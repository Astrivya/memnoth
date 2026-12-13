// `memnoth` — see `lib.rs` for the whole product. This file is the door.
// A plain comment, not `//!`: `src/bin/mn.rs` `include!`s this file, and an
// inner doc comment is only legal at the crate root it was written for.

/// Milestone line for the env-gated startup trace: a name plus elapsed whole
/// milliseconds since process start. The number is a measurement only; no
/// budget or threshold is implied by it.
fn startup_trace_line(milestone: &str, elapsed_ms: u128) -> String {
    format!("[startup-trace] {milestone} elapsed_ms={elapsed_ms}")
}

/// `MEMNOTH_STARTUP_TRACE=1` enables the trace. Any other value, or unset,
/// leaves it off — the same strict `=1` switch used for the other opt-in
/// `MEMNOTH_*` toggles in this tree.
fn startup_trace_enabled_from(value: Option<&str>) -> bool {
    value == Some("1")
}

fn startup_trace_enabled() -> bool {
    startup_trace_enabled_from(std::env::var("MEMNOTH_STARTUP_TRACE").ok().as_deref())
}

/// Clock for the startup trace. `Copy` so the worker thread and the joining
/// thread read the same start instant.
#[derive(Clone, Copy)]
struct StartupTrace {
    enabled: bool,
    start: std::time::Instant,
}

impl StartupTrace {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            start: std::time::Instant::now(),
        }
    }

    fn mark(&self, milestone: &str) {
        if self.enabled {
            eprintln!(
                "{}",
                startup_trace_line(milestone, self.start.elapsed().as_millis())
            );
        }
    }
}

fn main() -> std::process::ExitCode {
    // The startup-trace seams reachable from this file bracket the call into
    // `memnoth::run`: process entry here, run entry on the worker just before
    // the call, and run completion here after the join (both marks sit
    // outside any TUI the run may have driven). Milestones inside that call
    // are not visible from here.
    let trace = StartupTrace::new(startup_trace_enabled());
    trace.mark("process_start");
    // clap builds the whole verb tree recursively, and a debug build's frames are
    // large enough that the command tree alone overflows Windows' 1 MB main
    // stack before the first verb runs (`memnoth --version` died with
    // STATUS_STACK_OVERFLOW). Give the one worker that runs the product room;
    // nothing about the CLI changes, and the main thread only waits.
    let worker = std::thread::Builder::new()
        .name("memnoth".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            trace.mark("run_entry");
            memnoth::run()
        });
    match worker {
        Ok(worker) => {
            let code = worker.join().unwrap_or(std::process::ExitCode::FAILURE);
            trace.mark("run_done");
            code
        }
        // Spawning a thread can only fail when the process cannot allocate one;
        // running inline would then hit the same stack limit, so report it.
        Err(err) => {
            trace.mark("spawn_failed");
            eprintln!("memnoth: cannot start: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{startup_trace_enabled_from, startup_trace_line};

    #[test]
    fn startup_trace_is_on_only_for_one() {
        assert!(startup_trace_enabled_from(Some("1")));
        assert!(!startup_trace_enabled_from(Some("0")));
        assert!(!startup_trace_enabled_from(Some("true")));
        assert!(!startup_trace_enabled_from(Some("")));
        assert!(!startup_trace_enabled_from(None));
    }

    #[test]
    fn startup_trace_line_names_the_milestone_and_elapsed_ms() {
        assert_eq!(
            startup_trace_line("process_start", 0),
            "[startup-trace] process_start elapsed_ms=0"
        );
        assert_eq!(
            startup_trace_line("run_done", 42),
            "[startup-trace] run_done elapsed_ms=42"
        );
    }
}
