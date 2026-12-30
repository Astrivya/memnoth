//! Focused regression tests for `mcp add`, the one-click client registration.
//!
//! Every run uses a real process with HOME/USERPROFILE/APPDATA/XDG_CONFIG_HOME
//! pointed at a tempdir and an empty PATH. That matters: the Zed path used to
//! consult the ambient `%APPDATA%`, which sent a sandbox caller to the real
//! user's settings file. No config outside the tempdir is read or written, no
//! host CLI is found unless a test installs a fake one, and no token or network
//! is involved.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_memnoth");

struct Sandbox {
    dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("work");
        let home = dir.path().join("home");
        let bin = home.join("bin");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        // A file that exists but is not executable: `verify_written` picks it as
        // MEMNOTH_MCP_BIN and fails fast, so a test never spawns a real server.
        let fake_server = bin.join("not-a-server");
        std::fs::write(&fake_server, b"not executable\n").unwrap();
        Self {
            dir,
            root,
            home,
            bin,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_with_env(args, &[])
    }

    fn run_with_env(&self, args: &[&str], extra: &[(&str, &str)]) -> Output {
        let mut command = Command::new(BIN);
        command
            .arg("--trust-folder")
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .env("MEMNOTH_HOME", self.home.join(".memnoth"))
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("AppData").join("Roaming"))
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("PATH", &self.bin)
            .env("MEMNOTH_MCP_BIN", self.bin.join("not-a-server"))
            // Env-named host directories and the bearer env are the
            // developer's ambient state, not the sandbox's: a test that
            // wants one sets it explicitly through `run_with_env`.
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("MEMNOTH_MCP_TOKEN");
        for (key, value) in extra {
            command.env(key, value);
        }
        command.output().unwrap()
    }

    fn text(output: &Output) -> String {
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        text
    }

    fn json(output: &Output) -> serde_json::Value {
        serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("not JSON ({error}): {}", Self::text(output)))
    }

    fn zed_settings(&self) -> PathBuf {
        if cfg!(windows) {
            self.home
                .join("AppData")
                .join("Roaming")
                .join("Zed")
                .join("settings.json")
        } else {
            self.home.join(".config").join("zed").join("settings.json")
        }
    }

    fn write_zed_settings(&self, text: &str) {
        let path = self.zed_settings();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// A JSONC settings file with both comment styles, trailing commas, and a
/// server and a key that are not ours. Every one of those must survive `add`.
const ZED_JSONC: &str = r#"{
  // keep: the user's theme
  "theme": "One Dark",
  "context_servers": {
    /* another server the user owns */
    "other": { "command": "node", "args": ["other.js"], },
  },
}
"#;

/// Test-only JSONC reader: the production mask is exercised through the real
/// binary in the tests below; this just lets the assertions read the result.
fn parse_jsonc(text: &str) -> serde_json::Value {
    let chars: Vec<char> = text.chars().collect();
    let mut stripped = String::new();
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            stripped.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            stripped.push(ch);
            index += 1;
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(chars.len());
            stripped.push(' ');
            continue;
        }
        stripped.push(ch);
        index += 1;
    }
    let chars: Vec<char> = stripped.chars().collect();
    let mut clean = String::new();
    let mut in_string = false;
    let mut escaped = false;
    let mut pending: Option<usize> = None;
    for ch in chars {
        if in_string {
            clean.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                pending = None;
                clean.push(ch);
            }
            ',' => {
                pending = Some(clean.len());
                clean.push(ch);
            }
            '}' | ']' => {
                if let Some(at) = pending.take() {
                    clean.replace_range(at..at + 1, " ");
                }
                clean.push(ch);
            }
            ch if ch.is_whitespace() => clean.push(ch),
            _ => {
                pending = None;
                clean.push(ch);
            }
        }
    }
    serde_json::from_str(&clean).expect("edited Zed settings must still parse as JSONC")
}

/// The four clients named on the marketing site must all accept the one-click
/// `--local` path and get a stdio entry with the resolved vault and the
/// read-only flag. No token is involved, so none can leak into a shared config.
#[test]
fn local_registration_writes_all_four_advertised_clients() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "claude,cursor,codex,zed",
        "--json",
    ]);
    // The sandbox server binary is deliberately bogus, so the per-client
    // verification probe is attempted and fails: exit 1, config still written.
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));
    let value = Sandbox::json(&output);
    let data = &value["data"];
    assert_eq!(data["local"], true);
    assert_eq!(data["url"], "");
    assert_eq!(data["token_used"], false);
    assert_eq!(data["read_only"], true);
    assert_eq!(data["profile"], "memory");
    assert_eq!(data["verification"]["ok"], false, "{data}");
    assert_eq!(data["verification"]["attempted"], true, "{data}");

    let results = data["results"].as_array().unwrap();
    assert_eq!(results.len(), 4, "{results:?}");
    for row in results {
        assert_eq!(row["ok"], true, "{}", row["detail"]);
        assert!(
            Path::new(row["path"].as_str().unwrap()).starts_with(sandbox.dir.path()),
            "config path escaped the sandbox: {}",
            row["path"]
        );
    }

    let vault = data["vault"].as_str().unwrap();
    for config in [
        sandbox.home.join(".claude.json"),
        sandbox.home.join(".cursor").join("mcp.json"),
    ] {
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap();
        let entry = &root["mcpServers"]["memnoth"];
        assert!(
            entry["command"].as_str().unwrap().contains("memnoth"),
            "{entry}"
        );
        assert_eq!(entry["args"][0], "mcp");
        assert_eq!(entry["args"][1], "serve");
        assert_eq!(entry["args"][2], "--db");
        assert_eq!(entry["args"][3], vault);
        assert_eq!(entry["env"]["MEMNOTH_MCP_PROFILE"], "memory");
        assert_eq!(entry["env"]["MEMNOTH_MCP_READ_ONLY"], "1");
        assert!(entry.get("url").is_none(), "{entry}");
        assert!(entry.get("headers").is_none(), "{entry}");
        if config == sandbox.home.join(".claude.json") {
            assert_eq!(entry["type"], "stdio", "{entry}");
        }
    }

    let codex = std::fs::read_to_string(sandbox.home.join(".codex").join("config.toml")).unwrap();
    let codex: toml::Value = toml::from_str(&codex).unwrap();
    let entry = codex
        .get("mcp_servers")
        .and_then(|servers| servers.get("memnoth"))
        .unwrap();
    assert_eq!(
        entry.get("command").and_then(toml::Value::as_str).unwrap(),
        data["command"].as_str().unwrap()
    );
    assert!(entry.get("url").is_none(), "{entry:?}");
    assert_eq!(
        entry
            .get("env")
            .and_then(|env| env.get("MEMNOTH_MCP_READ_ONLY"))
            .and_then(toml::Value::as_str),
        Some("1")
    );

    let zed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.zed_settings()).unwrap()).unwrap();
    let entry = &zed["context_servers"]["memnoth"];
    assert_eq!(entry["args"][2], "--db");
    assert_eq!(entry["args"][3], vault);
    assert_eq!(entry["env"]["MEMNOTH_MCP_READ_ONLY"], "1");
}

/// `--allow-writes` is an actual `MEMNOTH_MCP_READ_ONLY=0` in the written
/// config, and the human-readable report must stop claiming read-only mode.
#[test]
fn allow_writes_changes_the_config_and_the_report() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "cursor",
        "--allow-writes",
    ]);
    let text = Sandbox::text(&output);
    assert_eq!(output.status.code(), Some(1), "{text}");
    assert!(text.contains("FAILED"), "{text}");
    assert!(
        text.contains("writes     allowed (--allow-writes)"),
        "{text}"
    );
    assert!(!text.contains("writes     read-only"), "{text}");

    let config = std::fs::read_to_string(sandbox.home.join(".cursor").join("mcp.json")).unwrap();
    let config: serde_json::Value = serde_json::from_str(&config).unwrap();
    assert_eq!(
        config["mcpServers"]["memnoth"]["env"]["MEMNOTH_MCP_READ_ONLY"],
        "0"
    );
}

/// An env-named config directory is where the host reads its config, so it
/// is where this CLI must write it — never the home-derived default.
#[test]
fn an_env_named_config_dir_is_honoured_for_codex() {
    let sandbox = Sandbox::new();
    let named = sandbox.home.join("codex-alt");
    let output = sandbox.run_with_env(
        &["mcp", "add", "--local", "--clients", "codex"],
        &[("CODEX_HOME", named.to_str().unwrap())],
    );
    // Bogus sandbox server: the verification probe fails, the config stands.
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));

    let text = std::fs::read_to_string(named.join("config.toml")).unwrap();
    assert!(
        !sandbox.home.join(".codex").join("config.toml").exists(),
        "the home-derived config must not be written while the env dir is named"
    );
    let root: toml::Value = toml::from_str(&text).unwrap();
    let entry = root
        .get("mcp_servers")
        .and_then(|servers| servers.get("memnoth"))
        .expect("memnoth entry");
    // The roomier budgets and state-change prompts travel with the entry.
    assert_eq!(entry["startup_timeout_sec"], toml::Value::Integer(30));
    assert_eq!(entry["tool_timeout_sec"], toml::Value::Integer(300));
    assert_eq!(
        entry["default_tools_approval_mode"],
        toml::Value::String("writes".to_string())
    );
    // A read-only local entry denies the tools that would refuse, and only
    // those: the search tools must stay reachable.
    let disabled: Vec<&str> = entry["disabled_tools"]
        .as_array()
        .expect("disabled_tools")
        .iter()
        .filter_map(toml::Value::as_str)
        .collect();
    assert!(disabled.contains(&"mem_add_fact"), "{disabled:?}");
    assert!(
        !disabled.contains(&"kg_index"),
        "the server allows kg_index while read-only: {disabled:?}"
    );
    assert!(!disabled.contains(&"mem_search"), "{disabled:?}");
    assert!(!disabled.contains(&"mem_find_facts"), "{disabled:?}");
    assert!(!disabled.contains(&"think"), "{disabled:?}");
}

#[test]
fn an_env_named_config_dir_is_honoured_for_claude() {
    let sandbox = Sandbox::new();
    let named = sandbox.home.join("claude-alt");
    let output = sandbox.run_with_env(
        &["mcp", "add", "--local", "--clients", "claude"],
        &[("CLAUDE_CONFIG_DIR", named.to_str().unwrap())],
    );
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));

    assert!(
        !sandbox.home.join(".claude.json").exists(),
        "the home-derived config must not be written while the env dir is named"
    );
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(named.join(".claude.json")).unwrap())
            .unwrap();
    let entry = &root["mcpServers"]["memnoth"];
    assert_eq!(entry["type"], "stdio", "{entry}");
    assert!(entry.get("url").is_none(), "{entry}");
}

/// Without the host binary the HTTP registration is written directly, and a
/// url-only entry must still name its transport or the host reads it as a
/// local process and skips it.
#[test]
fn a_direct_http_registration_names_its_transport() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--clients",
        "claude",
        "--url",
        "http://127.0.0.1:9/mcp",
        "--token",
        "direct-token",
    ]);
    // Closed loopback port: the verification probe fails, the config stands.
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));

    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.home.join(".claude.json")).unwrap())
            .unwrap();
    let entry = &root["mcpServers"]["memnoth"];
    assert_eq!(entry["type"], "http", "{entry}");
    assert_eq!(entry["url"], "http://127.0.0.1:9/mcp", "{entry}");
    assert_eq!(
        entry["headers"]["Authorization"], "Bearer direct-token",
        "{entry}"
    );
}

/// When the token came from the environment, a host with bearer indirection
/// gets the env var's name — the literal token never lands in its config.
#[test]
fn an_env_sourced_token_is_written_as_an_env_var_name_for_codex() {
    let sandbox = Sandbox::new();
    let output = sandbox.run_with_env(
        &[
            "mcp",
            "add",
            "--clients",
            "codex",
            "--url",
            "http://127.0.0.1:9/mcp",
        ],
        &[("MEMNOTH_MCP_TOKEN", "env-secret-token")],
    );
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));

    let text = std::fs::read_to_string(sandbox.home.join(".codex").join("config.toml")).unwrap();
    assert!(
        text.contains("bearer_token_env_var = \"MEMNOTH_MCP_TOKEN\""),
        "{text}"
    );
    assert!(
        !text.contains("env-secret-token"),
        "the literal token must not be written: {text}"
    );
    assert!(!text.contains("disabled_tools"), "{text}");
    let root: toml::Value = toml::from_str(&text).unwrap();
    let entry = &root["mcp_servers"]["memnoth"];
    assert_eq!(entry["startup_timeout_sec"], toml::Value::Integer(30));
    assert_eq!(entry["tool_timeout_sec"], toml::Value::Integer(300));
    assert_eq!(
        entry["default_tools_approval_mode"],
        toml::Value::String("writes".to_string())
    );
}

/// A dry run resolves paths but creates neither client configs, the persisted
/// CLI config, nor the team vault directory.
#[test]
fn dry_run_changes_nothing_including_team_directory() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "cursor,codex,zed",
        "--team",
        "acme",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let data = &Sandbox::json(&output)["data"];
    assert_eq!(data["dry_run"], true);
    assert_eq!(
        data["vault"].as_str().unwrap(),
        sandbox
            .home
            .join(".memnoth")
            .join("teams")
            .join("acme")
            .join("vault.db")
            .to_string_lossy()
            .as_ref()
    );
    assert!(!sandbox.home.join(".memnoth").join("teams").exists());
    assert!(!sandbox.home.join(".cursor").exists());
    assert!(!sandbox.home.join(".codex").exists());
    assert!(!sandbox.zed_settings().exists());
    assert!(!sandbox.home.join(".memnoth").join("config.toml").exists());

    // The same command without --dry-run creates exactly the team directory.
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "cursor",
        "--team",
        "acme",
        "--json",
    ]);
    // Bogus sandbox server: verification attempted and failed -> exit 1.
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));
    assert!(
        sandbox
            .home
            .join(".memnoth")
            .join("teams")
            .join("acme")
            .is_dir()
    );
}

/// `--clients` accepts exactly the advertised names; a typo fails instead of
/// silently registering nothing.
#[test]
fn unknown_client_name_is_refused() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zen", "--dry-run"]);
    assert_ne!(output.status.code(), Some(0));
    assert!(
        Sandbox::text(&output).contains("unknown client"),
        "{}",
        Sandbox::text(&output)
    );
}

/// When Claude Code owns its config, `mcp add` must ask its CLI to register the
/// stdio server with the read-only environment rather than guessing the shape.
#[test]
fn claude_registration_uses_the_host_cli_with_stdio_arguments() {
    let sandbox = Sandbox::new();
    let log = sandbox.home.join("claude-args.txt");
    install_fake_claude(&sandbox.bin, &log);

    let output = Command::new(BIN)
        .arg("--trust-folder")
        .arg("--root")
        .arg(&sandbox.root)
        .args(["mcp", "add", "--local", "--clients", "claude", "--json"])
        .env("MEMNOTH_HOME", sandbox.home.join(".memnoth"))
        .env("HOME", &sandbox.home)
        .env("USERPROFILE", &sandbox.home)
        .env("APPDATA", sandbox.home.join("AppData").join("Roaming"))
        .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
        .env("PATH", &sandbox.bin)
        .env("MEMNOTH_MCP_BIN", sandbox.bin.join("not-a-server"))
        .env("FAKE_CLAUDE_LOG", &log)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));

    let args = std::fs::read_to_string(&log).unwrap_or_else(|_| {
        panic!(
            "fake claude was not called; output: {}",
            Sandbox::text(&output)
        )
    });
    for expected in [
        "mcp add memnoth --scope user --transport stdio",
        "--env MEMNOTH_MCP_PROFILE=memory",
        "--env MEMNOTH_MCP_READ_ONLY=1",
        "-- ",
        "mcp serve --db ",
    ] {
        assert!(args.contains(expected), "missing {expected:?} in {args:?}");
    }
}

/// A machine that already has a `memnoth` entry cannot just add it again:
/// Claude Code refuses the second add and has no `--force`. `mcp add` must
/// remove the user-scope entry and register again instead of failing, or a
/// second `mn setup` reports every configured host as "not configured".
#[test]
fn existing_claude_registration_is_replaced_instead_of_failing() {
    let sandbox = Sandbox::new();
    let log = sandbox.home.join("claude-args.txt");
    let marker = sandbox.home.join("claude-has-memnoth");
    std::fs::write(&marker, "seeded\n").unwrap();
    install_stateful_claude(&sandbox.bin, &log, &marker);

    let output = Command::new(BIN)
        .arg("--trust-folder")
        .arg("--root")
        .arg(&sandbox.root)
        .args(["mcp", "add", "--local", "--clients", "claude", "--json"])
        .env("MEMNOTH_HOME", sandbox.home.join(".memnoth"))
        .env("HOME", &sandbox.home)
        .env("USERPROFILE", &sandbox.home)
        .env("APPDATA", sandbox.home.join("AppData").join("Roaming"))
        .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
        .env("PATH", &sandbox.bin)
        .env("MEMNOTH_MCP_BIN", sandbox.bin.join("not-a-server"))
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let args = std::fs::read_to_string(&log).expect("fake claude was not called");
    let removed = args
        .find("mcp remove memnoth --scope user")
        .unwrap_or_else(|| panic!("no remove between the two adds: {args:?}"));
    let readded = args
        .rfind("mcp add memnoth")
        .unwrap_or_else(|| panic!("the add was never retried: {args:?}"));
    assert!(
        removed < readded,
        "the remove must come before the retried add: {args:?}"
    );
    assert!(
        marker_is_taken(&marker),
        "the retried add must leave the name registered: {args:?}"
    );
    assert!(
        Sandbox::text(&output).contains("replaced the existing `memnoth` entry"),
        "{}",
        Sandbox::text(&output)
    );
}

/// The seeded marker says "already registered"; an empty or missing marker says
/// "not registered". Windows deletes the file, POSIX truncates it.
fn marker_is_taken(marker: &Path) -> bool {
    std::fs::read_to_string(marker)
        .map(|text| !text.trim().is_empty())
        .unwrap_or(false)
}

#[cfg(windows)]
fn install_stateful_claude(bin: &Path, log: &Path, marker: &Path) {
    let script = bin.join("claude.cmd");
    // Only cmd builtins: PATH is the sandbox, so `findstr` would not resolve.
    let body = format!(
        "@echo off\r\n\
         echo %*>>\"{}\"\r\n\
         if \"%1 %2 %3\"==\"mcp remove memnoth\" goto remove\r\n\
         if exist \"{}\" (\r\n\
         \x20 echo MCP server memnoth already exists in user config 1>&2\r\n\
         \x20 exit /b 1\r\n\
         )\r\n\
         >\"{}\" echo seeded\r\n\
         exit /b 0\r\n\
         :remove\r\n\
         if exist \"{}\" del \"{}\"\r\n\
         exit /b 0\r\n",
        log.display(),
        marker.display(),
        marker.display(),
        marker.display(),
        marker.display()
    );
    std::fs::write(&script, body).unwrap();
}

#[cfg(not(windows))]
fn install_stateful_claude(bin: &Path, log: &Path, marker: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = bin.join("claude");
    // Only shell builtins: PATH is the sandbox, so `rm` would not resolve.
    let body = format!(
        "#!/bin/sh\n\
         echo \"$*\" >> \"{log}\"\n\
         case \"$*\" in\n\
         \x20 *\"mcp remove\"*) : > \"{marker}\"; exit 0 ;;\n\
         esac\n\
         if [ -s \"{marker}\" ]; then\n\
         \x20 echo \"MCP server memnoth already exists in user config\" >&2\n\
         \x20 exit 1\n\
         fi\n\
         echo seeded > \"{marker}\"\n\
         exit 0\n",
        log = log.display(),
        marker = marker.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
}

#[cfg(windows)]
fn install_fake_claude(bin: &Path, log: &Path) {
    let script = bin.join("claude.cmd");
    std::fs::write(
        &script,
        format!("@echo off\r\necho %* > \"{}\"\r\n", log.display()),
    )
    .unwrap();
}

#[cfg(not(windows))]
fn install_fake_claude(bin: &Path, log: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let script = bin.join("claude");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s\\n' \"$*\" > \"{}\"\n", log.display()),
    )
    .unwrap();
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
}

/// A commented Zed settings file is now written directly: the comments, the
/// trailing commas, the unrelated key and the other server all survive, and
/// the Command Palette snippet is no longer the only outcome.
#[test]
fn zed_jsonc_is_written_with_comments_and_unrelated_settings_preserved() {
    let sandbox = Sandbox::new();
    sandbox.write_zed_settings(ZED_JSONC);

    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));
    let data = &Sandbox::json(&output)["data"];
    let results = data["results"].as_array().unwrap();
    assert_eq!(results.len(), 1, "{results:?}");
    assert_eq!(results[0]["ok"], true, "{}", results[0]["detail"]);
    assert_eq!(results[0]["registered"], true, "{}", results[0]["detail"]);
    let snippets = data["snippets"].as_array().unwrap();
    assert!(
        !snippets.iter().any(|snippet| snippet
            .as_str()
            .is_some_and(|s| s.contains("Command Palette"))),
        "a written config must not fall back to the snippet: {snippets:?}"
    );

    let written = std::fs::read_to_string(sandbox.zed_settings()).unwrap();
    assert!(written.contains("// keep: the user's theme"), "{written}");
    assert!(
        written.contains("/* another server the user owns */"),
        "{written}"
    );
    let root = parse_jsonc(&written);
    assert_eq!(root["theme"], "One Dark");
    assert_eq!(root["context_servers"]["other"]["command"], "node");
    let entry = &root["context_servers"]["memnoth"];
    assert_eq!(entry["args"][0], "mcp");
    assert_eq!(entry["args"][1], "serve");
    assert_eq!(entry["env"]["MEMNOTH_MCP_READ_ONLY"], "1");
    assert!(entry.get("url").is_none(), "{entry}");
}

/// Re-running `add` updates the same entry in place instead of appending a
/// second one, and leaves an already-correct file byte-identical.
#[test]
fn zed_jsonc_re_add_is_idempotent() {
    let sandbox = Sandbox::new();
    sandbox.write_zed_settings(ZED_JSONC);

    let first = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_eq!(first.status.code(), Some(1), "{}", Sandbox::text(&first));
    let once = std::fs::read_to_string(sandbox.zed_settings()).unwrap();

    let second = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_eq!(second.status.code(), Some(1), "{}", Sandbox::text(&second));
    let twice = std::fs::read_to_string(sandbox.zed_settings()).unwrap();
    assert_eq!(once, twice, "a second add must not change the file");

    let root = parse_jsonc(&twice);
    let servers = root["context_servers"].as_object().unwrap();
    assert_eq!(servers.keys().filter(|key| *key == "memnoth").count(), 1);
    assert!(twice.contains("// keep: the user's theme"), "{twice}");
}

/// Fields inside an existing memnoth entry that we do not own survive the
/// update, and switching to local mode drops the stale HTTP fields.
#[test]
fn zed_jsonc_updates_an_existing_entry_without_touching_its_neighbours() {
    let sandbox = Sandbox::new();
    sandbox.write_zed_settings(
        "{\n  // top note\n  \"context_servers\": {\n    \"memnoth\": {\n      \"url\": \"https://old.example/mcp\",\n      \"custom_field\": \"keep me\",\n    },\n    \"other\": { \"command\": \"node\" },\n  },\n}\n",
    );

    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));

    let written = std::fs::read_to_string(sandbox.zed_settings()).unwrap();
    assert!(written.contains("// top note"), "{written}");
    assert!(written.contains("keep me"), "{written}");
    let root = parse_jsonc(&written);
    let entry = &root["context_servers"]["memnoth"];
    assert_eq!(entry["custom_field"], "keep me");
    assert!(!entry["command"].as_str().unwrap().is_empty());
    assert!(entry.get("url").is_none(), "{entry}");
    assert_eq!(root["context_servers"]["other"]["command"], "node");
}

/// A Zed settings file that is not valid even as JSONC is never rewritten:
/// the command fails and the file is left byte-for-byte untouched.
#[test]
fn zed_malformed_jsonc_fails_closed() {
    let sandbox = Sandbox::new();
    let original = "{\n  // broken\n  \"context_servers\": { \"memnoth\": {\n";
    sandbox.write_zed_settings(original);

    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let text = Sandbox::text(&output);
    assert!(text.contains("refusing to rewrite"), "{text}");
    assert_eq!(
        std::fs::read_to_string(sandbox.zed_settings()).unwrap(),
        original
    );
}

/// Fail closed on a shape we cannot safely edit, too, not just broken syntax.
#[test]
fn zed_jsonc_with_a_non_object_context_servers_fails_closed() {
    let sandbox = Sandbox::new();
    let original = "{\n  // note\n  \"context_servers\": [],\n}\n";
    sandbox.write_zed_settings(original);

    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let text = Sandbox::text(&output);
    assert!(text.contains("is not an object"), "{text}");
    assert_eq!(
        std::fs::read_to_string(sandbox.zed_settings()).unwrap(),
        original
    );
}

/// `--dry-run` validates the JSONC path but leaves the user's file untouched.
#[test]
fn zed_jsonc_dry_run_leaves_the_file_untouched() {
    let sandbox = Sandbox::new();
    sandbox.write_zed_settings(ZED_JSONC);

    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "zed",
        "--dry-run",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    assert_eq!(
        std::fs::read_to_string(sandbox.zed_settings()).unwrap(),
        ZED_JSONC
    );
}

/// `//` and `/* */` inside a string value are data, not comments to strip.
#[test]
fn zed_jsonc_comment_markers_inside_strings_are_data() {
    let sandbox = Sandbox::new();
    let original = "{\n  \"note\": \"http://example.test//path /* still data */\",\n  \"context_servers\": {},\n}\n";
    sandbox.write_zed_settings(original);

    let output = sandbox.run(&["mcp", "add", "--local", "--clients", "zed", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", Sandbox::text(&output));
    let root = parse_jsonc(&std::fs::read_to_string(sandbox.zed_settings()).unwrap());
    assert_eq!(root["note"], "http://example.test//path /* still data */");
    assert!(root["context_servers"]["memnoth"].is_object());
}

/// `mcp remove` actually removes, per shape: peers and comments survive,
/// and `mcp list` afterwards reports every client unregistered.
#[test]
fn remove_round_trip_preserves_peers_and_comments_per_client() {
    let sandbox = Sandbox::new();

    // Cursor: strict JSON with a peer.
    let cursor = sandbox.home.join(".cursor").join("mcp.json");
    std::fs::create_dir_all(cursor.parent().unwrap()).unwrap();
    std::fs::write(
        &cursor,
        r#"{"theme":"dark","mcpServers":{"memnoth":{"command":"memnoth","args":["mcp","serve"]},"other":{"url":"https://other.example/mcp"}}}"#,
    )
    .unwrap();

    // Codex: TOML with a comment and a peer table.
    let codex = sandbox.home.join(".codex").join("config.toml");
    std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
    std::fs::write(
        &codex,
        "# keep this comment\nmodel = \"o3\"\n\n[mcp_servers.memnoth]\ncommand = \"memnoth\"\n\n[mcp_servers.other]\ncommand = \"node\"\n",
    )
    .unwrap();

    // VS Code workspace file with a peer.
    let vscode = sandbox.root.join(".vscode").join("mcp.json");
    std::fs::create_dir_all(vscode.parent().unwrap()).unwrap();
    std::fs::write(
        &vscode,
        r#"{"servers":{"memnoth":{"command":"memnoth"},"other":{"command":"node"}}}"#,
    )
    .unwrap();

    // Zed: JSONC with comments, a trailing comma, and a peer.
    sandbox.write_zed_settings(
        "{\n  // keep: theme note\n  \"context_servers\": {\n    \"memnoth\": { \"command\": \"memnoth\", \"args\": [\"mcp\", \"serve\"], },\n    /* peer we do not own */\n    \"other\": { \"command\": \"node\", \"args\": [\"other.js\"], },\n  },\n}\n",
    );

    let output = sandbox.run(&[
        "mcp",
        "remove",
        "--clients",
        "cursor,codex,zed,vscode",
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let data = &Sandbox::json(&output)["data"];
    let results = data["results"].as_array().unwrap();
    assert_eq!(results.len(), 4, "{results:?}");
    for row in results {
        assert_eq!(row["ok"], true, "{}", row["detail"]);
        assert_eq!(row["registered"], false, "{}", row["detail"]);
    }

    let cursor_root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cursor).unwrap()).unwrap();
    assert_eq!(cursor_root["theme"], "dark");
    assert_eq!(
        cursor_root["mcpServers"]["other"]["url"],
        "https://other.example/mcp"
    );
    assert!(
        cursor_root["mcpServers"].get("memnoth").is_none(),
        "{cursor_root}"
    );

    let codex_text = std::fs::read_to_string(&codex).unwrap();
    assert!(codex_text.contains("# keep this comment"), "{codex_text}");
    assert!(codex_text.contains("[mcp_servers.other]"), "{codex_text}");
    assert!(
        !codex_text.contains("[mcp_servers.memnoth]"),
        "{codex_text}"
    );

    let vscode_root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&vscode).unwrap()).unwrap();
    assert_eq!(vscode_root["servers"]["other"]["command"], "node");
    assert!(
        vscode_root["servers"].get("memnoth").is_none(),
        "{vscode_root}"
    );

    let zed_text = std::fs::read_to_string(sandbox.zed_settings()).unwrap();
    assert!(zed_text.contains("// keep: theme note"), "{zed_text}");
    assert!(zed_text.contains("peer we do not own"), "{zed_text}");
    let zed_root = parse_jsonc(&zed_text);
    assert_eq!(zed_root["context_servers"]["other"]["command"], "node");
    assert!(
        zed_root["context_servers"].get("memnoth").is_none(),
        "{zed_root}"
    );

    // And `list` agrees: nothing registered anywhere we removed from.
    let output = sandbox.run(&["mcp", "list", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    let clients = Sandbox::json(&output)["data"]["clients"]
        .as_array()
        .unwrap()
        .clone();
    for name in ["cursor", "codex", "zed", "vscode"] {
        let row = clients
            .iter()
            .find(|row| row["client"] == name)
            .unwrap_or_else(|| panic!("{name} row missing: {clients:?}"));
        assert_eq!(row["found"], false, "{name}: {row}");
        assert_eq!(row["registered"], false, "{name}: {row}");
    }
}

/// Add then remove a single client end to end through the real binary.
#[test]
fn add_then_remove_leaves_the_client_unregistered() {
    let sandbox = Sandbox::new();
    let added = sandbox.run(&["mcp", "add", "--local", "--clients", "cursor", "--json"]);
    // Exit 1 is the bogus-server verification failure; the write must hold.
    assert_eq!(added.status.code(), Some(1), "{}", Sandbox::text(&added));
    let cursor = sandbox.home.join(".cursor").join("mcp.json");
    assert!(cursor.exists());

    let removed = sandbox.run(&["mcp", "remove", "--clients", "cursor", "--json"]);
    assert_eq!(
        removed.status.code(),
        Some(0),
        "{}",
        Sandbox::text(&removed)
    );
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cursor).unwrap()).unwrap();
    assert!(root["mcpServers"].get("memnoth").is_none(), "{root}");
}

/// Claude removal goes through its CLI with `--scope user`; a dry run calls
/// nothing and prints no `Would run:` line of its own.
#[test]
fn claude_remove_uses_scope_user_and_dry_run_calls_nothing() {
    let sandbox = Sandbox::new();
    let log = sandbox.home.join("claude-args.txt");
    let marker = sandbox.home.join("claude-has-memnoth");
    std::fs::write(&marker, "seeded\n").unwrap();
    install_stateful_claude(&sandbox.bin, &log, &marker);

    let run_remove = |extra: &[&str]| {
        let mut args = vec![
            "--trust-folder",
            "--root",
            sandbox.root.to_str().unwrap(),
            "mcp",
            "remove",
            "--clients",
            "claude",
        ];
        args.extend_from_slice(extra);
        args.push("--json");
        Command::new(BIN)
            .args(&args)
            .env("MEMNOTH_HOME", sandbox.home.join(".memnoth"))
            .env("HOME", &sandbox.home)
            .env("USERPROFILE", &sandbox.home)
            .env("APPDATA", sandbox.home.join("AppData").join("Roaming"))
            .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
            .env("PATH", &sandbox.bin)
            .env("MEMNOTH_MCP_BIN", sandbox.bin.join("not-a-server"))
            .output()
            .unwrap()
    };

    let dry = run_remove(&["--dry-run"]);
    assert_eq!(dry.status.code(), Some(0), "{}", Sandbox::text(&dry));
    assert!(
        !Sandbox::text(&dry).contains("Would run:"),
        "dry run must not println: {}",
        Sandbox::text(&dry)
    );
    let dry_data = &Sandbox::json(&dry)["data"];
    assert!(
        dry_data["results"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("--scope user"),
        "{dry_data}"
    );
    assert!(
        !log.exists() || std::fs::read_to_string(&log).unwrap().is_empty(),
        "dry run must not call the host CLI"
    );
    assert!(marker_is_taken(&marker), "dry run must not remove");

    let real = run_remove(&[]);
    assert_eq!(real.status.code(), Some(0), "{}", Sandbox::text(&real));
    let calls = std::fs::read_to_string(&log).expect("fake claude was called");
    assert!(
        calls.contains("mcp remove memnoth --scope user"),
        "remove argv must carry --scope user: {calls:?}"
    );
    assert!(!marker_is_taken(&marker), "real remove must unregister");
}

/// `--local --profile agent` is refused before any config is written.
#[test]
fn local_agent_profile_is_refused() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--profile",
        "agent",
        "--clients",
        "cursor",
    ]);
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    assert!(
        Sandbox::text(&output).contains("agent profile needs the HTTP transport"),
        "{}",
        Sandbox::text(&output)
    );
    assert!(!sandbox.home.join(".cursor").join("mcp.json").exists());
}

/// `--local` with a token indirection is refused: there is no bearer to
/// indirect in a stdio registration.
#[test]
fn local_with_token_env_is_refused() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&[
        "mcp",
        "add",
        "--local",
        "--clients",
        "cursor",
        "--url",
        "https://example.test/mcp",
        "--token-env",
        "MEMNOTH_MCP_TOKEN",
    ]);
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    assert!(
        Sandbox::text(&output).contains("--token-env"),
        "{}",
        Sandbox::text(&output)
    );
}

/// An unknown client on `remove` is an error, never a silent no-op.
#[test]
fn unknown_client_on_remove_is_refused() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["mcp", "remove", "--clients", "zen"]);
    assert_ne!(output.status.code(), Some(0), "{}", Sandbox::text(&output));
    assert!(
        Sandbox::text(&output).contains("unknown client"),
        "{}",
        Sandbox::text(&output)
    );
}

/// Protocol purity: a clean stdio `serve` exit writes no prose to stdout.
/// Every non-empty stdout line must parse as JSON-RPC; the stopped note,
/// if any, belongs on stderr.
#[test]
fn stdio_serve_clean_exit_keeps_stdout_pure() {
    let sandbox = Sandbox::new();
    let fake = install_exiting_fake_server(&sandbox.bin);
    let vault = sandbox.home.join(".memnoth").join("vault.db");
    let output = Command::new(BIN)
        .arg("--trust-folder")
        .arg("--root")
        .arg(&sandbox.root)
        .args(["mcp", "serve", "--db"])
        .arg(&vault)
        .env("MEMNOTH_HOME", sandbox.home.join(".memnoth"))
        .env("HOME", &sandbox.home)
        .env("USERPROFILE", &sandbox.home)
        .env("APPDATA", sandbox.home.join("AppData").join("Roaming"))
        .env("XDG_CONFIG_HOME", sandbox.home.join(".config"))
        .env("PATH", &sandbox.bin)
        .env("MEMNOTH_MCP_BIN", &fake)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run serve");
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        !stdout.contains("MCP server stopped"),
        "prose leaked onto the wire: {stdout:?}"
    );
    for line in stdout.lines() {
        if line.trim().is_empty() {
            continue;
        }
        assert!(
            serde_json::from_str::<serde_json::Value>(line).is_ok(),
            "stdout line is not JSON-RPC: {line:?}"
        );
    }
}

#[cfg(windows)]
fn install_exiting_fake_server(bin: &Path) -> PathBuf {
    let script = bin.join("fake-exiting-server.cmd");
    std::fs::write(&script, "@echo off\r\nexit /b 0\r\n").unwrap();
    script
}

#[cfg(not(windows))]
fn install_exiting_fake_server(bin: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let script = bin.join("fake-exiting-server");
    std::fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    let mut permissions = std::fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&script, permissions).unwrap();
    script
}
