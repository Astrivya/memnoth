//! Configuration commands: get, set, list, edit.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::process::Command;

use crate::context::Config;
use crate::output::Outcome;

/// Known configuration keys with their descriptions and value types.
#[derive(Debug, Clone)]
struct ConfigKey {
    key: &'static str,
    description: &'static str,
    value_type: &'static str,
}

const CONFIG_KEYS: &[ConfigKey] = &[
    ConfigKey {
        key: "mcp_url",
        description: "MCP server endpoint URL",
        value_type: "string (URL)",
    },
    ConfigKey {
        key: "profile",
        description: "Default tool profile (micro, memory, coord, code, full, agent)",
        value_type: "string",
    },
    ConfigKey {
        key: "vault",
        description: "Default vault file path",
        value_type: "string (path)",
    },
    ConfigKey {
        key: "provider.kind",
        description: "Wire shape: anthropic, openai, or kilo (see provider.name for the preset)",
        value_type: "string",
    },
    ConfigKey {
        key: "provider.name",
        description: "Provider preset identity, also the credential slot (anthropic, opencode-go, …)",
        value_type: "string",
    },
    ConfigKey {
        key: "provider.model",
        description: "Model ID to use",
        value_type: "string",
    },
    ConfigKey {
        key: "provider.base_url",
        description: "Provider base URL (for gateways/local servers)",
        value_type: "string (URL)",
    },
    ConfigKey {
        key: "provider.auth_style",
        description: "Credential header: bearer, token, x-api-key, api-key, none or header:<name>",
        value_type: "string",
    },
    ConfigKey {
        key: "provider.models_endpoint",
        description: "Model discovery path relative to the base URL (default /models)",
        value_type: "string (path)",
    },
    ConfigKey {
        key: "provider.allow_local_network",
        description: "Allow a private-network provider endpoint you control; loopback needs no flag",
        value_type: "boolean",
    },
    ConfigKey {
        key: "provider.max_tokens",
        description: "Maximum tokens per response",
        value_type: "integer",
    },
    ConfigKey {
        key: "provider.context_window",
        description: "Model context window in tokens (override detected value)",
        value_type: "integer (tokens)",
    },
    ConfigKey {
        key: "provider.reasoning_efforts",
        description: "Comma-separated effort levels supported by the configured model",
        value_type: "string (comma-separated values)",
    },
    ConfigKey {
        key: "provider.input_per_mtok",
        description: "Input cost per million tokens (USD)",
        value_type: "float",
    },
    ConfigKey {
        key: "provider.output_per_mtok",
        description: "Output cost per million tokens (USD)",
        value_type: "float",
    },
    ConfigKey {
        key: "ui.onboarded",
        description: "Whether the first-run panel has been shown (set false to show it again)",
        value_type: "boolean",
    },
    ConfigKey {
        key: "ui.thinking",
        description: "How much reasoning the transcript shows: auto, always or never",
        value_type: "string",
    },
    ConfigKey {
        key: "ui.tool_cards",
        description: "Whether finished tool rows draw as case-file cards",
        value_type: "boolean",
    },
    ConfigKey {
        key: "ui.detail",
        description: "Transcript detail mode: calm, focus or verbose",
        value_type: "string",
    },
    ConfigKey {
        key: "ui.dossier",
        description: "Whether the optional Case File rail is on",
        value_type: "boolean",
    },
    ConfigKey {
        key: "update.channel",
        description: "Default release channel for `mn update`: stable, beta or nightly",
        value_type: "string",
    },
    ConfigKey {
        key: "update.pin_version",
        description: "Version the update policy names (stored and shown; not enforced yet)",
        value_type: "string (version)",
    },
    ConfigKey {
        key: "update.auto_apply",
        description: "Apply updates automatically (stored only in this build; never applied automatically yet)",
        value_type: "boolean",
    },
];

/// Validate that a key is known.
fn validate_key(key: &str) -> Result<&ConfigKey> {
    CONFIG_KEYS.iter().find(|k| k.key == key).ok_or_else(|| {
        anyhow::anyhow!(
            "unknown configuration key: {key}\nRun `mn config list` to see available keys"
        )
    })
}

/// Get the effective value of a config key, considering env vars and defaults.
fn get_effective_value(
    config: &Config,
    key: &str,
    resolved_vault: Option<&std::path::Path>,
) -> (Value, &'static str) {
    match key {
        "ui.onboarded" => {
            let stored = config.ui.as_ref().and_then(|ui| ui.onboarded);
            (
                json!(stored.unwrap_or(false)),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "ui.thinking" => {
            let stored = config.ui.as_ref().and_then(|ui| ui.thinking.clone());
            (
                json!(
                    stored
                        .clone()
                        .unwrap_or_else(|| crate::tui::app::ThinkingView::Auto
                            .as_str()
                            .to_string())
                ),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "ui.tool_cards" => {
            let stored = config.ui.as_ref().and_then(|ui| ui.tool_cards);
            (
                json!(stored.unwrap_or(true)),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "ui.detail" => {
            let stored = config.ui.as_ref().and_then(|ui| ui.detail.clone());
            (
                json!(
                    stored.clone().unwrap_or_else(|| {
                        crate::tui::app::DetailMode::Calm.as_str().to_string()
                    })
                ),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "ui.dossier" => {
            let stored = config.ui.as_ref().and_then(|ui| ui.dossier);
            (
                json!(stored.unwrap_or(false)),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "update.channel" => {
            let stored = config
                .update
                .as_ref()
                .and_then(|update| update.channel.clone());
            (
                json!(stored.clone().unwrap_or_else(|| "stable".to_string())),
                if stored.is_some() {
                    "config"
                } else {
                    "default"
                },
            )
        }
        "update.pin_version" => config
            .update
            .as_ref()
            .and_then(|update| update.pin_version.as_ref())
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(Value::Null), "default")),
        "update.auto_apply" => config
            .update
            .as_ref()
            .and_then(|update| update.auto_apply)
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(false), "default")),
        "mcp_url" => (
            json!(
                config
                    .mcp_url
                    .clone()
                    .unwrap_or_else(|| crate::DEFAULT_MCP_URL.to_string())
            ),
            if config.mcp_url.is_some() {
                "config"
            } else {
                "default"
            },
        ),
        "profile" => (
            json!(
                config
                    .profile
                    .clone()
                    .unwrap_or_else(|| crate::DEFAULT_PROFILE.to_string())
            ),
            if config.profile.is_some() {
                "config"
            } else {
                "default"
            },
        ),
        "vault" => {
            if let Ok(v) = std::env::var("MEMNOTH_VAULT") {
                (json!(v), "env")
            } else if let Some(v) = config.vault.clone() {
                (json!(v), "config")
            } else {
                // Use the path AppContext already resolved: it honours
                // MEMNOTH_HOME, the namespace and an opted-in project-local
                // vault, so `config get vault` agrees with `vault status`.
                let path = resolved_vault
                    .map(std::path::Path::to_path_buf)
                    .unwrap_or_else(|| {
                        crate::context::memnoth_home()
                            .map(|home| home.join("vault.db"))
                            .unwrap_or_default()
                    });
                (json!(path.to_string_lossy().to_string()), "default")
            }
        }
        "provider.kind" => {
            if let Some(ref p) = config.provider
                && let Some(ref v) = p.kind
            {
                return (json!(v.clone()), "config");
            }
            (json!(Value::Null), "default")
        }
        "provider.name" => config
            .provider
            .as_ref()
            .and_then(|provider| provider.name.as_ref())
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(Value::Null), "provider.kind")),
        "provider.model" => {
            if let Some(ref p) = config.provider
                && let Some(ref v) = p.model
            {
                return (json!(v.clone()), "config");
            }
            (json!(Value::Null), "default")
        }
        "provider.base_url" => {
            if let Some(ref p) = config.provider
                && let Some(ref v) = p.base_url
            {
                return (json!(v.clone()), "config");
            }
            (json!(Value::Null), "default")
        }
        "provider.auth_style" => config
            .provider
            .as_ref()
            .and_then(|provider| provider.auth_style.as_ref())
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(Value::Null), "preset or bearer")),
        "provider.models_endpoint" => config
            .provider
            .as_ref()
            .and_then(|provider| provider.models_endpoint.as_ref())
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(Value::Null), "default")),
        "provider.allow_local_network" => config
            .provider
            .as_ref()
            .and_then(|provider| provider.allow_local_network)
            .map(|value| (json!(value), "config"))
            .unwrap_or((json!(false), "default")),
        "provider.max_tokens" => {
            if let Some(ref p) = config.provider
                && let Some(v) = p.max_tokens
            {
                return (json!(v), "config");
            }
            (json!(Value::Null), "default")
        }
        "provider.context_window" => {
            if let Some(value) = config
                .provider
                .as_ref()
                .and_then(|provider| provider.context_window)
            {
                return (json!(value), "config");
            }
            (json!(Value::Null), "model registry or unknown")
        }
        "provider.reasoning_efforts" => config
            .provider
            .as_ref()
            .and_then(|provider| provider.reasoning_efforts.as_ref())
            .map(|values| (json!(values), "config"))
            .unwrap_or((json!(Value::Null), "provider metadata or model defaults")),
        "provider.input_per_mtok" => {
            if let Some(ref p) = config.provider
                && let Some(v) = p.input_per_mtok
            {
                return (json!(v), "config");
            }
            (json!(Value::Null), "default")
        }
        "provider.output_per_mtok" => {
            if let Some(ref p) = config.provider
                && let Some(v) = p.output_per_mtok
            {
                return (json!(v), "config");
            }
            (json!(Value::Null), "default")
        }
        _ => (json!(Value::Null), "unknown"),
    }
}

/// Get the value explicitly set in config file (not env or default).
fn get_config_file_value(config: &Config, key: &str) -> Option<Value> {
    match key {
        "mcp_url" => config.mcp_url.clone().map(|v| json!(v)),
        "profile" => config.profile.clone().map(|v| json!(v)),
        "vault" => config.vault.clone().map(|v| json!(v)),
        "provider.kind" => config.provider.as_ref()?.kind.clone().map(|v| json!(v)),
        "provider.name" => config.provider.as_ref()?.name.clone().map(|v| json!(v)),
        "provider.model" => config.provider.as_ref()?.model.clone().map(|v| json!(v)),
        "provider.base_url" => config.provider.as_ref()?.base_url.clone().map(|v| json!(v)),
        "provider.auth_style" => config
            .provider
            .as_ref()?
            .auth_style
            .clone()
            .map(|v| json!(v)),
        "provider.models_endpoint" => config
            .provider
            .as_ref()?
            .models_endpoint
            .clone()
            .map(|v| json!(v)),
        "provider.allow_local_network" => config
            .provider
            .as_ref()?
            .allow_local_network
            .map(|v| json!(v)),
        "provider.max_tokens" => config.provider.as_ref()?.max_tokens.map(|v| json!(v)),
        "provider.context_window" => config.provider.as_ref()?.context_window.map(|v| json!(v)),
        "provider.reasoning_efforts" => config
            .provider
            .as_ref()?
            .reasoning_efforts
            .clone()
            .map(|values| json!(values)),
        "provider.input_per_mtok" => config.provider.as_ref()?.input_per_mtok.map(|v| json!(v)),
        "provider.output_per_mtok" => config.provider.as_ref()?.output_per_mtok.map(|v| json!(v)),
        "update.channel" => config.update.as_ref()?.channel.clone().map(|v| json!(v)),
        "update.pin_version" => config
            .update
            .as_ref()?
            .pin_version
            .clone()
            .map(|v| json!(v)),
        "update.auto_apply" => config.update.as_ref()?.auto_apply.map(|v| json!(v)),
        _ => None,
    }
}

/// The environment variable that beats the file for this key, if any.
fn env_var_for(key: &str) -> Option<&'static str> {
    match key {
        "vault" => Some("MEMNOTH_VAULT"),
        _ => None,
    }
}

/// Print a JSON value the way a person reads it.
fn render(value: &Value) -> String {
    match value {
        Value::Null => "(unset)".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// `mn config explain <key>` — where the value comes from and what beats it.
///
/// `config get` answers "what is it". The question a user actually asks after
/// that is "why is it that", usually because they edited the file and the
/// program disagreed. So the answer names the layer that won, whether the file
/// holds a different value, and the command that would change it.
pub fn explain(
    ctx: &crate::context::AppContext,
    args: &crate::cli::ConfigExplainArgs,
) -> Result<Outcome, crate::output::ErrorOutcome> {
    use crate::output::ErrorOutcome;

    let key_info = CONFIG_KEYS
        .iter()
        .find(|k| k.key == args.key)
        .ok_or_else(|| {
            ErrorOutcome::not_found(format!("{} is not a configuration key", args.key))
                .with_fix("run `mn config list` to see the keys this build knows")
        })?;

    let (value, source) = get_effective_value(&ctx.config, key_info.key, Some(&ctx.vault_path));
    let file_value = get_config_file_value(&ctx.config, key_info.key);
    let env_var = env_var_for(key_info.key);
    let config_path = ctx.config_path.to_string_lossy().to_string();

    // The interesting case: the file sets it, and something else won anyway.
    let overridden = source == "env" && file_value.is_some();

    let data = json!({
        "key": key_info.key,
        "value": value,
        "source": source,
        "type": key_info.value_type,
        "description": key_info.description,
        "config_path": config_path,
        "config_file_value": file_value,
        "env_var": env_var,
        "overrides_file": overridden,
    });

    let text = if args.json {
        serde_json::to_string_pretty(&data).context("serialize explanation")?
    } else {
        let mut lines = vec![
            format!("key:    {}", key_info.key),
            format!("value:  {}", render(&value)),
            format!("source: {source}"),
            format!("type:   {}", key_info.value_type),
            format!("about:  {}", key_info.description),
            format!("file:   {config_path}"),
            format!(
                "        {}",
                match &file_value {
                    Some(stored) => format!("holds {}", render(stored)),
                    None => "does not set this key".to_string(),
                }
            ),
        ];
        if let Some(name) = env_var {
            lines.push(format!("env:    {name}"));
        }
        if overridden {
            lines.push(
                "note:   the environment wins over the file here; unset it to use the file value"
                    .to_string(),
            );
        }
        lines.push(format!("change: mn config set {} <value>", key_info.key));
        lines.join("\n")
    };

    Ok(Outcome::new("config.explain", text, data))
}

/// `mn config get <key>`
pub fn get(ctx: &crate::context::AppContext, args: &crate::cli::ConfigGetArgs) -> Result<Outcome> {
    let key_info = validate_key(&args.key)?;

    let (value, source) = get_effective_value(&ctx.config, &args.key, Some(&ctx.vault_path));
    let config_file_value = get_config_file_value(&ctx.config, &args.key);

    let data = json!({
        "key": args.key,
        "value": value,
        "source": source,
        "description": key_info.description,
        "type": key_info.value_type,
        "config_file_value": config_file_value,
    });

    let text = if args.json {
        serde_json::to_string_pretty(&data)?
    } else {
        format!(
            "{} = {}\n  source: {}\n  type: {}\n  description: {}",
            args.key,
            serde_json::to_string(&value)?,
            source,
            key_info.value_type,
            key_info.description
        )
    };

    Ok(Outcome::new("config.get", text, data))
}

/// `mn config set <key> <value>`
pub fn set(ctx: &crate::context::AppContext, args: &crate::cli::ConfigSetArgs) -> Result<Outcome> {
    let key_info = validate_key(&args.key)?;

    // Parse the value based on the expected type
    let mut parsed_value: Value = if key_info.key == "ui.onboarded"
        || key_info.key == "provider.allow_local_network"
        || key_info.key == "update.auto_apply"
    {
        json!(matches!(
            args.value.to_ascii_lowercase().as_str(),
            "true" | "yes" | "1" | "on"
        ))
    } else if key_info.key == "provider.reasoning_efforts" {
        json!(
            args.value
                .split(',')
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
                .collect::<Vec<_>>()
        )
    } else if key_info.key.contains("max_tokens") || key_info.key == "provider.context_window" {
        json!(
            args.value
                .parse::<u32>()
                .context("max_tokens must be an integer")?
        )
    } else if key_info.key.contains("per_mtok") {
        json!(
            args.value
                .parse::<f64>()
                .context("per_mtok values must be a number")?
        )
    } else {
        json!(args.value)
    };

    // Load current config
    let mut config = Config::load(&ctx.config_path)?;

    // Set the value
    match args.key.as_str() {
        "mcp_url" => config.mcp_url = Some(args.value.clone()),
        "profile" => {
            // Validate profile
            let valid_profiles = ["micro", "memory", "coord", "code", "full", "agent"];
            if !valid_profiles.contains(&args.value.as_str()) {
                bail!(
                    "invalid profile '{}'; must be one of: {}",
                    args.value,
                    valid_profiles.join(", ")
                );
            }
            config.profile = Some(args.value.clone());
        }
        "vault" => config.vault = Some(args.value.clone()),
        "provider.kind" => {
            // `Kind::parse` is the same parser the turn path uses. A second
            // allow-list here used to reject `kilo` in config while accepting it
            // everywhere else; storing the canonical name also normalises
            // aliases such as `gateway`.
            let kind = crate::provider::Kind::parse(&args.value)?;
            parsed_value = json!(kind.name());
            config.provider.get_or_insert_default().kind = Some(kind.name().to_string());
        }
        "provider.name" => {
            let preset =
                memnoth_provider_registry::resolve_alias(&args.value).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unknown provider preset '{}'; choose one of: {}",
                        args.value,
                        memnoth_provider_registry::provider_names().join(", ")
                    )
                })?;
            parsed_value = json!(preset.name);
            config.provider.get_or_insert_default().name = Some(preset.name.to_string());
            // The wire shape follows the preset, so a hand-edited config cannot
            // keep an incompatible kind after a preset switch.
            config.provider.get_or_insert_default().kind =
                Some(preset.wire_format.name().to_string());
        }
        "provider.model" => {
            let provider = config.provider.get_or_insert_default();
            // An explicit price pair states what one model costs, so it
            // belongs to the model it was set under — the rule the
            // context-window and reasoning-efforts stamps below enforce
            // by name. The pair has no stamp field yet, so this write
            // side enforces it instead: switching models drops the pair
            // in the same save, and pricing falls back to the built-in
            // rate for the new model at load. Copying that rate into the
            // file would freeze it and let it outlive an env model
            // override. Re-setting the current model keeps the pair, as
            // does naming a first model (a pair set with no model is
            // provider-wide, like an unset stamp).
            if provider.model.is_some() && provider.model.as_deref() != Some(args.value.as_str()) {
                provider.input_per_mtok = None;
                provider.output_per_mtok = None;
            }
            provider.model = Some(args.value.clone());
        }
        "provider.base_url" => {
            config.provider.get_or_insert_default().base_url = Some(args.value.clone())
        }
        "provider.auth_style" => {
            // Validate the spelling here so a typo fails at config time rather
            // than as a confusing missing-header error on the first turn.
            crate::provider::AuthStyle::parse(&args.value)?;
            config.provider.get_or_insert_default().auth_style = Some(args.value.clone());
        }
        "provider.models_endpoint" => {
            if !args.value.starts_with('/') {
                bail!("provider.models_endpoint must start with /");
            }
            config.provider.get_or_insert_default().models_endpoint = Some(args.value.clone());
        }
        "provider.allow_local_network" => {
            let value = parsed_value.as_bool().unwrap_or(false);
            config.provider.get_or_insert_default().allow_local_network = Some(value);
        }
        "provider.max_tokens" => {
            let val = args
                .value
                .parse::<u32>()
                .context("max_tokens must be an integer")?;
            config.provider.get_or_insert_default().max_tokens = Some(val);
        }
        "provider.context_window" => {
            let val = args
                .value
                .parse::<u32>()
                .context("context_window must be a positive integer number of tokens")?;
            if val == 0 {
                bail!("context_window must be greater than zero");
            }
            let provider = config.provider.get_or_insert_default();
            provider.context_window = Some(val);
            provider.context_window_model = provider.model.clone();
        }
        "provider.reasoning_efforts" => {
            let mut values = Vec::new();
            for value in args.value.split(',') {
                let value = value.trim().to_ascii_lowercase();
                if !value.is_empty() && !values.contains(&value) {
                    values.push(value);
                }
            }
            if values.is_empty()
                || values.iter().any(|value| {
                    !value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                })
            {
                bail!(
                    "reasoning_efforts must be comma-separated effort names (for example: low,medium,high,xhigh)"
                );
            }
            let provider = config.provider.get_or_insert_default();
            provider.reasoning_efforts = Some(values);
            provider.reasoning_efforts_model = provider.model.clone();
        }
        "provider.input_per_mtok" => {
            let val = args
                .value
                .parse::<f64>()
                .context("input_per_mtok must be a number")?;
            config.provider.get_or_insert_default().input_per_mtok = Some(val);
        }
        "provider.output_per_mtok" => {
            let val = args
                .value
                .parse::<f64>()
                .context("output_per_mtok must be a number")?;
            config.provider.get_or_insert_default().output_per_mtok = Some(val);
        }
        "ui.onboarded" => {
            let shown = match args.value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "on" => true,
                "false" | "no" | "0" | "off" => false,
                _ => bail!("ui.onboarded must be true or false"),
            };
            config.ui.get_or_insert_default().onboarded = Some(shown);
        }
        "ui.thinking" => {
            let view = crate::tui::app::ThinkingView::parse(&args.value)
                .map_err(|message| anyhow::anyhow!(message))?;
            config.ui.get_or_insert_default().thinking = Some(view.as_str().to_string());
        }
        "ui.tool_cards" => {
            let enabled = match args.value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "on" => true,
                "false" | "no" | "0" | "off" => false,
                _ => bail!("ui.tool_cards must be true or false"),
            };
            config.ui.get_or_insert_default().tool_cards = Some(enabled);
        }
        "ui.detail" => {
            let mode = crate::tui::app::DetailMode::parse(&args.value)
                .map_err(|message| anyhow::anyhow!(message))?;
            config.ui.get_or_insert_default().detail = Some(mode.as_str().to_string());
        }
        "ui.dossier" => {
            let enabled = match args.value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "on" => true,
                "false" | "no" | "0" | "off" => false,
                _ => bail!("ui.dossier must be true or false"),
            };
            config.ui.get_or_insert_default().dossier = Some(enabled);
        }
        "update.channel" => {
            let channel = memnoth_update::Channel::parse(&args.value).map_err(|_| {
                anyhow::anyhow!(
                    "invalid update.channel '{}'; must be one of: stable, beta, nightly",
                    args.value
                )
            })?;
            parsed_value = json!(channel.dist_subdir());
            config.update.get_or_insert_default().channel = Some(channel.dist_subdir().to_string());
        }
        "update.pin_version" => {
            let bare = args.value.trim().trim_start_matches('v');
            if bare.is_empty() || memnoth_update::check_version_policy(bare, bare, false).is_err() {
                bail!(
                    "invalid update.pin_version '{}'; must be a version such as 0.2.0",
                    args.value
                );
            }
            parsed_value = json!(bare);
            config.update.get_or_insert_default().pin_version = Some(bare.to_string());
        }
        "update.auto_apply" => {
            let value = match args.value.to_ascii_lowercase().as_str() {
                "true" | "yes" | "1" | "on" => true,
                "false" | "no" | "0" | "off" => false,
                _ => bail!("update.auto_apply must be true or false"),
            };
            config.update.get_or_insert_default().auto_apply = Some(value);
        }
        _ => bail!("unknown configuration key: {}", args.key),
    }

    // Save config
    config
        .save(&ctx.config_path)
        .context("failed to save config")?;

    let data = json!({
        "key": args.key,
        "value": parsed_value,
        "config_path": ctx.config_path.to_string_lossy().to_string(),
    });

    let text = if args.json {
        serde_json::to_string_pretty(&data)?
    } else {
        format!(
            "Set {} = {} in {}",
            args.key,
            serde_json::to_string(&parsed_value)?,
            ctx.config_path.display()
        )
    };

    Ok(Outcome::new("config.set", text, data))
}

/// `mn config list [--json]`
pub fn list(
    ctx: &crate::context::AppContext,
    args: &crate::cli::ConfigListArgs,
) -> Result<Outcome> {
    let mut entries = Vec::new();

    for key_info in CONFIG_KEYS {
        let (value, source) = get_effective_value(&ctx.config, key_info.key, Some(&ctx.vault_path));
        let config_file_value = get_config_file_value(&ctx.config, key_info.key);

        entries.push(json!({
            "key": key_info.key,
            "value": value,
            "source": source,
            "description": key_info.description,
            "type": key_info.value_type,
            "config_file_value": config_file_value,
        }));
    }

    let data = json!({
        "config_path": ctx.config_path.to_string_lossy().to_string(),
        "entries": entries,
    });

    let text = if args.json {
        serde_json::to_string_pretty(&data)?
    } else {
        let mut lines = vec![
            format!("Configuration file: {}", ctx.config_path.display()),
            "".to_string(),
        ];
        for entry in &entries {
            let key = entry["key"].as_str().unwrap();
            let value = &entry["value"];
            let source = entry["source"].as_str().unwrap();
            let desc = entry["description"].as_str().unwrap();
            let value_str = if value.is_null() {
                "(not set)".to_string()
            } else {
                serde_json::to_string(value).unwrap()
            };
            lines.push(format!("{} = {}  [{}]", key, value_str, source));
            lines.push(format!("  {}", desc));
            lines.push("".to_string());
        }
        lines.join("\n")
    };

    Ok(Outcome::new("config.list", text, data))
}

/// `mn config edit [--json]`
pub fn edit(
    ctx: &crate::context::AppContext,
    args: &crate::cli::ConfigEditArgs,
) -> Result<Outcome> {
    // Ensure config file exists
    if !ctx.config_path.exists() {
        Config::default()
            .save(&ctx.config_path)
            .context("failed to create default config")?;
    }

    if args.json {
        let data = json!({
            "config_path": ctx.config_path.to_string_lossy().to_string(),
        });
        return Ok(Outcome::new(
            "config.edit",
            serde_json::to_string_pretty(&data)?,
            data,
        ));
    }

    // Get editor from environment
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });

    let status = Command::new(&editor)
        .arg(&ctx.config_path)
        .status()
        .with_context(|| format!("failed to launch editor '{}'", editor))?;

    if !status.success() {
        bail!("editor exited with status: {}", status);
    }

    // Reload and validate config
    let _config = Config::load(&ctx.config_path).context("failed to reload config after edit")?;

    let data = json!({
        "config_path": ctx.config_path.to_string_lossy().to_string(),
        "reloaded": true,
    });

    let text = format!(
        "Edited and reloaded config from {}",
        ctx.config_path.display()
    );

    Ok(Outcome::new("config.edit", text, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Config;

    #[test]
    fn test_validate_key() {
        assert!(validate_key("mcp_url").is_ok());
        assert!(validate_key("provider.model").is_ok());
        assert!(validate_key("provider.name").is_ok());
        assert!(validate_key("unknown_key").is_err());
    }

    fn scratch_context(dir: &std::path::Path) -> crate::context::AppContext {
        crate::context::AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: dir.to_path_buf(),
            vault_path: dir.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: dir.join(".memnoth/graph.db"),
            sessions_dir: dir.join("sessions"),
            config_path: dir.join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("mn"),
        }
    }

    /// Serialises the tests that resolve settings, so a `MEMNOTH_MODEL`
    /// set by one cannot leak into another's `Settings::load`.
    static ENV_MODEL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn set_key(ctx: &crate::context::AppContext, key: &str, value: &str) {
        set(
            ctx,
            &crate::cli::ConfigSetArgs {
                key: key.to_string(),
                value: value.to_string(),
                json: false,
            },
        )
        .unwrap_or_else(|error| panic!("{key}={value} must be accepted: {error:#}"));
    }

    fn saved_config(ctx: &crate::context::AppContext) -> Config {
        toml::from_str(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap()
    }

    #[test]
    fn provider_kind_uses_the_runtime_parser_not_a_second_allow_list() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        for (input, expected) in [
            ("kilo", "kilo"),
            ("gateway", "kilo"),
            ("open-ai", "openai"),
            ("anthropic", "anthropic"),
        ] {
            set(
                &ctx,
                &crate::cli::ConfigSetArgs {
                    key: "provider.kind".to_string(),
                    value: input.to_string(),
                    json: false,
                },
            )
            .unwrap_or_else(|error| panic!("{input} must be accepted: {error:#}"));
            let saved: crate::context::Config =
                toml::from_str(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap();
            assert_eq!(saved.provider.unwrap().kind.as_deref(), Some(expected));
        }
        let error = set(
            &ctx,
            &crate::cli::ConfigSetArgs {
                key: "provider.kind".to_string(),
                value: "memnoth".to_string(),
                json: false,
            },
        )
        .expect_err("managed inference is not offered");
        assert!(
            format!("{error:#}").contains("not offered"),
            "the error must explain the retired path: {error:#}"
        );
    }

    #[test]
    fn provider_name_accepts_a_preset_alias_and_sets_its_wire_shape() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        set(
            &ctx,
            &crate::cli::ConfigSetArgs {
                key: "provider.name".to_string(),
                value: "opencode-zen".to_string(),
                json: false,
            },
        )
        .unwrap();
        let saved: crate::context::Config =
            toml::from_str(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap();
        let provider = saved.provider.unwrap();
        assert_eq!(provider.name.as_deref(), Some("opencode-console"));
        assert_eq!(provider.kind.as_deref(), Some("openai"));
    }

    #[test]
    fn test_get_effective_value() {
        let config = Config {
            mcp_url: Some("http://custom:8788/mcp".into()),
            profile: Some("code".into()),
            vault: None,
            provider: None,
            ..Default::default()
        };

        let (value, source) = get_effective_value(&config, "mcp_url", None);
        assert_eq!(value, "http://custom:8788/mcp");
        assert_eq!(source, "config");

        let (value, source) = get_effective_value(&config, "profile", None);
        assert_eq!(value, "code");
        assert_eq!(source, "config");

        let config = Config::default();
        let (value, source) = get_effective_value(&config, "mcp_url", None);
        assert_eq!(value, crate::DEFAULT_MCP_URL);
        assert_eq!(source, "default");
    }

    #[test]
    fn default_vault_uses_the_context_resolved_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut ctx = scratch_context(dir.path());
        ctx.vault_path = dir.path().join(".memnoth").join("vault.db");
        if std::env::var_os("MEMNOTH_VAULT").is_none() {
            let (value, source) = get_effective_value(&ctx.config, "vault", Some(&ctx.vault_path));
            assert_eq!(source, "default");
            assert_eq!(value, json!(ctx.vault_path.to_string_lossy().to_string()));
        }
    }

    #[test]
    fn test_get_config_file_value() {
        let config = Config {
            mcp_url: Some("http://custom:8788/mcp".into()),
            profile: Some("code".into()),
            vault: Some("/custom/vault.db".into()),
            provider: Some(crate::provider::ProviderConfig {
                kind: Some("anthropic".into()),
                model: Some("claude-3".into()),
                base_url: None,
                max_tokens: Some(2000),
                input_per_mtok: Some(3.0),
                output_per_mtok: Some(15.0),
                ..Default::default()
            }),
            ..Default::default()
        };

        assert_eq!(
            get_config_file_value(&config, "mcp_url"),
            Some(json!("http://custom:8788/mcp"))
        );
        assert_eq!(
            get_config_file_value(&config, "provider.kind"),
            Some(json!("anthropic"))
        );
        assert_eq!(
            get_config_file_value(&config, "provider.max_tokens"),
            Some(json!(2000))
        );
        assert_eq!(get_config_file_value(&config, "unknown"), None);
    }

    #[test]
    fn update_policy_keys_show_defaults_and_round_trip_through_set() {
        let default = Config::default();
        let (value, source) = get_effective_value(&default, "update.channel", None);
        assert_eq!(value, "stable");
        assert_eq!(source, "default");
        let (value, source) = get_effective_value(&default, "update.auto_apply", None);
        assert_eq!(value, false);
        assert_eq!(source, "default");
        let (value, source) = get_effective_value(&default, "update.pin_version", None);
        assert_eq!(value, Value::Null);
        assert_eq!(source, "default");
        assert_eq!(get_config_file_value(&default, "update.channel"), None);

        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        for (key, value) in [
            ("update.channel", "beta"),
            ("update.pin_version", "v0.2.0"),
            ("update.auto_apply", "true"),
        ] {
            set(
                &ctx,
                &crate::cli::ConfigSetArgs {
                    key: key.to_string(),
                    value: value.to_string(),
                    json: false,
                },
            )
            .unwrap_or_else(|error| panic!("{key}={value} must be accepted: {error:#}"));
        }
        let saved: Config =
            toml::from_str(&std::fs::read_to_string(&ctx.config_path).unwrap()).unwrap();
        let policy = saved.update.as_ref().expect("the policy was persisted");
        assert_eq!(policy.channel.as_deref(), Some("beta"));
        assert_eq!(policy.pin_version.as_deref(), Some("0.2.0"));
        assert!(policy.auto_apply_enabled());

        let (value, source) = get_effective_value(&saved, "update.channel", None);
        assert_eq!(value, "beta");
        assert_eq!(source, "config");
        assert_eq!(
            get_config_file_value(&saved, "update.auto_apply"),
            Some(json!(true))
        );
    }

    #[test]
    fn update_policy_set_refuses_values_it_cannot_interpret() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        for (key, value) in [
            ("update.channel", "canary"),
            ("update.pin_version", "not-a-version"),
            ("update.auto_apply", "maybe"),
        ] {
            let error = set(
                &ctx,
                &crate::cli::ConfigSetArgs {
                    key: key.to_string(),
                    value: value.to_string(),
                    json: false,
                },
            )
            .expect_err("an uninterpretable policy value must be refused at set time");
            assert!(
                format!("{error:#}").contains(key),
                "{key} must be named: {error:#}"
            );
        }
        assert!(
            !ctx.config_path.exists(),
            "a refused value must not be written"
        );
    }

    #[test]
    fn switching_model_drops_the_previous_models_price_pair() {
        let _lock = ENV_MODEL_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let prior_model = std::env::var_os("MEMNOTH_MODEL");
        // SAFETY: ENV_MODEL_LOCK is held for the whole test and the prior
        // value is restored below before any assertion can panic, so the
        // load under test sees no env model.
        unsafe {
            std::env::remove_var("MEMNOTH_MODEL");
        }
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        set_key(&ctx, "provider.model", "claude-sonnet-4-5");
        set_key(&ctx, "provider.input_per_mtok", "111");
        set_key(&ctx, "provider.output_per_mtok", "222");
        let provider = saved_config(&ctx).provider.unwrap();
        assert_eq!(provider.input_per_mtok, Some(111.0));
        assert_eq!(provider.output_per_mtok, Some(222.0));

        set_key(&ctx, "provider.model", "gpt-4.1-mini");
        let saved = saved_config(&ctx);
        let provider = saved.provider.as_ref().unwrap();
        assert_eq!(provider.model.as_deref(), Some("gpt-4.1-mini"));
        assert_eq!(
            provider.input_per_mtok, None,
            "the previous model's pair must not survive a switch"
        );
        assert_eq!(provider.output_per_mtok, None);

        // Resolving falls back to the built-in rate for the new model,
        // never to the switched-away custom pair.
        let settings = crate::provider::Settings::load(&saved).unwrap();
        assert_eq!(settings.model, "gpt-4.1-mini");
        assert_eq!(
            settings.pricing,
            crate::provider::builtin_price("gpt-4.1-mini")
        );

        // Re-setting the same model keeps a pair set for it.
        set_key(&ctx, "provider.input_per_mtok", "11");
        set_key(&ctx, "provider.output_per_mtok", "22");
        set_key(&ctx, "provider.model", "gpt-4.1-mini");
        let provider = saved_config(&ctx).provider.unwrap();
        assert_eq!(provider.input_per_mtok, Some(11.0));
        assert_eq!(provider.output_per_mtok, Some(22.0));

        // Switching to a model with no built-in rate leaves the pair
        // cleared, so pricing resolves as unknown rather than stale.
        set_key(&ctx, "provider.model", "a-local-model");
        let saved = saved_config(&ctx);
        let provider = saved.provider.as_ref().unwrap();
        assert_eq!(provider.input_per_mtok, None);
        assert_eq!(provider.output_per_mtok, None);
        let settings = crate::provider::Settings::load(&saved).unwrap();
        assert_eq!(settings.pricing, None);

        // SAFETY: still under ENV_MODEL_LOCK; restore the prior value.
        unsafe {
            match prior_model {
                Some(value) => std::env::set_var("MEMNOTH_MODEL", value),
                None => std::env::remove_var("MEMNOTH_MODEL"),
            }
        }
    }

    #[test]
    fn env_model_override_does_not_resurrect_a_switched_away_price_pair() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = scratch_context(dir.path());
        set_key(&ctx, "provider.model", "claude-sonnet-4-5");
        set_key(&ctx, "provider.input_per_mtok", "111");
        set_key(&ctx, "provider.output_per_mtok", "222");
        set_key(&ctx, "provider.model", "gpt-4.1-mini");
        let saved = saved_config(&ctx);
        assert_eq!(saved.provider.as_ref().unwrap().input_per_mtok, None);
        assert_eq!(saved.provider.as_ref().unwrap().output_per_mtok, None);

        let _lock = ENV_MODEL_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let prior_model = std::env::var_os("MEMNOTH_MODEL");
        // SAFETY: ENV_MODEL_LOCK is held and the prior value is restored
        // before any assertion can panic.
        unsafe {
            std::env::set_var("MEMNOTH_MODEL", "claude-sonnet-4-5");
        }
        let resolved = crate::provider::Settings::load(&saved);
        // SAFETY: still under ENV_MODEL_LOCK; restore the prior value.
        unsafe {
            match prior_model {
                Some(value) => std::env::set_var("MEMNOTH_MODEL", value),
                None => std::env::remove_var("MEMNOTH_MODEL"),
            }
        }

        let settings = resolved.unwrap();
        assert_eq!(settings.model, "claude-sonnet-4-5");
        assert_eq!(
            settings.pricing,
            crate::provider::builtin_price("claude-sonnet-4-5"),
            "the env model must price from its own rate, not the pair \
             set for it before the switch away"
        );
    }
}
