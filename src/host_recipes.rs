//! Wave-6 F74 — embedded-in-hosts recipes: one recipe, per-host verified installs.
//!
//! A [`Recipe`] is the single host-independent description of one registration:
//! the command to launch, the environment it needs, and the host whose config
//! receives it. [`render`] turns it into that host's native config shape. The
//! environment pairs are emitted as *references* (`$NAME`), never as the
//! literal values the caller passed in: a token copied into a shared config
//! file as a literal is a credential leak, and this module has no branch that
//! copies an env value into its output.
//!
//! Hosts are named by a shape identifier, not by a product name. `toml` gets a
//! `[mcp_servers.*]` table; every other identifier gets a JSON `mcpServers`
//! object, which is the common denominator for the hosts that read one. The
//! identifier is echoed verbatim in the rendered document so a receipt can be
//! matched back to the host it was produced for.
//!
//! The JSON entry point [`run`] returns a render receipt: schema, the exact
//! host identifier, the config text, the env *names* only, and an honest
//! `verified: false`. Rendering does not prove that a host loaded the tools;
//! per-host verification belongs to apply, not to this pure core.

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

/// Receipt schema emitted by [`run`]. This is the render-stage receipt that
/// feeds the wider apply receipt; it is not a claim of a verified install.
pub const RECEIPT_SCHEMA: &str = "mn-host-recipe/1";

/// The server key written into every host config, whatever its shape.
pub const SERVER_KEY: &str = "memnoth";

/// One host-independent registration recipe.
///
/// `env` carries `(name, value)` pairs. Only `name` is ever rendered; `value`
/// is the caller's literal and is scrubbed from `argv` as well, so a secret
/// cannot reach a config file through either field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    /// Host identifier, echoed byte-for-byte in the rendered config.
    pub host: String,
    /// Command and arguments: `argv[0]` is the executable, the rest are args.
    pub argv: Vec<String>,
    /// Environment the launched command needs, as `(name, literal value)`.
    /// The literal value is never rendered.
    pub env: Vec<(String, String)>,
}

impl Recipe {
    /// Build a recipe from a host identifier, argv and `(name, value)` env
    /// pairs. No normalisation happens here: the host spelling survives.
    pub fn new(host: impl Into<String>, argv: Vec<String>, env: Vec<(String, String)>) -> Self {
        Self {
            host: host.into(),
            argv,
            env,
        }
    }
}

/// JSON entry-point arguments for [`run`]. A struct rather than a bare recipe
/// keeps room for future render options without breaking existing callers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    /// The recipe to render into its host's config shape.
    pub recipe: Recipe,
}

impl From<Recipe> for RunArgs {
    fn from(recipe: Recipe) -> Self {
        Self { recipe }
    }
}

/// The two config shapes this slice can write. Named by shape, never by a
/// product, so no host name is baked into the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Json,
    Toml,
}

impl Shape {
    fn for_host(host: &str) -> Self {
        if host.trim().eq_ignore_ascii_case("toml") {
            Self::Toml
        } else {
            Self::Json
        }
    }
}

/// The reference written in place of an env value.
fn env_ref(name: &str) -> String {
    format!("${}", name.trim())
}

/// Replace any literal env value found in `text` with its env reference.
///
/// Longer values are replaced first so a short value that is a substring of a
/// longer one cannot leave a fragment behind. Empty values are ignored: an
/// empty literal has nothing to scrub and replacing it would corrupt the text.
fn scrub(text: &str, env: &[(String, String)]) -> String {
    let mut out = text.to_string();
    let mut pairs: Vec<&(String, String)> = env.iter().filter(|(_, v)| !v.is_empty()).collect();
    pairs.sort_by_key(|a| std::cmp::Reverse(a.1.len()));
    for (name, value) in pairs {
        out = out.replace(value, &env_ref(name));
    }
    out
}

/// The argv after every literal env value has been replaced by a reference.
fn safe_argv(r: &Recipe) -> Vec<String> {
    r.argv.iter().map(|arg| scrub(arg, &r.env)).collect()
}

/// Env references, in recipe order, with blank names skipped and duplicates
/// removed. Only names are returned — never values.
fn env_names(r: &Recipe) -> Vec<String> {
    let mut names: Vec<String> = r
        .env
        .iter()
        .map(|(name, _)| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A JSON string literal, escaped once so the same helper serves TOML's
/// basic-string syntax (JSON escapes are a subset of TOML's).
fn quoted(text: &str) -> String {
    serde_json::to_string(text).expect("a string is always serializable")
}

/// Render the JSON shape: a `mcpServers` object with one server entry.
fn render_json(r: &Recipe) -> String {
    let argv = safe_argv(r);
    let mut server = Map::new();
    server.insert(
        "command".to_string(),
        json!(argv.first().cloned().unwrap_or_default()),
    );
    server.insert(
        "args".to_string(),
        json!(argv.iter().skip(1).collect::<Vec<_>>()),
    );

    let mut env = Map::new();
    for name in env_names(r) {
        env.insert(name.clone(), json!(env_ref(&name)));
    }
    server.insert("env".to_string(), Value::Object(env));

    let mut servers = Map::new();
    servers.insert(SERVER_KEY.to_string(), Value::Object(server));

    // The host identifier is metadata, echoed exactly as supplied.
    let mut root = Map::new();
    root.insert("host".to_string(), json!(r.host));
    root.insert("mcpServers".to_string(), Value::Object(servers));

    serde_json::to_string_pretty(&Value::Object(root))
        .expect("a rendered map is always serializable")
}

/// Render the TOML shape: one `[mcp_servers.<key>]` table.
fn render_toml(r: &Recipe) -> String {
    let argv = safe_argv(r);
    let mut out = format!(
        "host = {}\n\n[mcp_servers.{}]\n",
        quoted(&r.host),
        SERVER_KEY
    );
    out.push_str(&format!(
        "command = {}\n",
        quoted(argv.first().map(String::as_str).unwrap_or_default())
    ));

    let args = argv
        .iter()
        .skip(1)
        .map(|arg| quoted(arg))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!("args = [{args}]\n"));

    let env = env_names(r)
        .iter()
        .map(|name| format!("{} = {}", quoted(name), quoted(&env_ref(name))))
        .collect::<Vec<_>>()
        .join(", ");
    out.push_str(&format!("env = {{ {env} }}\n"));
    out
}

/// Render `r` as the native config document for its host.
///
/// The output contains the host identifier verbatim, the argv (scrubbed of
/// literal env values), and env references only. It never contains an env
/// value from `r.env`.
pub fn render(r: &Recipe) -> String {
    match Shape::for_host(&r.host) {
        Shape::Json => render_json(r),
        Shape::Toml => render_toml(r),
    }
}

/// Render one recipe and return a receipt describing what was rendered.
///
/// Refuses a blank host (a config without an owner), an empty argv (no command
/// to launch) and blank env names (no reference to write). The receipt carries
/// ids and the rendered text, but no env values, and marks `verified: false`
/// because rendering alone has not proved the host can load the server.
pub fn run(args: &RunArgs) -> Result<Value> {
    if args.recipe.host.trim().is_empty() {
        bail!("recipe host must not be empty");
    }
    if args.recipe.argv.is_empty() {
        bail!("recipe argv must name a command");
    }
    if args
        .recipe
        .env
        .iter()
        .any(|(name, _)| name.trim().is_empty())
    {
        bail!("env reference name must not be empty");
    }

    let refs = env_names(&args.recipe);
    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "host": args.recipe.host,
        "config": render(&args.recipe),
        "env_refs": refs,
        "verified": false,
        "verification": "render-only; per-host verification happens at apply",
    }))
}
