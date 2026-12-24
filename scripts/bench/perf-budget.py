"""W12-05 perf budgets with a 10% regression gate.

Measures the process-level metrics that do not need a model or a network:
cold start (`version`), `--help`, `doctor`, and the peak RSS of a cold
`version` run. Recall at 10k beliefs is measured by the criterion bench
(`cargo bench -p memnoth-engine --bench recall`) and the TUI frame budget by
the Rust test `a_frame_stays_inside_the_perf_budget`; both are recorded in
the baseline so the gate names them instead of silently skipping them.

Usage:
    python scripts/bench/perf-budget.py --write   # (re)record ci/data/perf-baseline.json
    python scripts/bench/perf-budget.py --check   # fail if any metric regressed >10%
    python scripts/bench/perf-budget.py --check --strict-platform
    python scripts/bench/perf-budget.py --write --baseline ci/data/perf-baseline-linux.json

Options:
    --baseline PATH       baseline JSON (default: ci/data/perf-baseline.json)
    --strict-platform     a platform mismatch is a FAIL, not a skipped
                          relative comparison (evaluation.yml passes this)
    --self-test           run the check() unit cases and exit

The binary is `$MN_BIN`, else `./target/debug/memnoth(.exe)`, else `mn`.

The baseline records its profile and platform. The relative 10% gate only
compares like with like: a release image has different RSS from a debug build,
and Windows working sets differ from Linux ones. When either differs, the
absolute budgets still apply but the relative comparison is skipped rather
than reporting a regression that is only a profile or platform difference —
unless --strict-platform is given, in which case a platform mismatch fails
outright. The committed ci/data/perf-baseline.json was recorded on win32; the
evaluation workflow runs on ubuntu-latest, so its Linux baseline must be
recorded there (never fabricated or copied across platforms):

    MN_BIN=./target/release/memnoth python3 scripts/bench/perf-budget.py --write \\
        --baseline ci/data/perf-baseline-linux.json

Absolute budgets are read from the baseline JSON's `budgets` object (the
single source of truth, preserved across --write); DEFAULT_BUDGETS below is
only the fallback for a baseline that predates the field.
"""
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
BASELINE = os.path.join(HERE, "..", "ci", "perf-baseline.json")
TOLERANCE = 0.10
# Absolute ceilings — FALLBACK ONLY. The baseline JSON's `budgets` object is
# the single source check() reads; these defaults apply only to a baseline
# written before that field existed, and --write preserves a baseline's own
# budgets instead of overwriting them with these. Values are sane multiples
# of the win32-recorded baseline (cold 33.5ms, help 30.9ms, doctor 2257.2ms,
# RSS 7.2MB): ~7x for cold/help (CI noise on a 30ms metric is absolute, not
# relative), ~1.5x for doctor (already seconds; a tighter ceiling would flake
# on runner load), ~9x for RSS. The old 3500ms/250MB ceilings were 100x/35x
# the measured values and bounded nothing.
DEFAULT_BUDGETS = {
    "cold_start_ms": 250.0,
    "help_ms": 250.0,
    "doctor_ms": 3500.0,
    "idle_rss_mb": 64.0,
}
# Backwards-compatible alias for anything importing BUDGETS.
BUDGETS = DEFAULT_BUDGETS


def binary():
    env = os.environ.get("MN_BIN")
    if env:
        return env
    for name in ("memnoth.exe", "memnoth"):
        candidate = os.path.join(HERE, "..", "target", "debug", name)
        if os.path.isfile(candidate):
            return candidate
    return "mn"


def active_profile():
    """The Cargo profile of `MN_BIN`, used to keep the relative gate honest."""
    parts = os.environ.get("MN_BIN", "").replace("\\", "/").split("/")
    return "release" if "release" in parts else "debug"


def timed(args, env=None, runs=5):
    samples = []
    for _ in range(runs):
        started = time.perf_counter()
        done = subprocess.run(args, capture_output=True, text=True, env=env)
        samples.append((time.perf_counter() - started) * 1000.0)
        if done.returncode != 0:
            raise SystemExit(f"FAILED {' '.join(args)}: exit={done.returncode} {done.stderr[:200]}")
    return statistics.median(samples)


def peak_rss_mb(args, env=None):
    """Peak RSS (MB) of ONE child run, best available source per platform."""
    if os.name == "posix":
        # wait4() returns THIS child's rusage. The old RUSAGE_CHILDREN read
        # reported the maximum over every child waited so far (the timed
        # version/help/doctor runs included), which is not this run's RSS.
        proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
        _pid, status, rusage = os.wait4(proc.pid, 0)
        proc.returncode = os.waitstatus_to_exitcode(status)
        if proc.returncode != 0:
            raise SystemExit(f"FAILED {' '.join(args)}: exit={proc.returncode}")
        # ru_maxrss units: kilobytes on Linux, bytes on macOS.
        divisor = 1024.0 if sys.platform.startswith("linux") else 1024.0 * 1024.0
        return rusage.ru_maxrss / divisor
    if os.name == "nt":
        return windows_peak_rss_mb(args, env)
    try:
        import psutil  # type: ignore

        proc = psutil.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        proc.wait()
        return proc.memory_info().rss / (1024 * 1024)
    except Exception:
        return None


def windows_peak_rss_mb(args, env=None):
    """Poll GetProcessMemoryInfo while the child runs; peak working set."""
    import ctypes

    class Counters(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_ulong),
            ("PageFaultCount", ctypes.c_ulong),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    psapi = ctypes.windll.psapi
    get_info = psapi.GetProcessMemoryInfo
    get_info.argtypes = [ctypes.c_void_p, ctypes.POINTER(Counters), ctypes.c_ulong]
    proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=env)
    peak = 0
    while proc.poll() is None:
        counters = Counters()
        counters.cb = ctypes.sizeof(Counters)
        if get_info(proc._handle, ctypes.byref(counters), counters.cb):
            peak = max(peak, counters.PeakWorkingSetSize)
        time.sleep(0.01)
    return peak / (1024 * 1024) if peak else None


def measure():
    bin_path = binary()
    home = tempfile.mkdtemp(prefix="mn-perf-home-")
    env = dict(os.environ, MEMNOTH_HOME=os.path.join(home, "state"))
    result = {
        "profile": active_profile(),
        "platform": sys.platform,
        "cold_start_ms": round(timed([bin_path, "version"], env), 1),
        "help_ms": round(timed([bin_path, "--help"], env), 1),
        "doctor_ms": round(timed([bin_path, "--trust-folder", "doctor"], env), 1),
        "idle_rss_mb": peak_rss_mb([bin_path, "version"], env),
        # Measured elsewhere, recorded so the gate names them:
        "tui_frame_ms_budget": 25.0,
        "tui_frame_test": "a_frame_stays_inside_the_perf_budget (cargo test -p memnoth --lib)",
        "recall_10k": "cargo bench -p memnoth-engine --bench recall",
    }
    return result


def _budgets_from(baseline):
    """Absolute budgets: the baseline JSON is the single source of truth."""
    raw = baseline.get("budgets") if isinstance(baseline, dict) else None
    if not isinstance(raw, dict):
        raw = {}
    budgets = {}
    for key, default in DEFAULT_BUDGETS.items():
        value = raw.get(key, default)
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            value = default
        budgets[key] = float(value)
    return budgets


def _tolerance_from(baseline):
    value = baseline.get("tolerance") if isinstance(baseline, dict) else None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return TOLERANCE
    return float(value)


def check(current, baseline, strict_platform=False):
    failures = []
    budgets = _budgets_from(baseline)
    tolerance = _tolerance_from(baseline)
    platform_mismatch = bool(
        baseline.get("platform") and baseline["platform"] != current.get("platform")
    )
    profile_mismatch = bool(
        baseline.get("profile") and baseline["profile"] != current.get("profile")
    )
    if platform_mismatch and strict_platform:
        failures.append(
            f"platform mismatch: baseline recorded on {baseline.get('platform')!r} "
            f"but measured on {current.get('platform')!r}; re-record the baseline "
            "on this platform (see the --write --baseline note in this script's "
            "docstring) instead of comparing across platforms"
        )
    for key, budget in budgets.items():
        value = current.get(key)
        if value is None:
            failures.append(f"{key}: not measured on this platform")
            continue
        if value > budget:
            failures.append(f"{key}: {value} ms/MB exceeds absolute budget {budget}")
        ceiling = baseline.get(key)
        if ceiling is None:
            continue
        # Cross-profile and cross-platform comparisons measure the build, not
        # a regression: a release image and a debug image have different RSS,
        # and Windows and Linux report different working sets. The absolute
        # budget above still bounds every run. (With --strict-platform the
        # mismatch itself has already failed above.)
        if profile_mismatch or platform_mismatch:
            continue
        if value > ceiling * (1 + tolerance):
            failures.append(
                f"{key}: {value} regressed >{tolerance * 100:g}% over baseline {ceiling}"
            )
    return failures


def self_test():
    base_current = {
        "profile": "release",
        "platform": "linux",
        "cold_start_ms": 40.0,
        "help_ms": 40.0,
        "doctor_ms": 1000.0,
        "idle_rss_mb": 10.0,
    }
    base_baseline = {
        "profile": "release",
        "platform": "linux",
        "cold_start_ms": 38.0,
        "help_ms": 38.0,
        "doctor_ms": 1000.0,
        "idle_rss_mb": 10.0,
        "budgets": dict(DEFAULT_BUDGETS),
    }
    cases = []

    def case(label, current, baseline, strict, expect_failure_substr):
        failures = check(current, baseline, strict_platform=strict)
        if expect_failure_substr is None:
            cases.append((label, not failures, f"expected pass, got {failures}"))
        else:
            cases.append(
                (
                    label,
                    any(expect_failure_substr in f for f in failures),
                    f"expected failure containing {expect_failure_substr!r}, got {failures}",
                )
            )

    case("same platform within tolerance passes", dict(base_current), dict(base_baseline), False, None)
    case(
        "same-platform regression >tolerance fails",
        {**base_current, "cold_start_ms": 50.0},
        dict(base_baseline),
        False,
        "cold_start_ms: 50.0 regressed",
    )
    case(
        "cross-platform regression is skipped without --strict-platform",
        {**base_current, "cold_start_ms": 50.0, "platform": "win32"},
        dict(base_baseline),
        False,
        None,
    )
    case(
        "cross-platform mismatch fails with --strict-platform",
        {**base_current, "platform": "win32"},
        dict(base_baseline),
        True,
        "platform mismatch",
    )
    tight = dict(base_baseline)
    tight["budgets"] = {**DEFAULT_BUDGETS, "cold_start_ms": 10.0}
    case(
        "budgets come from the baseline JSON, not the code defaults",
        dict(base_current),
        tight,
        False,
        "exceeds absolute budget 10.0",
    )
    case(
        "missing measurement fails closed",
        {**base_current, "idle_rss_mb": None},
        dict(base_baseline),
        False,
        "idle_rss_mb: not measured",
    )

    print("SELF TEST (check cases)")
    all_passed = True
    for label, passed, detail in cases:
        print(f"  [{'PASS' if passed else 'FAIL'}] {label}: {detail}")
        all_passed = all_passed and passed
    print("SELF TEST RESULT: " + ("PASS" if all_passed else "FAIL"))
    return 0 if all_passed else 1


def main(argv=None):
    import argparse

    parser = argparse.ArgumentParser(description="Perf budgets with a regression gate.")
    parser.add_argument("--write", action="store_true", help="(re)record the baseline")
    parser.add_argument("--check", action="store_true", help="check against the baseline (default)")
    parser.add_argument(
        "--strict-platform",
        action="store_true",
        help="fail on a baseline/current platform mismatch instead of skipping the relative gate",
    )
    parser.add_argument(
        "--baseline",
        default=BASELINE,
        help="baseline JSON path (default: ci/data/perf-baseline.json)",
    )
    parser.add_argument("--self-test", action="store_true", help="run check() unit cases and exit")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    if args.write:
        baseline = measure()
        # Budgets and tolerance live in the JSON (single source): preserve an
        # existing baseline's values rather than overwriting them from code.
        existing = {}
        if os.path.isfile(args.baseline):
            try:
                with open(args.baseline, encoding="utf-8") as fh:
                    existing = json.load(fh)
            except (OSError, ValueError):
                existing = {}
        baseline["tolerance"] = _tolerance_from(existing) if existing else TOLERANCE
        baseline["budgets"] = _budgets_from(existing) if existing else dict(DEFAULT_BUDGETS)
        parent = os.path.dirname(os.path.abspath(args.baseline))
        os.makedirs(parent, exist_ok=True)
        with open(args.baseline, "w", encoding="utf-8") as fh:
            json.dump(baseline, fh, indent=2)
            fh.write("\n")
        print("baseline written:", args.baseline, json.dumps(baseline))
        return 0
    if not os.path.isfile(args.baseline):
        print(f"no baseline at {args.baseline}; run with --write first", file=sys.stderr)
        return 2
    with open(args.baseline, encoding="utf-8") as fh:
        baseline = json.load(fh)
    current = measure()
    if (
        baseline.get("platform")
        and baseline["platform"] != current.get("platform")
        and not args.strict_platform
    ):
        print(
            f"note: baseline platform {baseline['platform']!r} != current "
            f"{current.get('platform')!r}; relative gate skipped, absolute budgets still apply",
            file=sys.stderr,
        )
    failures = check(current, baseline, strict_platform=args.strict_platform)
    if failures:
        for failure in failures:
            print("REGRESSION", failure)
        return 1
    print("perf budget OK:", json.dumps(current))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
