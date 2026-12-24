fn set_prompt(app: &mut App, value: &str) {
    app.input = value.to_string();
    app.cursor = app.input.chars().count();
    app.sync_slash();
}
fn open_system_terminal(root: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        if Command::new("wt.exe")
            .args([
                "-w",
                "0",
                "new-tab",
                "--title",
                "Memnoth shell",
                "--startingDirectory",
            ])
            .arg(root)
            .current_dir(root)
            .spawn()
            .is_ok()
        {
            return Ok(());
        }
        Command::new("cmd.exe")
            .args(["/C", "start", "", "powershell.exe", "-NoExit", "-NoLogo"])
            .current_dir(root)
            .spawn()?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        let shell_path = root.to_string_lossy().replace('\'', "'\\''");
        let script = format!(
            "tell application \"Terminal\" to do script \"cd -- '{shell_path}'; exec $SHELL -l\""
        )
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
        Command::new("osascript").args(["-e", &script]).spawn()?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let candidates: [(&str, &[&str]); 4] = [
            ("x-terminal-emulator", &[]),
            ("gnome-terminal", &["--"]),
            ("konsole", &["--separate"]),
            ("xterm", &["-e", "sh", "-l"]),
        ];
        for (program, args) in candidates {
            if Command::new(program)
                .args(args)
                .current_dir(root)
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        anyhow::bail!("no supported terminal emulator was found")
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = root;
        anyhow::bail!("opening a system shell is not supported on this platform")
    }
}
