//! `mn connect` — configure model provider with API key.
//!
//! Provides interactive and non-interactive workflows for adding, listing,
//! removing, and testing model provider configurations. API keys are stored
//! securely using memnoth-auth's credential store (OS keychain with file fallback).

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io;
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;

use crate::context::{AppContext, Config};
use crate::mcp::clients;
use crate::output::Outcome;
use crate::provider::Kind;
use crate::tui::theme::{startup_palette, tokens};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use memnoth_auth::MultiCredentialStore;
use memnoth_ui::{confirm::ConfirmDialog, spinner::Spinner};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// Known provider configurations with defaults.
///
/// The standard catalogue lives in `memnoth-provider-registry`. This function
/// projects it into the shape the screens and the `connect` command use; it is
/// deliberately the only bridge, so a preset added to the catalogue appears in
/// `mn connect`, `/connect`, `/models` and the first-run tour at once. The one
/// row that is not a preset is the custom endpoint escape hatch at the end.
pub(crate) fn known_providers() -> Vec<ProviderInfo> {
    let mut list: Vec<ProviderInfo> = memnoth_provider_registry::KNOWN_PROVIDERS
        .iter()
        .map(|p| ProviderInfo {
            name: p.name,
            display_name: p.display_name,
            kind: Kind::parse(p.wire_format.name())
                .expect("the catalogue's wire format is a runtime provider kind"),
            default_base_url: p.base_url,
            default_model: p.default_models.first().copied().unwrap_or(""),
            env_var: p.api_key_env_var,
            alt_env_var: p.alt_key_env_var.unwrap_or(""),
            requires_key: p.requires_api_key,
            is_local: p.is_local,
            models_endpoint: p.models_endpoint,
            auth_style: p.auth_header_format.style_name(),
        })
        .collect();
    list.push(ProviderInfo {
        name: "custom",
        display_name: "Custom endpoint (local or gateway)",
        kind: Kind::OpenAi,
        default_base_url: "",
        default_model: "",
        env_var: "",
        alt_env_var: "",
        requires_key: false,
        is_local: true,
        models_endpoint: "/models",
        auth_style: "bearer",
    });
    list
}

#[derive(Debug, Clone)]
pub(crate) struct ProviderInfo {
    pub(crate) name: &'static str,
    pub(crate) display_name: &'static str,
    pub(crate) kind: Kind,
    pub(crate) default_base_url: &'static str,
    pub(crate) default_model: &'static str,
    pub(crate) env_var: &'static str,
    /// A second spelling for the same key that some of the provider's own
    /// tooling uses (`KILOCODE_API_KEY`). Empty when there is none.
    pub(crate) alt_env_var: &'static str,
    /// Whether a credential is needed. Local presets are keyless.
    pub(crate) requires_key: bool,
    /// A server on this machine: plain http and no key are expected here.
    pub(crate) is_local: bool,
    /// Path used to discover models, relative to the base URL.
    pub(crate) models_endpoint: &'static str,
    /// The config spelling of the auth header style.
    pub(crate) auth_style: &'static str,
}

impl ProviderInfo {
    /// The key named in the environment, with the variable it came from.
    ///
    /// One place, so readiness, key prompts and the turn path cannot disagree
    /// about which alias counts.
    pub(crate) fn env_key(&self) -> Option<(String, String)> {
        for variable in [self.env_var, self.alt_env_var] {
            if variable.is_empty() {
                continue;
            }
            if let Ok(key) = std::env::var(variable)
                && !key.trim().is_empty()
            {
                return Some((key, variable.to_string()));
            }
        }
        None
    }
}

/// Parse repeated `--header NAME=VALUE` arguments.
///
/// An empty name or a newline is refused here: a header that cannot be sent
/// should fail while configuring, not halfway through a model turn.
fn parse_headers(raw: &[String]) -> Result<BTreeMap<String, String>> {
    let mut headers = BTreeMap::new();
    for entry in raw {
        let Some((name, value)) = entry.split_once('=') else {
            bail!("--header needs NAME=VALUE, got {entry:?}");
        };
        let name = name.trim();
        if name.is_empty() || name.contains('\n') || name.contains('\r') {
            bail!("--header has an invalid name in {entry:?}");
        }
        headers.insert(name.to_string(), value.trim().to_string());
    }
    Ok(headers)
}

/// Write the shared `[provider]` section for both the non-interactive and the
/// interactive add flow, so the two spellings cannot drift apart.
fn write_provider_config(
    ctx: &AppContext,
    info: &ProviderInfo,
    args: &crate::cli::ConnectAddArgs,
    model: Option<String>,
) -> Result<Value> {
    let config_path = &ctx.config_path;
    let mut config: Config = if config_path.exists() {
        let content = std::fs::read_to_string(config_path)?;
        toml::from_str(&content).context("Failed to parse config.toml")?
    } else {
        Config::default()
    };

    let mut provider_config = config.provider.unwrap_or_default();
    provider_config.kind = Some(info.kind.name().to_string());
    provider_config.name = Some(info.name.to_string());
    let model = model
        .or_else(|| args.model.clone())
        .unwrap_or_else(|| info.default_model.to_string());
    let base_url = args
        .base_url
        .clone()
        .unwrap_or_else(|| info.default_base_url.to_string());
    if base_url.trim().is_empty() {
        bail!("--base-url is required for a custom endpoint");
    }
    provider_config.model = Some(model.clone());
    provider_config.base_url = Some(base_url.clone());
    provider_config.auth_style = Some(args.auth_style.clone().unwrap_or_else(|| {
        // A custom endpoint with no style given is keyless: the person has not
        // supplied a credential, so sending an empty Bearer header is worse
        // than sending none. They can ask for bearer explicitly when needed.
        if info.is_local && info.auth_style == "bearer" {
            "none".to_string()
        } else {
            info.auth_style.to_string()
        }
    }));
    provider_config.headers = parse_headers(&args.header)?;
    provider_config.models_endpoint = args
        .models_endpoint
        .clone()
        .or_else(|| (!info.models_endpoint.is_empty()).then(|| info.models_endpoint.to_string()));
    provider_config.allow_local_network = args.allow_local_network.then_some(true);

    config.provider = Some(provider_config);
    config.save(config_path)?;

    Ok(json!({
        "provider": info.name,
        "kind": info.kind.name(),
        "model": model,
        "base_url": base_url,
        "config_path": config_path.to_string_lossy(),
    }))
}

/// Credential key prefix for provider API keys
const PROVIDER_KEY_PREFIX: &str = "provider_api_key_";

/// Get the credential store
fn get_store() -> Result<MultiCredentialStore> {
    let rt = Runtime::new()?;
    rt.block_on(async { MultiCredentialStore::default().await })
}

/// Canonical preset name for a CLI/config spelling (`zen` -> `opencode-console`).
/// Unknown and non-registry names (`custom`) pass through unchanged.
fn canonical_preset_name(name: &str) -> String {
    memnoth_provider_registry::resolve_alias(name)
        .map(|preset| preset.name.to_string())
        .unwrap_or_else(|| name.to_string())
}

/// Credential accounts a preset may read, in priority order, canonicalised so
/// an alias (`zen`) resolves to the shared `opencode` slot, never a `zen` slot.
/// Go alone also reads its legacy per-preset slot; a Console row never does.
fn credential_accounts(name: &str) -> Vec<String> {
    let canonical = canonical_preset_name(name);
    let mut accounts = vec![memnoth_provider_registry::credential_slot(&canonical).to_string()];
    if canonical.eq_ignore_ascii_case("opencode-go") {
        accounts.push("opencode-go".to_string());
    }
    accounts.dedup();
    accounts
}

/// Resolve a preset row (registry presets, their aliases, and `custom`).
fn resolve_provider_info(name: &str) -> Option<ProviderInfo> {
    let canonical = canonical_preset_name(name);
    known_providers()
        .into_iter()
        .find(|info| info.name == canonical.as_str())
}

/// Join a base URL and a path fragment without duplicating the fragment's
/// first segment (`.../v1` + `/v1/messages` -> `.../v1/messages`).
fn join_url_fragment(base: &str, fragment: &str) -> String {
    let base = base.trim_end_matches('/');
    let fragment = if fragment.starts_with('/') {
        fragment.to_string()
    } else {
        format!("/{fragment}")
    };
    if let Some(first) = fragment.trim_start_matches('/').split('/').next()
        && !first.is_empty()
        && base
            .to_ascii_lowercase()
            .ends_with(&format!("/{first}").to_ascii_lowercase())
    {
        return format!("{}{}", base, &fragment[first.len() + 1..]);
    }
    format!("{base}{fragment}")
}

/// Base with a trailing duplicate of `path`'s first segment removed, for
/// handing to `fetch_provider_models`, which re-appends the preset path.
fn strip_duplicate_fragment(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    if let Some(first) = path.trim_start_matches('/').split('/').next()
        && !first.is_empty()
        && base
            .to_ascii_lowercase()
            .ends_with(&format!("/{first}").to_ascii_lowercase())
    {
        return base[..base.len() - first.len() - 1].to_string();
    }
    base.to_string()
}

/// Chat path implied by a preset's models path (`/v1/models` -> `/v1/chat/completions`).
fn chat_fragment_for_models_endpoint(models_endpoint: &str) -> String {
    match models_endpoint
        .trim_end_matches('/')
        .strip_suffix("/models")
    {
        Some(prefix) => format!("{prefix}/chat/completions"),
        None => "/chat/completions".to_string(),
    }
}

/// Store a provider's API key securely (always the primary shared slot).
pub(crate) fn store_provider_key(name: &str, key: &str) -> Result<()> {
    let store = get_store()?;
    let account = &credential_accounts(name)[0];
    let key_name = format!("{PROVIDER_KEY_PREFIX}{account}");
    let rt = Runtime::new()?;
    rt.block_on(async { store.set(&key_name, key.to_string()).await })
        .context("Failed to store API key")
}

/// Get a provider's API key (primary slot first; Go then its legacy slot).
pub(crate) fn get_provider_key(name: &str) -> Result<Option<String>> {
    let store = get_store()?;
    let rt = Runtime::new()?;
    for account in credential_accounts(name) {
        let key_name = format!("{PROVIDER_KEY_PREFIX}{account}");
        if let Some(key) = rt
            .block_on(async { store.get(&key_name).await })
            .context("Failed to retrieve API key")?
        {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

/// The environment key for a preset, using both accepted spellings.
pub(crate) fn provider_env_key(name: &str) -> Option<(String, String)> {
    resolve_provider_info(name).and_then(|info| info.env_key())
}

/// Every stored provider key, read with one credential store and one runtime.
///
/// `/models` asks whether six providers are connected on every open. Doing that
/// with six separate `get_provider_key` calls built six Tokio runtimes and six
/// stores on the UI thread. One snapshot is the same information for a fraction
/// of the work.
pub(crate) fn stored_provider_keys() -> BTreeMap<String, String> {
    let mut keys = BTreeMap::new();
    let Ok(rt) = Runtime::new() else {
        return keys;
    };
    let Ok(store) = rt.block_on(async { MultiCredentialStore::default().await }) else {
        return keys;
    };
    for info in known_providers() {
        for account in credential_accounts(info.name) {
            let key_name = format!("{PROVIDER_KEY_PREFIX}{account}");
            if let Ok(Some(key)) = rt.block_on(async { store.get(&key_name).await })
                && !key.trim().is_empty()
            {
                keys.insert(info.name.to_string(), key);
                break;
            }
        }
    }
    keys
}

/// Remove a provider's API key from every slot it may read, so a legacy
/// Go-only key cannot resurrect the provider after removal. Deletion goes
/// through `MultiCredentialStore::delete`, which attempts every store, so a
/// keyring-only entry is deleted from the keyring too, not just the file.
pub(crate) fn remove_provider_key(name: &str) -> Result<()> {
    let store = get_store()?;
    let rt = Runtime::new()?;
    for account in credential_accounts(name) {
        let key_name = format!("{PROVIDER_KEY_PREFIX}{account}");
        rt.block_on(async { store.delete(&key_name).await })
            .context("Failed to delete API key")?;
    }
    Ok(())
}

/// Every credential key name a preset may have stored a key under.
///
/// The OS keychain cannot enumerate the names it holds, so a listing is
/// built by probing these known names (see `list_keys_among` in
/// `memnoth-auth`) rather than by asking the store to list itself — the
/// previous approach only ever saw file-fallback keys, because the keyring
/// store's `list_keys` is always empty and `set` writes the keyring first.
fn provider_credential_key_names() -> Vec<String> {
    let mut names = Vec::new();
    for info in known_providers() {
        for account in credential_accounts(info.name) {
            let key_name = format!("{PROVIDER_KEY_PREFIX}{account}");
            if !names.contains(&key_name) {
                names.push(key_name);
            }
        }
    }
    names
}

/// Map stored credential accounts to the preset rows they satisfy.
///
/// Credentials are keyed by *slot*, not preset: `opencode-console` and
/// `opencode-go` share one account. A single stored key therefore appears as
/// both rows, which is honest — the same key works on both endpoints.
fn preset_names_for_accounts(accounts: &[String]) -> Vec<String> {
    known_providers()
        .into_iter()
        .filter(|info| {
            credential_accounts(info.name)
                .iter()
                .any(|account| accounts.contains(account))
        })
        .map(|info| info.name.to_string())
        .collect()
}

/// List the presets that have a stored key.
///
/// Presence is probed by key name (`list_keys_among` reads each candidate
/// and discards the value), so a key held only by the OS keychain is listed
/// exactly like one in the file fallback. `connect remove` gates on this
/// same list, which is what lets it reach — and delete from — the keyring.
fn list_provider_keys() -> Result<Vec<String>> {
    let store = get_store()?;
    let rt = Runtime::new()?;
    let candidates = provider_credential_key_names();
    let present = rt.block_on(async { store.list_keys_among(&candidates).await })?;
    let accounts: Vec<String> = present
        .into_iter()
        .filter_map(|k| k.strip_prefix(PROVIDER_KEY_PREFIX).map(str::to_string))
        .collect();
    Ok(preset_names_for_accounts(&accounts))
}

/// Run `mn connect add` - add or update a provider configuration
pub fn connect_add(ctx: &AppContext, args: &crate::cli::ConnectAddArgs) -> Result<Outcome> {
    if args.non_interactive {
        return connect_add_non_interactive(ctx, args);
    }
    connect_add_interactive(ctx, args)
}

/// Non-interactive provider addition
fn connect_add_non_interactive(
    ctx: &AppContext,
    args: &crate::cli::ConnectAddArgs,
) -> Result<Outcome> {
    let provider_name = args
        .provider
        .as_ref()
        .context("--provider is required in non-interactive mode")?;
    let provider_info = resolve_provider_info(provider_name)
        .with_context(|| format!("Unknown provider: {}", provider_name))?;

    let api_key = args.api_key.as_deref().filter(|key| !key.trim().is_empty());
    let keyless =
        args.no_key || args.auth_style.as_deref() == Some("none") || !provider_info.requires_key;
    if api_key.is_none() && !keyless {
        bail!(
            "--api-key is required for {} (use --no-key only for an endpoint that needs no credential)",
            provider_info.display_name
        );
    }
    if let Some(key) = api_key {
        store_provider_key(provider_info.name, key)?;
    }

    let data = write_provider_config(ctx, &provider_info, args, None)?;
    let text = format!(
        "Provider '{}' configured successfully.\nConfig updated: {}",
        provider_info.name,
        ctx.config_path.display()
    );

    Ok(Outcome::new("connect.add", text, data))
}

/// Interactive provider addition with TUI
fn connect_add_interactive(ctx: &AppContext, args: &crate::cli::ConnectAddArgs) -> Result<Outcome> {
    // Initialize terminal
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    let stored_theme = ctx.config.ui.as_ref().and_then(|ui| ui.theme.as_deref());
    crate::tui::theme::init_palette(startup_palette(stored_theme));

    let providers = known_providers();

    // Step 1: Select provider
    let selected_idx = select_provider_tui(&mut terminal, &providers, args.provider.as_deref())?;
    let provider_info = &providers[selected_idx];

    // Step 2: Get API key (masked input)
    let api_key = get_api_key_tui(&mut terminal, provider_info)?;

    // Step 3: Test connection
    test_connection_tui(
        &mut terminal,
        provider_info,
        &api_key,
        args.base_url.as_deref(),
    )?;

    // Step 4: Confirm and save
    let confirmed = confirm_save_tui(&mut terminal, provider_info)?;
    if !confirmed {
        // Cleanup terminal
        disable_raw_mode()?;
        execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
        terminal.show_cursor()?;
        anyhow::bail!("Cancelled by user");
    }

    // A keyless local server must not get an empty credential written to the
    // keyring; an entered key is still stored for gateways that ask for one.
    if !api_key.trim().is_empty() {
        store_provider_key(provider_info.name, &api_key)?;
    }

    let data = write_provider_config(ctx, provider_info, args, None)?;

    // Cleanup terminal
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    let text = format!(
        "Provider '{}' configured successfully.\nConfig updated: {}",
        provider_info.name,
        ctx.config_path.display()
    );

    Ok(Outcome::new("connect.add", text, data))
}

/// TUI provider selection
fn select_provider_tui(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    providers: &[ProviderInfo],
    preselected: Option<&str>,
) -> Result<usize> {
    let preselected = preselected.map(canonical_preset_name);
    let mut selected = providers
        .iter()
        .position(|p| Some(p.name) == preselected.as_deref())
        .unwrap_or(0);

    loop {
        terminal.draw(|f| {
            let area = f.area();
            let t = tokens();
            let title = "Select Provider";
            let items: Vec<ratatui::text::Line> = providers
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let style = if i == selected {
                        ratatui::style::Style::default()
                            .fg(t.accent)
                            .add_modifier(ratatui::style::Modifier::BOLD)
                    } else {
                        ratatui::style::Style::default().fg(t.text)
                    };
                    let prefix = if i == selected { "▸ " } else { "  " };
                    ratatui::text::Line::from(vec![
                        ratatui::text::Span::styled(format!("{}{}", prefix, p.display_name), style),
                        ratatui::text::Span::styled(
                            format!(" ({})", p.name),
                            ratatui::style::Style::default().fg(t.muted),
                        ),
                    ])
                })
                .collect();

            let list = ratatui::widgets::List::new(items)
                .block(
                    ratatui::widgets::Block::default()
                        .title(title)
                        .title_style(
                            ratatui::style::Style::default()
                                .fg(t.text)
                                .add_modifier(ratatui::style::Modifier::BOLD),
                        )
                        .borders(ratatui::widgets::Borders::ALL)
                        .border_style(ratatui::style::Style::default().fg(t.border))
                        .style(ratatui::style::Style::default().bg(t.canvas).fg(t.text)),
                )
                .highlight_style(ratatui::style::Style::default());

            f.render_widget(list, area);
        })?;

        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Up => {
                    selected = selected.saturating_sub(1);
                }
                KeyCode::Down => {
                    if selected < providers.len() - 1 {
                        selected += 1;
                    }
                }
                KeyCode::Enter => return Ok(selected),
                KeyCode::Esc => anyhow::bail!("Cancelled"),
                _ => {}
            }
        }
    }
}

/// TUI masked API key input
fn get_api_key_tui(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    provider_info: &ProviderInfo,
) -> Result<String> {
    let mut input = String::new();
    let env_var = provider_info
        .env_key()
        .map(|(_, variable)| variable)
        .unwrap_or_default();

    // Check if key exists in environment, including a provider's alternate
    // spelling (Kilo accepts KILO_API_KEY and KILOCODE_API_KEY).
    if let Some((env_key, _)) = provider_info.env_key() {
        input = env_key;
    }

    loop {
        terminal.draw(|f| {
            let area = f.area();
            let t = tokens();
            let title = if provider_info.requires_key {
                format!("Enter API Key for {}", provider_info.display_name)
            } else {
                format!(
                    "API Key for {} (optional — Enter for none)",
                    provider_info.display_name
                )
            };

            let masked = if input.is_empty() {
                "".to_string()
            } else {
                "•".repeat(input.len().min(50))
            };

            let hint = if !env_var.is_empty() && std::env::var(&env_var).is_ok() {
                format!(" (detected from ${})", env_var)
            } else {
                "".to_string()
            };

            let text = vec![
                ratatui::text::Line::from(vec![
                    ratatui::text::Span::styled(
                        "API Key: ",
                        ratatui::style::Style::default().fg(t.accent),
                    ),
                    ratatui::text::Span::styled(
                        &masked,
                        ratatui::style::Style::default().fg(t.text),
                    ),
                    ratatui::text::Span::styled(hint, ratatui::style::Style::default().fg(t.muted)),
                ]),
                ratatui::text::Line::from(""),
                ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                    "Press Enter when done, Esc to cancel",
                    ratatui::style::Style::default().fg(t.muted),
                )]),
            ];

            let paragraph = ratatui::widgets::Paragraph::new(text).block(
                ratatui::widgets::Block::default()
                    .title(title)
                    .title_style(
                        ratatui::style::Style::default()
                            .fg(t.text)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    )
                    .borders(ratatui::widgets::Borders::ALL)
                    .border_style(ratatui::style::Style::default().fg(t.border))
                    .style(ratatui::style::Style::default().bg(t.canvas).fg(t.text)),
            );

            f.render_widget(paragraph, area);
        })?;

        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
        {
            match key.code {
                KeyCode::Char(c) => input.push(c),
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Enter => {
                    // A local preset needs no key; Enter with an empty field is
                    // a real answer, not a prompt that cannot be dismissed.
                    if !input.is_empty() || !provider_info.requires_key {
                        return Ok(input);
                    }
                }
                KeyCode::Esc => anyhow::bail!("Cancelled"),
                _ => {}
            }
        }
    }
}

/// Test connection with spinner
fn test_connection_tui(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    provider_info: &ProviderInfo,
    api_key: &str,
    base_url_override: Option<&str>,
) -> Result<()> {
    let base_url = base_url_override.unwrap_or(provider_info.default_base_url);
    let model = provider_info.default_model;
    let kind = provider_info.kind;

    let mut spinner = Spinner::new().with_message("Testing connection...");
    let start = std::time::Instant::now();

    loop {
        terminal.draw(|f| {
            let area = f.area();
            let _ = start.elapsed();
            spinner.tick();
            spinner.render(f, area);
        })?;

        // Run test in background check
        if event::poll(std::time::Duration::from_millis(50))?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && key.code == KeyCode::Esc
        {
            anyhow::bail!("Cancelled");
        }

        // Actually test the connection (run once)
        static mut TESTED: bool = false;
        let mut tested = false;
        unsafe {
            if !TESTED {
                TESTED = true;
                tested = true;
            }
        }

        if tested {
            let result =
                test_provider_connection(kind, base_url, model, api_key, Some(provider_info.name));
            match result {
                Ok(_) => {
                    // Show success
                    terminal.draw(|f| {
                        let area = f.area();
                        let t = tokens();
                        let text = vec![
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                                "✓ Connection successful!",
                                ratatui::style::Style::default()
                                    .fg(t.success)
                                    .add_modifier(ratatui::style::Modifier::BOLD),
                            )]),
                            ratatui::text::Line::from(""),
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                                "Press any key to continue...",
                                ratatui::style::Style::default().fg(t.muted),
                            )]),
                        ];
                        let paragraph = ratatui::widgets::Paragraph::new(text).block(
                            ratatui::widgets::Block::default()
                                .title("Test Result")
                                .title_style(
                                    ratatui::style::Style::default()
                                        .fg(t.text)
                                        .add_modifier(ratatui::style::Modifier::BOLD),
                                )
                                .borders(ratatui::widgets::Borders::ALL)
                                .border_style(ratatui::style::Style::default().fg(t.border))
                                .style(ratatui::style::Style::default().bg(t.canvas).fg(t.text)),
                        );
                        f.render_widget(paragraph, area);
                    })?;

                    // Wait for key press
                    loop {
                        if let Event::Key(key) = event::read()?
                            && key.kind == KeyEventKind::Press
                        {
                            break;
                        }
                    }
                    return Ok(());
                }
                Err(e) => {
                    // Show error
                    terminal.draw(|f| {
                        let area = f.area();
                        let t = tokens();
                        let text = vec![
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                                "✗ Connection failed!",
                                ratatui::style::Style::default()
                                    .fg(t.error)
                                    .add_modifier(ratatui::style::Modifier::BOLD),
                            )]),
                            ratatui::text::Line::from(""),
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                                e.to_string(),
                                ratatui::style::Style::default().fg(t.text),
                            )]),
                            ratatui::text::Line::from(""),
                            ratatui::text::Line::from(vec![ratatui::text::Span::styled(
                                "Press Esc to cancel, Enter to continue anyway...",
                                ratatui::style::Style::default().fg(t.muted),
                            )]),
                        ];
                        let paragraph = ratatui::widgets::Paragraph::new(text).block(
                            ratatui::widgets::Block::default()
                                .title("Test Result")
                                .title_style(
                                    ratatui::style::Style::default()
                                        .fg(t.text)
                                        .add_modifier(ratatui::style::Modifier::BOLD),
                                )
                                .borders(ratatui::widgets::Borders::ALL)
                                .border_style(ratatui::style::Style::default().fg(t.border))
                                .style(ratatui::style::Style::default().bg(t.canvas).fg(t.text)),
                        );
                        f.render_widget(paragraph, area);
                    })?;

                    // Wait for key press
                    loop {
                        if let Event::Key(key) = event::read()?
                            && key.kind == KeyEventKind::Press
                        {
                            match key.code {
                                KeyCode::Esc => anyhow::bail!("Cancelled"),
                                KeyCode::Enter => return Ok(()),
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Confirm save dialog
fn confirm_save_tui(
    terminal: &mut Terminal<CrosstermBackend<std::io::Stdout>>,
    provider_info: &ProviderInfo,
) -> Result<bool> {
    let mut dialog = ConfirmDialog::with_message(
        "Save Configuration",
        format!(
            "Save provider '{}' configuration?",
            provider_info.display_name
        ),
    );
    dialog.show();
    dialog.select_yes();

    loop {
        terminal.draw(|f| {
            let area = f.area();
            dialog.render(f, area);
        })?;

        if let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && let Some(response) = dialog.handle_key(key)
        {
            return Ok(response == memnoth_ui::confirm::ConfirmResponse::Yes);
        }
    }
}

/// What a connectivity probe observed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Probe {
    /// Time to the reply, in milliseconds.
    pub(crate) latency_ms: u128,
    /// Models the provider advertises, when its catalogue endpoint answers.
    pub(crate) model_count: usize,
}

/// Send one minimal completion, the way a turn would.
///
/// This is the only connectivity test in the binary: the provider's own wire
/// shape, its own model, its own auth header. A gateway that answers 401 here
/// answers 401 on a real turn, which is the point — the old TUI test asked the
/// Memnoth catalogue endpoint about every provider and therefore always failed.
pub(crate) fn probe_provider(
    kind: Kind,
    base_url: &str,
    model: &str,
    api_key: &str,
    provider_name: Option<&str>,
) -> Result<Probe> {
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("memnoth/", env!("CARGO_PKG_VERSION")))
        .build()?;

    // The preset's discovery path defines its version prefix, so OpenCode
    // (`/v1/models` on an unversioned base) is probed at `/v1/chat/completions`
    // while Mistral/Command Code (`/models` on a `/v1` base) use `/chat/completions`.
    // `join_url_fragment` refuses to duplicate a `/v1` the base already carries.
    let preset = provider_name.and_then(memnoth_provider_registry::resolve_alias);
    let (url, body) = match kind {
        Kind::Anthropic => {
            let url = join_url_fragment(base_url, "/v1/messages");
            let body = json!({
                "model": model,
                "max_tokens": 10,
                "messages": [{"role": "user", "content": "Hi"}]
            });
            (url, body)
        }
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
            let fragment = preset
                .map(|entry| chat_fragment_for_models_endpoint(entry.models_endpoint))
                .unwrap_or_else(|| "/chat/completions".to_string());
            let url = join_url_fragment(base_url, &fragment);
            let body = json!({
                "model": model,
                "max_tokens": 10,
                "messages": [{"role": "user", "content": "Hi"}]
            });
            (url, body)
        }
    };

    let mut req = client
        .post(&url)
        .header("Content-Type", "application/json")
        .json(&body);

    match kind {
        Kind::Anthropic => {
            req = req
                .header("x-api-key", api_key)
                .header("anthropic-version", "2023-06-01");
        }
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
            req = req.header("Authorization", format!("Bearer {}", api_key));
        }
    }

    let started = std::time::Instant::now();
    let response = req.send()?;
    let latency_ms = started.elapsed().as_millis();

    if !response.status().is_success() {
        return Err(crate::provider::provider_status_error(
            response.status().as_u16(),
            &response.text().unwrap_or_default(),
            kind,
            provider_name,
            Some(api_key),
            &url,
        ));
    }

    // The count is a nice-to-have: a provider that serves completions but not a
    // model list is connected, not broken. The preset's own discovery path is
    // used, so an OpenCode `/v1/models` endpoint is not probed at `/models`.
    let fetch_base = match preset.map(|entry| entry.models_endpoint) {
        Some(path) => strip_duplicate_fragment(base_url, path),
        None if kind == Kind::Anthropic => strip_duplicate_fragment(base_url, "/v1/models"),
        None => base_url.to_string(),
    };
    let model_count = crate::provider::fetch_provider_models(
        kind,
        &fetch_base,
        Some(api_key),
        None,
        false,
        provider_name,
    )
    .map(|models| models.len())
    .unwrap_or(0);

    Ok(Probe {
        latency_ms,
        model_count,
    })
}

/// Test provider connection by making a simple API call
fn test_provider_connection(
    kind: Kind,
    base_url: &str,
    model: &str,
    api_key: &str,
    provider_name: Option<&str>,
) -> Result<()> {
    probe_provider(kind, base_url, model, api_key, provider_name).map(|_| ())
}

/// Run `mn connect list` - list configured providers
pub fn connect_list(ctx: &AppContext, _args: &crate::cli::ConnectListArgs) -> Result<Outcome> {
    let stored_keys = list_provider_keys()?;
    let config: Config = Config::load(&ctx.config_path)?;
    let provider_config = config.provider;

    let mut rows = Vec::new();

    for name in &stored_keys {
        let providers = known_providers();
        let info = providers.iter().find(|p| p.name == name);

        // `name` is the identity: two OpenAI-compatible gateways share a
        // `kind`, so kind alone would mark both rows active.
        let is_active = provider_config
            .as_ref()
            .map(|configured| {
                configured.name.as_deref() == Some(name.as_str())
                    || (configured.name.is_none()
                        && configured.kind.as_deref() == info.map(|info| info.kind.name()))
            })
            .unwrap_or(false);

        // Only the active row can claim the config's model and endpoint; the
        // other rows show what their preset would be, not what this one is.
        let active = provider_config.as_ref().filter(|_| is_active);
        let model = active
            .and_then(|p| p.model.clone())
            .or_else(|| info.map(|i| i.default_model.to_string()))
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| "—".to_string());
        let base_url = active
            .and_then(|p| p.base_url.clone())
            .or_else(|| info.map(|i| i.default_base_url.to_string()))
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| "—".to_string());

        rows.push(json!({
            "name": name,
            "display_name": info.map(|i| i.display_name).unwrap_or(name),
            "kind": info.map(|i| i.kind.name()).unwrap_or("unknown"),
            "model": model,
            "base_url": base_url,
            "is_active": is_active,
            "has_key": true,
        }));
    }

    if rows.is_empty() {
        let text = "No providers configured. Run `mn connect add` to add one.".to_string();
        let data = json!({ "providers": [] });
        return Ok(Outcome::new("connect.list", text, data));
    }

    // Render table
    let mut table_text = String::new();
    table_text.push_str(&format!(
        "{:<20} {:<12} {:<30} {:<40} {}\n",
        "NAME", "KIND", "MODEL", "BASE URL", "STATUS"
    ));
    table_text.push_str(&"-".repeat(120));
    table_text.push('\n');

    for row in &rows {
        let name = row["name"].as_str().unwrap_or("");
        let kind = row["kind"].as_str().unwrap_or("");
        let model = row["model"].as_str().unwrap_or("");
        let base_url = row["base_url"].as_str().unwrap_or("");
        let is_active = row["is_active"].as_bool().unwrap_or(false);

        let status = if is_active { "● active" } else { "○" };
        table_text.push_str(&format!(
            "{:<20} {:<12} {:<30} {:<40} {}\n",
            truncate(name, 19),
            truncate(kind, 11),
            truncate(model, 29),
            truncate(base_url, 39),
            status
        ));
    }

    let data = json!({ "providers": rows });
    Ok(Outcome::new("connect.list", table_text, data))
}

/// Run `mn connect remove <name>` - remove a provider configuration
pub fn connect_remove(ctx: &AppContext, args: &crate::cli::ConnectRemoveArgs) -> Result<Outcome> {
    let name = &args.name;
    // Aliases (`zen`) and kind-only names resolve to the canonical preset row.
    let canonical = resolve_provider_info(name)
        .map(|info| info.name.to_string())
        .unwrap_or_else(|| canonical_preset_name(name));

    // Check if provider exists
    let stored_keys = list_provider_keys()?;
    if !stored_keys.contains(&canonical) {
        anyhow::bail!(
            "Provider '{}' not found. Run `mn connect list` to see configured providers.",
            name
        );
    }

    // Remove API key
    remove_provider_key(&canonical)?;

    // If this was the active provider, clear config
    let config_path = &ctx.config_path;
    let mut config: Config = if config_path.exists() {
        let content = std::fs::read_to_string(config_path)?;
        toml::from_str(&content).context("Failed to parse config.toml")?
    } else {
        Config::default()
    };

    if let Some(ref provider) = config.provider
        && (provider
            .name
            .as_deref()
            .map(canonical_preset_name)
            .as_deref()
            == Some(canonical.as_str())
            || provider.kind.as_deref() == Some(canonical.as_str())
            || provider.kind.as_deref() == Some(name.as_str()))
    {
        config.provider = None;
        config.save(config_path)?;
    }

    let text = format!("Provider '{}' removed.", canonical);
    let data = json!({ "provider": canonical, "removed": true });
    Ok(Outcome::new("connect.remove", text, data))
}

/// Run `mn connect test` - test connection to a provider
pub fn connect_test(ctx: &AppContext, args: &crate::cli::ConnectTestArgs) -> Result<Outcome> {
    let config: Config = Config::load(&ctx.config_path)?;
    let provider_config = config
        .provider
        .context("No provider configured. Run `mn connect add` first.")?;

    let provider_name = args
        .provider
        .as_ref()
        .or(provider_config.name.as_ref())
        .or(provider_config.kind.as_ref())
        .context("No provider specified and no default configured")?;
    let provider_info = resolve_provider_info(provider_name)
        .with_context(|| format!("Unknown provider: {}", provider_name))?;

    // Get API key
    let api_key = get_provider_key(provider_info.name)?.context(format!(
        "No API key stored for provider '{}'. Run `mn connect add` first.",
        provider_name
    ))?;

    // Overrides from the config describe the active provider; testing a
    // different one must use that preset's own endpoint and model.
    let testing_active = provider_config
        .name
        .as_deref()
        .map(|name| canonical_preset_name(name) == provider_info.name)
        .unwrap_or_else(|| provider_config.kind.as_deref() == Some(provider_info.name));

    let base_url = provider_config
        .base_url
        .as_deref()
        .filter(|_| testing_active)
        .unwrap_or(provider_info.default_base_url);
    let model = provider_config
        .model
        .as_deref()
        .filter(|_| testing_active)
        .unwrap_or(provider_info.default_model);
    let kind = provider_info.kind;

    // Test connection
    let probe = probe_provider(kind, base_url, model, &api_key, Some(provider_info.name))?;

    let text = format!(
        "Connection to '{}' successful — {} ms, {} models advertised",
        provider_info.display_name, probe.latency_ms, probe.model_count
    );
    let data = json!({
        "provider": provider_info.name,
        "kind": kind.name(),
        "model": model,
        "base_url": base_url,
        "success": true,
        "latency_ms": probe.latency_ms,
        "model_count": probe.model_count,
    });

    Ok(Outcome::new("connect.test", text, data))
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max.saturating_sub(1)])
    }
}

/// Render one compact, single-line status for the `connect` surfaces.
///
/// The state word comes from `connected`; a blank (empty or whitespace-only)
/// target is spelled `none`, so callers never have to invent a spelling for
/// "no endpoint". This is a pure formatter: it reads no context and touches
/// no state.
pub fn render_connect_status(connected: bool, target: &str) -> String {
    let state = if connected {
        "connected"
    } else {
        "disconnected"
    };
    let target = if target.trim().is_empty() {
        "none"
    } else {
        target
    };
    format!("connect {state} target={target}")
}

/// Blank-safe label for a connect target, used wherever a target is shown on
/// its own rather than inside [`render_connect_status`]'s fixed sentence.
///
/// A target that is empty or whitespace-only has no spelling of its own, so
/// callers are given the sentinel `none` instead of inventing one. Any other
/// target is returned trimmed, byte for byte otherwise. Pure: no I/O, no clock,
/// no context — the only literal here is the blank sentinel.
pub fn connect_target_label(target: &str) -> &str {
    let trimmed = target.trim();
    if trimmed.is_empty() { "none" } else { trimmed }
}

/// Pure composition of [`connect_target_label`] and [`render_connect_status`].
///
/// The target is labelled first (blank becomes `none`) and then rendered, so
/// the two earlier helpers cannot disagree about the spelling of a target.
/// This is a formatter only: it reads no context, performs no I/O and consults
/// no clock.
pub fn connect_state_summary(connected: bool, target: &str) -> String {
    render_connect_status(connected, connect_target_label(target))
}

/// Whether a connect target names a real endpoint rather than the blank
/// sentinel. Pure composition of [`connect_target_label`]: the target counts
/// as present exactly when its blank-safe label is not `none`, so a target
/// spelled literally `none` (or padded around it) also counts as absent.
/// Reads no context, performs no I/O and consults no clock.
pub fn connect_has_target(target: &str) -> bool {
    connect_target_label(target) != "none"
}

/// Exact equality of two connect targets after blank-safe normalisation.
///
/// Both sides pass through [`connect_target_label`] first, so padding is
/// trimmed and a blank (empty or whitespace-only) target compares equal to
/// the literal sentinel `none`. The comparison is byte-for-byte exact after
/// that: no case folding and no Unicode normalisation. Pure: no I/O, no
/// clock, no context.
pub fn connect_target_eq(target: &str, expected: &str) -> bool {
    connect_target_label(target) == connect_target_label(expected)
}

/// How many connect targets equal `expected` under [`connect_target_eq`].
///
/// Each entry passes through the same blank-safe, byte-exact comparison as the
/// equality helper before being counted, so a blank target matches a blank
/// (or literal `none`) expectation and padding is trimmed on both sides. Pure:
/// no I/O, no clock, no context — the only inputs are the borrowed slice and
/// the expected target.
pub fn count_matching_targets(targets: &[String], expected: &str) -> usize {
    targets
        .iter()
        .filter(|target| connect_target_eq(target.as_str(), expected))
        .count()
}

/// First connect target equal to `expected` under [`connect_target_eq`].
///
/// Entries are tested in slice order and the first match is returned as the
/// borrowed entry itself (padding and all), not its normalised label: a blank
/// entry comes back as the original whitespace string rather than the `none`
/// sentinel, and a padded entry keeps its padding. `None` means no entry
/// matched, which includes the empty slice. Pure: no I/O, no clock, no context
/// — the only inputs are the borrowed slice and the expected target.
pub fn first_matching_target<'a>(targets: &'a [String], expected: &str) -> Option<&'a str> {
    targets
        .iter()
        .find(|target| connect_target_eq(target.as_str(), expected))
        .map(String::as_str)
}

/// Every connect target equal to `expected` under [`connect_target_eq`].
///
/// Each entry is tested with the same blank-safe, byte-exact comparison as the
/// equality helper. Every match is returned as the borrowed entry itself (padding
/// and all), not its normalised label, in the original slice order: duplicates
/// are preserved rather than collapsed, and an empty slice yields an empty vec.
/// Pure: no I/O, no clock, no context — the only inputs are the borrowed slice
/// and the expected target.
pub fn matching_targets<'a>(targets: &'a [String], expected: &str) -> Vec<&'a str> {
    targets
        .iter()
        .filter(|target| connect_target_eq(target.as_str(), expected))
        .map(String::as_str)
        .collect()
}

/// Every connect target that does not equal `expected` under [`connect_target_eq`].
///
/// This is the exact complement of [`matching_targets`]: each entry is tested
/// with the same blank-safe, byte-exact comparison as the equality helper and
/// is returned as the borrowed entry itself (padding and all), not its
/// normalised label, in the original slice order. Duplicates are preserved
/// rather than collapsed, and an empty slice yields an empty vec. Pure: no I/O,
/// no clock, no context — the only inputs are the borrowed slice and the
/// expected target.
pub fn unmatched_targets<'a>(targets: &'a [String], expected: &str) -> Vec<&'a str> {
    targets
        .iter()
        .filter(|target| !connect_target_eq(target.as_str(), expected))
        .map(String::as_str)
        .collect()
}

/// How many connect targets do not equal `expected` under [`connect_target_eq`].
///
/// This is the exact complement of [`count_matching_targets`]: the count is the
/// length of [`unmatched_targets`] for the same slice and expectation, so a blank
/// target is unmatched for a real expectation and padding is trimmed on both
/// sides before comparison. Pure composition only: no I/O, no clock, no context
/// — the only inputs are the borrowed slice and the expected target.
pub fn unmatched_count(targets: &[String], expected: &str) -> usize {
    unmatched_targets(targets, expected).len()
}

/// Sorted, distinct set of blank-safe connect-target labels.
///
/// Every entry passes through [`connect_target_label`] first, so padding is
/// trimmed and every blank (empty or whitespace-only) target becomes the `none`
/// sentinel. The labels are then deduplicated and sorted ascending in byte
/// order — no case folding and no Unicode normalisation — and returned in a
/// freshly allocated vec, not a view borrowed into the input slice's order.
/// Pure: no I/O, no clock, no context — the only input is the borrowed slice.
pub fn target_label_set<'a>(targets: &'a [String]) -> Vec<&'a str> {
    let mut labels: Vec<&'a str> = targets
        .iter()
        .map(|target| connect_target_label(target.as_str()))
        .collect();
    labels.sort_unstable();
    labels.dedup();
    labels
}

/// How many distinct blank-safe connect-target labels a slice contains.
///
/// This is the exact composition of [`target_label_set`]: the count is the
/// length of that helper's sorted, distinct label vec for the same slice, so
/// the two cannot disagree about how many distinct labels a slice holds. Pure:
/// no I/O, no clock, no context — the only input is the borrowed slice.
pub fn target_label_count(targets: &[String]) -> usize {
    target_label_set(targets).len()
}

// ── `mn connect --watch` — opt-in agent-host watcher ────────────────────────
//
// Deliberately additive to the provider configuration above. This half never
// reads, writes, or prints a provider key or a cloud token: every registration
// it makes is a local stdio entry with `allow_writes = false` and `token = None`.
//
// Safety rules, in the order they are applied:
//   1. opt-in — nothing here runs unless `mn connect` is invoked with no
//      provider subcommand, and the polling loop only with `--watch`;
//   2. visible — every action is printed to stderr and appended to
//      `~/.memnoth/connect.log` before the next host is considered;
//   3. reversible — the entry is an ordinary `mcp add --local` registration,
//      removable with the existing `mn mcp remove` path;
//   4. no silent writes — only hosts with an existing config file or config
//      *directory* are candidates, and configs we cannot parse are skipped;
//   5. no token — `mcp::add(local = true)` refuses a URL or token outright.

/// Set by SIGINT/SIGTERM (or a Windows console control event). The handler
/// only touches an atomic, so it is safe to run at signal time; the loop
/// checks it between hosts and between sleep slices, never mid-write.
static STOP: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn note_stop(_signal: i32) {
    STOP.store(true, Ordering::SeqCst);
}

#[cfg(unix)]
unsafe extern "C" {
    fn signal(signal: i32, handler: extern "C" fn(i32)) -> usize;
}

/// Install the Unix stop handlers. `SIG_ERR` is `(void (*)(int))-1`, i.e. a
/// pointer-sized all-ones value; a failure is reported instead of leaving a
/// watcher that ignores Ctrl-C.
#[cfg(unix)]
fn install_stop_handlers() -> Result<()> {
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    unsafe {
        if signal(SIGINT, note_stop) == usize::MAX {
            anyhow::bail!("cannot install a SIGINT handler");
        }
        if signal(SIGTERM, note_stop) == usize::MAX {
            anyhow::bail!("cannot install a SIGTERM handler");
        }
    }
    Ok(())
}

#[cfg(windows)]
extern "system" fn note_console_ctrl(kind: u32) -> i32 {
    // CTRL_C_EVENT, CTRL_BREAK_EVENT and CTRL_CLOSE_EVENT. Windows has no
    // SIGTERM; a console close is its nearest equivalent.
    if matches!(kind, 0..=2) {
        STOP.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}

#[cfg(windows)]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

#[cfg(windows)]
fn install_stop_handlers() -> Result<()> {
    unsafe {
        if SetConsoleCtrlHandler(Some(note_console_ctrl), 1) == 0 {
            anyhow::bail!("cannot install a console control handler");
        }
    }
    Ok(())
}

/// Sleep in short slices so a stop request is observed without waiting out a
/// full 300-second interval.
fn sleep_until_stop(total: Duration) {
    const SLICE: Duration = Duration::from_millis(250);
    let mut left = total;
    while left > Duration::ZERO && !STOP.load(Ordering::SeqCst) {
        let step = if left < SLICE { left } else { SLICE };
        std::thread::sleep(step);
        left -= step;
    }
}

/// One redacted, single-line JSON record. `scrub_secrets` is the crate's
/// generic token redactor; newlines are flattened so one action is one line
/// in the audit log no matter what a host CLI printed.
fn connect_log_line(event: &str, client: &str, detail: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    let clean = |text: &str| crate::provider::scrub_secrets(text, None).replace(['\r', '\n'], " ");
    json!({
        "ts": crate::output::rfc3339(now),
        "event": clean(event),
        "client": clean(client),
        "detail": clean(detail),
    })
    .to_string()
}

/// Append one audit line to `~/.memnoth/connect.log`. A log that cannot be
/// written is an error: a watcher that registrations without a record is the
// one thing this design must not allow.
fn append_connect_log(path: &Path, line: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    writeln!(file, "{line}").with_context(|| format!("cannot write {}", path.display()))
}

/// A host is a candidate only when its own config file or config *directory*
/// exists. `clients::detect` alone also matches a binary on PATH and, for
/// Claude, a config path whose parent is the home directory — neither proves
/// the user configured that host. Refusing those avoids creating a config for
/// a program the user has never set up.
fn host_has_config_dir(kind: clients::ClientKind, home: &Path) -> bool {
    let path = kind.config_path(home);
    if path.exists() {
        return true;
    }
    match path.parent() {
        Some(parent) if parent != home => parent.is_dir(),
        _ => false,
    }
}

/// `clients::detect` is still the single source of "known hosts"; the filter
/// above only narrows what this opt-in daemon is allowed to write.
fn detect_configured_hosts(home: &Path) -> Vec<clients::ClientKind> {
    clients::detect(home)
        .into_iter()
        .filter(|kind| host_has_config_dir(*kind, home))
        .collect()
}

/// What one candidate host needs. `Skip` is used for a config we must not
/// touch — an unparsable file, or JSONC whose comments our writer would lose.
#[derive(Debug, PartialEq, Eq)]
enum HostAction {
    Already,
    Register,
    Skip(String),
}

fn plan_host(kind: clients::ClientKind, home: &Path) -> (String, String, HostAction) {
    let path = kind.config_path(home).display().to_string();
    let status = clients::status_for_workspace(kind, home, None, "");
    let action = if !status.ok {
        HostAction::Skip(format!("cannot read config: {}", status.detail))
    } else if status.detail.contains("JSON with comments") {
        HostAction::Skip("config is JSONC; register it manually to preserve comments".into())
    } else if status.registered {
        HostAction::Already
    } else {
        HostAction::Register
    };
    (kind.name().to_string(), path, action)
}

/// The accumulated result of every pass in this process.
#[derive(Debug, Default)]
struct PassReport {
    detected: Vec<String>,
    registered: Vec<String>,
    would_register: Vec<String>,
    already: Vec<String>,
    skipped: Vec<Value>,
    failed: Vec<Value>,
}

impl PassReport {
    fn merge(&mut self, other: PassReport) {
        self.detected.extend(other.detected);
        self.registered.extend(other.registered);
        self.would_register.extend(other.would_register);
        self.already.extend(other.already);
        self.skipped.extend(other.skipped);
        self.failed.extend(other.failed);
    }
}

/// One detection pass. `seen` makes each host an attempt at most once per
/// process: a refused config is never retried in a loop, and a host the user
/// later unregisters is not silently added back.
///
/// `ctx` is only needed for a real registration; `--dry-run` passes `None`,
/// which keeps a dry run entirely free of writes.
fn connect_pass(
    ctx: Option<&AppContext>,
    home: &Path,
    log_path: &Path,
    dry_run: bool,
    seen: &mut std::collections::BTreeSet<&'static str>,
) -> Result<PassReport> {
    let mut report = PassReport::default();
    let hosts = detect_configured_hosts(home);
    report.detected = hosts.iter().map(|kind| kind.name().to_string()).collect();

    for kind in hosts {
        let name = kind.name();
        if seen.contains(name) {
            continue;
        }
        let (client, path, action) = plan_host(kind, home);
        match action {
            HostAction::Already => {
                append_connect_log(
                    log_path,
                    &connect_log_line("skip", &client, "already registered"),
                )?;
                report.already.push(client.clone());
                seen.insert(name);
            }
            HostAction::Skip(reason) => {
                append_connect_log(log_path, &connect_log_line("skip", &client, &reason))?;
                report
                    .skipped
                    .push(json!({ "client": client, "reason": reason }));
                seen.insert(name);
            }
            HostAction::Register if dry_run => {
                let detail = format!("would register local read-only entry at {path}");
                eprintln!("[connect] {detail} (no token)");
                append_connect_log(log_path, &connect_log_line("dry-run", &client, &detail))?;
                report.would_register.push(client.clone());
                seen.insert(name);
            }
            HostAction::Register => {
                let ctx = ctx.context("an AppContext is required to register a host")?;
                eprintln!("[connect] registering {client} at {path} (local, read-only, no token)");
                let names = [name.to_string()];
                let added = crate::mcp::add(
                    ctx,
                    crate::mcp::AddOptions {
                        client_names: &names,
                        profile: None,
                        url: None,
                        token: None,
                        token_env: None,
                        db: None,
                        team: None,
                        local: true,
                        allow_writes: false,
                        dry_run: false,
                        home: None,
                    },
                );
                match added {
                    Ok(add_report) => {
                        let detail = add_report
                            .results
                            .first()
                            .map(|row| row.detail.clone())
                            .unwrap_or_else(|| "registered".to_string());
                        append_connect_log(
                            log_path,
                            &connect_log_line("register", &client, &detail),
                        )?;
                        report.registered.push(client.clone());
                    }
                    Err(error) => {
                        let detail = format!("registration failed: {error:#}");
                        append_connect_log(log_path, &connect_log_line("error", &client, &detail))?;
                        eprintln!(
                            "[connect] {client}: registration failed; see {}",
                            log_path.display()
                        );
                        let clean = crate::provider::scrub_secrets(&detail, None);
                        report
                            .failed
                            .push(json!({ "client": client, "reason": clean }));
                    }
                }
                seen.insert(name);
            }
        }
    }
    Ok(report)
}

/// Run `mn connect` with no provider subcommand.
///
/// Default is a single pass. `--watch` starts a foreground loop (never a
/// detached daemon), `--once` forces one pass, and `--dry-run` never writes a
/// host config. Ctrl-C or SIGTERM sets [`STOP`] and the loop logs a clean stop.
pub fn run(ctx: &AppContext, args: &crate::cli::ConnectArgs) -> Result<Outcome> {
    let home = clients::home_dir()
        .context("cannot find a home directory; connect needs one to inspect host configs")?;
    let interval = args.interval.max(1);
    let log_path = ctx.home.join("connect.log");
    let mut seen = std::collections::BTreeSet::new();

    append_connect_log(
        &log_path,
        &connect_log_line(
            "start",
            "",
            &format!(
                "watch={} once={} interval_s={} dry_run={}",
                args.watch, args.once, interval, args.dry_run
            ),
        ),
    )?;
    eprintln!("[connect] audit log: {}", log_path.display());

    let mut total = PassReport::default();
    if !args.watch || args.once {
        let pass = connect_pass(Some(ctx), &home, &log_path, args.dry_run, &mut seen)?;
        total.merge(pass);
    } else {
        install_stop_handlers()?;
        while !STOP.load(Ordering::SeqCst) {
            let pass = connect_pass(Some(ctx), &home, &log_path, args.dry_run, &mut seen)?;
            total.merge(pass);
            if STOP.load(Ordering::SeqCst) {
                break;
            }
            sleep_until_stop(Duration::from_secs(interval));
        }
    }

    append_connect_log(&log_path, &connect_log_line("stop", "", "clean stop"))?;
    eprintln!("[connect] stopped; audit log: {}", log_path.display());

    let summary = format!(
        "connect: detected {} host(s), registered {}, would register {}, already {}, skipped {}, failed {}; log {}",
        total.detected.len(),
        total.registered.len(),
        total.would_register.len(),
        total.already.len(),
        total.skipped.len(),
        total.failed.len(),
        log_path.display()
    );
    let data = json!({
        "watch": args.watch && !args.once,
        "once": !args.watch || args.once,
        "interval_s": interval,
        "dry_run": args.dry_run,
        "detected": total.detected,
        "registered": total.registered,
        "would_register": total.would_register,
        "already_registered": total.already,
        "skipped": total.skipped,
        "failed": total.failed,
        "log": log_path.display().to_string(),
    });
    Ok(Outcome::new("connect.watch", summary, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_providers() {
        let providers = known_providers();
        // Twenty-five standard presets plus the custom endpoint escape hatch.
        assert_eq!(providers.len(), 26);
        assert!(providers.iter().any(|p| p.name == "anthropic"));
        assert!(providers.iter().any(|p| p.name == "openai"));
        assert!(providers.iter().any(|p| p.name == "kilo"));
        assert!(providers.iter().any(|p| p.name == "openrouter"));
        assert!(providers.iter().any(|p| p.name == "deepseek"));
        assert!(providers.iter().any(|p| p.name == "meta"));
        assert!(providers.iter().any(|p| p.name == "nvidia"));
        assert!(providers.iter().any(|p| p.name == "custom"));
        assert!(!providers.iter().any(|p| p.name == "memnoth"));
        let kilo = providers.iter().find(|p| p.name == "kilo").unwrap();
        assert_eq!(kilo.alt_env_var, "KILOCODE_API_KEY");
        let deepseek = providers.iter().find(|p| p.name == "deepseek").unwrap();
        assert_eq!(deepseek.default_base_url, "https://api.deepseek.com/v1");
        let ollama = providers.iter().find(|p| p.name == "ollama").unwrap();
        assert!(!ollama.requires_key, "a local server needs no credential");
        assert!(ollama.is_local);
        assert_eq!(ollama.auth_style, "none");
        assert_eq!(ollama.models_endpoint, "/models");
    }

    #[test]
    fn connect_rows_cover_every_gateway_preset() {
        let providers = known_providers();
        let names: Vec<_> = providers.iter().map(|provider| provider.name).collect();
        for name in [
            "opencode-console",
            "opencode-go",
            "command-code",
            "mistral",
            "anthropic",
        ] {
            assert!(names.contains(&name), "{name} must have a /connect row");
        }
        let console = providers
            .iter()
            .find(|p| p.name == "opencode-console")
            .unwrap();
        let go = providers.iter().find(|p| p.name == "opencode-go").unwrap();
        assert_eq!(console.kind, Kind::OpenAi);
        assert_eq!(go.kind, Kind::OpenAi);
        assert_ne!(console.default_base_url, go.default_base_url);
        assert_eq!(console.env_var, "OPENCODE_API_KEY");
        assert_eq!(go.env_var, "OPENCODE_API_KEY");
        assert_eq!(
            console.models_endpoint, "/v1/models",
            "a gateway's discovery path must come from the preset"
        );
        let command_code = providers.iter().find(|p| p.name == "command-code").unwrap();
        assert_eq!(command_code.env_var, "CMD_API_KEY");
        assert_eq!(command_code.alt_env_var, "COMMAND_CODE_API_KEY");
        assert_eq!(
            command_code.default_base_url,
            "https://api.commandcode.ai/provider/v1"
        );
        assert_eq!(command_code.models_endpoint, "/models");
        assert_eq!(
            memnoth_provider_registry::credential_slot("command-code"),
            "command_code"
        );
        let mistral = providers.iter().find(|p| p.name == "mistral").unwrap();
        assert_eq!(mistral.default_base_url, "https://api.mistral.ai/v1");
        assert_eq!(mistral.models_endpoint, "/models");
        assert_eq!(mistral.env_var, "MISTRAL_API_KEY");
        assert_eq!(mistral.default_model, "mistral-large-4-0");
        assert!(!memnoth_provider_registry::is_deprecated_model(
            mistral.default_model
        ));
        let anthropic = providers.iter().find(|p| p.name == "anthropic").unwrap();
        assert_eq!(anthropic.default_base_url, "https://api.anthropic.com");
        assert_eq!(anthropic.default_model, "claude-sonnet-4-5");
        assert_eq!(anthropic.models_endpoint, "/v1/models");
    }

    #[test]
    fn known_providers_project_the_registry_plus_custom() {
        let providers = known_providers();
        assert_eq!(
            providers.len(),
            memnoth_provider_registry::KNOWN_PROVIDERS.len() + 1
        );
        let names: Vec<_> = providers.iter().map(|p| p.name).collect();
        let registry: Vec<_> = memnoth_provider_registry::provider_names();
        assert_eq!(&names[..names.len() - 1], registry.as_slice());
        assert_eq!(names.last(), Some(&"custom"));
        // Aliases and the custom escape hatch resolve to a row.
        assert_eq!(
            resolve_provider_info("zen").unwrap().name,
            "opencode-console"
        );
        assert_eq!(
            resolve_provider_info("opencode-zen").unwrap().name,
            "opencode-console"
        );
        assert_eq!(resolve_provider_info("custom").unwrap().name, "custom");
        assert!(resolve_provider_info("nope").is_none());
    }

    #[test]
    fn shared_credential_accounts_are_canonical_and_lane_bound() {
        assert_eq!(credential_accounts("opencode-console"), vec!["opencode"]);
        assert_eq!(
            credential_accounts("opencode-go"),
            vec!["opencode", "opencode-go"]
        );
        // An alias must land on the shared slot, never a per-alias slot.
        assert_eq!(credential_accounts("zen"), vec!["opencode"]);
        assert_eq!(credential_accounts("opencode-zen"), vec!["opencode"]);
        assert_eq!(credential_accounts("command-code"), vec!["command_code"]);
        assert_eq!(credential_accounts("mistral"), vec!["mistral"]);
        // The Go legacy slot is never a Console candidate.
        assert!(
            !credential_accounts("opencode-console")
                .iter()
                .any(|a| a == "opencode-go")
        );
    }

    #[test]
    fn probe_urls_do_not_duplicate_version_fragments() {
        assert_eq!(
            join_url_fragment("https://api.anthropic.com", "/v1/messages"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            join_url_fragment("https://api.anthropic.com/v1", "/v1/messages"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            chat_fragment_for_models_endpoint("/v1/models"),
            "/v1/chat/completions"
        );
        assert_eq!(
            join_url_fragment(
                "https://opencode.ai/inference",
                &chat_fragment_for_models_endpoint("/v1/models")
            ),
            "https://opencode.ai/inference/v1/chat/completions"
        );
        assert_eq!(
            join_url_fragment(
                "https://opencode.ai/inference/go/v1",
                "/v1/chat/completions"
            ),
            "https://opencode.ai/inference/go/v1/chat/completions"
        );
        assert_eq!(
            chat_fragment_for_models_endpoint("/models"),
            "/chat/completions"
        );
        assert_eq!(
            join_url_fragment("https://api.mistral.ai/v1", "/models"),
            "https://api.mistral.ai/v1/models"
        );
        assert_eq!(
            join_url_fragment("https://api.commandcode.ai/provider/v1", "/models"),
            "https://api.commandcode.ai/provider/v1/models"
        );
        assert_eq!(
            strip_duplicate_fragment("https://opencode.ai/inference/v1", "/v1/models"),
            "https://opencode.ai/inference"
        );
        assert_eq!(
            strip_duplicate_fragment("https://api.mistral.ai/v1", "/models"),
            "https://api.mistral.ai/v1"
        );
    }

    #[test]
    fn an_opencode_go_key_cannot_answer_a_console_row() {
        assert!(memnoth_provider_registry::resolve_alias("zen").is_some());
        assert!(memnoth_provider_registry::resolve_alias("opencode-zen").is_some());
        assert_eq!(
            memnoth_provider_registry::resolve_alias("opencode-zen")
                .unwrap()
                .name,
            "opencode-console"
        );
        // Both presets share one credential slot, and the Go-only legacy slot
        // is never a candidate for the Console row.
        assert_eq!(
            memnoth_provider_registry::credential_slot("opencode-console"),
            memnoth_provider_registry::credential_slot("opencode-go")
        );
        assert!(
            !crate::provider::credential_candidates("opencode-console").contains(&"opencode-go")
        );

        // A Command Code key is a different vendor entirely: it must never
        // satisfy either OpenCode row's environment lookup.
        let providers = known_providers();
        for name in ["opencode-console", "opencode-go"] {
            let info = providers.iter().find(|p| p.name == name).unwrap();
            assert_ne!(info.env_var, "CMD_API_KEY");
            assert_ne!(info.alt_env_var, "COMMAND_CODE_API_KEY");
            assert_eq!(info.env_var, "OPENCODE_API_KEY");
        }
    }

    #[test]
    fn provider_credential_key_names_cover_every_preset_slot_once() {
        let names = provider_credential_key_names();
        // Every known preset contributes at least its primary slot, so the
        // probe in `list_provider_keys` can see a keyring-only key for it.
        for info in known_providers() {
            let primary = format!("{PROVIDER_KEY_PREFIX}{}", credential_accounts(info.name)[0]);
            assert!(
                names.contains(&primary),
                "{primary} ({}) must be probed",
                info.name
            );
        }
        // The shared slot is probed once, and Go's legacy slot is probed too:
        // a legacy-only Go key is invisible under either omission.
        assert_eq!(
            names
                .iter()
                .filter(|name| name.as_str() == "provider_api_key_opencode")
                .count(),
            1
        );
        assert!(names.contains(&"provider_api_key_opencode-go".to_string()));
        assert!(names.contains(&"provider_api_key_command_code".to_string()));
        assert!(
            names
                .iter()
                .all(|name| name.starts_with(PROVIDER_KEY_PREFIX))
        );
    }

    #[test]
    fn preset_names_for_accounts_map_shared_and_legacy_slots() {
        // One shared-slot key satisfies both rows that share the slot.
        let shared = preset_names_for_accounts(&["opencode".to_string()]);
        assert_eq!(shared.len(), 2);
        assert!(shared.contains(&"opencode-console".to_string()));
        assert!(shared.contains(&"opencode-go".to_string()));

        // The Go legacy slot alone satisfies only the Go row, never Console.
        let legacy = preset_names_for_accounts(&["opencode-go".to_string()]);
        assert_eq!(legacy, vec!["opencode-go".to_string()]);

        assert_eq!(
            preset_names_for_accounts(&["anthropic".to_string()]),
            vec!["anthropic".to_string()]
        );
        assert!(preset_names_for_accounts(&[]).is_empty());
        assert!(preset_names_for_accounts(&["nope".to_string()]).is_empty());
    }

    #[test]
    fn test_truncate() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 8), "hello w…");
    }

    #[test]
    fn render_connect_status_exact_cases() {
        assert_eq!(
            render_connect_status(true, "provider-a"),
            "connect connected target=provider-a"
        );
        assert_eq!(
            render_connect_status(false, "provider-a"),
            "connect disconnected target=provider-a"
        );
        assert_eq!(
            render_connect_status(true, ""),
            "connect connected target=none"
        );
        assert_eq!(
            render_connect_status(false, ""),
            "connect disconnected target=none"
        );
        // Whitespace-only is blank too, on either state.
        assert_eq!(
            render_connect_status(true, "   "),
            "connect connected target=none"
        );
        assert_eq!(
            render_connect_status(false, "\t\n"),
            "connect disconnected target=none"
        );
        // A non-blank target is kept verbatim, and the shape is one line with
        // no trailing newline.
        let line = render_connect_status(false, "gateway.example");
        assert_eq!(line, "connect disconnected target=gateway.example");
        assert_eq!(line.lines().count(), 1);
        assert!(!line.ends_with('\n'));
    }

    #[test]
    fn connect_target_label_exact_cases() {
        // (input, expected) — exact outputs, no rounding or case folding.
        let cases: &[(&str, &str)] = &[
            ("provider-a", "provider-a"),             // normal: verbatim
            ("gateway.example", "gateway.example"),   // normal: another shape
            ("  provider-a  ", "provider-a"),         // padded: trimmed both sides
            ("\tprovider-a\t", "provider-a"),         // padded: tabs
            ("", "none"),                             // empty
            (" ", "none"),                            // one space
            ("   ", "none"),                          // many spaces
            ("\t\n", "none"),                         // mixed ASCII whitespace
            ("\u{3000}provider\u{3000}", "provider"), // unicode whitespace padding
            ("\u{3000}", "none"),                     // unicode whitespace only
            ("café", "café"),                         // non-ASCII target: verbatim
            ("网关", "网关"),                         // CJK target: verbatim
        ];
        for &(input, expected) in cases {
            assert_eq!(
                connect_target_label(input),
                expected,
                "connect_target_label({input:?})"
            );
        }
    }

    #[test]
    fn connect_state_summary_is_the_exact_composition() {
        // (connected, target, expected line) — connected/disconnected crossed
        // with real and blank targets. Expected strings are literal exact
        // output, not values borrowed from either helper.
        let cases: &[(bool, &str, &str)] = &[
            (true, "provider-a", "connect connected target=provider-a"),
            (
                false,
                "provider-a",
                "connect disconnected target=provider-a",
            ),
            (true, "", "connect connected target=none"),
            (false, "", "connect disconnected target=none"),
            // Whitespace-only is blank on either state.
            (true, "   ", "connect connected target=none"),
            (false, "\t\n", "connect disconnected target=none"),
            // The label trims a padded real target before it is rendered.
            (
                true,
                "  gateway.example  ",
                "connect connected target=gateway.example",
            ),
        ];
        for &(connected, target, expected) in cases {
            let actual = connect_state_summary(connected, target);
            assert_eq!(
                actual, expected,
                "connect_state_summary({connected}, {target:?})"
            );
            // It is exactly the composition of the two earlier helpers — not a
            // third spelling that could drift from either one.
            assert_eq!(
                actual,
                render_connect_status(connected, connect_target_label(target))
            );
            assert_eq!(actual.lines().count(), 1, "{actual}");
            assert!(!actual.ends_with('\n'), "{actual}");
        }
    }

    #[test]
    fn connect_has_target_exact_cases() {
        // (input, expected) — expected values are literal booleans, not derived
        // from the helper, so a drift in the blank sentinel cannot hide here.
        let cases: &[(&str, bool)] = &[
            ("provider-a", true),               // real
            ("gateway.example", true),          // real, another shape
            ("  provider-a  ", true),           // padded: trimmed both sides
            ("\tprovider-a\t", true),           // padded: tabs
            ("", false),                        // blank: empty
            (" ", false),                       // blank: one space
            ("   ", false),                     // blank: many spaces
            ("\t\n", false),                    // blank: mixed ASCII whitespace
            ("\u{3000}provider\u{3000}", true), // unicode whitespace padding -> real
            ("\u{3000}", false),                // unicode whitespace only -> blank
            ("café", true),                     // non-ASCII real target
            ("网关", true),                     // CJK real target
            ("none", false),                    // literal sentinel -> absent
            ("  none  ", false),                // padded sentinel -> absent
        ];
        for &(input, expected) in cases {
            assert_eq!(
                connect_has_target(input),
                expected,
                "connect_has_target({input:?})"
            );
            // Exact composition of the label helper: present exactly when the
            // blank-safe label is not the sentinel.
            assert_eq!(
                connect_has_target(input),
                connect_target_label(input) != "none",
                "connect_has_target({input:?}) must compose connect_target_label"
            );
        }
    }

    #[test]
    fn connect_target_eq_exact_cases() {
        // (target, expected, expected_bool) — expected values are literal
        // booleans, not borrowed from either helper, so a drift in the label
        // normalisation cannot hide here.
        let cases: &[(&str, &str, bool)] = &[
            // real: exact match, and a different real target
            ("provider-a", "provider-a", true),
            ("gateway.example", "gateway.example", true),
            ("provider-a", "gateway.example", false),
            // blank: empty, spaces and mixed ASCII whitespace all normalise to `none`
            ("", "", true),
            ("", "   ", true),
            (" ", "\t\n", true),
            ("", "none", true), // blank equals the literal sentinel
            // padded real targets compare equal to their bare spelling
            ("  provider-a  ", "provider-a", true),
            ("\tprovider-a\t", "provider-a", true),
            ("  provider-a  ", "\tprovider-a\t", true),
            ("  provider-a  ", "provider-b", false),
            // literal sentinel and its padding
            ("none", "none", true),
            ("  none  ", "none", true),
            ("none", "provider-a", false),
            // unicode: whitespace padding is trimmed, content is byte-exact
            ("\u{3000}provider\u{3000}", "provider", true),
            ("\u{3000}", "none", true),
            ("\u{3000}", "", true),
            ("café", "café", true),
            ("café", "Café", false), // no case folding
            ("网关", "网关", true),
            ("网关", "网关2", false),
            ("Provider-A", "provider-a", false), // no case folding
        ];
        for &(target, expected, want) in cases {
            assert_eq!(
                connect_target_eq(target, expected),
                want,
                "connect_target_eq({target:?}, {expected:?})"
            );
            // Exact composition of the label helper: equality of the two
            // blank-safe labels, with no third spelling of a target.
            assert_eq!(
                connect_target_eq(target, expected),
                connect_target_label(target) == connect_target_label(expected),
                "connect_target_eq({target:?}, {expected:?}) must compose connect_target_label"
            );
        }
    }

    #[test]
    fn count_matching_targets_exact_cases() {
        // (targets, expected, want) — `want` is a literal count, never derived
        // from the helper, so a drift in `connect_target_eq` cannot hide here.
        let cases: &[(&[&str], &str, usize)] = &[
            // empty slice: zero for any expectation, blank or real
            (&[], "provider-a", 0),
            (&[], "", 0),
            // mixed: only the exact, real spelling counts
            (&["provider-a", "provider-b", "provider-a"], "provider-a", 2),
            (&["provider-a", "provider-b"], "gateway.example", 0),
            // blanks: empty, spaces and mixed whitespace all normalise to `none`
            (&["", "   ", "\t\n", "none"], "", 4),
            (&["", " ", "provider-a"], "none", 2),
            // padded: trimmed on both sides before comparison
            (
                &["  provider-a  ", "\tprovider-a\t", "provider-a"],
                "provider-a",
                3,
            ),
            (&["  none  ", "none"], "none", 2),
            // case: byte-exact, no folding
            (&["provider-a", "Provider-A", "PROVIDER-A"], "provider-a", 1),
            (&["café", "Café"], "café", 1),
            // unicode: whitespace padding trimmed, content byte-exact
            (
                &["\u{3000}provider\u{3000}", "provider", "\u{3000}"],
                "provider",
                2,
            ),
            (&["网关", "网关2", "网关"], "网关", 2),
        ];
        for &(targets, expected, want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                count_matching_targets(&owned, expected),
                want,
                "count_matching_targets({targets:?}, {expected:?})"
            );
        }
    }

    #[test]
    fn first_matching_target_exact_cases() {
        // (targets, expected, want) — `want` is a literal `Option<&str>`, never
        // derived from the helper, so a drift in `connect_target_eq` or in the
        // "first entry wins" ordering cannot hide here. The returned entry is
        // the raw string from the slice, not its normalised label.
        let cases: &[(&[&str], &str, Option<&str>)] = &[
            // empty slice: None for any expectation, blank or real
            (&[], "provider-a", None),
            (&[], "", None),
            // mixed: the one exact, real spelling is returned
            (
                &["provider-b", "provider-a", "provider-c"],
                "provider-a",
                Some("provider-a"),
            ),
            (&["provider-a", "provider-b"], "gateway.example", None),
            // duplicates: the first match wins, with its original padding
            (
                &["  provider-a  ", "provider-a"],
                "provider-a",
                Some("  provider-a  "),
            ),
            (
                &["\tprovider-a\t", "provider-a", "provider-a"],
                "provider-a",
                Some("\tprovider-a\t"),
            ),
            // blanks: empty, spaces and mixed whitespace normalise to `none`;
            // the raw first matching entry is returned, not the sentinel
            (&["", "   ", "\t\n", "none"], "", Some("")),
            (&["provider-a", "   ", "none"], "none", Some("   ")),
            (&["", " ", "provider-a"], "none", Some("")),
            (&["none", "provider-a"], "   ", Some("none")),
            // padded: trimmed on both sides, but the entry is returned verbatim
            (
                &["  provider-a  ", "provider-b"],
                "provider-a",
                Some("  provider-a  "),
            ),
            (
                &["\u{3000}provider\u{3000}", "provider"],
                "provider",
                Some("\u{3000}provider\u{3000}"),
            ),
            // unicode: whitespace padding trimmed, content byte-exact
            (&["café", "Café"], "café", Some("café")),
            (&["网关", "网关2"], "网关", Some("网关")),
            // case: byte-exact, no folding — no entry matches
            (&["Provider-A", "PROVIDER-A"], "provider-a", None),
            (&["Café", "café2"], "café", None),
        ];
        for &(targets, expected, want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                first_matching_target(&owned, expected),
                want,
                "first_matching_target({targets:?}, {expected:?})"
            );
            // Exact composition: the entry at the first index where the
            // equality helper holds, with no second spelling of "first".
            let first = targets
                .iter()
                .position(|target| connect_target_eq(target, expected));
            assert_eq!(
                first_matching_target(&owned, expected),
                first.map(|index| targets[index]),
                "first_matching_target({targets:?}, {expected:?}) must return the first match"
            );
        }
    }

    #[test]
    fn matching_targets_exact_cases() {
        // (targets, expected, want) — `want` is a literal `Vec<&str>`, never
        // derived from the helper, so a drift in `connect_target_eq` or in the
        // "every match, original order, duplicates preserved" rule cannot hide
        // here. Returned entries are the raw strings from the slice, not their
        // normalised labels.
        let cases: &[(&[&str], &str, Vec<&str>)] = &[
            // empty slice: no matches for any expectation, blank or real
            (&[], "provider-a", vec![]),
            (&[], "", vec![]),
            // mixed: only the exact, real spelling is returned, once
            (
                &["provider-b", "provider-a", "provider-c"],
                "provider-a",
                vec!["provider-a"],
            ),
            (&["provider-a", "provider-b"], "gateway.example", vec![]),
            // duplicates: every match is kept, in original order
            (
                &["provider-a", "provider-b", "provider-a"],
                "provider-a",
                vec!["provider-a", "provider-a"],
            ),
            (
                &["  provider-a  ", "provider-a", "\tprovider-a\t"],
                "provider-a",
                vec!["  provider-a  ", "provider-a", "\tprovider-a\t"],
            ),
            // blanks: empty, spaces and mixed whitespace normalise to `none`,
            // but the raw entries are returned, not the sentinel
            (
                &["", "   ", "\t\n", "none"],
                "",
                vec!["", "   ", "\t\n", "none"],
            ),
            (&["", " ", "provider-a"], "none", vec!["", " "]),
            (&["none", "provider-a"], "   ", vec!["none"]),
            // padded: trimmed on both sides before comparison, returned verbatim
            (
                &["  provider-a  ", "provider-b", "\tprovider-a\t"],
                "provider-a",
                vec!["  provider-a  ", "\tprovider-a\t"],
            ),
            // unicode: whitespace padding trimmed, content byte-exact
            (
                &["\u{3000}provider\u{3000}", "provider", "\u{3000}"],
                "provider",
                vec!["\u{3000}provider\u{3000}", "provider"],
            ),
            (&["网关", "网关2", "网关"], "网关", vec!["网关", "网关"]),
            (&["café", "Café"], "café", vec!["café"]),
            // case: byte-exact, no folding — no entry matches
            (&["Provider-A", "PROVIDER-A"], "provider-a", vec![]),
        ];
        for &(targets, expected, ref want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                matching_targets(&owned, expected),
                want.as_slice(),
                "matching_targets({targets:?}, {expected:?})"
            );
            // Exact composition: the entries at every index where the equality
            // helper holds, with no second spelling of "all matches".
            let expected_entries: Vec<&str> = targets
                .iter()
                .copied()
                .filter(|target| connect_target_eq(target, expected))
                .collect();
            assert_eq!(
                matching_targets(&owned, expected),
                expected_entries,
                "matching_targets({targets:?}, {expected:?}) must return every match"
            );
        }
    }

    #[test]
    fn unmatched_targets_exact_cases() {
        // (targets, expected, want) — `want` is a literal `Vec<&str>`, never
        // derived from the helper, so a drift in `connect_target_eq` or in the
        // "every non-match, original order, duplicates preserved" rule cannot
        // hide here. Returned entries are the raw strings from the slice, not
        // their normalised labels.
        let cases: &[(&[&str], &str, Vec<&str>)] = &[
            // empty slice: no non-matches for any expectation, blank or real
            (&[], "provider-a", vec![]),
            (&[], "", vec![]),
            // mixed: every non-match is returned in slice order
            (
                &["provider-b", "provider-a", "provider-c"],
                "provider-a",
                vec!["provider-b", "provider-c"],
            ),
            (
                &["provider-a", "provider-b"],
                "gateway.example",
                vec!["provider-a", "provider-b"],
            ),
            // duplicates: every non-match is kept, in original order
            (
                &["provider-a", "provider-b", "provider-a"],
                "provider-a",
                vec!["provider-b"],
            ),
            (
                &["provider-b", "provider-a", "provider-b"],
                "provider-a",
                vec!["provider-b", "provider-b"],
            ),
            // blanks: empty, spaces and mixed whitespace normalise to `none`,
            // so they match a blank expectation and are excluded here
            (&["", "   ", "\t\n", "none"], "", vec![]),
            (&["", " ", "provider-a"], "none", vec!["provider-a"]),
            (&["none", "provider-a"], "   ", vec!["provider-a"]),
            // a blank entry is a non-match for a real target, returned raw
            (&["none", "provider-a", ""], "provider-a", vec!["none", ""]),
            // padded: trimmed on both sides before comparison; a non-match is
            // returned verbatim, padding included
            (
                &["  provider-a  ", "provider-b", "\tprovider-a\t"],
                "provider-a",
                vec!["provider-b"],
            ),
            (
                &["  provider-b  ", "provider-a", "\tprovider-c\t"],
                "provider-a",
                vec!["  provider-b  ", "\tprovider-c\t"],
            ),
            // unicode: whitespace padding trimmed, content byte-exact
            (
                &["\u{3000}provider\u{3000}", "provider", "\u{3000}"],
                "provider",
                vec!["\u{3000}"],
            ),
            (&["网关", "网关2", "网关"], "网关", vec!["网关2"]),
            (&["café", "Café"], "café", vec!["Café"]),
            // no Unicode normalisation: decomposed stays distinct from composed
            (&["cafe\u{301}", "café"], "café", vec!["cafe\u{301}"]),
            // case: byte-exact, no folding
            (
                &["Provider-A", "PROVIDER-A", "provider-a"],
                "provider-a",
                vec!["Provider-A", "PROVIDER-A"],
            ),
        ];
        for &(targets, expected, ref want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                unmatched_targets(&owned, expected),
                want.as_slice(),
                "unmatched_targets({targets:?}, {expected:?})"
            );
            // Exact composition: the entries at every index where the equality
            // helper fails, with no second spelling of "every non-match".
            let expected_entries: Vec<&str> = targets
                .iter()
                .copied()
                .filter(|target| !connect_target_eq(target, expected))
                .collect();
            assert_eq!(
                unmatched_targets(&owned, expected),
                expected_entries,
                "unmatched_targets({targets:?}, {expected:?}) must return every non-match"
            );
            // Partition property: matching and unmatched lists together are
            // exactly the input slice, as a multiset (order is preserved in each).
            let mut split: Vec<&str> = matching_targets(&owned, expected)
                .into_iter()
                .chain(unmatched_targets(&owned, expected))
                .collect();
            split.sort_unstable();
            let mut all: Vec<&str> = targets.to_vec();
            all.sort_unstable();
            assert_eq!(
                split, all,
                "matching_targets + unmatched_targets must partition the slice"
            );
        }
    }

    #[test]
    fn unmatched_count_exact_cases() {
        // (targets, expected, want) — `want` is a literal count, never derived
        // from the helper, so a drift in `connect_target_eq` or in `.len()`
        // cannot hide here.
        let cases: &[(&[&str], &str, usize)] = &[
            // empty slice: zero for any expectation, blank or real
            (&[], "provider-a", 0),
            (&[], "", 0),
            // mixed: every non-match is counted
            (&["provider-b", "provider-a", "provider-c"], "provider-a", 2),
            (&["provider-a", "provider-b"], "gateway.example", 2),
            // duplicates: every non-match is counted, matches are excluded
            (&["provider-a", "provider-b", "provider-a"], "provider-a", 1),
            (&["provider-b", "provider-a", "provider-b"], "provider-a", 2),
            // blanks: empty, spaces and mixed whitespace normalise to `none`
            (&["", "   ", "\t\n", "none"], "", 0),
            (&["", " ", "provider-a"], "none", 1),
            // a blank entry is a non-match for a real target
            (&["none", "provider-a", ""], "provider-a", 2),
            // padded: trimmed on both sides before comparison
            (
                &["  provider-a  ", "provider-b", "\tprovider-a\t"],
                "provider-a",
                1,
            ),
            (
                &["  provider-b  ", "provider-a", "\tprovider-c\t"],
                "provider-a",
                2,
            ),
            // unicode: whitespace padding trimmed, content byte-exact
            (
                &["\u{3000}provider\u{3000}", "provider", "\u{3000}"],
                "provider",
                1,
            ),
            (&["网关", "网关2", "网关"], "网关", 1),
            (&["café", "Café"], "café", 1),
            // no Unicode normalisation: decomposed stays distinct from composed
            (&["cafe\u{301}", "café"], "café", 1),
            // case: byte-exact, no folding
            (&["Provider-A", "PROVIDER-A", "provider-a"], "provider-a", 2),
        ];
        for &(targets, expected, want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                unmatched_count(&owned, expected),
                want,
                "unmatched_count({targets:?}, {expected:?})"
            );
            // Exact composition: the count is precisely the length of the
            // non-match list, with no second spelling of "how many".
            assert_eq!(
                unmatched_count(&owned, expected),
                unmatched_targets(&owned, expected).len(),
                "unmatched_count({targets:?}, {expected:?}) must compose unmatched_targets"
            );
            // Partition property: matching and unmatched counts together are
            // exactly the slice length.
            assert_eq!(
                count_matching_targets(&owned, expected) + unmatched_count(&owned, expected),
                owned.len(),
                "matching + unmatched counts must partition the slice"
            );
        }
    }

    #[test]
    fn target_label_set_exact_cases() {
        // (targets, want) — `want` is a literal `Vec<&str>` of the sorted,
        // distinct blank-safe labels, never derived from the helper. The output
        // is a fresh vec: sorted ascending in byte order and deduplicated, with
        // every entry passed through `connect_target_label`.
        let cases: &[(&[&str], Vec<&str>)] = &[
            // empty: an empty slice yields an empty vec
            (&[], vec![]),
            // mixed: sorted ascending, independent of input order
            (
                &["provider-c", "provider-a", "provider-b"],
                vec!["provider-a", "provider-b", "provider-c"],
            ),
            // duplicates: collapsed to one entry per distinct label
            (
                &["provider-a", "provider-b", "provider-a"],
                vec!["provider-a", "provider-b"],
            ),
            // blanks: empty, spaces and literal `none` all normalise to `none`
            (&["", "   ", "\t\n", "none"], vec!["none"]),
            // blanks mixed with real: sorted, `none` sorts before `provider-a`
            (&["", "provider-a", "none", " "], vec!["none", "provider-a"]),
            // padded: trimmed through the label helper, then deduplicated
            (
                &["  provider-a  ", "provider-a", "\tprovider-a\t"],
                vec!["provider-a"],
            ),
            // padded distinct labels sort after trimming
            (
                &["  provider-b  ", "provider-a"],
                vec!["provider-a", "provider-b"],
            ),
            // unicode: content byte-exact, sorted, deduplicated
            (&["网关", "café", "café", "  café  "], vec!["café", "网关"]),
            // unicode whitespace padding: `\u{3000}` blanks to `none`
            (
                &["\u{3000}provider\u{3000}", "provider", "\u{3000}"],
                vec!["none", "provider"],
            ),
            // case: byte-exact, no folding — distinct labels stay distinct
            (
                &["Provider-A", "provider-a", "PROVIDER-A"],
                vec!["PROVIDER-A", "Provider-A", "provider-a"],
            ),
        ];
        for &(targets, ref want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            let got = target_label_set(&owned);
            assert_eq!(got, want.as_slice(), "target_label_set({targets:?})");
            // Exact composition: sorted distinct `connect_target_label` values,
            // with no second spelling of "label" or of "distinct".
            let mut labels: Vec<&str> = targets
                .iter()
                .map(|target| connect_target_label(target))
                .collect();
            labels.sort_unstable();
            labels.dedup();
            assert_eq!(
                got, labels,
                "target_label_set({targets:?}) must be sorted distinct labels"
            );
            // The returned vec is sorted ascending and distinct.
            assert!(
                got.windows(2).all(|pair| pair[0] <= pair[1]),
                "not sorted: {got:?}"
            );
            let mut deduped = got.clone();
            deduped.dedup();
            assert_eq!(deduped.len(), got.len(), "not distinct: {got:?}");
        }
    }

    #[test]
    fn target_label_count_exact_cases() {
        // (targets, want) — `want` is a literal count, never derived from the
        // helper, so a drift in `target_label_set` or in `.len()` cannot hide
        // here. Empty, mixed, duplicates, blanks, padded and unicode slices are
        // all covered.
        let cases: &[(&[&str], usize)] = &[
            // empty: an empty slice has zero distinct labels
            (&[], 0),
            // mixed: three distinct real labels, independent of input order
            (&["provider-c", "provider-a", "provider-b"], 3),
            // duplicates: collapsed to one label each
            (&["provider-a", "provider-b", "provider-a"], 2),
            // blanks: empty, spaces, mixed whitespace and literal `none` all
            // normalise to the single `none` label
            (&["", "   ", "\t\n", "none"], 1),
            // blanks mixed with a real label: `none` and `provider-a`
            (&["", "provider-a", "none", " "], 2),
            // padded: trimmed through the label helper, then deduplicated
            (&["  provider-a  ", "provider-a", "\tprovider-a\t"], 1),
            // padded distinct labels count separately after trimming
            (&["  provider-b  ", "provider-a"], 2),
            // unicode: content byte-exact, `café` and `网关` are distinct
            (&["网关", "café", "café", "  café  "], 2),
            // unicode whitespace padding: `\u{3000}` blanks to `none`
            (&["\u{3000}provider\u{3000}", "provider", "\u{3000}"], 2),
            // case: byte-exact, no folding — three distinct labels
            (&["Provider-A", "provider-a", "PROVIDER-A"], 3),
        ];
        for &(targets, want) in cases {
            let owned: Vec<String> = targets.iter().map(|target| target.to_string()).collect();
            assert_eq!(
                target_label_count(&owned),
                want,
                "target_label_count({targets:?})"
            );
            // Exact composition: the count is precisely the length of the label
            // set, with no second spelling of "how many distinct labels".
            assert_eq!(
                target_label_count(&owned),
                target_label_set(&owned).len(),
                "target_label_count({targets:?}) must compose target_label_set"
            );
        }
    }

    #[test]
    fn connect_log_line_redacts_tokens_and_stays_on_one_line() {
        let line = connect_log_line(
            "register",
            "cursor",
            "Bearer sk-abcdefghijklmnop wrote /tmp/x\nsecond line",
        );
        assert_eq!(line.lines().count(), 1, "{line}");
        assert!(!line.contains("sk-abcdefghijklmnop"), "{line}");
        assert!(line.contains("Bearer ***"), "{line}");
        let value: Value = serde_json::from_str(&line).expect("one JSON object per action");
        assert_eq!(value["event"], "register");
        assert_eq!(value["client"], "cursor");
        assert!(value["ts"].as_str().is_some(), "{value}");
    }

    #[test]
    fn a_bare_home_does_not_make_claude_a_candidate() {
        let dir = tempfile::tempdir().unwrap();
        // Claude's config file sits directly in home; the home directory
        // existing is not evidence that Claude has ever been configured.
        assert!(!host_has_config_dir(
            clients::ClientKind::Claude,
            dir.path()
        ));
        std::fs::write(dir.path().join(".claude.json"), "{}").unwrap();
        assert!(host_has_config_dir(clients::ClientKind::Claude, dir.path()));
    }

    #[test]
    fn a_cursor_config_directory_makes_cursor_a_candidate() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".cursor")).unwrap();
        assert!(host_has_config_dir(clients::ClientKind::Cursor, dir.path()));
        assert!(detect_configured_hosts(dir.path()).contains(&clients::ClientKind::Cursor));
    }

    #[test]
    fn dry_run_reports_a_host_without_touching_its_config() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let config = home.join(".cursor").join("mcp.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "{\"mcpServers\":{}}\n").unwrap();
        let before = std::fs::read(&config).unwrap();
        let log = home.join("connect.log");
        let mut seen = std::collections::BTreeSet::new();

        let report = connect_pass(None, home, &log, true, &mut seen).unwrap();
        assert_eq!(report.would_register, vec!["cursor".to_string()]);
        assert!(report.registered.is_empty());
        assert_eq!(
            std::fs::read(&config).unwrap(),
            before,
            "dry run wrote a config"
        );

        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("\"dry-run\""), "{text}");
        assert!(text.contains("cursor"), "{text}");
    }

    #[test]
    fn an_existing_memnoth_entry_is_already_registered() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let config = home.join(".cursor").join("mcp.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(
            &config,
            "{\"mcpServers\":{\"memnoth\":{\"command\":\"mn\"}}}\n",
        )
        .unwrap();
        let log = home.join("connect.log");
        let mut seen = std::collections::BTreeSet::new();

        let report = connect_pass(None, home, &log, true, &mut seen).unwrap();
        assert_eq!(report.already, vec!["cursor".to_string()]);
        assert!(report.would_register.is_empty());
    }

    #[test]
    fn a_host_is_attempted_at_most_once_per_process() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        let log = home.join("connect.log");
        let mut seen = std::collections::BTreeSet::new();

        let first = connect_pass(None, home, &log, true, &mut seen).unwrap();
        let second = connect_pass(None, home, &log, true, &mut seen).unwrap();
        assert_eq!(first.would_register, vec!["cursor".to_string()]);
        assert!(second.would_register.is_empty());
        assert_eq!(second.detected, vec!["cursor".to_string()]);
    }
}
