/// Name the window after the session, the turn state, or the finished turn.
/// Control characters are stripped: a session title is user text.
fn set_terminal_title(title: &str) {
    let clean: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(120)
        .collect();
    let mut out = io::stdout();
    let _ = write!(out, "\x1b]0;{clean}\x07");
    let _ = out.flush();
}
/// One audible mark for work that finished while the window was out of focus.
/// Never called on a guess: focus reporting must have said the terminal lost
/// focus, or the bell would interrupt someone already reading the answer.
fn ring_terminal_bell() {
    let mut out = io::stdout();
    let _ = out.write_all(b"\x07");
    let _ = out.flush();
}
/// Leave raw mode and the alternate screen, on every path.
struct RestoreTerminal {
    output_code_page: Option<u32>,
}
impl Drop for RestoreTerminal {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let mut out = io::stdout();
        set_terminal_title("memnoth");
        // Optional modes can be unsupported on Windows. A failure resetting
        // one must never skip returning to the shell screen or cursor.
        let _ = execute!(out, PopKeyboardEnhancementFlags);
        let _ = execute!(out, DisableFocusChange);
        let _ = execute!(out, DisableMouseCapture);
        let _ = execute!(out, DisableBracketedPaste);
        let _ = execute!(out, LeaveAlternateScreen);
        let _ = execute!(out, Show);
        let _ = out.flush();
        restore_console_output_code_page(self.output_code_page);
    }
}
fn resume_command(name: &str) -> String {
    if !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return format!("memnoth --resume {name}");
    }
    // Quote the complete option so even names starting with '-' are values.
    #[cfg(windows)]
    let escaped = {
        let mut quoted = String::new();
        for ch in name.chars() {
            if matches!(ch, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
                quoted.push('\'');
            }
            quoted.push(ch);
        }
        quoted
    };
    #[cfg(not(windows))]
    let escaped = name.replace('\'', "'\\''");
    format!("memnoth '--resume={escaped}'")
}
/// One command, ready to spawn, with the boundary that will (or will not) hold it.
struct Launch {
    program: String,
    args: Vec<String>,
    confinement: memnoth_sandbox::Confinement,
}
/// Decide the argv for a command line and confine it where this machine can.
///
/// The plan is applied here rather than in the child, because there is no child
/// yet: `bwrap` *is* the child, and its argv is the boundary.
fn launch_shell(ctx: &AppContext, cmd: &str) -> Launch {
    let (program, args) = jobs::shell_argv(cmd);
    let mut argv = vec![program.clone()];
    argv.extend(args.iter().cloned());
    let confinement = match shell_plan(ctx) {
        Ok(plan) => memnoth_sandbox::confine(&plan, &ctx.root, &argv),
        Err(error) => memnoth_sandbox::Confinement::Unavailable {
            reason: format!("{error:#}"),
        },
    };
    match confinement.confined_argv() {
        Some((wrapped, wrapped_args)) => Launch {
            program: wrapped,
            args: wrapped_args,
            confinement,
        },
        None => Launch {
            program,
            args,
            confinement,
        },
    }
}
