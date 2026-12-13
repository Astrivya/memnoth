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

/// Effective logging directive, resolved from the environment once at
/// process entry. `directive` is filter syntax as written by the user, or
/// `info` when only the boolean switch below asked for logging.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LogConfig {
    // Read by the subscriber initialisation when it lands; until then only
    // the tests (and the panic-hook gate via `is_some`) touch this struct.
    #[allow(dead_code)]
    directive: String,
}

/// Resolve the logging directive by precedence: `MEMNOTH_LOG`, then
/// `RUST_LOG`, then `MEMNOTH_DEBUG=1` (mapped to `info`). A value that is
/// empty or all whitespace counts as unset and falls through. The debug
/// switch is the same strict `=1` as the startup trace, so `true` or `0`
/// do not enable it. `None` means no logging was asked for.
///
/// The directive is carried verbatim; it is not validated here, so a
/// malformed filter cannot turn process entry into a panic.
fn log_config_from_env(
    memnoth_log: Option<&str>,
    rust_log: Option<&str>,
    memnoth_debug: Option<&str>,
) -> Option<LogConfig> {
    for value in [memnoth_log, rust_log] {
        let trimmed = value.map(str::trim).filter(|value| !value.is_empty());
        if let Some(directive) = trimmed {
            return Some(LogConfig {
                directive: directive.to_string(),
            });
        }
    }
    if memnoth_debug == Some("1") {
        return Some(LogConfig {
            directive: "info".to_string(),
        });
    }
    None
}

fn log_config() -> Option<LogConfig> {
    log_config_from_env(
        std::env::var("MEMNOTH_LOG").ok().as_deref(),
        std::env::var("RUST_LOG").ok().as_deref(),
        std::env::var("MEMNOTH_DEBUG").ok().as_deref(),
    )
}

/// One panic line: which thread, what it was told, and where. The message
/// shape matches what the default hook prints, so enabling the custom hook
/// changes the framing, not the facts.
fn panic_report_line(thread_name: &str, message: &str, location: Option<&str>) -> String {
    match location {
        Some(location) => format!("[panic] thread '{thread_name}' {message} at {location}"),
        None => format!("[panic] thread '{thread_name}' {message} (location unknown)"),
    }
}

/// The note printed when no backtrace was captured: how to ask for one.
/// Empty when a backtrace follows instead.
fn panic_backtrace_note(captured: bool) -> &'static str {
    if captured {
        ""
    } else {
        "note: run with RUST_BACKTRACE=1 for a backtrace"
    }
}

/// Install the panic hook. It reports the thread, message and location,
/// then the captured backtrace or the note above. Callers gate this on
/// logging having been asked for, so an ordinary run keeps the default
/// hook untouched. The hook is process-global, so installing it here also
/// covers the worker thread spawned below.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("<unnamed>");
        let message = if let Some(message) = info.payload().downcast_ref::<&str>() {
            (*message).to_string()
        } else if let Some(message) = info.payload().downcast_ref::<String>() {
            message.clone()
        } else {
            "unknown panic payload".to_string()
        };
        let location = info.location().map(|location| {
            format!(
                "{}:{}:{}",
                location.file(),
                location.line(),
                location.column()
            )
        });
        eprintln!(
            "{}",
            panic_report_line(thread_name, &message, location.as_deref())
        );
        let backtrace = std::backtrace::Backtrace::capture();
        if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
            eprintln!("{backtrace}");
        } else {
            let note = panic_backtrace_note(false);
            if !note.is_empty() {
                eprintln!("{note}");
            }
        }
    }));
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
    // Resolve the logging directive before the worker spawns. The tracing
    // subscriber itself is initialised once the crate providing it is a
    // dependency of this package — it is not one today, and no other binary
    // in this tree installs one to mirror — so until that dependency lands
    // this resolution gates the panic hook only, and `RUST_LOG` alone still
    // emits no tracing events. A `--debug` flag needs the clap surface in
    // `lib.rs`; `MEMNOTH_DEBUG=1` is the switch until then.
    let logging = log_config();
    if logging.is_some() {
        install_panic_hook();
    }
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
    use super::{
        LogConfig, log_config_from_env, panic_backtrace_note, panic_report_line,
        startup_trace_enabled_from, startup_trace_line,
    };

    fn directive(config: Option<LogConfig>) -> Option<String> {
        config.map(|config| config.directive)
    }

    #[test]
    fn startup_trace_is_on_only_for_one() {
        assert!(startup_trace_enabled_from(Some("1")));
        assert!(!startup_trace_enabled_from(Some("0")));
        assert!(!startup_trace_enabled_from(Some("true")));
        assert!(!startup_trace_enabled_from(Some("")));
        assert!(!startup_trace_enabled_from(None));
    }

    #[test]
    fn log_config_prefers_memnoth_log_then_rust_log_then_debug() {
        assert_eq!(
            directive(log_config_from_env(
                Some(" memnoth=debug "),
                Some("warn"),
                Some("1")
            )),
            Some("memnoth=debug".to_string())
        );
        assert_eq!(
            directive(log_config_from_env(None, Some("warn"), Some("1"))),
            Some("warn".to_string())
        );
        assert_eq!(
            directive(log_config_from_env(None, None, Some("1"))),
            Some("info".to_string())
        );
    }

    #[test]
    fn log_config_blank_values_fall_through() {
        assert_eq!(
            directive(log_config_from_env(Some(""), Some("warn"), None)),
            Some("warn".to_string())
        );
        assert_eq!(
            directive(log_config_from_env(Some("  "), Some(""), Some("1"))),
            Some("info".to_string())
        );
        assert_eq!(directive(log_config_from_env(Some(""), None, None)), None);
        assert_eq!(directive(log_config_from_env(None, Some(" "), None)), None);
    }

    #[test]
    fn memnoth_debug_maps_only_the_strict_one_to_info() {
        assert_eq!(
            directive(log_config_from_env(None, None, Some("1"))),
            Some("info".to_string())
        );
        for value in [Some("0"), Some("true"), Some(""), Some(" 1"), None] {
            assert_eq!(
                directive(log_config_from_env(None, None, value)),
                None,
                "MEMNOTH_DEBUG={value:?} must not enable logging"
            );
        }
    }

    #[test]
    fn panic_report_line_names_thread_message_and_location() {
        assert_eq!(
            panic_report_line("memnoth", "boom", Some("src/main.rs:12:3")),
            "[panic] thread 'memnoth' boom at src/main.rs:12:3"
        );
        assert_eq!(
            panic_report_line("memnoth", "boom", None),
            "[panic] thread 'memnoth' boom (location unknown)"
        );
    }

    #[test]
    fn panic_backtrace_note_is_only_for_a_missing_backtrace() {
        assert_eq!(panic_backtrace_note(true), "");
        assert_eq!(
            panic_backtrace_note(false),
            "note: run with RUST_BACKTRACE=1 for a backtrace"
        );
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
