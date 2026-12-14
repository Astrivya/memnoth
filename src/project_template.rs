//! Wave-6 MC-05 — project-scope template core: one stdio entry per scope.
//!
//! [`template`] builds the settings entry for a named server under the
//! `mcpServers` key. The first element of `argv` is the command and the
//! rest are its arguments, preserved in order; the template appends
//! `--db` and the vault path for the requested scope. Nothing is resolved
//! at template time: the placeholders below are written verbatim for the
//! host that reads the file to substitute when it launches the server.
//!
//! - `project`: the vault path is the workspace placeholder followed by
//!   the vault's path inside the workspace, and the entry's
//!   `MEMNOTH_MCP_WORKSPACE` env value is that same placeholder, so the
//!   server anchors to the workspace the file lives in.
//! - `global`: the entry lives outside any workspace, so the vault path
//!   uses the home placeholder instead and the env map is empty.
//!
//! [`shadows`] is the scope-detection predicate: a project entry shadows
//! a global one when both exist. [`run`] is the JSON receipt entry point
//! over both.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-project-template/1";

/// The top-level object holding one entry per server in the settings file.
pub const SERVERS_KEY: &str = "mcpServers";

/// The supported scope identifiers, in canonical order.
pub const SCOPES: [&str; 2] = ["project", "global"];

/// Placeholder for the workspace the settings file lives in. Written
/// verbatim; only the reading host substitutes it.
pub const WORKSPACE_PLACEHOLDER: &str = "${workspaceFolder}";

/// Placeholder for the user's home directory, used by the global scope
/// whose file lives outside any workspace. Written verbatim.
pub const HOME_PLACEHOLDER: &str = "${userHome}";

/// Vault path for the project scope: inside the workspace.
pub const PROJECT_VAULT_PATH: &str = "${workspaceFolder}/.memnoth/vault.db";

/// Vault path for the global scope: inside the home directory.
pub const GLOBAL_VAULT_PATH: &str = "${userHome}/.memnoth/vault.db";

/// The environment variable carrying the workspace anchor on a project
/// entry.
pub const WORKSPACE_ENV_VAR: &str = "MEMNOTH_MCP_WORKSPACE";

/// Canonical spelling of a scope, ignoring surrounding whitespace and
/// case. `None` for anything outside [`SCOPES`].
fn canonical_scope(scope: &str) -> Option<&'static str> {
    let wanted = scope.trim();
    SCOPES
        .iter()
        .find(|known| known.eq_ignore_ascii_case(wanted))
        .copied()
}

/// The vault path for a canonical scope.
fn vault_path(canonical_scope: &str) -> &'static str {
    match canonical_scope {
        "project" => PROJECT_VAULT_PATH,
        _ => GLOBAL_VAULT_PATH,
    }
}

/// The root placeholder anchored by a canonical scope's vault path.
fn root_placeholder(canonical_scope: &str) -> &'static str {
    match canonical_scope {
        "project" => WORKSPACE_PLACEHOLDER,
        _ => HOME_PLACEHOLDER,
    }
}

/// Check the inputs every entry point shares: a named server and a
/// non-empty argv whose first element (the command) is not blank.
fn validate(server: &str, argv: &[String]) -> std::result::Result<(), String> {
    if server.trim().is_empty() {
        return Err("server name must not be empty".to_string());
    }
    if argv.is_empty() || argv[0].trim().is_empty() {
        return Err("argv must name a command".to_string());
    }
    Ok(())
}

/// The settings-entry template for `server` at `scope`, as compact JSON
/// text under [`SERVERS_KEY`].
///
/// The entry is an explicit stdio entry: `type` is `"stdio"`, `command`
/// is the first element of `argv`, and `args` is the rest of `argv`
/// followed by `--db` and the scope's vault path. A project entry also
/// carries [`WORKSPACE_ENV_VAR`] set to [`WORKSPACE_PLACEHOLDER`]; a
/// global entry's env map is empty and its vault path uses
/// [`HOME_PLACEHOLDER`]. Placeholders are preserved verbatim.
///
/// Any scope outside [`SCOPES`] is refused with an error naming the
/// scope as supplied.
pub fn template(scope: &str, server: &str, argv: &[String]) -> std::result::Result<String, String> {
    let Some(canonical) = canonical_scope(scope) else {
        return Err(format!(
            "unknown scope `{scope}`; supported scopes: {}",
            SCOPES.join(", ")
        ));
    };
    validate(server, argv)?;

    let mut args: Vec<Value> = argv[1..].iter().map(|arg| json!(arg)).collect();
    args.push(json!("--db"));
    args.push(json!(vault_path(canonical)));

    let env = if canonical == "project" {
        json!({ WORKSPACE_ENV_VAR: WORKSPACE_PLACEHOLDER })
    } else {
        json!({})
    };

    let entry = json!({
        "type": "stdio",
        "command": argv[0],
        "args": args,
        "env": env,
    });
    let settings = json!({ SERVERS_KEY: { server: entry } });
    serde_json::to_string(&settings)
        .map_err(|error| format!("template does not serialize: {error}"))
}

/// Whether a project entry shadows a global one: true only when both
/// exist, so a lone project entry shadows nothing.
pub fn shadows(project: bool, global: bool) -> bool {
    project && global
}

/// The scope a reader effectively gets: the project scope when a project
/// entry exists, else the global scope, else no scope.
fn effective_scope(project: bool, global: bool) -> Option<&'static str> {
    if project {
        Some("project")
    } else if global {
        Some("global")
    } else {
        None
    }
}

/// JSON-shaped receipt entry point over [`template`] and [`shadows`].
///
/// Input is a JSON object:
///
/// - `action`: `template` (default when `scope` is present) or
///   `shadow` (default when `project` or `global` is present). Anything
///   else is refused by name.
/// - `scope`, `server`, `argv`: the [`template`] inputs, for `template`.
///   The receipt carries the canonical `scope`, the entry's `type`,
///   `command` and `args`, the `vault_path` and `root_placeholder` the
///   scope anchored, the parsed `config`, and the same bytes as `text`.
/// - `project`, `global`: booleans naming whether an entry exists at
///   each scope, for `shadow`. The receipt carries `shadows` and the
///   `effective_scope` (`"project"`, `"global"`, or `null`).
///
/// Nothing is coerced: a non-string field or a non-array `argv` fails
/// the call, and an unknown scope is refused naming it.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a project-template call needs a JSON object");
    }
    let action = match args.get("action") {
        None | Some(Value::Null) => {
            if args.get("project").is_some() || args.get("global").is_some() {
                "shadow"
            } else {
                "template"
            }
        }
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    match action {
        "template" => run_template(args),
        "shadow" => run_shadow(args),
        other => bail!("unknown project-template action `{other}`"),
    }
}

/// The `template` receipt: [`template`]'s text plus its parsed shape.
fn run_template(args: &Value) -> Result<Value> {
    let scope = required_str(args, "scope")?;
    let server = required_str(args, "server")?;
    if server.trim().is_empty() {
        bail!("`server` must be a non-empty string");
    }
    let argv = required_str_array(args, "argv")?;
    if argv.is_empty() || argv[0].trim().is_empty() {
        bail!("`argv` must name a command");
    }

    let text = template(scope, server, &argv).map_err(|error| anyhow!(error))?;
    let canonical = canonical_scope(scope)
        .ok_or_else(|| anyhow!("unknown scope `{scope}`"))
        .expect("template accepted the scope");
    let config: Value =
        serde_json::from_str(&text).map_err(|error| anyhow!("template does not parse: {error}"))?;

    let mut entry_args: Vec<Value> = argv[1..].iter().map(|arg| json!(arg)).collect();
    entry_args.push(json!("--db"));
    entry_args.push(json!(vault_path(canonical)));

    Ok(json!({
        "schema": SCHEMA,
        "action": "template",
        "ok": true,
        "scope": canonical,
        "server": server,
        "type": "stdio",
        "command": argv[0],
        "args": entry_args,
        "vault_path": vault_path(canonical),
        "root_placeholder": root_placeholder(canonical),
        "config": config,
        "text": text,
    }))
}

/// The `shadow` receipt: whether the project entry shadows the global
/// one, and which scope a reader effectively gets.
fn run_shadow(args: &Value) -> Result<Value> {
    let project = required_bool(args, "project")?;
    let global = required_bool(args, "global")?;
    Ok(json!({
        "schema": SCHEMA,
        "action": "shadow",
        "ok": true,
        "project": project,
        "global": global,
        "shadows": shadows(project, global),
        "effective_scope": effective_scope(project, global),
    }))
}

/// A required string field; null and absent both fail the call.
fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    match args.get(key) {
        Some(Value::String(value)) => Ok(value.as_str()),
        _ => bail!("`{key}` must be a string"),
    }
}

/// A required array-of-strings field, read as owned strings.
fn required_str_array(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(text) => Ok(text.clone()),
                _ => bail!("`{key}` must be an array of strings"),
            })
            .collect(),
        _ => bail!("`{key}` must be an array of strings"),
    }
}

/// Whether the named field is present and true. Absent or null counts
/// as not present; a non-boolean value fails the call.
fn required_bool(args: &Value, key: &str) -> Result<bool> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => bail!("`{key}` must be a bool"),
    }
}
