//! The model: one turn of conversation against a provider, with the vault and
//! the code graph as tools.
//!
//! The session is the product's front door, and until this module existed it
//! only knew how to search two local stores. That is honest but it is not an
//! agent: a question like "what breaks if I change `MemoryEngine`" needs the
//! model and the graph in the same turn. So this module owns exactly three
//! things:
//!
//! * **Resolution.** Which provider, model and endpoint this machine is
//!   configured for, and whether a key is present. Configuration is TOML; the
//!   key is an environment variable, never a file, for the same reason
//!   `MEMNOTH_MCP_TOKEN` is: a config file gets copied, committed and pasted
//!   into issues.
//! * **Transport.** Two wire shapes are enough to reach the field — Anthropic's
//!   `/v1/messages`, and the OpenAI-compatible `/chat/completions` that every
//!   gateway, local server and hosted provider also speaks.
//! * **The tool loop.** The model asks for a tool, the tool is one of the same
//!   [`crate::commands::execute`] verbs a slash command runs, and its text comes
//!   back to the model. There is no second implementation of `vault recall` for
//!   agents; that is the point.
//!
//! What it deliberately does not own: the screen, the session file, and
//! redrawing. [`run_turn`] is synchronous and reports progress through a
//! callback, so the TUI can run it on a thread and stay responsive while a turn
//! is in flight. Tests drive the same function against a socket of their own.
//!
//! Two tools change state: `vault_remember` records a belief and `edit_file`
//! changes a file. Neither can run silently. [`Toolbox`] carries an
//! [`Approver`] — the screen, or a mode's standing rule — and the turn's mode
//! decides how much reaches the screen. A build-capable mode lets local
//! workspace operations through without a prompt; a read-only mode refuses them
//! with the mode's reason, before any question is shown. External systems (MCP,
//! cloud, team) keep their prompt in every mode. With no approver at all the
//! write is refused. That is deliberately not something the model can talk its
//! way around: the gate lives in the tool, not in the instructions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use memnoth_agent::ToolPattern;
use memnoth_context::assemble::{Assembly, Layer, Piece, Receipt, assemble};
use memnoth_context::budget::{Budget, DropReason, Slot};
use memnoth_context::compact::{Fact, FactKind, Selection, retention_ok, select};
use memnoth_engine::hooks::{HookCommand, run_hooks_with_detail, scrubbed_env};
use memnoth_engine::workflow::HookPoint;
use memnoth_harness_api::ApiEvent;
use memnoth_session::{Role, WriteReceipt, now_ms as session_now_ms};
use memnoth_worktree::create_worktree;
use memnoth_worktree::hygiene::remove_worktree_and_branch;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::{KgArgs, KgCommand, VaultArgs, VaultCommand, Verb};
use crate::compaction_loss::{CompactionLossRecord, CompactionTrigger};
use crate::context::Config;
use memnoth_auth::{KeyringCredentialStore, account_key_sync, get_credential_sync};

/// Tokens a single reply may spend. Enough for a real answer, small enough that
/// a runaway turn is cheap. Reasoning tokens count against this budget, so the
/// old 1600 could be spent thinking and leave the reply cut off.
pub const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Rounds of tool calls before the turn gives up.
///
/// A model that has not answered after eight rounds of recall/search is
/// looping, not investigating. Stopping is honest; the alternative is a session
/// that burns tokens until the user notices.
pub const MAX_ROUNDS: usize = 24;

/// Extra tool rounds granted while a recoverable tool error is unresolved.
///
/// Diagnosing a failed command, editing the affected file, retrying the
/// command, and verifying success takes more than the normal exploration
/// budget. The extension only applies while a tool failure is still being
/// fixed; a normal turn still stops at [`MAX_ROUNDS`], and the extended turn
/// stops at [`MAX_ROUNDS`] + [`RECOVERY_EXTRA_ROUNDS`].
pub const RECOVERY_EXTRA_ROUNDS: usize = 24;

/// Rounds left when the model gets one explicit wrap-up instruction.
///
/// Six rounds before the active limit is late enough that real evidence exists
/// and early enough that the model still has room to answer. The instruction is
/// appended to the conversation once; it is not a tool round.
const WRAP_UP_ROUNDS_LEFT: usize = 6;

/// Ceilings one turn must stop at, beyond the global [`MAX_ROUNDS`].
///
/// A delegated child's spec declares `max_turns`, `max_runtime_s` and a
/// `budget` of tokens and USD. They used to be parsed, range-checked and then
/// ignored, so a spec that said `budget: { usd: 0.25 }` ran as far as the
/// global round cap allowed. Every check here runs before a provider request
/// is made: a stop spends nothing more.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TurnLimits {
    /// Most tool rounds; clamped to `1..=MAX_ROUNDS`.
    pub max_rounds: usize,
    /// Wall-clock stop, with the seconds it came from for the stop note.
    pub deadline: Option<(Instant, u32)>,
    /// Token ceiling across every request of the turn.
    pub max_tokens: Option<u64>,
    /// USD ceiling across every request of the turn.
    pub max_usd: Option<f64>,
    /// Whether a recoverable tool failure may open the extra recovery rounds.
    /// Ordinary turns allow it; a delegated spec's `max_turns` is a hard ceiling.
    allow_recovery_extra: bool,
}

impl Default for TurnLimits {
    fn default() -> Self {
        Self {
            max_rounds: MAX_ROUNDS,
            deadline: None,
            max_tokens: None,
            max_usd: None,
            allow_recovery_extra: true,
        }
    }
}

impl TurnLimits {
    /// A delegated child's limits, from its spec, starting now.
    pub(crate) fn for_spec(spec: &memnoth_agent::AgentSpec) -> Self {
        Self {
            max_rounds: spec.max_turns as usize,
            deadline: Some((
                Instant::now() + Duration::from_secs(u64::from(spec.max_runtime_s)),
                spec.max_runtime_s,
            )),
            max_tokens: spec.budget.tokens,
            max_usd: spec.budget.usd,
            allow_recovery_extra: false,
        }
    }

    /// Tool rounds this turn may take.
    fn rounds(&self) -> usize {
        self.max_rounds.clamp(1, MAX_ROUNDS)
    }

    /// The round that carries the one wrap-up instruction: six before the
    /// stop, as the global cap does, or the last round of a shorter turn.
    fn wrap_up_round(&self) -> usize {
        let rounds = self.rounds();
        let lead = WRAP_UP_ROUNDS_LEFT;
        if rounds > lead {
            rounds - lead
        } else {
            rounds - 1
        }
    }

    /// Why the turn has to stop before a request of about `next_tokens`, if it
    /// does. `spent` is what the turn's requests have used so far.
    fn stop_before(
        &self,
        settings: &Settings,
        spent: Spent,
        next_tokens: u64,
        now: Instant,
    ) -> Option<String> {
        if let Some((deadline, seconds)) = self.deadline
            && now >= deadline
        {
            return Some(format!(
                "stopped at the subagent's {seconds}s max_runtime_s"
            ));
        }
        let total = spent.total().saturating_add(next_tokens);
        if let Some(limit) = self.max_tokens
            && total > limit
        {
            return Some(format!(
                "stopped at the subagent's {limit}-token budget ({} used, about {next_tokens} \
                 more for the next request)",
                spent.total()
            ));
        }
        if let Some(limit) = self.max_usd {
            let micros = settings
                .cost_micros(spent.input.saturating_add(next_tokens), spent.output)
                .unwrap_or(u64::MAX);
            if micros as f64 / 1_000_000.0 > limit {
                return Some(format!(
                    "stopped at the subagent's ${limit} budget (about ${:.4} with the next request)",
                    micros as f64 / 1_000_000.0
                ));
            }
        }
        None
    }

    /// Whether the next-request token estimate is needed for a budget check.
    fn needs_token_estimate(&self) -> bool {
        self.max_tokens.is_some() || self.max_usd.is_some()
    }

    /// A USD ceiling needs a price to be checked against. Without one it is
    /// refused up front rather than silently not enforced.
    pub(crate) fn unenforceable(&self, settings: &Settings) -> Option<String> {
        (self.max_usd.is_some() && settings.cost_micros(0, 0).is_none()).then(|| {
            format!(
                "its spec sets `budget.usd`, but no price is known for `{}`, so that ceiling \
                 cannot be enforced; set provider.input_per_mtok and provider.output_per_mtok, \
                 or use `budget.tokens`",
                settings.model
            )
        })
    }
}

/// Tokens a turn has used: the provider's own counts when it reports them,
/// otherwise an estimate from the bytes sent and received.
#[derive(Debug, Clone, Copy, Default)]
struct Spent {
    input: u64,
    output: u64,
}

impl Spent {
    fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
}

/// About how many tokens `text` is: four bytes a token, never zero.
fn estimate_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4).max(1)
}

/// Bounds for the deterministic answer used when the model never speaks.
///
/// A turn that spent 24 rounds scraping a workspace can have thousands of
/// clipped results; the transcript must stay readable, so only a few
/// informative lines are kept and the rest are counted, not printed.
const FALLBACK_MAX_ITEMS: usize = 12;
const FALLBACK_ITEM_CHARS: usize = 200;
const FALLBACK_MAX_CHARS: usize = 6000;

/// Characters of one tool result the model is allowed to see.
///
/// `kg impact` on a real symbol returns thousands of references; pasting all of
/// them crowds out the question. The truncation is stated to the model, which
/// can narrow the query instead of pretending it saw everything.
pub const TOOL_RESULT_CHARS: usize = 4000;
/// How long a delivered tool result stays visible in one turn.
///
/// A result older than this has its body dropped from the context the model
/// sees. The call itself stays on the record (the model can still see that it
/// asked for `{tool}`), and a short hint in place of the body tells it to
/// re-call the tool when it needs the output again.
pub const TOOL_RESULT_MAX_AGE_MS: i64 = 5 * 60 * 1000;

const TIMEOUT_SECONDS: u64 = 120;

/// Tokens of history allowed through compaction before exact facts are asserted.
///
/// The prefix keeps every exact fact verbatim; only narrative may be summarised.
/// If exact facts alone overflow this budget, the caller still gets them all —
/// compaction never drops a decision to make room.
const COMPACT_BUDGET_TOKENS: usize = 2_000;
/// Used only when the registry has no entry for the configured model.
///
/// A documented, conservative number is better than a silent 200k assumption:
/// the budget stays small and `/budget` can say the window was assumed rather
/// than advertised.
const FALLBACK_CONTEXT_WINDOW: usize = 32_000;
/// Kept clear of the prompt so the reply and the next tool round fit.
const RESERVED_OUTPUT_TOKENS: usize = 4_096;
/// Which wire shape to speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Anthropic's `/v1/messages`.
    Anthropic,
    /// OpenAI's `/chat/completions`, and everything that copies it.
    OpenAi,
    /// Memnoth managed inference: `/api/v1/chat/completions` with account token auth.
    Memnoth,
    /// Kilo's AI Gateway. OpenAI-compatible, with vendor-prefixed model ids
    /// (`anthropic/claude-sonnet-4.5`) behind one key.
    Kilo,
}

impl Kind {
    /// The name written in `config.toml`.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Anthropic => "anthropic",
            Kind::OpenAi => "openai",
            Kind::Memnoth => "memnoth",
            Kind::Kilo => "kilo",
        }
    }

    /// The provider's name, for reports and tables.
    pub fn display_name(self) -> &'static str {
        self.name()
    }

    /// Where the provider lives when nothing says otherwise.
    pub fn default_base_url(self) -> &'static str {
        match self {
            Kind::Anthropic => "https://api.anthropic.com",
            Kind::OpenAi => "https://api.openai.com/v1",
            Kind::Memnoth => "https://memnoth.astrivya.ai/api/v1",
            Kind::Kilo => "https://ai-gateway.kilo.ai/api/v1",
        }
    }

    /// The model a first run uses. Overridable, and named in `doctor` so a
    /// stale default is visible rather than mysterious.
    pub fn default_model(self) -> &'static str {
        match self {
            Kind::Anthropic => "claude-sonnet-4-5",
            Kind::OpenAi => "gpt-4.1",
            Kind::Memnoth => "memnoth-default",
            // The gateway names a model as `<vendor>/<model>`; this is the one
            // its own quickstart uses.
            Kind::Kilo => "anthropic/claude-sonnet-4.5",
        }
    }

    /// The env var the provider's own SDKs use, as a fallback for
    /// `MEMNOTH_API_KEY`.
    pub fn key_env(self) -> &'static str {
        match self {
            Kind::Anthropic => "ANTHROPIC_API_KEY",
            Kind::OpenAi => "OPENAI_API_KEY",
            Kind::Memnoth => "MEMNOTH_API_KEY",
            Kind::Kilo => "KILO_API_KEY",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "anthropic" | "claude" => Ok(Kind::Anthropic),
            "openai" | "open-ai" | "openai-compatible" | "compatible" => Ok(Kind::OpenAi),
            "memnoth" | "managed" => bail!(
                "managed inference is not offered: configure your own provider key with \
                 `mn connect add` (`anthropic`, `openai`, `kilo`, or an OpenAI-compatible host)"
            ),
            "kilo" | "kilo-code" | "kilocode" | "kilo-gateway" | "gateway" => Ok(Kind::Kilo),
            other => bail!(
                "unknown provider kind {other:?} — use `anthropic`, `openai`, or `kilo` \
                 (set it in `provider.kind` or MEMNOTH_PROVIDER)"
            ),
        }
    }
}

impl std::fmt::Display for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// How the credential is placed on an outbound request.
///
/// Every OpenAI-compatible gateway takes a Bearer token, but a surprising
/// number take `x-api-key` or `api-key` instead, and a local server often takes
/// none. This is config, not a wire shape: it changes the header, not the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStyle {
    Bearer,
    Token,
    XApiKey,
    ApiKey,
    None,
    /// A named header, written in config as `header:<name>`.
    Custom(String),
}

impl AuthStyle {
    pub fn parse(raw: &str) -> Result<Self> {
        let raw = raw.trim();
        // The keyword is case-insensitive; the header name after `header:` is
        // kept as written, because that is what the person will see in a proxy
        // log and what a case-sensitive gateway may compare against.
        match raw.to_ascii_lowercase().as_str() {
            "bearer" | "authorization" => Ok(AuthStyle::Bearer),
            "token" => Ok(AuthStyle::Token),
            "x-api-key" | "xapikey" => Ok(AuthStyle::XApiKey),
            "api-key" | "apikey" => Ok(AuthStyle::ApiKey),
            "none" | "off" | "keyless" => Ok(AuthStyle::None),
            _ => match raw
                .get(..7)
                .filter(|prefix| prefix.eq_ignore_ascii_case("header:"))
                .map(|_| &raw[7..])
            {
                Some(name)
                    if !name.trim().is_empty()
                        && !name.trim().eq_ignore_ascii_case("authorization") =>
                {
                    Ok(AuthStyle::Custom(name.trim().to_string()))
                }
                _ => bail!(
                    "unknown auth style {raw:?}; use bearer, token, x-api-key, api-key, none, or header:<name>"
                ),
            },
        }
    }

    pub fn header_name(&self) -> Option<&str> {
        match self {
            AuthStyle::Bearer | AuthStyle::Token => Some("authorization"),
            AuthStyle::XApiKey => Some("x-api-key"),
            AuthStyle::ApiKey => Some("api-key"),
            AuthStyle::None => None,
            AuthStyle::Custom(name) => Some(name),
        }
    }

    pub fn value_prefix(&self) -> &'static str {
        match self {
            AuthStyle::Bearer => "Bearer ",
            AuthStyle::Token => "Token ",
            _ => "",
        }
    }
}

/// Whether a model's API accepts `reasoning_effort`.
///
/// The wire shape says nothing about the model: a gateway (Kilo, OpenRouter)
/// routes many vendors behind one OpenAI-compatible endpoint, so a Claude or
/// Llama id sent `reasoning_effort` answers 400 — the parameter is not a no-op
/// there, it is an error. Only the OpenAI reasoning families document it, and
/// the models screen offers the arrows on exactly these ids.
#[cfg(test)]
pub(crate) fn takes_reasoning_effort(model: &str) -> bool {
    !reasoning_efforts_for(Kind::OpenAi, model).is_empty()
}

/// Known effort values for a wire/model pair. Newer OpenAI model families
/// expose the expanded API scale; recent direct Claude models use Anthropic's
/// adaptive-thinking `output_config.effort` field.
pub(crate) fn reasoning_efforts_for(kind: Kind, model: &str) -> Vec<String> {
    let id = model.to_ascii_lowercase();
    if kind == Kind::Anthropic
        && (id.contains("claude-opus-4-6")
            || id.contains("claude-opus-4-7")
            || id.contains("claude-opus-4-8")
            || id.contains("claude-sonnet-4-6")
            || id.contains("claude-sonnet-5")
            || id.contains("claude-opus-5")
            || id.contains("claude-fable-5")
            || id.contains("claude-mythos-5"))
    {
        return ["low", "medium", "high"]
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    let reasoning_model = id.starts_with("o1")
        || id.starts_with("o3")
        || id.starts_with("o4")
        || id.contains("gpt-5")
        || id.contains("gpt-6")
        || id.contains("/o3")
        || id.contains("/o4")
        || id.contains("/gpt-5")
        || id.contains("/gpt-6");
    if !reasoning_model {
        return Vec::new();
    }
    let expanded = id.contains("gpt-5.1")
        || id.contains("gpt-5.2")
        || id.contains("gpt-5.3")
        || id.contains("gpt-5.4")
        || id.contains("gpt-5.5")
        || id.contains("gpt-6")
        || id.contains("/gpt-5.1")
        || id.contains("/gpt-5.2")
        || id.contains("/gpt-5.3")
        || id.contains("/gpt-5.4")
        || id.contains("/gpt-5.5")
        || id.contains("/gpt-6");
    if expanded {
        ["none", "minimal", "low", "medium", "high", "xhigh", "max"]
            .into_iter()
            .map(str::to_string)
            .collect()
    } else {
        ["low", "medium", "high"]
            .into_iter()
            .map(str::to_string)
            .collect()
    }
}

/// The `[provider]` table in `~/.memnoth/config.toml`.
///
/// Every field is optional so a config can name only the model and inherit the
/// endpoint, or only the key's provider and inherit the model. It never holds
/// the key.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderConfig {
    /// `anthropic` or `openai`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// The preset this came from (`anthropic`, `openrouter`, `kilo`, …).
    ///
    /// `kind` is the wire shape, and every OpenAI-compatible gateway collapses
    /// to `openai`. This is the identity the API key is stored under, so it is
    /// what lets two compatible gateways coexist on one machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Model id sent to the provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Endpoint base; a gateway or a local server goes here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// How the credential is sent. `none` makes a local server keyless.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_style: Option<String>,
    /// Extra headers for a gateway that needs its own routing metadata.
    /// Values are written to the request only; they are never printed.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Model discovery path, when a gateway does not serve `/models`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub models_endpoint: Option<String>,
    /// Explicit consent to reach a private-network endpoint (LAN, Tailscale).
    /// Off by default; loopback never needs it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_local_network: Option<bool>,
    /// Reply budget, in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Context window in tokens for models whose limit is not in the registry,
    /// or when a provider's documented limit differs from the registry.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u32>,
    /// Model that the explicit context-window value applies to. Older config
    /// files leave this unset, making their override provider-wide.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_model: Option<String>,
    /// Explicit effort values for one model, including provider metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts_model: Option<String>,
    /// USD per million input tokens, for the session's cost estimate. Either
    /// this and `output_per_mtok` are set, or the built-in list price for the
    /// model is used, or the cost is reported as unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_per_mtok: Option<f64>,
    /// USD per million output tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_per_mtok: Option<f64>,
    /// Sampling temperature, sent on the wire when set.
    ///
    /// Absent is not `0.0`: it means "the provider's own default", which is
    /// the right answer for anyone who never opened the setting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Nucleus sampling (`top_p`), sent on the wire when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// Reasoning effort for the models that take one (`low`/`medium`/`high`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

/// What a million tokens cost, in USD.
///
/// Used only to answer "what has this session spent", and always labelled an
/// estimate: a price is a fact about a provider's page on a day, so the config
/// can override it and `doctor`/`/models` name the rates they used.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pricing {
    /// USD per million input tokens.
    pub input_per_mtok: f64,
    /// USD per million output tokens.
    pub output_per_mtok: f64,
}

impl Pricing {
    /// A model that costs nothing: the gateway's free tier, or a local model
    /// behind a paid endpoint. Distinct from *unpriced*, which is a rate nobody
    /// knows — a zero here is a number the screen may print.
    pub const FREE: Self = Self {
        input_per_mtok: 0.0,
        output_per_mtok: 0.0,
    };

    /// Whether both rates are zero, so a bill of `$0.00` is the truth rather
    /// than a rounding accident.
    pub fn is_free(&self) -> bool {
        self.input_per_mtok == 0.0 && self.output_per_mtok == 0.0
    }

    /// Cost in micro-dollars, rounded. `None` would mean unpriced, which is why
    /// this returns `u64`: callers only hold a `Pricing` when they have rates.
    pub fn cost_micros(&self, input_tokens: u64, output_tokens: u64) -> u64 {
        let micros = (input_tokens as f64 * self.input_per_mtok
            + output_tokens as f64 * self.output_per_mtok)
            .round();
        micros.max(0.0).min(u64::MAX as f64) as u64
    }
}

/// The list price for a model, when one is known.
///
/// The table is the published first-party rate for the model families this
/// build offers in `mn models`, keyed by family rather than by dated id: a
/// provider renames `claude-sonnet-4.5` to `claude-sonnet-4-5-20250929` and the
/// price does not move with the spelling. Anything absent is reported as an
/// unknown cost rather than guessed, and `provider.input_per_mtok` /
/// `output_per_mtok` make it exact for whatever this deployment actually pays.
///
/// Reseller-hosted ids are deliberately absent: Llama on Groq, Together and
/// Fireworks is three different prices for one model name, so a table keyed by
/// the model alone would print a number the host did not charge.
pub(crate) fn builtin_price(model: &str) -> Option<Pricing> {
    // OpenCode Go spends an included allowance with its own rolling caps.
    // There is no per-token rate to print, and guessing one from a model name
    // would make `/models` and `session status` disagree with the plan. This
    // must be checked on the full id: stripping the prefix first would turn
    // `opencode-go/gpt-4.1` into the bare family name and price it.
    if model
        .trim()
        .trim_start_matches('/')
        .to_ascii_lowercase()
        .starts_with("opencode-go/")
    {
        return None;
    }
    // A gateway names the model `vendor/model`; the vendor prefix is routing,
    // not part of the price. `anthropic/claude-sonnet-4.5` is a Sonnet. Dots
    // become dashes so `gpt-4.1-mini` and `gpt-4-1-mini` are one family.
    let model = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase()
        .replace('.', "-");
    // `kilo-auto/free`, `openrouter/free`, `ling-3.0-flash-vl:free`: the id
    // already says what the gateway charges, so the price is a fact of the name
    // rather than a guess. Leaving it unpriced printed "cost unknown" for a
    // free model, which is the one case where the screen did know.
    if model == "free" || model.ends_with("-free") || model.ends_with(":free") {
        return Some(Pricing::FREE);
    }
    // USD per million tokens, as printed on the provider's pricing page.
    const TABLE: &[(&str, f64, f64)] = &[
        // Anthropic. The `claude-3-…` ids predate the `claude-<tier>-<n>`
        // spelling and are pinned separately because their tiers are not the
        // current ones: 3 Haiku is a quarter the price of 3.5 Haiku.
        ("claude-opus-4", 15.0, 75.0),
        ("claude-3-opus", 15.0, 75.0),
        ("claude-opus", 15.0, 75.0),
        ("claude-sonnet-4", 3.0, 15.0),
        ("claude-3-7-sonnet", 3.0, 15.0),
        ("claude-3-5-sonnet", 3.0, 15.0),
        ("claude-3-sonnet", 3.0, 15.0),
        ("claude-sonnet", 3.0, 15.0),
        ("claude-haiku-4", 1.0, 5.0),
        ("claude-3-5-haiku", 0.8, 4.0),
        ("claude-3-haiku", 0.25, 1.25),
        ("claude-haiku", 1.0, 5.0),
        // OpenAI.
        ("gpt-4-1-nano", 0.1, 0.4),
        ("gpt-4-1-mini", 0.4, 1.6),
        ("gpt-4-1", 2.0, 8.0),
        ("gpt-4o-mini", 0.15, 0.6),
        ("gpt-4o", 2.5, 10.0),
        ("gpt-4-turbo", 10.0, 30.0),
        ("gpt-3-5-turbo", 0.5, 1.5),
        ("o1-mini", 1.1, 4.4),
        ("o1-preview", 15.0, 60.0),
        ("o3-mini", 1.1, 4.4),
        ("o1", 15.0, 60.0),
        // Google. `gemini-flash-1-5` is the gateway spelling of 1.5 Flash.
        ("gemini-1-5-pro", 1.25, 5.0),
        ("gemini-1-5-flash", 0.075, 0.3),
        ("gemini-flash-1-5", 0.075, 0.3),
        ("gemini-1-0-pro", 0.5, 1.5),
        ("gemini-2-0-flash", 0.1, 0.4),
        ("gemini-2-5-pro", 1.25, 10.0),
        ("gemini-2-5-flash", 0.3, 2.5),
        // DeepSeek, Mistral, Cohere, Perplexity: first-party list prices.
        ("deepseek-chat", 0.27, 1.1),
        ("deepseek-coder", 0.27, 1.1),
        ("deepseek-reasoner", 0.55, 2.19),
        // Mistral Large 4 / Small first-party list (source-backed); the older
        // Mistral Large keeps its own rate. Ministral stays unpriced until a
        // reliable first-party rate is recorded rather than guessed.
        ("mistral-large-4", 0.7, 2.1),
        ("mistral-large", 2.0, 6.0),
        ("mistral-small", 0.15, 0.6),
        ("codestral", 0.3, 0.9),
        ("pixtral-12b", 0.15, 0.15),
        ("command-r-plus", 2.5, 10.0),
        ("command-r", 0.15, 0.6),
        ("sonar-pro", 3.0, 15.0),
        ("sonar", 1.0, 1.0),
    ];
    // Longest family wins, so `gpt-4.1-mini` is not billed as `gpt-4.1`, and a
    // dated id (`claude-3-5-sonnet-20241022`) still finds its family.
    let mut best: Option<Pricing> = None;
    let mut best_len = 0; // Sentinel: every family is longer than zero characters.
    for &(family, input, output) in TABLE {
        if family.len() > best_len && contains_token(&model, family) {
            best = Some(Pricing {
                input_per_mtok: input,
                output_per_mtok: output,
            });
            best_len = family.len();
        }
    }
    best
}

/// Whether `needle` appears in `haystack` as one whole family name.
///
/// Model ids put the family in the middle (`llama-3-1-sonar-large-128k`), so a
/// prefix test is not enough — but a bare `contains` would price `gpt-40` as
/// `gpt-4`. The characters either side have to be separators.
fn contains_token(haystack: &str, needle: &str) -> bool {
    let bytes = haystack.as_bytes();
    let mut from = 0;
    while let Some(pos) = haystack[from..].find(needle) {
        let start = from + pos;
        let end = start + needle.len();
        let before = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let after = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before && after {
            return true;
        }
        from = start + 1;
    }
    false
}

/// What this machine is actually configured for, after flags, env and defaults
/// have been reconciled.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Wire shape.
    pub kind: Kind,
    /// Model id.
    pub model: String,
    /// Endpoint base, without a trailing slash.
    pub base_url: String,
    /// Reply budget.
    pub max_tokens: u32,
    /// `MEMNOTH_API_KEY`, then the provider's own variable. `None` means the
    /// session keeps answering from the stores and says why.
    pub api_key: Option<String>,
    /// How the credential is sent, and whether there is one at all.
    pub auth_style: AuthStyle,
    /// No credential is needed: a local server with `auth_style = "none"`.
    pub keyless: bool,
    /// Extra headers in addition to the auth header.
    pub headers: BTreeMap<String, String>,
    /// Model discovery path override.
    pub models_endpoint: Option<String>,
    /// Explicit consent to reach a private-network endpoint.
    pub allow_local_network: bool,
    /// Rates for the cost estimate, when the model is priced.
    pub pricing: Option<Pricing>,
    /// The preset the key is stored under, when the config names one.
    pub provider_name: Option<String>,
    /// Sampling temperature for this turn, when the config sets one.
    pub temperature: Option<f32>,
    /// Nucleus sampling for this turn, when the config sets one.
    pub top_p: Option<f32>,
    /// Reasoning effort for this turn, when the config sets one.
    pub reasoning_effort: Option<String>,
    /// Allowed effort values for the selected model and wire protocol.
    pub reasoning_efforts: Vec<String>,
    /// User-provided context-window limit, which takes precedence over the
    /// built-in provider catalogue.
    pub context_window_override: Option<usize>,
    /// Where the key came from, for the screens that explain a connection.
    pub key_source: Option<String>,
}

impl Settings {
    /// The window the provider advertises for this model.
    ///
    /// Never a hard-coded 200k: an unknown model gets
    /// [`FALLBACK_CONTEXT_WINDOW`], which the budget may report as assumed.
    pub fn context_window(&self) -> usize {
        self.known_context_window()
            .unwrap_or(FALLBACK_CONTEXT_WINDOW)
    }

    /// An authoritative configured or catalogue value. `None` means the
    /// fallback is only a safety budget and must not be presented as the
    /// model's actual window.
    pub fn known_context_window(&self) -> Option<usize> {
        self.context_window_override.or_else(|| {
            memnoth_provider_registry::context_window_for(&self.model).map(|tokens| tokens as usize)
        })
    }

    /// Tokens one request may spend on context: the window minus the reply
    /// reservation, and never less than one compaction budget.
    pub fn prompt_budget(&self) -> usize {
        let window = self.context_window();
        window
            .saturating_sub(RESERVED_OUTPUT_TOKENS)
            .max(COMPACT_BUDGET_TOKENS.min(window))
    }

    /// Resolve the session's model settings.
    ///
    /// Precedence, highest first: environment, `[provider]` in the config, the
    /// provider's default. `MEMNOTH_PROVIDER` makes an experiment possible
    /// without editing a config that the rest of the machine reads.
    pub fn load(config: &Config) -> Result<Self> {
        let section = config.provider.clone().unwrap_or_default();

        let env_kind = env_string("MEMNOTH_PROVIDER");
        let kind = match env_kind.clone().or(section.kind) {
            Some(raw) => Kind::parse(&raw)?,
            // A key in the environment is the strongest signal of intent there
            // is: someone who exported ANTHROPIC_API_KEY wants to use it.
            None => {
                if std::env::var_os("ANTHROPIC_API_KEY").is_some() {
                    Kind::Anthropic
                } else if std::env::var_os("OPENAI_API_KEY").is_some() {
                    Kind::OpenAi
                } else if std::env::var_os("KILO_API_KEY").is_some()
                    || std::env::var_os("KILOCODE_API_KEY").is_some()
                {
                    Kind::Kilo
                } else {
                    Kind::Anthropic
                }
            }
        };

        // The preset is the identity for defaults the wire kind cannot carry:
        // auth style and whether a credential is needed at all. An environment
        // override names a wire shape, not a preset, so it gets plain defaults.
        let preset_name = if env_kind.is_some() {
            None
        } else {
            section.name.clone()
        };
        let preset = preset_name
            .as_deref()
            .and_then(memnoth_provider_registry::resolve_alias);
        let auth_style = match section.auth_style.as_deref() {
            Some(raw) => AuthStyle::parse(raw)?,
            None => match preset {
                Some(p) => AuthStyle::parse(p.auth_header_format.style_name())?,
                None => AuthStyle::Bearer,
            },
        };
        let keyless = auth_style == AuthStyle::None || preset.is_some_and(|p| !p.requires_api_key);
        let allow_local_network = section.allow_local_network.unwrap_or(false);
        let headers = section.headers.clone();
        let models_endpoint = section.models_endpoint.clone();

        let base_url = env_string("MEMNOTH_PROVIDER_BASE_URL")
            .or(section.base_url)
            .unwrap_or_else(|| kind.default_base_url().to_string());
        // The endpoint receives the prompt. Refuse an unsafe shape or literal
        // address here; a private-network host is allowed only when the person
        // explicitly opted in. A domain is re-checked before every request.
        crate::net_guard::validate_provider_url(&base_url, allow_local_network)
            .map_err(|error| anyhow::anyhow!("provider.base_url is not allowed: {error}"))?;
        let model = env_string("MEMNOTH_MODEL")
            .or(section.model)
            .unwrap_or_else(|| kind.default_model().to_string());
        let max_tokens = section
            .max_tokens
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_MAX_TOKENS);
        let context_window_override = section
            .context_window
            .filter(|value| *value > 0)
            .filter(|_| {
                section
                    .context_window_model
                    .as_deref()
                    .is_none_or(|configured_model| configured_model == model)
            })
            .map(|value| value as usize);
        let reasoning_efforts = section
            .reasoning_efforts
            .as_ref()
            .filter(|_| {
                section
                    .reasoning_efforts_model
                    .as_deref()
                    .is_none_or(|configured_model| configured_model == model)
            })
            .filter(|efforts| !efforts.is_empty())
            .cloned()
            .unwrap_or_else(|| reasoning_efforts_for(kind, &model));

        // The key is resolved once, here, so every screen that reports a
        // connection reports the same one a turn would use. An environment
        // override means "not the configured preset", so its stored key is not
        // the one this turn should use.
        let provider_name = preset_name;
        let (api_key, key_source) = resolve_api_key(kind, provider_name.as_deref());

        // An explicit pair of rates is a statement about what this deployment
        // pays, so it wins over the built-in list price. One rate alone is not
        // a price; it is a mistake worth ignoring rather than half-applying.
        let pricing = match (section.input_per_mtok, section.output_per_mtok) {
            (Some(input), Some(output)) if input >= 0.0 && output >= 0.0 => Some(Pricing {
                input_per_mtok: input,
                output_per_mtok: output,
            }),
            _ => builtin_price(&model),
        };

        Ok(Self {
            kind,
            model,
            base_url: base_url.trim_end_matches('/').to_string(),
            max_tokens,
            context_window_override,
            api_key,
            auth_style,
            keyless,
            headers,
            models_endpoint,
            allow_local_network,
            pricing,
            provider_name,
            temperature: section.temperature,
            top_p: section.top_p,
            reasoning_effort: section
                .reasoning_effort
                .as_deref()
                .map(str::trim)
                .filter(|effort| reasoning_efforts.iter().any(|allowed| allowed == *effort))
                .map(str::to_string),
            reasoning_efforts,
            key_source,
        })
    }

    /// Whether a turn can run.
    pub fn ready(&self) -> bool {
        // For Memnoth provider, we can run without an explicit API key
        // because it can work with mn login (token from credential store)
        // and will give a helpful error if credits are exhausted.
        match self.kind {
            Kind::Memnoth => true,
            // A local server that needs no credential is ready with no key.
            _ => self.keyless || self.api_key.is_some(),
        }
    }

    /// The env var to name when the key is missing.
    pub fn key_hint(&self) -> String {
        match self.kind {
            Kind::Memnoth => {
                "run `mn login` to authenticate, or export MEMNOTH_API_KEY".to_string()
            }
            Kind::Kilo => "KILO_API_KEY (or KILOCODE_API_KEY)".to_string(),
            _ => format!("MEMNOTH_API_KEY (or {})", self.kind.key_env()),
        }
    }

    /// The cost of one turn, in micro-dollars, when the model is priced.
    pub fn cost_micros(&self, input_tokens: u64, output_tokens: u64) -> Option<u64> {
        self.pricing
            .map(|pricing| pricing.cost_micros(input_tokens, output_tokens))
    }

    /// What the brief and the composer label show: provider and model only.
    ///
    /// The endpoint and the key state belong to `doctor` and `/model`
    /// (`describe`), where a person is diagnosing a connection. On a home
    /// screen they are noise beside the one fact that matters: which model
    /// answers the next turn.
    pub fn label(&self) -> String {
        format!("{} · {}", self.kind.name(), self.model)
    }

    /// One line for `doctor`: what would answer, not what might.
    pub fn describe(&self) -> String {
        let key = if self.ready() {
            "key set".to_string()
        } else {
            format!("no key — export {}", self.key_hint())
        };
        format!(
            "{} · {} · {} · {key}",
            self.kind.name(),
            self.model,
            self.base_url
        )
    }
}

/// The key a turn would use, and where it came from.
///
/// A key stored for the *preset* wins: someone who typed it into `/connect` (or
/// ran `mn connect add`) has just said which provider they mean, and the
/// collapsed `kind` — every OpenAI-compatible gateway is `openai` — cannot tell
/// them apart. After that the account token and the environment, then the key
/// stored under the kind's own name.
/// Credential accounts a preset may read, in priority order.
///
/// The two OpenCode lanes share the `opencode` slot by design. The older
/// Go-only slot is accepted by Go alone, so a key saved for a subscription lane
/// can never silently answer a pay-as-you-go Console turn.
pub(crate) fn credential_candidates(name: &str) -> Vec<&str> {
    let mut candidates = vec![memnoth_provider_registry::credential_slot(name)];
    if name.eq_ignore_ascii_case("opencode-go") {
        candidates.push("opencode-go");
    }
    candidates.dedup();
    candidates
}

fn resolve_api_key(kind: Kind, provider_name: Option<&str>) -> (Option<String>, Option<String>) {
    let stored = |name: &str| {
        let credential = format!("provider_api_key_{name}");
        get_credential_sync(&credential)
            .ok()
            .flatten()
            .and_then(|key| (!key.trim().is_empty()).then_some(key))
            // The file is the fallback store; a key can be in the OS keychain
            // only when the file write failed. `/models` already counted that
            // key as present, so the turn path must see it too.
            .or_else(|| {
                KeyringCredentialStore::memnoth()
                    .get_blocking(&credential)
                    .and_then(|key| (!key.trim().is_empty()).then_some(key))
            })
    };

    if let Some(name) = provider_name {
        for account in credential_candidates(name) {
            if let Some(key) = stored(account) {
                return (Some(key), Some(format!("stored for {account}")));
            }
        }
    }

    if matches!(kind, Kind::Memnoth)
        && let Some(key) = account_key_sync()
    {
        return (Some(key), Some("account sign-in".to_string()));
    }

    if let Some(key) = env_string("MEMNOTH_API_KEY") {
        return (Some(key), Some("MEMNOTH_API_KEY".to_string()));
    }

    // A preset may have its own variable even when the wire shape collapses
    // several gateways into one `Kind` (OpenRouter, DeepSeek and OpenAI are all
    // `openai` on the wire). Reading the preset's variable here is what keeps
    // the rail's "ready" and the turn path's key the same key.
    if let Some(name) = provider_name
        && let Some((key, source)) = crate::connect::provider_env_key(name)
    {
        return (Some(key), Some(source));
    }

    if matches!(kind, Kind::Kilo) {
        // The gateway documents KILO_API_KEY; Kilo Code's own tooling has long
        // exported KILOCODE_API_KEY, so both are read.
        for variable in ["KILO_API_KEY", "KILOCODE_API_KEY"] {
            if let Some(key) = env_string(variable) {
                return (Some(key), Some(variable.to_string()));
            }
        }
    } else if let Some(key) = env_string(kind.key_env()) {
        return (Some(key), Some(kind.key_env().to_string()));
    }

    if let Some(key) = stored(kind.name()) {
        return (Some(key), Some(format!("stored for {}", kind.name())));
    }

    (None, None)
}

/// Fetch available models from the Memnoth API.
/// Returns a list of model IDs, or an error if the request fails.
pub fn fetch_memnoth_models(base_url: &str, api_key: Option<&str>) -> Result<Vec<String>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(concat!("memnoth/", env!("CARGO_PKG_VERSION")))
        .redirect(crate::net_guard::redirect_policy())
        .no_proxy()
        .build()
        .context("cannot build the HTTP client")?;

    let url = format!("{}/models", base_url.trim_end_matches('/'));
    crate::net_guard::validate_configured_url(&url)
        .map_err(|error| anyhow::anyhow!("refusing the model request: {error}"))?;
    let mut request = client.get(&url);
    if let Some(key) = api_key
        && !key.trim().is_empty()
    {
        request = request.header("authorization", format!("Bearer {}", key));
    }
    let host = endpoint_host(&url);
    let response = request
        .send()
        .with_context(|| format!("cannot reach {host}"))?;
    let status = response.status();
    let text = response
        .text()
        .with_context(|| format!("cannot read the reply from {host}"))?;

    if !status.is_success() {
        return Err(provider_status_error(
            status.as_u16(),
            &text,
            Kind::Memnoth,
            None,
            api_key,
            &url,
        ));
    }

    let value: Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{host} did not answer with JSON: {}",
            scrub_secrets(&clip(&text, 400), api_key)
        )
    })?;

    // Expect OpenAI-compatible format: { "data": [{ "id": "model-1" }, ...] }
    let models = value["data"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("unexpected models response format: missing 'data' array"))?
        .iter()
        .filter_map(|m| m["id"].as_str().map(|s| s.to_string()))
        .collect();

    Ok(models)
}

/// Fetch the models a configured provider offers, including any context limit
/// published in its catalogue response.
///
/// Each wire shape speaks its own dialect, so `/models` can show what the
/// provider actually serves instead of a catalogue baked into the binary. A
/// provider that does not implement `GET /models` is a normal failure here, not
/// a broken config: the caller keeps its offline catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderModel {
    pub id: String,
    pub context_window: Option<u32>,
    pub reasoning_efforts: Option<Vec<String>>,
}

pub fn deduplicate_provider_models(models: Vec<ProviderModel>) -> Vec<ProviderModel> {
    let mut unique = std::collections::BTreeMap::<String, ProviderModel>::new();
    for model in models {
        let entry = unique
            .entry(model.id.clone())
            .or_insert_with(|| ProviderModel {
                id: model.id.clone(),
                context_window: None,
                reasoning_efforts: None,
            });
        if entry.context_window.is_none() {
            entry.context_window = model.context_window;
        }
        if entry.reasoning_efforts.is_none() {
            entry.reasoning_efforts = model.reasoning_efforts;
        }
    }
    unique.into_values().collect()
}

pub fn fetch_provider_models(
    kind: Kind,
    base_url: &str,
    api_key: Option<&str>,
    models_endpoint: Option<&str>,
    allow_local_network: bool,
    provider_name: Option<&str>,
) -> Result<Vec<ProviderModel>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("memnoth/", env!("CARGO_PKG_VERSION")))
        .redirect(crate::net_guard::redirect_policy())
        .no_proxy()
        .build()
        .context("cannot build the HTTP client")?;

    // Explicit config wins; otherwise the preset's own catalogue path wins
    // (OpenCode serves `/v1/models` under an unversioned base), and only then
    // the wire-shape default. Anthropic's override is the fixed drift case.
    let preset = provider_name.and_then(memnoth_provider_registry::resolve_alias);
    let path = models_endpoint
        .or(preset.map(|entry| entry.models_endpoint))
        .unwrap_or(match kind {
            Kind::Anthropic => "/v1/models",
            _ => "/models",
        });
    let url = format!("{}{}", base_url.trim_end_matches('/'), path);

    crate::net_guard::validate_provider_url(&url, allow_local_network)
        .map_err(|error| anyhow::anyhow!("refusing the model request: {error}"))?;
    let mut request = client.get(&url);
    if let Some(key) = api_key.filter(|key| !key.trim().is_empty()) {
        request = match kind {
            Kind::Anthropic => request
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01"),
            _ => request.header("authorization", format!("Bearer {}", key)),
        };
    }

    let host = endpoint_host(&url);
    let response = request
        .send()
        .with_context(|| format!("cannot reach {host}"))?;
    let status = response.status();
    let text = response
        .text()
        .with_context(|| format!("cannot read the reply from {host}"))?;

    if !status.is_success() {
        return Err(provider_status_error(
            status.as_u16(),
            &text,
            kind,
            provider_name,
            api_key,
            &url,
        ));
    }

    let value: Value =
        serde_json::from_str(&text).with_context(|| format!("{host} did not answer with JSON"))?;
    let entries = value["data"]
        .as_array()
        .or_else(|| value["models"].as_array())
        .ok_or_else(|| anyhow::anyhow!("unexpected models response: no model array"))?;
    let models = entries
        .iter()
        .filter_map(|model| {
            let id = ["id", "name", "modelId"]
                .iter()
                .find_map(|key| model[*key].as_str())?;
            // A gateway may advertise a model it can only serve on a wire we
            // do not speak. Offering that id would produce a 404 on the first
            // turn, so it is filtered here and named nowhere in the UI.
            if !model_speaks_chat_completions(model)
                || memnoth_provider_registry::is_deprecated_model(id)
            {
                return None;
            }
            Some(ProviderModel {
                id: id.to_string(),
                context_window: provider_model_context_window(model),
                reasoning_efforts: provider_model_reasoning_efforts(model, id),
            })
        })
        .collect();
    Ok(models)
}

/// Whether a catalogue entry has a route this build can actually use.
///
/// An absent `supported_endpoints` field means the provider did not constrain
/// the model, so the OpenAI-compatible route stays available. A present field
/// is authority: entries that only list `/messages` or Google's
/// `generateContent` are excluded instead of being offered as broken rows.
pub(crate) fn model_speaks_chat_completions(model: &Value) -> bool {
    let Some(endpoints) = model["supported_endpoints"].as_array() else {
        return true;
    };
    endpoints.iter().any(|endpoint| {
        let text = endpoint.as_str().map(str::to_string).or_else(|| {
            ["path", "endpoint", "url", "name"]
                .iter()
                .find_map(|key| endpoint[key].as_str().map(str::to_string))
        });
        let Some(endpoint) = text else { return false };
        let endpoint = endpoint.trim().to_ascii_lowercase();
        // Only the Chat Completions wire this build speaks counts. A bare
        // `openai`/`responses` label or an Anthropic/Google route is not it.
        endpoint.contains("chat/completions")
            || endpoint.contains("chat_completion")
            || endpoint == "chat"
            || endpoint.ends_with("/chat")
    })
}

fn provider_model_reasoning_efforts(model: &Value, id: &str) -> Option<Vec<String>> {
    let candidates = [
        &model["reasoning_efforts"],
        &model["reasoning_effort_values"],
        &model["supported_reasoning_efforts"],
        &model["reasoning_effort_options"],
        &model["reasoning_effort_levels"],
        &model["reasoning"]["effort_levels"],
        &model["reasoning"]["efforts"],
        &model["reasoning"]["effort"]["enum"],
        &model["reasoning_effort"]["enum"],
    ];
    let declared = candidates.into_iter().find_map(|candidate| {
        let options = candidate.as_array()?;
        let values: Vec<String> = options
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|value| {
                !value.is_empty()
                    && value.len() <= 32
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            })
            .map(str::to_ascii_lowercase)
            .collect();
        (!values.is_empty()).then_some(values)
    });
    declared.or_else(|| {
        let supports_effort = model["supported_parameters"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .any(|parameter| {
                matches!(
                    parameter,
                    "reasoning_effort" | "reasoning.effort" | "output_config.effort"
                )
            });
        supports_effort
            .then(|| reasoning_efforts_for(Kind::OpenAi, id))
            .filter(|efforts| !efforts.is_empty())
    })
}

/// Read common context-limit fields from provider model-list responses.
/// OpenAI-compatible gateways use several spellings; providers that return
/// only ids leave this unset for the registry/config fallback.
fn provider_model_context_window(model: &Value) -> Option<u32> {
    let candidates = [
        &model["context_length"],
        &model["context_window"],
        &model["context_window_tokens"],
        &model["contextWindow"],
        &model["input_token_limit"],
        &model["inputTokenLimit"],
        &model["max_context_length"],
        &model["top_provider"]["context_length"],
        &model["architecture"]["context_length"],
        &model["limits"]["context_window"],
        &model["limits"]["context_length"],
    ];
    candidates.into_iter().find_map(|value| {
        let tokens = value
            .as_u64()
            .or_else(|| {
                let number = value.as_f64()?;
                (number.is_finite() && number > 0.0 && number.fract() == 0.0)
                    .then_some(number as u64)
            })
            .or_else(|| value.as_str()?.parse::<u64>().ok())?;
        (tokens > 0 && tokens <= u32::MAX as u64).then_some(tokens as u32)
    })
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange {
    /// Who said it.
    pub role: Role,
    /// What was said.
    pub text: String,
}

/// A completed turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The model's final text.
    pub text: String,
    /// Prompt tokens reported by the provider.
    pub input_tokens: u64,
    /// Input tokens reported for the final provider request in this turn.
    /// Unlike `input_tokens`, this is a window occupancy reading, not a sum
    /// across tool rounds.
    pub context_window_used: Option<u64>,
    /// Completion tokens reported by the provider.
    pub output_tokens: u64,
    /// Whether at least one provider response included input/output usage.
    pub input_usage_reported: bool,
    pub output_usage_reported: bool,
    /// Number of HTTP request attempts completed for this turn, including a
    /// non-streaming retry when a provider refuses the stream format.
    pub provider_requests: u32,
    /// Provider-reported token categories. `None` means the wire did not report it.
    pub reasoning_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    /// How many tool rounds it took (0 for an immediate answer).
    pub rounds: usize,
    /// The full system prompt text sent to the provider this turn.
    ///
    /// Stored so session replay can reproduce the same prompt bytes:
    /// two turns with the same prefix + tail produce identical prompts.
    pub prompt: String,
    /// Identity of the cacheable prefix this turn sent. Two turns of one
    /// session share it; a project change moves it.
    pub prefix_hash: u64,
    /// Tokens the assembler admitted into the prompt, from its receipt.
    pub context_tokens: usize,
    /// Per-layer token accounting (Global, Project, Session, Turn).
    pub layer_tokens: [usize; 4],
    /// How many pieces survived the budget.
    pub pieces: usize,
    /// Pieces the budget refused, with the reason each was refused.
    pub dropped: Vec<(&'static str, DropReason)>,
    /// Compaction loss records captured while preparing this turn's history
    /// (empty when nothing left the history). Carried here the same way
    /// assembly drops ride on `dropped`; the caller settling the turn writes
    /// them into the session file (see [`crate::compaction_loss`]).
    pub compaction_losses: Vec<CompactionLossRecord>,
    /// The final reply ended because the provider's token budget ran out.
    /// Rendered as a quiet line beside the usage stats, never inside the text.
    pub truncated: bool,
}

impl Answer {
    /// Accounting for the session file.
    pub fn usage(&self) -> (u64, u64) {
        (self.input_tokens, self.output_tokens)
    }

    /// Compaction loss records captured for this turn, in order.
    pub fn compaction_losses(&self) -> &[CompactionLossRecord] {
        &self.compaction_losses
    }
}

fn add_reported(total: &mut Option<u64>, value: Option<u64>) {
    if let Some(value) = value {
        *total = Some(total.unwrap_or(0).saturating_add(value));
    }
}

/// Whether a `run_command` result starts with the shell framing and reports a
/// non-zero exit code. A failing command is an application error the turn can
/// recover from, not a successful tool call.
#[cfg(test)]
fn run_command_failed(output: &str) -> bool {
    let mut lines = output.lines();
    if !lines.next().is_some_and(|line| line.starts_with("$ ")) {
        return false;
    }
    lines
        .next()
        .and_then(|line| line.strip_prefix("exit "))
        .and_then(|code| code.trim().parse::<i32>().ok())
        .is_some_and(|code| code != 0)
}

/// The one recoverable failure the turn is currently working through.
///
/// A failure stays open until a later call to the same tool succeeds. While it
/// is open the loop keeps the extra recovery rounds and sends a recovery
/// instruction instead of the stop-and-answer nudge.
#[derive(Debug, Default)]
struct RecoveryState {
    failing_tool: Option<String>,
}

impl RecoveryState {
    fn note_failure(&mut self, tool: &str) {
        self.failing_tool = Some(tool.to_string());
    }

    fn note_success(&mut self, tool: &str) {
        if self.failing_tool.as_deref() == Some(tool) {
            self.failing_tool = None;
        }
    }

    fn active(&self) -> bool {
        self.failing_tool.is_some()
    }
}

/// A stable signature for one tool call: name plus arguments with object keys
/// sorted, so the same request spelled in a different key order is one call.
///
/// This is what the repeated-failure guard compares. A path is never expanded
/// or guessed here; two different paths are two different calls.
fn call_signature(name: &str, input: &Value) -> String {
    fn canonical(value: &Value) -> String {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map.iter().collect();
                entries.sort_by(|left, right| left.0.cmp(right.0));
                let body = entries
                    .into_iter()
                    .map(|(key, value)| format!("{key}:{}", canonical(value)))
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{{{body}}}")
            }
            Value::Array(items) => format!(
                "[{}]",
                items.iter().map(canonical).collect::<Vec<_>>().join(",")
            ),
            other => other.to_string(),
        }
    }
    format!("{name}:{}", canonical(input))
}

/// Tracks failed tool calls inside one turn so a loop cannot burn every round.
///
/// A call counts as failed when the tool returns `Err`, and also when
/// `run_command` returns `Ok` with a non-zero exit code. Three failures of the
/// same tool while no tool call succeeds remove that tool from the wire for the
/// rest of the turn, even when the model changes the arguments each time.
struct FailureGuard {
    last: Option<(String, String)>,
    repeat_streak: usize,
    tool_failures: BTreeMap<String, usize>,
}

impl FailureGuard {
    fn new() -> Self {
        Self {
            last: None,
            repeat_streak: 0,
            tool_failures: BTreeMap::new(),
        }
    }

    fn succeeded(&mut self) {
        self.last = None;
        self.repeat_streak = 0;
        self.tool_failures.clear();
    }

    fn failed(&mut self, name: &str, signature: String, error: &str) -> (Option<String>, bool) {
        let repeats = self
            .last
            .as_ref()
            .is_some_and(|(seen, old)| seen == &signature && old == error);
        self.repeat_streak = if repeats { self.repeat_streak + 1 } else { 1 };
        self.last = Some((signature, error.to_string()));
        let count = self.tool_failures.entry(name.to_string()).or_insert(0);
        *count += 1;
        let count = *count;
        let note = if self.repeat_streak == 2 {
            Some(
                "That call failed twice with the same error. Do not repeat it. \
                 Use a different tool or answer with the evidence you have."
                    .to_string(),
            )
        } else if count == 2 {
            Some(format!(
                "`{name}` failed twice in a row. Diagnose the error and do not retry the \
                 same approach. Try at most one different tool or command, then answer \
                 with what you could verify."
            ))
        } else {
            None
        };
        (note, count >= 3)
    }
}

/// One failed call's model-visible result, kept so an identical retry does not
/// re-run the tool.
#[derive(Debug, Clone)]
struct CachedToolFailure {
    output: String,
    error: String,
}

/// Per-turn memo of exact tool calls, keyed by [`call_signature`].
///
/// Two kinds of repetition are pointless inside one turn:
///
/// * A successful read-only call whose identical arguments are asked for again
///   while no state-changing tool has run since returns the memoized output
///   instead of reading/searching the same thing twice.
/// * A failed call (including a non-zero `run_command`) whose identical
///   arguments are asked for again while no state-changing tool has run since
///   returns the cached error instead of replaying a call known to fail.
///
/// Any call outside the read-only set invalidates both maps before it runs,
/// because it may have changed files, the code graph, the vault or a service.
/// A successful call also clears its own cached failure, so a fixed command is
/// never blocked by an old error.
#[derive(Debug, Default)]
struct ToolCallCache {
    readonly_results: BTreeMap<String, String>,
    failures: BTreeMap<String, CachedToolFailure>,
    /// Background-job revision when the current entries were observed. A
    /// change means a run started or ended since the observation.
    jobs_revision: u64,
}

impl ToolCallCache {
    fn contains(&self, signature: &str) -> bool {
        self.readonly_results.contains_key(signature) || self.failures.contains_key(signature)
    }

    fn result(&self, signature: &str) -> Option<&str> {
        self.readonly_results.get(signature).map(String::as_str)
    }

    fn failure(&self, signature: &str) -> Option<&CachedToolFailure> {
        self.failures.get(signature)
    }

    fn remember_result(&mut self, signature: String, output: String) {
        self.readonly_results.insert(signature, output);
    }

    fn remember_failure(&mut self, signature: String, output: String, error: String) {
        self.failures
            .insert(signature, CachedToolFailure { output, error });
    }

    fn clear_failure(&mut self, signature: &str) {
        self.failures.remove(signature);
    }

    fn invalidate(&mut self) {
        self.readonly_results.clear();
        self.failures.clear();
    }

    /// Drop memoized entries while a background run is live or after its
    /// lifecycle changed since they were saved. Returns true when entries can
    /// still be served.
    fn sync_jobs(&mut self, has_live_jobs: bool, jobs_revision: u64) -> bool {
        if has_live_jobs || self.jobs_revision != jobs_revision {
            self.invalidate();
            self.jobs_revision = jobs_revision;
            false
        } else {
            true
        }
    }
}

fn note_tool_failure(
    guard: &mut FailureGuard,
    notes: &mut Vec<String>,
    conversation: &mut Conversation,
    name: &str,
    input: &Value,
    error: &str,
) {
    let signature = call_signature(name, input);
    let (note, block) = guard.failed(name, signature, error);
    if let Some(note) = note {
        notes.push(note);
    }
    if block && conversation.block_tool(name) {
        notes.push(format!(
            "`{name}` has failed three times in a row and is no longer offered \
             this turn. Do not ask for it again; answer from the evidence you \
             have."
        ));
    }
}

/// A tool call that returned `Ok` can still report a failed shell command:
/// `run_command` returns the captured output with `exit <code>` in its header,
/// and a non-zero code is a failure for the repeated-call guard.
fn tool_output_failure(name: &str, output: &str) -> Option<String> {
    if name != "run_command" {
        return None;
    }
    let header = output.split("\n--stdout--").next().unwrap_or(output);
    let header = header.split("\n--stderr--").next().unwrap_or(header);
    let (_, tail) = header.rsplit_once("\nexit ")?;
    let code: i32 = tail.lines().next()?.trim().parse().ok()?;
    if code == 0 {
        return None;
    }
    let detail = output
        .split_once("--stderr--\n")
        .and_then(|(_, stderr)| stderr.lines().next())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .unwrap_or("no stderr");
    Some(format!("exit {code}: {detail}"))
}

/// The shared cancellation flag for one turn: `memnoth-agent`'s own scoped
/// token, threaded through the turn loop, the stream reader and the toolbox.
///
/// Cloning shares the flag: the host cancels from its own thread, and the
/// turn checks it before a request is sent, per streamed chunk, before each
/// tool dispatch, and in the toolbox before a tool runs. Cancellation is
/// checked at those boundaries only — never mid-tool, because a tool already
/// in flight finishes and reports — and a cancelled turn is an error, never
/// a partial answer persisted as final. The TUI wires its Esc/`/stop`
/// gesture to this token; until it does, a turn runs with a fresh token
/// nobody cancels, exactly as it did before the token existed.
pub type CancelToken = memnoth_agent::CancelToken;

/// Give event consumers a stable identity even when a compatible provider
/// omitted its own call ID. The model response still uses the provider ID.
fn lifecycle_call_id(call_id: &str, round: usize, call_index: usize) -> String {
    if call_id.is_empty() {
        format!("missing-{round}-{call_index}")
    } else {
        call_id.to_string()
    }
}

/// One-line rendering of a provider and its mode for logs and status lines.
///
/// The shape is always `provider <name> mode=<mode>`, so a consumer can split
/// on the fixed label without guessing. A blank field (empty or whitespace) is
/// spelled `none` rather than left as an empty slot: an unnamed provider or an
/// unchosen mode is a real state, and printing it keeps the line unambiguous.
/// Pure: no config, no environment, no I/O.
pub fn render_provider_mode_text(name: &str, mode: &str) -> String {
    let name = name.trim();
    let mode = mode.trim();
    format!(
        "provider {} mode={}",
        if name.is_empty() { "none" } else { name },
        if mode.is_empty() { "none" } else { mode },
    )
}

/// Coerce one tool call's arguments into the object every tool expects.
///
/// Returns `(input, malformed)`. An object passes through; `null` becomes
/// `{}`; any other *valid* JSON value is wrapped as `{"value": …}` so the
/// tool's own argument validation refuses it by name. A string that does not
/// parse is `malformed`: the caller must not dispatch it (see
/// [`Call::malformed`]), because executing a guessed prefix of a call is how
/// a truncated reply becomes a real change.
fn coerce_tool_input(value: &Value) -> (Value, bool) {
    match value {
        Value::Object(_) => (value.clone(), false),
        Value::Null => (json!({}), false),
        Value::String(raw) => {
            if raw.trim().is_empty() {
                return (json!({}), false);
            }
            match serde_json::from_str::<Value>(raw) {
                Ok(object @ Value::Object(_)) => (object, false),
                Ok(Value::Null) => (json!({}), false),
                Ok(other) => (json!({ "value": other }), false),
                Err(_) => (json!({}), true),
            }
        }
        other => (json!({ "value": other.clone() }), false),
    }
}

/// The tools a turn may call. Implemented once, over the CLI's own dispatcher.
pub trait Tools {
    /// Run one tool and return the text the model should see.
    fn call(&mut self, name: &str, input: &Value) -> Result<String>;

    /// Retrieve any write receipts generated during tool calls.
    /// Called after a turn completes to persist file edits to the session.
    fn take_writes(&mut self) -> Vec<memnoth_session::WriteReceipt> {
        Vec::new()
    }

    /// Retrieve approval decisions made during tool calls.
    ///
    /// A write whose consent is not recorded is a write nobody can audit, so
    /// the decision travels beside the write it authorised.
    fn take_approvals(&mut self) -> Vec<memnoth_session::ApprovalRecord> {
        Vec::new()
    }

    /// Whether this call may join a parallel batch with other read-only calls.
    /// Default implementations stay serial so a custom toolbox never gains
    /// concurrency it did not opt into.
    fn can_parallel_call(&self, _name: &str, _input: &Value) -> bool {
        false
    }

    /// Run a batch of calls that [`Tools::can_parallel_call`] accepted. Returns
    /// `None` when the implementation cannot parallelise this batch and the
    /// caller should fall back to serial dispatch.
    fn call_parallel_batch(&mut self, _calls: &[(String, Value)]) -> Option<Vec<Result<String>>> {
        None
    }

    /// Bind the turn's resolved provider settings before the tool loop starts.
    ///
    /// A toolbox that can spawn delegated children uses this to give them the
    /// same provider/model/endpoint the parent turn is using, instead of
    /// reloading a stale startup config.
    fn bind_settings(&mut self, _settings: &Settings) {}

    /// `(has_live_jobs, jobs_revision)` for the session's background runs.
    /// The turn memo drops itself while a run is live or after one changes.
    fn background_jobs_state(&self) -> (bool, u64) {
        (false, 0)
    }
}
/// How the policy layer classified a confirmable call before consent.
///
/// Only `run_command` is classified today, by the sandbox rules engine
/// (`Allow` or `Ask`; a `Deny` never reaches the approver). Every other
/// gated tool carries `Allow` — not a rules verdict, just the absence of
/// one — so the mode matrix keeps deciding those exactly as before. `Ask`
/// is a floor the mode matrix cannot waive where the mode permits the
/// operation at all: an `Ask`-classified call reaches the screen in
/// Build/Debug even though `Allow`-classified local writes run receipted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApprovalClassification {
    /// May run unasked where the mode allows local operations unasked.
    #[default]
    Allow,
    /// The rules engine asked. Reaches the screen regardless of autonomy
    /// in any mode that permits local operations; read-only modes still
    /// refuse the operation itself without a prompt.
    Ask,
}

impl ApprovalClassification {
    /// Whether this classification must reach a person rather than being
    /// waived by mode or autonomy (subject to the mode permitting the
    /// operation at all — see `Mode::must_prompt_for_local_op`).
    pub fn forces_prompt(self) -> bool {
        matches!(self, Self::Ask)
    }
}

/// A change the model wants to make, shown to the person before it happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    /// The tool that asked.
    pub tool: &'static str,
    /// One line: what, and where.
    pub title: String,
    /// What will change, in words a person can judge without reading code.
    pub body: String,
    /// How the policy layer classified the call, when it classified it.
    pub classification: ApprovalClassification,
}

/// How a tool asks for permission.
///
/// Implemented by the session, which has a screen and a keyboard. A caller
/// without one supplies no approver — and then every write is refused rather
/// than performed silently, because "no one could be asked" is not consent.
/// One choice a question offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionOption {
    pub label: String,
    /// The trade-off, in one line. Never a restatement of the label.
    pub description: String,
    /// The model's own preference, shown so the person is not made to re-derive
    /// an opinion the model already holds.
    pub recommended: bool,
}

/// One question, with the answers it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// A two-word chip: `Scope`, `Format`.
    pub header: String,
    pub question: String,
    pub options: Vec<QuestionOption>,
    /// Whether several options may be picked at once.
    pub multi_select: bool,
}

/// A set of questions the agent needs answered before it can continue.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuestionRequest {
    pub questions: Vec<Question>,
}

/// The person's answers, in question order. An empty string means skipped.
pub type Answers = Vec<String>;

/// Something that can show questions to the person and come back with answers.
///
/// `None` means nobody could be asked: a headless session, a script. That is a
/// refusal, not a default answer — the agent must then state its assumptions
/// instead of inventing a preference and calling it the person's.
pub trait Questioner {
    fn ask(&mut self, request: &QuestionRequest) -> Option<Answers>;
}

/// The shape a tool call must have to be a question set.
///
/// Validated here rather than in the overlay: a model that sends one option, or
/// six questions, gets a message it can act on instead of a card that cannot be
/// answered.
pub fn parse_questions(input: &Value) -> Result<QuestionRequest> {
    let Some(items) = input.get("questions").and_then(Value::as_array) else {
        bail!("ask_user needs a `questions` array of one to four questions");
    };
    if items.is_empty() || items.len() > 4 {
        bail!(
            "ask_user takes one to four questions; this call had {} — ask the most important ones",
            items.len()
        );
    }
    let mut questions = Vec::new();
    for (at, item) in items.iter().enumerate() {
        let question = item["question"].as_str().unwrap_or("").trim().to_string();
        if question.is_empty() {
            bail!("question {} has no text", at + 1);
        }
        let header = item["header"]
            .as_str()
            .map(str::trim)
            .filter(|header| !header.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("Q{}", at + 1));
        let Some(options) = item.get("options").and_then(Value::as_array) else {
            bail!(
                "question {} needs an `options` array; a question with no choices is prose, not a choice",
                at + 1
            )
        };
        if options.len() < 2 || options.len() > 6 {
            bail!(
                "question {} offers {} option(s); give two to six",
                at + 1,
                options.len()
            );
        }
        let mut parsed = Vec::new();
        for option in options {
            let label = option["label"].as_str().unwrap_or("").trim().to_string();
            if label.is_empty() {
                bail!(
                    "question {} has an option with no label; options must be objects like {{\"label\": \"Yes\", \"description\": \"trade-off\" }}, not bare strings",
                    at + 1
                );
            }
            parsed.push(QuestionOption {
                label,
                description: option["description"]
                    .as_str()
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                recommended: option["recommended"].as_bool().unwrap_or(false),
            });
        }
        questions.push(Question {
            header,
            question,
            options: parsed,
            multi_select: item["multi_select"].as_bool().unwrap_or(false),
        });
    }
    Ok(QuestionRequest { questions })
}

pub trait Approver {
    /// `true` to perform the change, `false` to refuse it.
    fn approve(&mut self, request: &ApprovalRequest) -> bool;

    /// The standing rule behind this decision, when no person answered.
    ///
    /// A mode that auto-approves local writes is a rule, not a person's yes;
    /// recording it keeps the audit row honest. `None` means a screen answer.
    fn decision_rule(&self) -> Option<&'static str> {
        None
    }

    /// Why a refusal came from a rule rather than from the person.
    ///
    /// The model is told this instead of a generic "the user declined", so it
    /// can switch modes rather than retry the same write.
    fn refusal_reason(&self) -> Option<String> {
        None
    }
}

/// Tools gated by consent: local writes and external/egress calls (web and
/// MCP) ask first in the tool layer, subject to the mode/autonomy matrix the
/// approver applies. The permissions screen reads this as its "asks first"
/// column, so web egress must be listed here to be shown honestly.
pub fn requires_approval(name: &str) -> bool {
    matches!(
        name,
        "vault_remember"
            | "edit_file"
            | "write_file"
            | "create_dir"
            | "run_command"
            | "start_run"
            | "run_control"
            | "mcp_add"
            | "mcp_call"
            | "mcp_host_control"
            | "web_search"
            | "web_fetch"
    )
}

/// Lifecycle of a child the main agent delegated to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentKind {
    /// The child exists and its plan is about to run.
    Started,
    /// The child reached a step worth naming.
    Progress,
    /// The child finished and returned a result.
    Returned,
    /// The child stopped with an error.
    Failed,
}

/// What one child spent. `estimated` is true when the provider returned no
/// usage receipt, so the Deck can say `~` instead of inventing precision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubagentUsage {
    pub tokens: u64,
    pub usd: f64,
    pub turns: u32,
    pub tool_calls: u32,
    pub estimated: bool,
}

/// What one completed delegated run produced, shared by the in-session model
/// tool and the headless `mn delegate` verb.
#[derive(Debug, Clone)]
pub(crate) struct DelegateOutcome {
    pub run_id: String,
    pub name: String,
    pub task: String,
    pub text: String,
    pub usage: SubagentUsage,
    pub tool_calls: u32,
    pub log_path: PathBuf,
    pub model: String,
    pub provider: String,
    /// Changes the child made in its own worktree, captured before cleanup.
    pub worktree_diff: Option<String>,
}

/// One child event sent to the host so the Deck and the transcript can show
/// the same run the model is waiting on.
#[derive(Debug, Clone)]
pub struct SubagentEvent {
    pub run_id: String,
    pub name: String,
    pub task: String,
    pub kind: SubagentKind,
    /// A step name while running, or the returned/failure line when settled.
    pub detail: String,
    /// Measured or estimated spend; `None` until the child reports.
    pub usage: Option<SubagentUsage>,
    /// Recorded at the event boundary; the Deck derives active time from it.
    pub at_ms: i64,
}

/// Called for every delegated child event. A host without a screen can leave
/// it unset; the run still completes, it is just not displayed.
type SubagentObserver<'a> = Box<dyn FnMut(SubagentEvent) + Send + 'a>;

/// How long a discovered tool list is trusted before `mcp_list` re-reads it.
const MCP_LIST_TTL: Duration = Duration::from_secs(60);
/// Character budget for one `mcp_list` result, before the caller is told how
/// to narrow the view by server.
const MCP_LIST_MAX_CHARS: usize = 4000;

/// Whether a server's tools need re-reading. Pure so the TTL and the
/// error-triggered retry are pinned without a real server.
fn should_refresh_mcp(last: Option<Instant>, now: Instant) -> bool {
    match last {
        None => true,
        Some(at) => now.saturating_duration_since(at) >= MCP_LIST_TTL,
    }
}

/// Whether `root`'s project config may activate, judged from the root
/// alone: a persisted trust grant on this machine. `--trust-folder` cannot
/// be seen from a bare path, so surfaces that hold an [`AppContext`] use
/// [`ctx_activatable`] and this stays the fail-closed fallback.
fn root_activatable(root: &Path) -> bool {
    crate::trust::is_trusted(root)
}

/// [`root_activatable`] with the invocation's one-run `--trust-folder`
/// escape included. Either source of trust activates; neither means the
/// folder was entered restricted (or never trusted) and its hooks, specs
/// and policy stay inert.
fn ctx_activatable(ctx: &crate::context::AppContext) -> bool {
    ctx.trust_folder || crate::trust::is_trusted(&ctx.root)
}

type McpPooledClient = Arc<Mutex<(String, memnoth_mcp_client::Client)>>;
type McpClientPool = Arc<Mutex<std::collections::BTreeMap<String, McpPooledClient>>>;

/// One shared MCP client pool per Memnoth home. A TUI session builds a fresh
/// Toolbox each turn; reusing the pool keeps MCP servers alive and initialized
/// across turns instead of respawning them. Config fingerprints still replace
/// a stale connection when a server entry changes.
fn shared_mcp_pool(home: &Path) -> McpClientPool {
    static POOLS: std::sync::OnceLock<Mutex<std::collections::BTreeMap<PathBuf, McpClientPool>>> =
        std::sync::OnceLock::new();
    let homes = POOLS.get_or_init(|| Mutex::new(std::collections::BTreeMap::new()));
    let mut homes = homes.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        homes
            .entry(home.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(std::collections::BTreeMap::new()))),
    )
}

/// Read-only tools that are safe to run concurrently when the model asks for
/// several in one round. Shell, MCP, web, edits, vault writes and run control
/// stay serial: they either need an approval card or mutate shared state.
fn is_parallel_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "read_file"
            | "search_text"
            | "get_diagnostics"
            | "kg_search"
            | "kg_impact"
            | "kg_explore"
            | "kg_callers"
            | "kg_callees"
            | "kg_def"
            | "kg_refs"
            | "kg_status"
            | "vault_recall"
            | "vault_history"
            | "vault_asof"
            | "vault_contradictions"
    )
}

/// Snapshot of the toolbox fields a worker needs to build its own independent
/// runner on a scoped thread. It deliberately excludes the interactive
/// approver/questioner and collected receipts, so the parent toolbox never
/// needs to cross a thread boundary (and never needs to be `Sync`).
struct ParallelConfig<'a> {
    ctx: &'a crate::context::AppContext,
    root_override: Option<PathBuf>,
    hooks: Vec<HookCommand>,
    hooks_error: Option<String>,
    activatable: bool,
    mode: crate::mode::Mode,
    autonomy: crate::mode::Autonomy,
    cancel: Option<CancelToken>,
    settings: Option<Settings>,
    jobs: crate::tui::jobs::JobsHandle,
    observer: Option<Arc<Mutex<SubagentObserver<'a>>>>,
    mcp_clients: McpClientPool,
    turn_id: Option<usize>,
}

/// The vault, the code graph and the workspace, as the model sees them.
pub struct Toolbox<'a> {
    ctx: &'a crate::context::AppContext,
    /// Workspace root this runner acts in when it differs from `ctx.root`,
    /// such as a delegated child with `isolation: worktree`.
    root_override: Option<PathBuf>,
    approver: Option<Box<dyn Approver + 'a>>,
    /// Write receipts collected during this turn.
    writes: Vec<WriteReceipt>,
    /// Approval decisions collected during this turn.
    approvals: Vec<memnoth_session::ApprovalRecord>,
    /// Current turn index for correlating writes with receipts.
    turn_id: Option<usize>,
    /// Shell hooks from `.memnoth/hooks.toml`, fired at the tool boundary.
    hooks: Vec<HookCommand>,
    /// Why the hook file could not be read, kept so the first tool call refuses
    /// loudly instead of running with the policy silently switched off.
    hooks_error: Option<String>,
    /// Host-side mirror of the delegated children this turn creates. Shared so
    /// a running child can report each tool call while it still holds the
    /// toolbox.
    subagent_observer: Option<Arc<Mutex<SubagentObserver<'a>>>>,
    /// Live MCP clients for this turn, keyed by server name, with the config
    /// fingerprint they were opened for.
    ///
    /// A call used to connect, handshake and spawn a process for every single
    /// `tools/call`, so `mcp_list` followed by one call paid the startup twice
    /// and a stateful server was cold on every turn. The connection is dropped
    /// — and the child process killed — when the turn's toolbox is dropped, or
    /// when the server's config entry changes underneath it.
    /// Session-level MCP client pool keyed by home and server name, with the
    /// config fingerprint each connection was opened for. Reused across turns.
    mcp_clients: McpClientPool,
    /// When each server's tool list was last re-read. A connection caches its
    /// list for its lifetime, which is correct for a session but wrong for a
    /// long-running TUI: a server upgraded between turns would otherwise stay
    /// frozen for the life of the process.
    mcp_refreshed_at: BTreeMap<String, Instant>,
    /// Servers whose last `tools/list` failed. The next read retries even if
    /// the TTL has not elapsed: a transient failure must not freeze the list.
    mcp_failed: BTreeSet<String>,
    /// What this turn is for. The mode gates the tool itself, so a refusal
    /// reads as the mode's rule rather than as a person's mood.
    mode: crate::mode::Mode,
    /// How much runs unasked. The approver is built from this.
    autonomy: crate::mode::Autonomy,
    /// Whether this turn has already seen a command fail. Debug mode refuses a
    /// fix before a reproduction, and this is the only evidence of one.
    debug_reproduced: bool,
    /// How the turn asks the person a structured question, when it can.
    questioner: Option<Box<dyn Questioner + 'a>>,
    /// Whether this root's project config may activate at all: the folder is
    /// trusted (persisted grant) or this run carries `--trust-folder`. An
    /// untrusted root entered restricted activates nothing — no project
    /// hooks, no project agent specs, no project policy — because reading
    /// those files is exactly what trust gates (SECURITY C1).
    activatable: bool,
    /// Shared cancellation flag for the turn, when the host supplied one.
    cancel: Option<CancelToken>,
    /// The host's resolved provider settings for this turn, when it supplied
    /// them. A delegated child inherits these instead of reloading the startup
    /// config, so a provider/model switch in the session reaches its children
    /// and the child sees the same endpoint, environment and credentials as
    /// the parent.
    settings: Option<Settings>,
    /// Shared session runs. The TUI passes its own handle so a server started
    /// by `start_run` appears in the Work deck and can be stopped there.
    jobs: crate::tui::jobs::JobsHandle,
}
impl<'a> Toolbox<'a> {
    /// Bind the tools to this invocation's workspace and vault.
    pub fn new(ctx: &'a crate::context::AppContext) -> Self {
        let activatable = ctx_activatable(ctx);
        // Project hooks are shell commands from the folder being opened:
        // loading (let alone running) them for an untrusted root is the
        // code-execution path restricted entry exists to close.
        let (hooks, hooks_error) = if activatable {
            load_hooks(&ctx.root)
        } else {
            (Vec::new(), None)
        };
        Self {
            ctx,
            root_override: None,
            approver: None,
            writes: Vec::new(),
            approvals: Vec::new(),
            turn_id: None,
            hooks,
            hooks_error,
            subagent_observer: None,
            mcp_clients: shared_mcp_pool(&ctx.home),
            mcp_refreshed_at: BTreeMap::new(),
            mcp_failed: BTreeSet::new(),
            mode: crate::mode::Mode::default(),
            autonomy: crate::mode::Autonomy::default(),
            debug_reproduced: false,
            questioner: None,
            activatable,
            cancel: None,
            settings: None,
            jobs: Arc::new(Mutex::new(crate::tui::jobs::Jobs::new())),
        }
    }

    /// The workspace root this runner acts in. A worktree child gets its own
    /// checkout; every other run uses the session root.
    fn workspace_root(&self) -> &Path {
        self.root_override.as_deref().unwrap_or(&self.ctx.root)
    }

    /// A context view rooted at the worktree, when this runner is scoped. The
    /// vault, home, sessions and config stay shared; only workspace paths and
    /// the derived graph move with the child.
    fn workspace_ctx(&self) -> Option<crate::context::AppContext> {
        self.root_override.as_ref().map(|root| {
            let mut ctx = self.ctx.clone();
            ctx.root = root.clone();
            ctx.previous_root = None;
            ctx.added_roots.clear();
            ctx.graph_path = root.join(".memnoth").join("graph.db");
            ctx
        })
    }

    /// Share the session's run registry with this turn.
    pub fn with_jobs(mut self, jobs: crate::tui::jobs::JobsHandle) -> Self {
        self.jobs = jobs;
        self
    }

    /// Copy the thread-safe slice of this toolbox needed to build an
    /// independent runner on a scoped worker thread.
    fn parallel_config(&self) -> ParallelConfig<'a> {
        ParallelConfig {
            ctx: self.ctx,
            root_override: self.root_override.clone(),
            hooks: self.hooks.clone(),
            hooks_error: self.hooks_error.clone(),
            activatable: self.activatable,
            mode: self.mode,
            autonomy: self.autonomy,
            cancel: self.cancel.clone(),
            settings: self.settings.clone(),
            jobs: Arc::clone(&self.jobs),
            observer: self.subagent_observer.clone(),
            mcp_clients: Arc::clone(&self.mcp_clients),
            turn_id: self.turn_id,
        }
    }

    /// Build an independent runner for one parallel call. It has no approver
    /// or questioner because only calls that cannot ask have been admitted.
    fn from_parallel(cfg: &ParallelConfig<'a>) -> Self {
        let mut runner = Self::new(cfg.ctx);
        runner.root_override = cfg.root_override.clone();
        runner.hooks = cfg.hooks.clone();
        runner.hooks_error = cfg.hooks_error.clone();
        runner.activatable = cfg.activatable;
        runner.mode = cfg.mode;
        runner.autonomy = cfg.autonomy;
        runner.cancel = cfg.cancel.clone();
        runner.settings = cfg.settings.clone();
        runner.jobs = Arc::clone(&cfg.jobs);
        runner.subagent_observer = cfg.observer.clone();
        runner.mcp_clients = Arc::clone(&cfg.mcp_clients);
        runner.turn_id = cfg.turn_id;
        runner
    }

    /// Whether this exact call can join a parallel read-only/delegate batch.
    fn can_run_parallel(&self, name: &str, input: &Value) -> bool {
        if self.check_cancelled().is_err() || self.hooks_error.is_some() {
            return false;
        }
        if name == "delegate" {
            let Some(spec_name) = ["name", "agent", "subagent", "role", "agent_name"]
                .iter()
                .find_map(|key| input.get(*key).and_then(Value::as_str))
            else {
                return false;
            };
            let Ok(spec) = self.resolve_delegate_spec(spec_name) else {
                return false;
            };
            let has_task = ["task", "prompt", "assignment", "instruction", "message"]
                .iter()
                .any(|key| {
                    input
                        .get(*key)
                        .and_then(Value::as_str)
                        .is_some_and(|task| !task.trim().is_empty())
                });
            if spec.isolation != memnoth_agent::Isolation::Readonly || !has_task {
                return false;
            }
            let (allowed, mcp, _, _) = Self::delegate_tools(Some(&spec));
            if !mcp.is_empty() {
                return false;
            }
            if allowed.iter().any(|tool| {
                matches!(
                    tool.as_str(),
                    "edit_file"
                        | "write_file"
                        | "create_dir"
                        | "run_command"
                        | "start_run"
                        | "run_control"
                        | "mcp_call"
                        | "mcp_list"
                        | "mcp_add"
                        | "mcp_hosts"
                        | "mcp_host_control"
                        | "web_search"
                        | "web_fetch"
                        | "vault_remember"
                        | "ask_user"
                        | "delegate"
                        | "kg_index"
                )
            }) {
                return false;
            }
            // KG readers auto-index a missing graph, which is a write. Keep
            // those serial unless the graph already exists.
            !allowed.iter().any(|tool| {
                tool.starts_with("kg_") && tool != "kg_status" && !self.ctx.graph_path.is_file()
            })
        } else if is_parallel_read_only_tool(name) {
            if requires_approval(name) || self.denied(name).is_some() {
                return false;
            }
            if name.starts_with("kg_") && name != "kg_status" && !self.ctx.graph_path.is_file() {
                return false;
            }
            true
        } else {
            false
        }
    }

    /// Whether this toolbox's root may activate project config (hooks,
    /// specs, policy). See the `activatable` field.
    pub fn activatable(&self) -> bool {
        self.activatable
    }

    /// Override the activation decision, for a host that entered the folder
    /// restricted after this toolbox was built (e.g. a `/cd` move). Hooks
    /// already loaded are dropped when activation is turned off.
    pub fn with_activatable(mut self, activatable: bool) -> Self {
        self.activatable = activatable;
        if !activatable {
            self.hooks.clear();
            self.hooks_error = None;
        }
        self
    }

    /// Give this turn a shared cancellation flag. A cancelled toolbox
    /// refuses every further tool call before it runs.
    pub fn with_cancel_token(mut self, cancel: CancelToken) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Refuse work once the host has cancelled the turn.
    fn check_cancelled(&self) -> Result<()> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
        {
            bail!("cancelled; the tool call was not run and nothing was changed by it");
        }
        Ok(())
    }

    /// Give the toolbox a way to ask structured questions.
    pub fn with_questioner(mut self, questioner: Box<dyn Questioner + 'a>) -> Self {
        self.questioner = Some(questioner);
        self
    }

    /// Bind the turn's mode and autonomy.
    pub fn with_mode(mut self, mode: crate::mode::Mode, autonomy: crate::mode::Autonomy) -> Self {
        self.mode = mode;
        self.autonomy = autonomy;
        self
    }

    /// Report delegated child lifecycle to the host that owns the Deck.
    pub fn with_subagent_observer(mut self, observer: SubagentObserver<'a>) -> Self {
        self.subagent_observer = Some(Arc::new(Mutex::new(observer)));
        self
    }

    fn observe_subagent(&mut self, event: SubagentEvent) {
        if let Some(observer) = self.subagent_observer.as_ref()
            && let Ok(mut observer) = observer.lock()
        {
            observer(event);
        }
    }

    /// Give the toolbox a way to ask the person before a write.
    pub fn with_approver(mut self, approver: Box<dyn Approver + 'a>) -> Self {
        self.approver = Some(approver);
        self
    }

    /// Set the current turn index for correlating writes with receipts.
    pub fn with_turn_id(mut self, turn_id: usize) -> Self {
        self.turn_id = Some(turn_id);
        self
    }

    /// Ask, and turn a refusal into an error the model can read and respect.
    ///
    /// Every outcome is recorded, including the refusal: "nothing was written"
    /// and "the agent never asked" are different facts, and only one of them is
    /// visible from the file system afterwards.
    fn confirm(&mut self, request: &ApprovalRequest) -> Result<()> {
        let Some(approver) = self.approver.as_mut() else {
            // No approver is a refusal by policy, not by absence of evidence.
            self.approvals.push(self.approval_record(
                request,
                false,
                "no-approver",
                &approver_identity(),
            ));
            bail!(
                "this change needs the user's confirmation, and this session has no one to ask, \
                 so nothing was written"
            );
        };
        let approved = approver.approve(request);
        let rule = approver.decision_rule();
        let reason = approver.refusal_reason();
        let actor = rule
            .map(|name| name.to_string())
            .unwrap_or_else(approver_identity);
        self.approvals.push(self.approval_record(
            request,
            approved,
            rule.unwrap_or("user"),
            &actor,
        ));
        if approved {
            return Ok(());
        }
        if let Some(reason) = reason.filter(|reason| !reason.trim().is_empty()) {
            bail!("{reason}");
        }
        bail!(
            "the user declined this change. Do not retry it; say what you would have changed and \
             ask how they want to proceed."
        )
    }

    /// The row written for one decision.
    fn approval_record(
        &self,
        request: &ApprovalRequest,
        approved: bool,
        rule: &str,
        actor: &str,
    ) -> memnoth_session::ApprovalRecord {
        // The record persists what was approved, not only its clipped title:
        // a receipt that says "run cargo test …" cannot answer what actually
        // ran. `ApprovalRecord` has no detail field this build may add (it
        // lives in `memnoth-session`, outside this change's owned files), so
        // the body rides in `subject` after the title until that field lands.
        let subject = if request.body.trim().is_empty() {
            request.title.clone()
        } else {
            format!("{}\n\n{}", request.title, clip(&request.body, 2000))
        };
        let mut record = memnoth_session::ApprovalRecord {
            approved_by: actor.to_string(),
            ..memnoth_session::ApprovalRecord::user(request.tool, &subject, approved, actor)
        };
        record.rule = rule.to_string();
        // What the turn was for, and how much it could do unasked. Recorded at
        // the decision, because that is the only moment both are true.
        record.mode = Some(self.mode.as_str().to_string());
        record.autonomy = Some(self.autonomy.as_str().to_string());
        if let Some(turn_id) = self.turn_id {
            record = record.at_turn(turn_id);
        }
        record
    }

    /// Every tool on every enabled MCP server, with enough schema for the model
    /// to form a call.
    ///
    /// The list comes from the servers themselves, not from a cached catalogue:
    /// a tool added by a server upgrade is visible on the next call, and a
    /// server that fails to start is reported by name instead of looking like a
    /// server with no tools.
    fn mcp_list(&mut self, input: &Value) -> Result<String> {
        // Copied out before the client borrow: the cache write below needs the
        // context while a client is still checked out of the pool.
        let ctx = self.ctx;
        let filter = input
            .get("server")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let mut servers = crate::agent_mcp::all(ctx)?;
        if let Some(filter) = filter {
            servers.retain(|server| server.name == filter);
            if servers.is_empty() {
                return Ok(format!(
                    "No MCP server named `{filter}` is configured; call `mcp_list` without a filter \
                     to see the names."
                ));
            }
        }
        if servers.is_empty() {
            return Ok(
                "No MCP servers are configured for this agent. Use `mcp_add` to connect one from \
                 chat (stdio: `command` + `args`; HTTP: `url`)."
                    .to_string(),
            );
        }
        let mut out = String::new();
        let mut shown = Vec::new();
        for server in &servers {
            let label = server
                .command
                .as_deref()
                .or(server.url.as_deref())
                .unwrap_or("no endpoint");
            if !server.enabled {
                out.push_str(&format!(
                    "{} [off] — disabled in /mcps; space there or ask to enable it. {label}\n",
                    server.name
                ));
                shown.push(server.name.clone());
                continue;
            }
            // A connection caches its tool list for its lifetime. That is right
            // for a single call but wrong for a long-running TUI, so re-read on
            // a TTL or after a previous failure — whichever came first.
            let failed = self.mcp_failed.remove(&server.name);
            let refresh = failed
                || should_refresh_mcp(
                    self.mcp_refreshed_at.get(&server.name).copied(),
                    Instant::now(),
                );
            let (listed, tail) = match self.with_mcp_client(server, |client| {
                let listed = if refresh {
                    client.refresh_tools().map(|tools| tools.to_vec())
                } else {
                    client.tools().map(|tools| tools.to_vec())
                };
                let tail = client.stderr_tail();
                (listed, tail)
            }) {
                Ok(pair) => pair,
                Err(error) => {
                    // Stale cached names must not be advertised next turn.
                    let _ = crate::agent_mcp::forget_tools_in(&ctx.home, &server.name);
                    out.push_str(&format!(
                        "{} [error] - cannot connect via {label}: {error:#}\n",
                        server.name
                    ));
                    shown.push(server.name.clone());
                    continue;
                }
            };
            match listed {
                Ok(tools) if tools.is_empty() => {
                    self.mcp_refreshed_at
                        .insert(server.name.clone(), Instant::now());
                    out.push_str(&format!(
                        "{} — connected, but it offers no tools\n",
                        server.name
                    ));
                    let _ = crate::agent_mcp::remember_tools(ctx, &server.name, &[]);
                }
                Ok(tools) => {
                    self.mcp_refreshed_at
                        .insert(server.name.clone(), Instant::now());
                    out.push_str(&format!(
                        "{} — {} tool{}\n",
                        server.name,
                        tools.len(),
                        if tools.len() == 1 { "" } else { "s" }
                    ));
                    for tool in &tools {
                        // A signature, not the raw schema: a tool result is cut
                        // at `TOOL_RESULT_CHARS`, and 500 characters of JSON per
                        // tool used up the whole budget after four tools. The
                        // names, types and requiredness are what a call needs.
                        let signature = tool_signature(&tool.input_schema);
                        let description = clip(tool.description.trim(), 200);
                        out.push_str(&format!("  {}({signature}) — {description}\n", tool.name));
                    }
                    // The names feed the next turn's prompt, so the model
                    // stops needing a discovery call to know what exists.
                    let names: Vec<String> = tools.iter().map(|tool| tool.name.clone()).collect();
                    let _ = crate::agent_mcp::remember_tools(ctx, &server.name, &names);
                }
                Err(error) => {
                    // A failed list must be retried on the next call, and the
                    // pooled child must not be reused while it is failing.
                    // Forget cached names so the next prompt hint cannot
                    // advertise tools this server no longer offers.
                    let _ = crate::agent_mcp::forget_tools_in(&ctx.home, &server.name);
                    self.mcp_failed.insert(server.name.clone());
                    if let Ok(mut pool) = self.mcp_clients.lock() {
                        pool.remove(&server.name);
                    }
                    out.push_str(&format!(
                        "{} [error] — tools/list failed: {error:#}\n",
                        server.name
                    ));
                    if let Some(line) = tail.last() {
                        out.push_str(&format!("  stderr: {}\n", clip(line, 220)));
                    }
                }
            }
            shown.push(server.name.clone());
        }
        // A model with forty servers would otherwise spend its whole tool result
        // on inventory and still be unable to name a tool. Keep every server's
        // name visible and tell it how to narrow the view.
        if out.len() > MCP_LIST_MAX_CHARS {
            let mut cut = MCP_LIST_MAX_CHARS.min(out.len());
            while cut > 0 && !out.is_char_boundary(cut) {
                cut -= 1;
            }
            out.truncate(cut);
            out.push_str(&format!(
                "\n… list truncated. Call `mcp_list` with server=<name> for one server. \
                 Servers: {}.",
                shown.join(", ")
            ));
        }
        Ok(out)
    }

    /// The live client for one server, connected on first use this turn.
    ///
    /// Keyed by name with the config fingerprint it was opened for: an entry
    /// replaced between two calls (`mcp_add` replaces by name) must not be
    /// served by a process started for the old command.
    fn with_mcp_client<R>(
        &mut self,
        server: &memnoth_mcp_client::ServerConfig,
        use_client: impl FnOnce(&mut memnoth_mcp_client::Client) -> R,
    ) -> Result<R> {
        use std::collections::btree_map::Entry;
        let fingerprint = mcp_fingerprint(server);
        let connect = || {
            let config = server.clone();
            memnoth_mcp_client::Client::connect(
                server.transport_scrubbed()?,
                Duration::from_secs(20),
            )
            // Pooled for the whole session, so a server can die between two
            // turns; the client then restarts it from the same entry.
            .map(|client| client.with_reconnect(move || config.transport_scrubbed()))
            .with_context(|| format!("cannot connect to MCP server `{}`", server.name))
        };
        // Hold the shared pool lock only while looking up the server's entry.
        // The actual call holds a per-server lock, so a slow call to one server
        // never blocks a call to another.
        let existing = {
            let mut pool = self
                .mcp_clients
                .lock()
                .map_err(|_| anyhow::anyhow!("MCP client pool is poisoned"))?;
            match pool.entry(server.name.clone()) {
                Entry::Occupied(entry) => Some(Arc::clone(entry.get())),
                Entry::Vacant(_) => None,
            }
        };
        let entry = match existing {
            Some(entry) => entry,
            None => {
                let client = connect()?;
                let mut pool = self
                    .mcp_clients
                    .lock()
                    .map_err(|_| anyhow::anyhow!("MCP client pool is poisoned"))?;
                Arc::clone(
                    pool.entry(server.name.clone())
                        .or_insert_with(|| Arc::new(Mutex::new((fingerprint.clone(), client)))),
                )
            }
        };
        let mut guard = entry
            .lock()
            .map_err(|_| anyhow::anyhow!("MCP client lock is poisoned"))?;
        if guard.0 != fingerprint {
            let client = connect()?;
            *guard = (fingerprint, client);
        }
        Ok(use_client(&mut guard.1))
    }

    /// Whether a failed call means the pooled connection is unusable and must
    /// be recreated. A JSON-RPC error reply from a working server (bad
    /// arguments, unknown tool) is not a transport failure.
    fn mcp_error_needs_reconnect(error: &anyhow::Error) -> bool {
        matches!(
            memnoth_mcp_client::recovery::classify_error(error),
            memnoth_mcp_client::recovery::ErrorKind::Timeout
                | memnoth_mcp_client::recovery::ErrorKind::TransportClosed
                | memnoth_mcp_client::recovery::ErrorKind::TransportUnreachable
                | memnoth_mcp_client::recovery::ErrorKind::WriteFailed
        )
    }

    /// Run one tool on one enabled server. The caller has already asked the
    /// person; this method only performs the call.
    fn mcp_call(&mut self, input: &Value) -> Result<String> {
        let server_name = text_arg("mcp_call", input, "server")?;
        let tool = text_arg("mcp_call", input, "tool")?;
        let arguments = match input.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(value) if value.is_object() => value.clone(),
            Some(_) => bail!("mcp_call needs `arguments` to be a JSON object"),
        };
        let servers = crate::agent_mcp::all(self.ctx)?;
        let Some(server) = servers
            .into_iter()
            .find(|server| server.name == server_name)
        else {
            bail!(
                "no MCP server named `{server_name}`; call `mcp_list` to see the connected names"
            );
        };
        if !server.enabled {
            bail!(
                "MCP server `{server_name}` is disabled in /mcps; ask the person to enable it there, \
                 then retry"
            );
        }
        let started = std::time::Instant::now();
        let cancel = self.cancel.clone();
        let outcome = self
            .with_mcp_client(&server, |client| {
                client.set_cancel_check(cancel.clone().map(|token| {
                    Arc::new(move || token.is_cancelled()) as Arc<dyn Fn() -> bool + Send + Sync>
                }));
                let result = client.call(&tool, arguments);
                client.set_cancel_check(None);
                result
            })
            .and_then(|outcome| outcome)
            // Only a transport-level failure drops the pooled connection. A
            // server that answered with a JSON-RPC error is still alive and
            // keeps its state.
            .inspect_err(|error| {
                if Self::mcp_error_needs_reconnect(error)
                    && let Ok(mut pool) = self.mcp_clients.lock()
                {
                    pool.remove(&server_name);
                }
            })
            .with_context(|| format!("MCP server `{server_name}` could not run `{tool}`"))?;
        // The shared ledger answers "which clients called memnoth?"; the agent
        // is one of those clients. Only the server, tool, verdict and duration
        // are recorded — arguments and results are the caller's content.
        crate::agent_mcp::record_call_with_ms(
            self.ctx,
            &server_name,
            &tool,
            !outcome.is_error,
            started.elapsed().as_millis().min(u64::MAX as u128) as u64,
        );
        if outcome.is_error {
            let text = outcome.text();
            bail!(
                "MCP server `{server_name}` reported an error from `{tool}`: {}",
                if text.trim().is_empty() {
                    "(no text)".to_string()
                } else {
                    text
                }
            );
        }
        let text = outcome.text();
        if text.trim().is_empty() {
            Ok(serde_json::to_string_pretty(&outcome.content)?)
        } else {
            Ok(text)
        }
    }

    /// Write a server into the agent's own list. The caller has already asked
    /// the person; enabling it is the point of adding it.
    fn mcp_add(&mut self, input: &Value) -> Result<String> {
        let name = text_arg("mcp_add", input, "name")?;
        let command = input.get("command").and_then(Value::as_str);
        let url = input.get("url").and_then(Value::as_str);
        let args = match input.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(values)) => values
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_string)
                        .with_context(|| "mcp_add needs `args` to be an array of strings")
                })
                .collect::<Result<Vec<_>>>()?,
            Some(_) => bail!("mcp_add needs `args` to be an array of strings"),
        };
        let env = match input.get("env") {
            None | Some(Value::Null) => std::collections::BTreeMap::new(),
            Some(Value::Object(values)) => values
                .iter()
                .map(|(key, value)| {
                    let value = value
                        .as_str()
                        .with_context(|| format!("mcp_add needs `env.{key}` to be a string"))?;
                    Ok((key.clone(), value.to_string()))
                })
                .collect::<Result<std::collections::BTreeMap<_, _>>>()?,
            Some(_) => bail!("mcp_add needs `env` to be an object of strings"),
        };
        let headers = match input.get("headers") {
            None | Some(Value::Null) => BTreeMap::new(),
            Some(Value::Object(values)) => values
                .iter()
                .map(|(key, value)| {
                    let value = value
                        .as_str()
                        .with_context(|| format!("mcp_add needs `headers.{key}` to be a string"))?;
                    Ok((key.clone(), value.to_string()))
                })
                .collect::<Result<BTreeMap<_, _>>>()?,
            Some(_) => bail!("mcp_add needs `headers` to be an object of strings"),
        };
        let token_env = input
            .get("token_env")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        // For memnoth's hosted MCP, use the same token door the CLI exposes as
        // `mn mcp token`. Only the env-var *name* goes into the config; the
        // bearer itself lives in this process's environment, never in a file
        // the model can read back or a prompt it can repeat.
        let token_env = match url {
            Some(url) if token_env.is_none() && !headers.contains_key("Authorization") => {
                Self::hosted_token_env(self.ctx, url)
            }
            _ => token_env,
        };
        let server = crate::agent_mcp::add_with_auth(
            self.ctx,
            &name,
            command,
            args,
            env,
            url,
            crate::agent_mcp::McpAuth { headers, token_env },
        )?;
        Ok(format!(
            "Connected `{}` to this agent ({}). It is enabled. Call `mcp_list` to see its tools.",
            server.name,
            server
                .command
                .as_deref()
                .or(server.url.as_deref())
                .unwrap_or("no endpoint")
        ))
    }

    /// Report how Memnoth MCP is registered in each supported coding-agent
    /// host on this machine. Content-free: names and states only.
    fn mcp_hosts(&mut self) -> Result<String> {
        let snapshot = crate::mcp::build_context_snapshot(self.ctx)?;
        let hosts: Vec<Value> = snapshot
            .hosts
            .into_iter()
            .map(|host| {
                let client = crate::mcp::ClientKind::from_name(&host.harness)
                    .map(|kind| kind.name().to_string())
                    .unwrap_or_else(|| host.harness.clone());
                json!({
                    "client": client,
                    "harness": host.harness,
                    "state": host.state,
                    "enabled": host.enabled,
                    "parked": host.parked,
                    "detected": host.detected,
                    "scope": host.scope,
                    "profile": host.profile,
                    "transport": host.transport,
                })
            })
            .collect();
        serde_json::to_string_pretty(&json!({
            "hosts": hosts,
            "profile": "code",
            "note": "Point-in-time local config state. Use mcp_host_control to connect, disconnect, enable, disable or check one host; those changes ask the person first and are written with the same local writers as /mcps."
        }))
        .context("serialize MCP host report")
    }

    /// Change one coding agent's Memnoth MCP registration through the same
    /// local writers `/mcps` and `mcp apply` use.
    fn mcp_host_control(&mut self, input: &Value) -> Result<String> {
        let action = text_arg("mcp_host_control", input, "action")?;
        let client = text_arg("mcp_host_control", input, "client")?;
        let kind = crate::mcp::ClientKind::from_name(&client)
            .with_context(|| format!("unknown MCP host `{client}`"))?;
        crate::mcp::apply_local_mcp_action(self.ctx, &action, kind.name(), &json!({}))
    }

    /// Mint a hosted MCP bearer through `mn mcp token` and hand back only the
    /// environment-variable name that carries it.
    ///
    /// A failure is not fatal here: a server that merely happens to be on the
    /// hosted origin may still be reachable with a header the person supplied, and
    /// a chat tool must not fail because a sign-in is missing. The transport fails
    /// with a clear "token env unset" message when no token is actually present.
    fn hosted_token_env(ctx: &crate::context::AppContext, url: &str) -> Option<String> {
        let hosted = ctx.mcp_url();
        if !url
            .trim()
            .trim_end_matches('/')
            .eq_ignore_ascii_case(hosted.trim().trim_end_matches('/'))
        {
            return None;
        }
        let minted = crate::mcp::token(ctx).ok()?;
        memnoth_mcp_client::remember_runtime_token("MEMNOTH_MCP_TOKEN", &minted.token);
        Some("MEMNOTH_MCP_TOKEN".to_string())
    }

    /// Spawn one scoped subagent and run a real model/tool loop for it.
    ///
    /// The child gets its own provider turn with the spec's prompt and tool
    /// allowlist, under the same approval gate as the parent. Its tool calls
    /// stream to the Deck as progress and its measured usage goes back in the
    /// return event. A child with no configured model fails honestly rather
    /// than pretending a scripted read was an answer.
    fn delegate_tool(&mut self, input: &Value) -> Result<String> {
        let name = first_text_arg(
            "delegate",
            input,
            &["name", "agent", "subagent", "role", "agent_name"],
        )?;
        let task = first_text_arg(
            "delegate",
            input,
            &["task", "prompt", "assignment", "instruction", "message"],
        )?;
        let spec = self
            .resolve_delegate_spec(&name)
            .map_err(|message| anyhow::anyhow!(message))?;
        let outcome = self.run_delegate_prepared(&spec, &task, None)?;
        let estimated = if outcome.usage.estimated { "~" } else { "" };
        let worktree = outcome
            .worktree_diff
            .as_deref()
            .map(|diff| format!("\n\nworktree changes (not applied to this checkout):\n{diff}"))
            .unwrap_or_default();
        Ok(format!(
            "child {} ({}) returned:\n\n{}\n\nusage: {}{} tokens · {} tool call(s) · log {}{}",
            outcome.run_id,
            outcome.name,
            outcome.text.trim(),
            estimated,
            outcome.usage.tokens,
            outcome.tool_calls,
            outcome.log_path.display(),
            worktree
        ))
    }

    /// Resolve an agent spec by name from the same layers the model tool uses.
    pub(crate) fn resolve_delegate_spec(
        &self,
        name: &str,
    ) -> Result<memnoth_agent::AgentSpec, String> {
        let set = self.delegate_set();
        let raw = name.trim().trim_start_matches('@');
        if let Some(spec) = set.get(raw) {
            return Ok(spec.clone());
        }
        let names = set.names();
        let normalized = normalize_spec_name(raw);
        if normalized.is_empty() {
            return Err(format!(
                "no subagent named `{name}`; this workspace offers {}.",
                names.join(", ")
            ));
        }
        // Friendly role names models commonly invent (`explorer`, `reviewer`,
        // `scout`, `tester`) map to the nearest built-in before failing.
        if let Some(alias) = delegate_alias(&normalized) {
            let wanted = normalize_spec_name(alias);
            if let Some(found) = names
                .iter()
                .copied()
                .find(|candidate| normalize_spec_name(candidate) == wanted)
            {
                return set.get(found).cloned().ok_or_else(|| {
                    format!("subagent `{found}` disappeared while resolving `{name}`")
                });
            }
        }
        // Exact match ignoring case and separators (`general purpose`,
        // `test_runner`, `Explore`).
        let direct: Vec<&str> = names
            .iter()
            .copied()
            .filter(|candidate| normalize_spec_name(candidate) == normalized)
            .collect();
        if let [only] = direct.as_slice()
            && let Some(spec) = set.get(only)
        {
            return Ok(spec.clone());
        }
        // Unique prefix/suffix match for truncated names (`explor`, `migrat`).
        let partial: Vec<&str> = names
            .iter()
            .copied()
            .filter(|candidate| {
                let candidate_norm = normalize_spec_name(candidate);
                candidate_norm.len() >= 4
                    && (candidate_norm.starts_with(&normalized)
                        || normalized.starts_with(&candidate_norm))
            })
            .collect();
        if let [only] = partial.as_slice()
            && let Some(spec) = set.get(only)
        {
            return Ok(spec.clone());
        }
        // One-character typo with a unique nearest candidate is safe to repair;
        // anything farther away gets a suggestion instead of guessing a role.
        let mut nearest: Option<(&str, usize)> = None;
        for candidate in &names {
            let distance = edit_distance(&normalized, &normalize_spec_name(candidate));
            match nearest {
                Some((_, best)) if best <= distance => {}
                _ => nearest = Some((candidate, distance)),
            }
        }
        if let Some((candidate, distance)) = nearest {
            if distance <= 1
                && let Some(spec) = set.get(candidate)
            {
                return Ok(spec.clone());
            }
            if distance <= 4 {
                return Err(format!(
                    "no subagent named `{name}`; did you mean `{candidate}`? This workspace offers {}. A project spec lives in .memnoth/agents.",
                    names.join(", ")
                ));
            }
        }
        Err(format!(
            "no subagent named `{name}`; this workspace offers {}. A project spec lives in .memnoth/agents.",
            names.join(", ")
        ))
    }

    /// Run one resolved spec against a task. Shared by the in-session model
    /// tool and the headless `mn delegate` verb.
    pub(crate) fn run_delegate_prepared(
        &mut self,
        spec: &memnoth_agent::AgentSpec,
        task: &str,
        settings_override: Option<Settings>,
    ) -> Result<DelegateOutcome> {
        let name = spec.name.clone();
        let task = task.to_string();
        if spec.isolation == memnoth_agent::Isolation::Worktree {
            if let Err(error) = spec.check_isolation(is_git_work_tree(&self.ctx.root)) {
                bail!("{error}");
            }
            if !git_has_head(&self.ctx.root) {
                bail!(
                    "agent `{}` asks for worktree isolation, but this repository has no commit yet; \
                     make an initial commit so a worktree can start from HEAD",
                    name
                );
            }
        }
        let mut delegator = memnoth_agent::Delegator::new(self.ctx.home.join("agents"));
        let root = delegator.root(None, "memnoth", "session")?;
        let child = delegator.spawn(Some(&root.agent_id), None, &name, &task)?;
        let run_id = child.agent_id.clone();
        let log_path = child.log.clone();
        let worktree = if spec.isolation == memnoth_agent::Isolation::Worktree {
            match create_worktree(&self.ctx.root, &run_id, None, None) {
                Ok(info) => {
                    let _ = delegator.set_worktree(&run_id, info.path.display().to_string());
                    Some(WorktreeGuard::new(
                        self.ctx.root.clone(),
                        run_id.clone(),
                        info.path,
                    ))
                }
                Err(error) => {
                    let detail =
                        format!("could not create an isolated worktree for `{name}`: {error:#}");
                    self.observe_subagent(SubagentEvent {
                        run_id: run_id.clone(),
                        name: name.clone(),
                        task: task.clone(),
                        kind: SubagentKind::Failed,
                        detail: detail.clone(),
                        usage: None,
                        at_ms: memnoth_engine::now_ms(),
                    });
                    bail!("{detail}");
                }
            }
        } else {
            None
        };
        let started = memnoth_engine::now_ms();
        self.observe_subagent(SubagentEvent {
            run_id: run_id.clone(),
            name: name.clone(),
            task: task.clone(),
            kind: SubagentKind::Started,
            detail: "delegated".to_string(),
            usage: None,
            at_ms: started,
        });
        let mut settings = match settings_override
            .or_else(|| self.settings.clone())
            .map(Ok)
            .unwrap_or_else(|| Settings::load(&self.ctx.config))
        {
            Ok(settings) => settings,
            Err(error) => {
                let detail =
                    format!("the subagent's provider settings could not be resolved: {error:#}");
                self.observe_subagent(SubagentEvent {
                    run_id: run_id.clone(),
                    name: name.clone(),
                    task: task.clone(),
                    kind: SubagentKind::Failed,
                    detail: detail.clone(),
                    usage: None,
                    at_ms: memnoth_engine::now_ms(),
                });
                bail!("{detail}");
            }
        };
        if let Some(model) = spec.model.as_str() {
            settings.model = model.to_string();
        }
        if !settings.ready() {
            let error = format!(
                "no model is configured for the `{name}` subagent ({})",
                settings.key_hint()
            );
            self.observe_subagent(SubagentEvent {
                run_id: run_id.clone(),
                name: name.clone(),
                task: task.clone(),
                kind: SubagentKind::Failed,
                detail: error.clone(),
                usage: None,
                at_ms: memnoth_engine::now_ms(),
            });
            bail!("{error}");
        }
        let limits = TurnLimits::for_spec(spec);
        if let Some(reason) = limits.unenforceable(&settings) {
            let error = format!("the `{name}` subagent was not started: {reason}");
            self.observe_subagent(SubagentEvent {
                run_id: run_id.clone(),
                name: name.clone(),
                task: task.clone(),
                kind: SubagentKind::Failed,
                detail: error.clone(),
                usage: None,
                at_ms: memnoth_engine::now_ms(),
            });
            bail!("{error}");
        }
        let (allowed, mcp, patterns, disallowed) = Self::delegate_tools(Some(spec));
        let prompt = child_prompt(
            &name,
            Some(spec),
            &task,
            &mcp,
            self.mode,
            self.autonomy,
            allowed.iter().any(|tool| tool == "ask_user"),
        );
        self.observe_subagent(SubagentEvent {
            run_id: run_id.clone(),
            name: name.clone(),
            task: task.clone(),
            kind: SubagentKind::Progress,
            detail: "reasoning over the assignment".to_string(),
            usage: None,
            at_ms: memnoth_engine::now_ms(),
        });
        let observer = self.subagent_observer.clone();
        // Captured before `child_tools` borrows self mutably.
        let activatable = self.activatable;
        let cancel = self.cancel.clone();
        let max_calls = spec.max_tool_calls;
        let root = worktree
            .as_ref()
            .map(|guard| guard.path.clone())
            .unwrap_or_else(|| self.ctx.root.clone());
        let wire_tools = allowed.clone();
        let previous_root_override = worktree
            .as_ref()
            .map(|guard| self.root_override.replace(guard.path.clone()));
        let mut child_tools = ChildTools {
            inner: self,
            run_id: run_id.clone(),
            name: name.clone(),
            task: task.clone(),
            allowed,
            patterns,
            disallowed,
            mcp,
            calls: 0,
            max_calls,
            deadline: limits.deadline,
            observer,
        };
        let mut silent = |_line: &str| {};
        // The child log is advertised in outcome/delegate output; create it and
        // record lifecycle rows even though tool boundaries live in the observer.
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        {
            use std::io::Write as _;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
            {
                let _ = writeln!(
                    file,
                    "{}",
                    json!({"event": "run.start", "run_id": run_id, "agent": name, "task": task})
                );
            }
        }
        let result = run_turn_scoped_activatable(
            &settings,
            &root,
            &[],
            &prompt,
            &mut child_tools,
            &mut silent,
            &run_id,
            &mut |_event| {},
            &wire_tools,
            activatable,
            cancel,
            limits,
        );
        let tool_calls = child_tools.calls;
        drop(child_tools);
        if let Some(previous) = previous_root_override {
            self.root_override = previous;
        }
        let worktree_diff = worktree
            .as_ref()
            .filter(|_| result.is_ok())
            .and_then(|guard| worktree_change_diff(&guard.path).ok())
            .filter(|diff| !diff.trim().is_empty())
            .map(|diff| clip(&diff, 20_000));
        {
            use std::io::Write as _;
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log_path)
            {
                let event = if result.is_ok() {
                    "run.done"
                } else {
                    "run.failed"
                };
                let _ = writeln!(
                    file,
                    "{}",
                    json!({"event": event, "run_id": run_id, "tool_calls": tool_calls})
                );
            }
        }
        match result {
            Ok(answer) => {
                // A child a limit stopped before its first request spent
                // nothing; that is a measured zero, not something to estimate.
                let measured = answer.provider_requests == 0
                    || answer.input_usage_reported
                    || answer.output_usage_reported;
                let tokens = if measured {
                    answer.input_tokens.saturating_add(answer.output_tokens)
                } else {
                    // No receipt: estimate the bytes the child actually saw and
                    // wrote, and say so. Never report a measured zero.
                    ((prompt.chars().count() + answer.text.chars().count()) / 4) as u64
                        + 160
                        + (tool_calls as u64 * 120)
                };
                let usd = if measured {
                    settings.cost_micros(answer.input_tokens, answer.output_tokens)
                } else {
                    // Price estimated tokens with a 75/25 input/output split
                    // instead of pricing the zero reported counts at $0.
                    settings.cost_micros(tokens.saturating_mul(3) / 4, tokens / 4)
                }
                .map(|micros| micros as f64 / 1_000_000.0)
                .unwrap_or(0.0);
                let usage = SubagentUsage {
                    tokens,
                    usd,
                    turns: if answer.provider_requests == 0 {
                        0
                    } else {
                        (answer.rounds as u32).saturating_add(1)
                    },
                    tool_calls,
                    estimated: !measured,
                };
                self.observe_subagent(SubagentEvent {
                    run_id: run_id.clone(),
                    name: name.clone(),
                    task: task.clone(),
                    kind: SubagentKind::Returned,
                    detail: answer.text.clone(),
                    usage: Some(usage),
                    at_ms: memnoth_engine::now_ms(),
                });
                Ok(DelegateOutcome {
                    run_id,
                    name,
                    task,
                    text: answer.text.trim().to_string(),
                    usage,
                    tool_calls,
                    log_path,
                    model: settings.model,
                    provider: settings.kind.name().to_string(),
                    worktree_diff,
                })
            }
            Err(error) => {
                self.observe_subagent(SubagentEvent {
                    run_id: run_id.clone(),
                    name: name.clone(),
                    task: task.clone(),
                    kind: SubagentKind::Failed,
                    detail: format!("{error:#}"),
                    usage: None,
                    at_ms: memnoth_engine::now_ms(),
                });
                Err(error).with_context(|| format!("child {run_id} ({name}) failed"))
            }
        }
    }

    /// The agent specs this workspace resolves: built-ins first, then user, then
    /// project, with the later layer winning a shared name.
    fn delegate_set(&self) -> memnoth_agent::spec::SpecSet {
        use memnoth_agent::spec::SpecSet;
        // A project spec is project config: an untrusted root's specs (and
        // its plugins) do not load, exactly like its hooks. Built-ins and
        // the person's own user specs remain available.
        let mut set = if self.activatable {
            SpecSet::discover(None, Some(&self.ctx.root))
                .unwrap_or_else(|_| SpecSet::with_builtins())
        } else {
            SpecSet::with_builtins()
        };
        let _ = set.load_dir(&self.ctx.home.join("agents"), memnoth_agent::Layer::User);
        let _ = set.check_cycles();
        set
    }

    /// Resolve a spec's tool names onto the tools this runtime actually
    /// exposes. Specs speak the portable vocabulary (`fs_read`, `code_search`);
    /// the model sees the wire names (`read_file`, `kg_search`). Anything with
    /// no runtime equivalent is omitted rather than faked.
    /// The child's tool surface: provider tool names, plus the MCP grants its
    /// spec declared.
    ///
    /// `mcp__server__tool*` used to be dropped here, so a subagent given MCP
    /// permission silently had none. The grant is returned beside the names
    /// because the generic `mcp_call` has to enforce the scope itself.
    fn delegate_tools(
        spec: Option<&memnoth_agent::AgentSpec>,
    ) -> (
        Vec<String>,
        Vec<McpGrant>,
        Vec<ToolPattern>,
        Vec<ToolPattern>,
    ) {
        use memnoth_agent::ToolPattern;
        let runtime = |tool: &str| -> Option<&'static str> {
            match tool {
                "fs_read" | "read_file" => Some("read_file"),
                "fs_write" | "edit_file" => Some("edit_file"),
                "write_file" => Some("write_file"),
                "fs_mkdir" | "create_dir" => Some("create_dir"),
                "get_diagnostics" | "fs_diagnostics" => Some("get_diagnostics"),
                "command" | "bash" | "shell" | "run_command" => Some("run_command"),
                "start_run" => Some("start_run"),
                "run_control" => Some("run_control"),
                "code_search" | "grep" | "glob_search" | "search_text" => Some("search_text"),
                "web_search" => Some("web_search"),
                "web_fetch" => Some("web_fetch"),
                "kg_search" => Some("kg_search"),
                "kg_impact" => Some("kg_impact"),
                "kg_explore" => Some("kg_explore"),
                "kg_callers" => Some("kg_callers"),
                "kg_callees" => Some("kg_callees"),
                "kg_def" => Some("kg_def"),
                "kg_refs" => Some("kg_refs"),
                "kg_status" => Some("kg_status"),
                "kg_index" => Some("kg_index"),
                "vault_recall" => Some("vault_recall"),
                "vault_history" => Some("vault_history"),
                "vault_asof" => Some("vault_asof"),
                "vault_contradictions" => Some("vault_contradictions"),
                "vault_remember" => Some("vault_remember"),
                "mcp_hosts" => Some("mcp_hosts"),
                "mcp_host_control" => Some("mcp_host_control"),
                _ => None,
            }
        };
        // A spec's `isolation` and `memory` are promises about what the child
        // can change. They used to be labels only: a `readonly` spec that also
        // listed `edit_file` or a bare `run_command` got both, and only its
        // prompt asked it not to write. Grants that break the promise are
        // dropped here, so a prompt the child reads cannot talk it into a write.
        let granted =
            |pattern: &&ToolPattern| spec.is_none_or(|spec| grant_permitted(spec, pattern));
        let mut allowed: Vec<String> = spec
            .into_iter()
            .flat_map(|spec| spec.tools.iter())
            .filter(granted)
            .filter_map(|pattern| match pattern {
                ToolPattern::Bare { name } | ToolPattern::Scoped { name, .. } => {
                    runtime(name).map(str::to_string)
                }
                ToolPattern::Mcp { .. } => None,
            })
            .collect();
        // `memory: none` means no vault slice at all, including read tools.
        if spec.is_some_and(|spec| spec.memory == memnoth_agent::MemoryAccess::None) {
            allowed.retain(|tool| {
                !matches!(
                    tool.as_str(),
                    "vault_recall"
                        | "vault_history"
                        | "vault_asof"
                        | "vault_contradictions"
                        | "vault_remember"
                )
            });
        }
        let mcp: Vec<McpGrant> = spec
            .into_iter()
            .flat_map(|spec| spec.tools.iter())
            .filter_map(|pattern| match pattern {
                ToolPattern::Mcp { server, tool } => Some(McpGrant {
                    server: server.clone(),
                    tool: tool.clone(),
                }),
                _ => None,
            })
            .collect();
        if !mcp.is_empty() {
            allowed.push("mcp_list".to_string());
            allowed.push("mcp_call".to_string());
        }
        // Wire-translated patterns, so scoped grants (`run_command(git diff*)`)
        // are enforced in ChildTools instead of silently widening to any call.
        let translate = |pattern: &ToolPattern| -> Option<ToolPattern> {
            match pattern {
                ToolPattern::Bare { name } => runtime(name).map(|wire| ToolPattern::Bare {
                    name: wire.to_string(),
                }),
                ToolPattern::Scoped { name, spec: scope } => {
                    runtime(name).map(|wire| ToolPattern::Scoped {
                        name: wire.to_string(),
                        spec: scope.clone(),
                    })
                }
                ToolPattern::Mcp { .. } => None,
            }
        };
        let mut patterns: Vec<ToolPattern> = spec
            .into_iter()
            .flat_map(|spec| spec.tools.iter())
            .filter(granted)
            .filter_map(&translate)
            .filter(|pattern| {
                !spec.is_some_and(|spec| spec.memory == memnoth_agent::MemoryAccess::None)
                    || !matches!(
                        pattern,
                        ToolPattern::Bare { name } | ToolPattern::Scoped { name, .. }
                            if matches!(
                                name.as_str(),
                                "vault_recall"
                                    | "vault_history"
                                    | "vault_asof"
                                    | "vault_contradictions"
                                    | "vault_remember"
                            )
                    )
            })
            .collect();
        let disallowed: Vec<ToolPattern> = spec
            .into_iter()
            .flat_map(|spec| spec.disallowed_tools.iter())
            .filter_map(&translate)
            .collect();
        allowed.sort();
        allowed.dedup();
        if allowed.is_empty() {
            allowed = vec!["kg_search".to_string(), "read_file".to_string()];
            patterns = vec![
                ToolPattern::Bare {
                    name: "kg_search".to_string(),
                },
                ToolPattern::Bare {
                    name: "read_file".to_string(),
                },
            ];
        }
        allowed.sort();
        (allowed, mcp, patterns, disallowed)
    }

    fn kg_index(&mut self, input: &Value) -> Result<String> {
        let full = input["full"].as_bool().unwrap_or(false);
        let no_embed = input["no_embed"].as_bool().unwrap_or(false);
        let mut quiet = |_: &str| {};
        let scoped_ctx = self.workspace_ctx();
        let ctx = scoped_ctx.as_ref().unwrap_or(self.ctx);
        let report = crate::kg::index(ctx, full, no_embed, &mut quiet)?;
        Ok(crate::kg::render_index(&report))
    }

    /// A lexical text search over the workspace.
    ///
    /// `kg_search` matches symbol *names*. Finding a string — an error message,
    /// a config key, a SQL fragment, a call site whose symbol you do not know —
    /// needs the text. The engine for this already existed in `memnoth-search`
    /// and nothing called it, while the graph's own miss message told the model
    /// to use `grep`, which no tool offered: a dead end dressed as advice.
    fn search_text(&mut self, input: &Value) -> Result<String> {
        let query = first_text_arg(
            "search_text",
            input,
            &["query", "pattern", "text", "q", "search", "term"],
        )?;
        let scope = ["path", "dir", "directory", "root", "folder"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|path| !path.is_empty());
        if let Some(scope) = scope {
            // The scope is a path the agent supplied, so it passes the same
            // confinement as every other file path. `search_text` must not be
            // the tool that reads the one directory everyone forgot about.
            crate::edit::resolve(self.workspace_root(), scope)?;
        }
        let limit = opt_usize_arg(input, &["limit", "max_results", "max", "count"])
            .unwrap_or(60)
            .clamp(1, 200);
        let regex = ["regex", "is_regex", "use_regex"]
            .iter()
            .find_map(|key| opt_bool_arg(input, key))
            .unwrap_or(false);
        let glob = ["glob", "include", "file_glob"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::to_string);
        let file_type = ["file_type", "filetype", "type"]
            .iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::to_string);
        let args = memnoth_search::cli::GrepArgs {
            query,
            regex,
            file_type,
            json: false,
            paths_only: false,
            hidden: false,
            // The workspace's own ignore files decide what is source: searching
            // build output would bury the answer under the same string.
            no_ignore: false,
            path: scope.map(str::to_string),
            glob,
        };
        let result = memnoth_search::search::run_grep(self.workspace_root(), &args)
            .map_err(|error| anyhow::anyhow!(error))?;
        Ok(memnoth_search::render::render_grep_output(
            &result,
            &args,
            Some(limit),
        ))
    }

    /// Run a shell command in the workspace.
    ///
    /// Debug mode cannot prove a fix without one and Review cannot read a diff
    /// without one, so the tool exists. It is not a back door around the gate:
    /// the same `rules.txt` policy a person's `!cmd` passes is decided first, a
    /// denial refuses before anyone is asked, and `ask` reaches the same
    /// approval dialog. The output is captured, because a check whose result
    /// nobody can see is not a check.
    fn run_command(&mut self, input: &Value) -> Result<String> {
        let command = text_arg("run_command", input, "command")?;
        if let Some(reason) = detach_guard(&command) {
            bail!(
                "{reason}; use `start_run` with `cwd` for applications and servers. \
                 `run_command` captures output and kills the process tree on timeout."
            );
        }
        let timeout_ms = input["timeout_ms"]
            .as_u64()
            .unwrap_or(120_000)
            .clamp(2_000, 600_000);
        let cwd = match input["cwd"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(relative) => crate::edit::resolve_dir(self.workspace_root(), relative)?,
            None => self
                .workspace_root()
                .canonicalize()
                .unwrap_or_else(|_| self.workspace_root().to_path_buf()),
        };

        let rules_path = self.ctx.home.join("rules.txt");
        let user_rules = match std::fs::read_to_string(&rules_path) {
            Ok(text) => memnoth_sandbox::rules::parse_rules(&text)
                .with_context(|| format!("{}: unparseable rule file", rules_path.display()))?,
            Err(_) => Vec::new(),
        };
        let rule_set = memnoth_sandbox::rules::RuleSet::with_user_rules(user_rules);
        match memnoth_sandbox::rules::decide(&rule_set, "Bash", &command) {
            memnoth_sandbox::rules::RuleDecision::Allow { .. } => {
                // A rules.txt allow must not defeat a read-only mode: in Ask
                // and Plan the mode gate still decides (and refuses), even
                // for a command the rules would allow.
                if matches!(self.mode, crate::mode::Mode::Ask | crate::mode::Mode::Plan) {
                    self.confirm(&ApprovalRequest {
                        tool: "run_command",
                        title: format!("run {}", clip(&command, 80)),
                        body: format!(
                            "Command:\n{command}\n\nRun this in {}?",
                            self.workspace_root().display()
                        ),
                        classification: ApprovalClassification::Allow,
                    })?;
                }
            }
            memnoth_sandbox::rules::RuleDecision::Deny { reason, rule } => {
                bail!("denied by policy: {reason} (rule: {rule}); the command was not run")
            }
            memnoth_sandbox::rules::RuleDecision::Ask { reason, .. } => {
                // An Ask decision reaches the approver in every mode carrying
                // its classification: the tool layer never pre-decides it
                // from the mode (only a Deny, or the approver's own mode
                // refusal in a read-only mode, short-circuits a prompt), and
                // the card carries the full command. The classification is
                // what stops Build/Debug mode waiving the prompt the rules
                // engine just decided was needed.
                self.confirm(&ApprovalRequest {
                    tool: "run_command",
                    title: format!("run {}", clip(&command, 80)),
                    body: format!(
                        "{reason}\n\nCommand:\n{command}\n\nRun this in {}?",
                        self.workspace_root().display()
                    ),
                    classification: ApprovalClassification::Ask,
                })?;
            }
        }

        // Approval is a cancellation boundary: an approver that cancels the
        // turn must stop the command before it starts, not rely on the watchdog
        // to kill a child (a Windows grandchild can keep the stdout pipe open
        // long after `cmd` is gone).
        self.check_cancelled()?;

        let mut command_process =
            std::process::Command::new(if cfg!(windows) { "cmd" } else { "sh" });
        #[cfg(windows)]
        {
            // `cmd /C` needs the command text verbatim: Rust's ordinary
            // argument quoting escapes the inner double quotes of inline
            // scripts (`python -c "..."`) and cmd then misparses them.
            use std::os::windows::process::CommandExt;
            command_process.arg("/C");
            command_process.raw_arg(&command);
        }
        #[cfg(not(windows))]
        {
            command_process.arg("-c").arg(&command);
        }
        command_process
            .current_dir(&cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        // The child is a model-supplied shell, so it must not inherit this
        // process's environment: provider keys and every other credential
        // (`MEMNOTH_API_KEY`, `*_API_KEY`, `*_TOKEN`) would otherwise be one
        // `echo` away from the model's context. It starts from a cleared
        // environment plus the same scrubbed allowlist the engine hooks use
        // — PATH, home, temp, locale and the other non-secret path roots a
        // check needs. cwd, capture and the watchdog below are unchanged.
        command_process.env_clear();
        for (key, value) in scrubbed_env() {
            command_process.env(key, value);
        }
        // Own process group on unix: the watchdog kills the group, so a
        // shell that forks `sleep`/a compiler cannot leave a grandchild
        // holding the stdout pipe open — that inheritance, not the shell,
        // is what made a cancelled command hang until it finished itself.
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command_process.process_group(0);
        }
        let child = command_process
            .spawn()
            .with_context(|| format!("cannot start `{command}`"))?;
        // A check that hangs must not take the session with it. The watchdog
        // kills the process group, not just the shell: `cmd /C` happily leaves
        // children behind, and a live compiler after a timeout is a locked
        // binary that breaks the next build.
        let pid = child.id();
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watching = finished.clone();
        let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let timed_out_watch = timed_out.clone();
        // The watchdog also carries the turn's cancellation token: a cancel
        // requested while a check runs kills its process tree at the next
        // poll instead of waiting out the timeout.
        let cancel_watch = self.cancel.clone();
        let cancel_after = self.cancel.clone();
        std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
            while std::time::Instant::now() < deadline {
                if watching.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                if cancel_watch
                    .as_ref()
                    .is_some_and(|token| token.is_cancelled())
                {
                    kill_tree(pid);
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            timed_out_watch.store(true, std::sync::atomic::Ordering::Relaxed);
            kill_tree(pid);
        });
        let output = child
            .wait_with_output()
            .with_context(|| format!("`{command}` did not finish"))?;
        finished.store(true, std::sync::atomic::Ordering::Relaxed);
        if cancel_after
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
        {
            bail!("cancelled; the command was killed and its output was discarded");
        }

        let code = output.status.code().unwrap_or(-1);
        if code != 0 {
            // The only evidence Debug mode has. Recorded here because this is
            // the one place a failure is observed.
            self.debug_reproduced = true;
        }
        if command.to_ascii_lowercase().contains("test") {
            crate::goals::record_test_run(
                self.workspace_root(),
                command.trim(),
                code,
                crate::session::now_ms(),
            );
        }
        let was_timed_out = timed_out.load(std::sync::atomic::Ordering::Relaxed);
        let mut text = format!("$ {command}\nexit {code}\n");
        if was_timed_out {
            text.push_str(&format!(
                "--timeout--\ncommand exceeded {timeout_ms} ms; the process tree was killed and the output below is everything captured before the timeout\n"
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stdout.trim().is_empty() {
            text.push_str(&format!("--stdout--\n{}\n", clip(&stdout, 8000)));
        }
        if !stderr.trim().is_empty() {
            text.push_str(&format!("--stderr--\n{}\n", clip(&stderr, 4000)));
        }
        if let Some(hint) = cmd_failure_hint(&stderr) {
            text.push_str(hint);
        }
        if stdout.trim().is_empty() && stderr.trim().is_empty() {
            text.push_str("(no output)\n");
        }
        Ok(text)
    }

    /// Start a long-running application or service as a managed session run.
    ///
    /// This is the supported path for "run the application": the process is
    /// spawned directly in a verified workspace `cwd` (never through
    /// `start`/`cd /d`), gets the scrubbed environment, and is registered in
    /// the same run registry the Work deck and `/tasks` read.
    fn start_run(&mut self, input: &Value) -> Result<String> {
        let name = input["name"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("run")
            .to_string();
        let command = text_arg("start_run", input, "command")?;
        if let Some(reason) = detach_guard(&command) {
            bail!(
                "{reason}; `start_run` already manages the background process. \
                 Pass the direct command, name and cwd instead."
            );
        }
        let relative_cwd = input["cwd"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(".");
        let cwd = crate::edit::resolve_dir(self.workspace_root(), relative_cwd)?;
        let wait_ms = input["wait_ms"].as_u64().unwrap_or(1200).clamp(0, 30_000);
        let ready_port = input["ready_port"]
            .as_u64()
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port > 0);

        let rules_path = self.ctx.home.join("rules.txt");
        let user_rules = match std::fs::read_to_string(&rules_path) {
            Ok(text) => memnoth_sandbox::rules::parse_rules(&text)
                .with_context(|| format!("{}: unparseable rule file", rules_path.display()))?,
            Err(_) => Vec::new(),
        };
        let rule_set = memnoth_sandbox::rules::RuleSet::with_user_rules(user_rules);
        match memnoth_sandbox::rules::decide(&rule_set, "Bash", &command) {
            memnoth_sandbox::rules::RuleDecision::Allow { .. } => {
                if matches!(self.mode, crate::mode::Mode::Ask | crate::mode::Mode::Plan) {
                    self.confirm(&ApprovalRequest {
                        tool: "start_run",
                        title: format!("start {name}: {}", clip(&command, 70)),
                        body: format!(
                            "Service: {name}\nWorking directory: {relative_cwd}\nCommand:\n{command}\n\nStart this managed run?"
                        ),
                        classification: ApprovalClassification::Allow,
                    })?;
                }
            }
            memnoth_sandbox::rules::RuleDecision::Deny { reason, rule } => {
                bail!("denied by policy: {reason} (rule: {rule}); the run was not started")
            }
            memnoth_sandbox::rules::RuleDecision::Ask { reason, .. } => {
                self.confirm(&ApprovalRequest {
                    tool: "start_run",
                    title: format!("start {name}: {}", clip(&command, 70)),
                    body: format!(
                        "{reason}\n\nService: {name}\nWorking directory: {relative_cwd}\nCommand:\n{command}\n\nStart this managed run?"
                    ),
                    classification: ApprovalClassification::Ask,
                })?;
            }
        }
        self.check_cancelled()?;

        let (program, args) = crate::tui::jobs::shell_argv(&command);
        let id = {
            let mut jobs = self
                .jobs
                .lock()
                .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
            jobs.start_scrubbed(&program, &args, &command, &cwd)?
        };
        let mut ready = if ready_port.is_none() {
            Some(false)
        } else {
            None
        };
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_millis(wait_ms.max(if ready_port.is_some() {
                100
            } else {
                0
            }));
        loop {
            self.check_cancelled()?;
            let live = {
                let mut jobs = self
                    .jobs
                    .lock()
                    .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
                jobs.poll();
                jobs.get(&id).is_some_and(|job| job.status.is_live())
            };
            if let Some(port) = ready_port
                && let Ok(address) = format!("127.0.0.1:{port}").parse::<std::net::SocketAddr>()
                && std::net::TcpStream::connect_timeout(
                    &address,
                    std::time::Duration::from_millis(80),
                )
                .is_ok()
            {
                ready = Some(true);
                break;
            }
            if !live {
                if ready_port.is_some() {
                    ready = Some(false);
                }
                break;
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        if self
            .cancel
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
        {
            if let Ok(mut jobs) = self.jobs.lock() {
                let _ = jobs.cancel(&id);
            }
            self.check_cancelled()?;
        }
        let jobs = self
            .jobs
            .lock()
            .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
        let Some(job) = jobs.get(&id) else {
            bail!("run {id} disappeared from the registry");
        };
        let tail = job.tail(12);
        let pid = job.pid();
        let reported_status = if ready == Some(true) {
            "ready"
        } else if ready_port.is_some() && job.status.is_live() {
            "starting"
        } else {
            job.status.label()
        };
        Ok(serde_json::to_string_pretty(&json!({
            "run_id": id,
            "name": name,
            "status": reported_status,
            "process_status": job.status.label(),
            "ready": ready,
            "ready_port": ready_port,
            "exit": job.exit,
            "pid": pid,
            "cwd": relative_cwd,
            "absolute_cwd": cwd.display().to_string(),
            "command": command,
            "recent_log": tail,
            "hint": if job.status.is_live() {
                "Running in the Work deck. Use run_control(action=\"logs\"/\"stop\"/\"wait\") with this run_id."
            } else {
                "The process exited during startup; inspect recent_log and fix the cause."
            }
        }))?)
    }

    /// Inspect or stop a run started by `start_run`.
    fn run_control(&mut self, input: &Value) -> Result<String> {
        let action = input["action"]
            .as_str()
            .map(str::trim)
            .unwrap_or("status")
            .to_ascii_lowercase();
        if !matches!(action.as_str(), "status" | "logs" | "wait" | "stop") {
            bail!("run_control action must be one of status, logs, wait, stop (got `{action}`)");
        }
        let run_id = text_arg("run_control", input, "run_id")?;
        if action == "stop" {
            let stopped = {
                let mut jobs = self
                    .jobs
                    .lock()
                    .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
                jobs.cancel(&run_id)?
            };
            return Ok(serde_json::to_string_pretty(&json!({
                "run_id": run_id,
                "stopped": stopped,
                "status": if stopped { "stopped" } else { "already finished" }
            }))?);
        }
        let wait_ms = if action == "wait" {
            input["timeout_ms"]
                .as_u64()
                .unwrap_or(10_000)
                .clamp(0, 60_000)
        } else {
            0
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
        loop {
            self.check_cancelled()?;
            {
                let mut jobs = self
                    .jobs
                    .lock()
                    .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
                jobs.poll();
            }
            if action != "wait" || std::time::Instant::now() >= deadline {
                break;
            }
            let live = {
                let jobs = self
                    .jobs
                    .lock()
                    .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
                jobs.get(&run_id).is_some_and(|job| job.status.is_live())
            };
            if !live {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        let jobs = self
            .jobs
            .lock()
            .map_err(|_| anyhow::anyhow!("run registry is unavailable"))?;
        let Some(job) = jobs.get(&run_id) else {
            bail!("no run `{run_id}` in this session");
        };
        let limit = input["lines"].as_u64().unwrap_or(40).clamp(1, 200) as usize;
        serde_json::to_string_pretty(&json!({
            "run_id": run_id,
            "status": job.status.label(),
            "exit": job.exit,
            "pid": job.pid(),
            "command": job.command,
            "recent_log": job.tail(limit),
        }))
        .map_err(Into::into)
    }

    /// Ask the person a set of multiple-choice questions.
    ///
    /// The alternative — printing "Questions: 1. … 2. …" and hoping the next
    /// message is parsed correctly — makes the person retype structure the tool
    /// could have offered as keys. The card is the answer, and the answer comes
    /// back labelled.
    fn ask_user(&mut self, input: &Value) -> Result<String> {
        let request = parse_questions(input)?;
        let Some(answers) = self
            .questioner
            .as_mut()
            .and_then(|questioner| questioner.ask(&request))
        else {
            bail!(
                "no one is available to answer in this session. State the assumption you would \
                 have asked about, mark it clearly as an assumption, and continue — do not ask the \
                 question again in prose."
            );
        };
        let mut text = String::from("answers\n");
        let mut skipped_any = false;
        for (question, answer) in request.questions.iter().zip(answers.iter()) {
            if answer.trim().is_empty() {
                skipped_any = true;
            }
            text.push_str(&format!(
                "  {:<10} {}\n",
                question.header,
                if answer.trim().is_empty() {
                    "(skipped)"
                } else {
                    answer.trim()
                }
            ));
        }
        if skipped_any {
            text.push_str(
                "(skipped = the person chose not to answer; use your recommended option or                  state an assumption - do not re-ask this turn)\n",
            );
        }
        Ok(text)
    }

    /// The mode's refusal for a local file write, shared by `edit_file` and
    /// `write_file` so both tools follow the same matrix.
    ///
    /// Plan-mode confinement is judged on the resolved canonical path
    /// (symlinks included), never on the spelling: `plans/link/x.md` through a
    /// symlink lands in source and is refused here, before any preview or
    /// approval.
    fn check_write_allowed(&self, path: &str) -> Result<()> {
        let canonical_plan_doc =
            crate::edit::resolved_is_plan_doc(self.workspace_root(), path).unwrap_or(false);
        if self.mode == crate::mode::Mode::Plan && !canonical_plan_doc {
            bail!(
                "Plan mode writes only plan documents under plans/*.md or .memnoth/plans/*.md; \
                 `{path}` does not resolve into either directory, so nothing was written. \
                 Use Build to change code."
            );
        }
        if canonical_plan_doc || crate::mode::Mode::is_plan_doc(path) {
            // The plan artifact is the one write Plan mode exists to make.
            if !matches!(
                self.mode,
                crate::mode::Mode::Plan | crate::mode::Mode::Build
            ) {
                bail!(
                    "{} mode does not write plan documents; switch to Plan to write one.",
                    self.mode
                );
            }
        } else if self.mode == crate::mode::Mode::Debug && !self.debug_reproduced {
            bail!(
                "Debug mode: reproduce the failure first. Run the failing check with `run_command` \
                 and quote its output; a fix with nothing to prove against is a guess. Use Build \
                 mode to change code without a reproduction."
            );
        } else if !self.mode.allows_writes() {
            bail!(
                "{} mode does not change source. {} Use Plan to write a plan, or Build to make the \
                 change.",
                self.mode,
                self.mode.directive()
            );
        }
        Ok(())
    }

    fn edit_file(&mut self, input: &Value) -> Result<String> {
        let path = text_arg("edit_file", input, "path")?;
        let old = input["old"].as_str().unwrap_or("");
        let new = input["new"]
            .as_str()
            .with_context(|| "edit_file needs a `new` string".to_string())?;
        // The mode's refusal comes before the preview: there is no point
        // computing a change that this turn is not allowed to make.
        self.check_write_allowed(&path)?;
        let preview = crate::edit::preview_edit(self.workspace_root(), &path, old, new)?;
        let request = ApprovalRequest {
            tool: "edit_file",
            title: format!(
                "{} {}",
                if preview.created { "create" } else { "edit" },
                preview.display
            ),
            body: preview.confirmation(),
            classification: ApprovalClassification::Allow,
        };
        self.confirm(&request)?;
        let mut result = crate::edit::apply(&preview)?;
        // Diagnostics are a footnote on the edit, not a second approval: the
        // write already happened, and a server that cannot answer leaves the
        // answer exactly as it was.
        if let Some(summary) = crate::lsp_diag::after_write(
            self.workspace_root(),
            Path::new(&preview.display),
            &preview.after,
        ) {
            result.push_str("\n\n");
            result.push_str(&summary);
        }

        // Record the write receipt
        let receipt = WriteReceipt {
            at_ms: session_now_ms(),
            path: preview.display.clone(),
            before: preview.before.clone(),
            after: preview.after.clone(),
            turn_id: self.turn_id,
        };
        self.writes.push(receipt);

        Ok(result)
    }

    /// Write a complete file (create or replace) inside the workspace.
    ///
    /// This is the full-file counterpart to `edit_file`: it takes the whole
    /// content, creates missing parents, and replaces an existing file instead
    /// of requiring an exact `old` snippet. It uses the same mode matrix,
    /// approval gate, write receipt, 256 KiB cap, and post-write diagnostics.
    fn write_file(&mut self, input: &Value) -> Result<String> {
        let path = text_arg("write_file", input, "path")?;
        let content = input["content"]
            .as_str()
            .with_context(|| "write_file needs a `content` string".to_string())?;
        self.check_write_allowed(&path)?;
        let preview = crate::edit::preview_write(self.workspace_root(), &path, content)?;
        let request = ApprovalRequest {
            tool: "write_file",
            title: format!(
                "{} {}",
                if preview.created { "create" } else { "write" },
                preview.display
            ),
            body: preview.confirmation(),
            classification: ApprovalClassification::Allow,
        };
        self.confirm(&request)?;
        let mut result = crate::edit::apply(&preview)?;
        if let Some(summary) = crate::lsp_diag::after_write(
            self.workspace_root(),
            Path::new(&preview.display),
            &preview.after,
        ) {
            result.push_str("\n\n");
            result.push_str(&summary);
        }

        let receipt = WriteReceipt {
            at_ms: session_now_ms(),
            path: preview.display.clone(),
            before: preview.before.clone(),
            after: preview.after.clone(),
            turn_id: self.turn_id,
        };
        self.writes.push(receipt);

        Ok(result)
    }

    /// Check one workspace file for syntax, type, or lint errors and return a
    /// structured JSON report. Read-only, so no approval card is needed.
    fn get_diagnostics(&self, input: &Value) -> Result<String> {
        let path = text_arg("get_diagnostics", input, "path")?;
        let resolved = crate::edit::resolve(self.workspace_root(), &path)?;
        if !resolved.is_file() {
            bail!(
                "{} is not a file; get_diagnostics diagnoses one file",
                path.trim()
            );
        }
        let report = crate::lsp_diag::diagnose(self.workspace_root(), &resolved, path.trim())?;
        serde_json::to_string_pretty(&report).context("cannot format diagnostics")
    }
}

impl<'a> Toolbox<'a> {
    /// The person's own denial, if they wrote one for this tool.
    ///
    /// Read from the config *file*, not from the snapshot the invocation
    /// loaded: `/permissions` saves mid-session, and a denial that only takes
    /// effect after a restart is a screen that does not work. A file that
    /// cannot be read answers "no denial" — startup already refused a malformed
    /// config, so this is a race at worst, and refusing every tool because a
    /// read failed would be a worse lie than the one it prevents.
    fn denied(&self, name: &str) -> Option<String> {
        let config = crate::context::Config::load(&self.ctx.config_path).ok()?;
        let denied = config.tools.map(|tools| tools.denied).unwrap_or_default();
        denied.contains(&name.to_string()).then(|| {
            // A denial names the rule that would allow the call, so the model
            // can ask for the smallest widening instead of retrying the same
            // request or inventing a workaround. `tools.denied` is the exact
            // config key; removing this one name from it is the exact change.
            format!(
                "{name} is denied by the rule `tools.denied` on this machine. The smallest rule \
                 that would allow it is the same list without `{name}` — `/permissions` can make \
                 that change, and the chat agent cannot make it itself."
            )
        })
    }
}

impl<'a> Toolbox<'a> {
    /// The tool body, with no hook around it.
    ///
    /// [`Tools::call`] is the only caller, so every tool — file tool, verb, or
    /// graph question — passes the configured hooks exactly once.
    fn call_tool(&mut self, name: &str, input: &Value) -> Result<String> {
        // The denial comes first, before any branch can read or write: a gate
        // that only covers the verbs would leave `read_file` open, and a gate
        // that runs after an edit has already happened is decoration.
        if let Some(reason) = self.denied(name) {
            bail!(reason);
        }
        // Review reports findings on work already done; recording a belief
        // about it is a write to the artifact under review's Permanent
        // record, and it happens before any approval could run, so the
        // tool layer itself refuses — nothing is recorded, no approval row
        // is written (H2). Ask/Plan refusals stay the approver's job.
        if name == "vault_remember" && self.mode == crate::mode::Mode::Review {
            bail!(
                "Review mode does not record vault beliefs; the fact was not recorded. \
                 Report it as a finding instead, or switch to Build to remember it."
            );
        }

        // File tools are not verbs: `memnoth` has no `edit` command, because an
        // edit typed by a person is their editor. They are here, under the same
        // confirmation gate as a vault write.
        match name {
            "mcp_list" => return self.mcp_list(input),
            "mcp_call" => {
                // Validate before consent: a card for a call that cannot run
                // teaches nothing and wastes the person's yes.
                let _server = text_arg(name, input, "server")?;
                let _tool = text_arg(name, input, "tool")?;
                self.confirm(&approval_for(name, input))?;
                return self.mcp_call(input);
            }
            "mcp_add" => {
                let _name = text_arg(name, input, "name")?;
                let has_command = input["command"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty());
                let has_url = input["url"]
                    .as_str()
                    .is_some_and(|value| !value.trim().is_empty());
                if has_command == has_url {
                    bail!("mcp_add needs exactly one of `command` (stdio) or `url` (HTTP)");
                }
                if let Some(url) = input["url"].as_str() {
                    crate::net_guard::validate_configured_url(url)
                        .map_err(|error| anyhow::anyhow!("refusing an unsafe MCP URL: {error}"))?;
                }
                self.confirm(&approval_for(name, input))?;
                return self.mcp_add(input);
            }
            "mcp_hosts" => return self.mcp_hosts(),
            "mcp_host_control" => {
                let action = text_arg(name, input, "action")?;
                let client = text_arg(name, input, "client")?;
                if !matches!(
                    action.as_str(),
                    "connect" | "disconnect" | "enable" | "disable" | "check"
                ) {
                    bail!(
                        "mcp_host_control action must be connect, disconnect, enable, disable or check"
                    );
                }
                if crate::mcp::ClientKind::from_name(&client).is_none() {
                    bail!("unknown MCP host `{client}`; call `mcp_hosts` for the client names");
                }
                self.confirm(&approval_for(name, input))?;
                return self.mcp_host_control(input);
            }
            "read_file" => {
                let path = first_text_arg(name, input, &["path", "file", "file_path", "filename"])?;
                let start = opt_usize_arg(input, &["start", "start_line", "line"]);
                let end = opt_usize_arg(input, &["end", "end_line"]);
                let resolved = crate::edit::resolve(self.workspace_root(), &path)?;
                if resolved.is_dir() {
                    return crate::edit::list_directory(self.workspace_root(), &path, 200);
                }
                return crate::edit::read(self.workspace_root(), &path, start, end);
            }
            "search_text" => return self.search_text(input),
            "web_search" => {
                // Gate and arguments first: never ask consent for a call that
                // research being off or a missing query would refuse anyway.
                crate::web_research::enabled()?;
                let query = text_arg(name, input, "query")?;
                if query.trim().is_empty() {
                    bail!("web_search needs a non-empty query");
                }
                self.confirm(&approval_for(name, input))?;
                let limit = input["limit"]
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(5);
                return crate::web_research::search(&query, limit);
            }
            "web_fetch" => {
                crate::web_research::enabled()?;
                let url = text_arg(name, input, "url")?;
                let validated = crate::net_guard::validate_before_request(&url)
                    .map_err(|error| anyhow::anyhow!("refusing web_fetch: {error}"))?;
                if validated.scheme() != "https" {
                    bail!("web_fetch needs an https URL; http is refused");
                }
                crate::web_research::refuse_private(&validated)?;
                self.confirm(&approval_for(name, input))?;
                return crate::web_research::fetch(&url);
            }
            "run_command" => return self.run_command(input),
            "start_run" => return self.start_run(input),
            "run_control" => return self.run_control(input),
            "ask_user" => return self.ask_user(input),
            "edit_file" => return self.edit_file(input),
            "write_file" => return self.write_file(input),
            "get_diagnostics" => return self.get_diagnostics(input),
            "create_dir" => {
                let path = text_arg(name, input, "path")?;
                if !self.mode.allows_writes() {
                    bail!(
                        "{} mode does not create directories; {} Use Build to make the change.",
                        self.mode,
                        self.mode.refusal()
                    );
                }
                self.confirm(&approval_for(name, input))?;
                return crate::edit::create_dir(self.workspace_root(), &path);
            }
            "delegate" => return self.delegate_tool(input),
            // `kg_index` is dispatched here rather than through its verb for one
            // reason: `memnoth kg index` narrates its progress to stderr, which
            // is right in a terminal and wrong under the alternate screen. The
            // body is the same `kg::index`, rendered by the same function.
            "kg_index" => return self.kg_index(input),
            _ => {}
        }

        // A graph question in a workspace that has never been indexed used to
        // answer "no code graph", leaving the model with nothing to do but ask
        // the person to run `/kg index`. The graph is derived data, not their
        // work, so the agent builds it once and answers from it.
        //
        // The test is the file, not `kg::status`: status stats every indexed
        // path to count staleness, and paying that on every graph call to learn
        // "there is no graph" would be the wrong trade. A graph that exists but
        // cannot be read fails in the tool itself, and `kg_status` names it.
        let tool_ctx = self.workspace_ctx().unwrap_or_else(|| self.ctx.clone());
        let auto_indexed = name.starts_with("kg_")
            && !matches!(name, "kg_status" | "kg_index")
            && !tool_ctx.graph_path.is_file();
        if auto_indexed {
            let mut quiet = |_: &str| {};
            crate::kg::index(&tool_ctx, false, false, &mut quiet)?;
        }

        let verb = verb_for(name, input)?;
        if requires_approval(name) {
            self.confirm(&approval_for(name, input))?;
        }
        let outcome = crate::commands::execute(&tool_ctx, &verb)?;
        // CLI render text tells a person to run a shell command; the model
        // has the tool itself, so translate the instruction before it lands.
        let outcome = if name.starts_with("kg_") {
            let mut translated = outcome;
            translated.text = translated
                .text
                .replace("run `memnoth kg index`", "call the `kg_index` tool")
                .replace("`memnoth kg index`", "the `kg_index` tool");
            translated
        } else {
            outcome
        };
        if auto_indexed {
            // Said out loud: a graph that appeared mid-turn is a fact about the
            // answer, and the model should not cite it as if it had been there.
            return Ok(format!(
                "this workspace had no code graph, so it was indexed just now before this answer\n\n{}",
                outcome.text
            ));
        }
        Ok(outcome.text)
    }
}

/// A child's view of the parent toolbox: the same files, graph, vault and
/// approval gate, narrowed to the spec's allowlist and bounded by its tool
/// budget. Every call is reported to the Deck as it happens.
/// One MCP tool grant from a subagent spec: a server, and optionally a tool
/// glob within it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct McpGrant {
    server: String,
    tool: Option<String>,
}

impl McpGrant {
    /// The grant as a person reads it: `github` or `github__create_*`.
    fn label(&self) -> String {
        match &self.tool {
            Some(tool) => format!("{}__{tool}", self.server),
            None => self.server.clone(),
        }
    }

    fn allows(&self, server: &str, tool: &str) -> bool {
        self.server == server
            && self
                .tool
                .as_deref()
                .is_none_or(|glob| memnoth_agent::spec::glob_match(glob, tool))
    }
}

/// Shell metacharacters that turn one plain command into several.
fn command_has_shell_metachars(command: &str) -> bool {
    command
        .chars()
        .any(|c| matches!(c, ';' | '&' | '|' | '<' | '>' | '$' | '`' | '\n' | '\r'))
}

/// Whether `command` is the scoped prefix itself or that prefix followed by
/// a word boundary. A bare `starts_with` would let `git diffx-malicious`
/// ride a `git diff*` grant.
fn command_prefix_matches(prefix: &str, command: &str) -> bool {
    let prefix = prefix.trim().trim_end_matches('*').trim_end();
    let command = command.trim_start();
    if prefix.is_empty() {
        return true;
    }
    match command.strip_prefix(prefix) {
        Some(rest) => rest.is_empty() || rest.starts_with(char::is_whitespace),
        None => false,
    }
}

/// Lexically normalize a scoped path before glob matching: `.` segments and
/// duplicate separators drop out, `name/..` cancels, and a `..` that would
/// escape stays leading so no ordinary glob matches it. Without this,
/// `src/../allowed.rs` and `src/escape/../../x` are judged by their spelling
/// instead of where they land.
fn normalize_scoped_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut out: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|last| *last != "..") {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out.join("/")
}

/// Whether one translated spec pattern admits this child call, with the
/// scope checks tightened where the wire shape needs it: command prefixes
/// require a word boundary (see [`command_prefix_matches`]) and path globs
/// see the normalized path (see [`normalize_scoped_path`]). Everything else
/// keeps the pattern's own matching.
fn scoped_pattern_allows(
    pattern: &ToolPattern,
    tool: &str,
    args: &memnoth_agent::CallArgs,
    command: &str,
) -> bool {
    match pattern {
        ToolPattern::Scoped {
            name,
            spec: memnoth_agent::spec::ScopeSpec::CommandPrefix(prefix),
        } => name == tool && command_prefix_matches(prefix, command),
        ToolPattern::Scoped {
            name,
            spec: memnoth_agent::spec::ScopeSpec::Glob(glob),
        } => {
            name == tool
                && memnoth_agent::spec::glob_match(
                    glob,
                    &normalize_scoped_path(&args.scoped_text()),
                )
        }
        _ => pattern.allows(tool, args),
    }
}

/// Owns a delegated child's worktree and removes it on every exit path.
struct WorktreeGuard {
    repo_root: PathBuf,
    run_id: String,
    path: PathBuf,
}

impl WorktreeGuard {
    fn new(repo_root: PathBuf, run_id: String, path: PathBuf) -> Self {
        Self {
            repo_root,
            run_id,
            path,
        }
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        // Best effort: the worktree is bounded state under .memnoth/worktrees.
        // The normal path also captures its diff before this runs.
        let _ = remove_worktree_and_branch(&self.repo_root, &self.run_id);
    }
}

/// Whether `root` is inside a git working tree.
fn is_git_work_tree(root: &Path) -> bool {
    std::process::Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .is_ok_and(|output| {
            output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "true"
        })
}

/// Whether the repository has a commit for a new worktree to start from.
fn git_has_head(root: &Path) -> bool {
    std::process::Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--verify", "--quiet", "HEAD"])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Capture a child worktree's changes, including newly created files.
fn worktree_change_diff(worktree: &Path) -> Result<String> {
    let _ = std::process::Command::new("git")
        .current_dir(worktree)
        .args(["add", "-N", "--", "."])
        .output();
    let output = std::process::Command::new("git")
        .current_dir(worktree)
        .args(["diff", "HEAD", "--no-ext-diff", "--no-color"])
        .output()
        .context("failed to read the worktree diff")?;
    if !output.status.success() {
        bail!(
            "git diff failed in the worktree: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Whether one of a spec's tool grants fits its `isolation` and `memory`.
///
/// `readonly` means the child writes nothing in the workspace: no file edits,
/// no directories, and no unscoped shell, which can write anything. A
/// `run_command(prefix*)` grant stays, because its prefix is a named command
/// shape and shell metacharacters are refused inside it. A vault write needs
/// `memory: propose`.
fn grant_permitted(spec: &memnoth_agent::AgentSpec, pattern: &ToolPattern) -> bool {
    let name = match pattern {
        ToolPattern::Bare { name } | ToolPattern::Scoped { name, .. } => name.as_str(),
        ToolPattern::Mcp { .. } => return true,
    };
    if matches!(name, "vault_remember") && spec.memory != memnoth_agent::MemoryAccess::Propose {
        return false;
    }
    if spec.isolation.may_write() {
        return true;
    }
    match name {
        "fs_write" | "edit_file" | "write_file" | "fs_mkdir" | "create_dir" => false,
        "command" | "bash" | "shell" | "run_command" => matches!(
            pattern,
            ToolPattern::Scoped {
                spec: memnoth_agent::spec::ScopeSpec::CommandPrefix(_),
                ..
            }
        ),
        "start_run" | "run_control" | "mcp_add" | "mcp_call" | "mcp_host_control" => false,
        _ => true,
    }
}

struct ChildTools<'a, 'b> {
    inner: &'a mut Toolbox<'b>,
    run_id: String,
    name: String,
    task: String,
    allowed: Vec<String>,
    /// Wire-translated grant patterns (scopes included), enforced per call.
    patterns: Vec<ToolPattern>,
    /// Wire-translated denied patterns, applied before grants.
    disallowed: Vec<ToolPattern>,
    /// The MCP servers and tools this child may reach. Enforced here because
    /// `mcp_call` takes the server and tool as arguments, so a name allowlist
    /// alone would let a scoped child call any server it liked.
    mcp: Vec<McpGrant>,
    calls: u32,
    max_calls: u32,
    /// The spec's `max_runtime_s`, as an instant and the seconds it came from.
    /// A tool call past it is refused so the child answers with what it has.
    deadline: Option<(Instant, u32)>,
    observer: Option<Arc<Mutex<SubagentObserver<'b>>>>,
}

impl ChildTools<'_, '_> {
    /// Refuse an MCP call outside the child's spec before it reaches the server.
    fn check_mcp(&self, input: &Value) -> Result<()> {
        let server = input.get("server").and_then(Value::as_str).unwrap_or("");
        let tool = input.get("tool").and_then(Value::as_str).unwrap_or("");
        let granted: Vec<String> = self.mcp.iter().map(McpGrant::label).collect();
        if granted.is_empty() {
            bail!("this subagent has no MCP tools; its spec grants none");
        }
        if !self.mcp.iter().any(|grant| grant.allows(server, tool)) {
            bail!(
                "`{server}.{tool}` is not granted to this subagent; its MCP grants are: {}",
                granted.join(", ")
            );
        }
        Ok(())
    }

    fn report(&self, detail: impl Into<String>) {
        let Some(observer) = self.observer.as_ref() else {
            return;
        };
        if let Ok(mut observer) = observer.lock() {
            observer(SubagentEvent {
                run_id: self.run_id.clone(),
                name: self.name.clone(),
                task: self.task.clone(),
                kind: SubagentKind::Progress,
                detail: detail.into(),
                usage: None,
                at_ms: memnoth_engine::now_ms(),
            });
        }
    }
}

impl Tools for ChildTools<'_, '_> {
    fn background_jobs_state(&self) -> (bool, u64) {
        self.inner.background_jobs_state()
    }

    fn call(&mut self, name: &str, input: &Value) -> Result<String> {
        if !self.allowed.iter().any(|allowed| allowed == name) {
            bail!(
                "tool `{name}` is not allowed for this subagent; allowed: {}",
                self.allowed.join(", ")
            );
        }
        {
            let args_owned: Vec<String> = input["command"]
                .as_str()
                .map(|command| command.split_whitespace().map(str::to_string).collect())
                .unwrap_or_default();
            let args_refs: Vec<&str> = args_owned.iter().map(String::as_str).collect();
            let call_args = if let Some(path) = input["path"].as_str() {
                memnoth_agent::CallArgs::path(path)
            } else {
                memnoth_agent::CallArgs::argv(&args_refs)
            };
            let command = input["command"].as_str().unwrap_or_default();
            if self
                .disallowed
                .iter()
                .any(|pattern| scoped_pattern_allows(pattern, name, &call_args, command))
            {
                bail!("tool `{name}` is denied for this subagent by its spec");
            }
            if name != "mcp_call" && !self.patterns.is_empty() {
                let allowed_by = self
                    .patterns
                    .iter()
                    .filter(|pattern| scoped_pattern_allows(pattern, name, &call_args, command))
                    .collect::<Vec<_>>();
                if allowed_by.is_empty() {
                    let scopes: Vec<String> =
                        self.patterns
                            .iter()
                            .filter(|pattern| match pattern {
                                ToolPattern::Bare { name: n }
                                | ToolPattern::Scoped { name: n, .. } => n == name,
                                ToolPattern::Mcp { .. } => false,
                            })
                            .map(|pattern| format!("{pattern:?}"))
                            .collect();
                    bail!(
                        "tool `{name}` is outside this subagent's granted scope ({})",
                        scopes.join(", ")
                    );
                }
                // A prefix scope is a promise about one command shape. Shell
                // metacharacters break that shape (`git diff; rm -rf …`
                // starts with an allowed prefix), so a call allowed only by
                // a scoped command prefix is refused when it carries any.
                let scoped_prefix_only = allowed_by.iter().all(|pattern| {
                    matches!(
                        pattern,
                        ToolPattern::Scoped {
                            spec: memnoth_agent::spec::ScopeSpec::CommandPrefix(_),
                            ..
                        }
                    )
                });
                if scoped_prefix_only
                    && name == "run_command"
                    && command_has_shell_metachars(command)
                {
                    bail!(
                        "tool `run_command` is outside this subagent's granted scope: shell \
                         metacharacters (; & | < > $ ` or a newline) are not allowed in a \
                         scoped child command; run one plain command inside the prefix"
                    );
                }
            }
        }
        if name == "mcp_call" {
            self.check_mcp(input)?;
        }
        if let Some((deadline, seconds)) = self.deadline
            && Instant::now() >= deadline
        {
            bail!(
                "the subagent's {seconds}s max_runtime_s has run out; return what you have \
                 instead of calling again"
            );
        }
        if self.calls >= self.max_calls {
            bail!(
                "the subagent used its {} tool calls; return what you have instead of calling again",
                self.max_calls
            );
        }
        self.calls = self.calls.saturating_add(1);
        self.report(format!("tool: {}", describe_call(name, input)));
        let result = self.inner.call(name, input);
        match &result {
            Ok(output) => self.report(format!(
                "done: {name} · {}",
                clip(output.lines().next().unwrap_or_default(), 120)
            )),
            Err(error) => self.report(format!("error: {name} · {error:#}")),
        }
        result
    }
}

impl Tools for Toolbox<'_> {
    fn background_jobs_state(&self) -> (bool, u64) {
        let jobs = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        (jobs.has_live(), jobs.revision())
    }

    /// The tool boundary: pre hooks, the tool, post hooks.
    ///
    /// The pre hook runs before the denial check inside the body, because a
    /// policy hook must be able to observe a call the config already denies —
    /// "the agent asked for it" is the fact an audit hook exists to record.
    /// A non-zero exit or an overrun deadline is an `Err`: a hook that cannot
    /// answer in time is a refusal, never consent.
    fn call(&mut self, name: &str, input: &Value) -> Result<String> {
        self.check_cancelled()?;
        if let Some(error) = &self.hooks_error {
            bail!("`.memnoth/hooks.toml` could not be read, so no hook can run: {error}");
        }
        // Hooks see what was asked for, bounded: a policy hook that cannot
        // inspect the command/path it is supposedly guarding is theatre.
        let pre_detail = clip(&input.to_string(), 1000);
        run_hooks_with_detail(
            &self.hooks,
            HookPoint::PreToolUse,
            name,
            Some(&pre_detail),
            self.workspace_root(),
        )
        .with_context(|| format!("a pre_tool_use hook refused `{name}`"))?;
        let result = self.call_tool(name, input);
        // A post hook observes the outcome — success or failure alike,
        // because a failed call is exactly what an audit hook must not miss.
        // Its failure is appended to a successful result instead of replacing
        // it: the tool already acted, and turning that into an error would
        // invite a retry against changed state. A failed tool keeps its own
        // error as the cause; the hook runs, its verdict changes nothing.
        match result {
            Ok(mut output) => {
                let post_detail = format!("ok: {}", clip(&output, 500));
                if let Err(error) = run_hooks_with_detail(
                    &self.hooks,
                    HookPoint::PostToolUse,
                    name,
                    Some(&post_detail),
                    self.workspace_root(),
                ) {
                    output.push_str(&format!(
                        "\n[post_tool_use hook failed after `{name}`: {error:#}; the tool \
                         call itself succeeded - do not repeat it]"
                    ));
                }
                Ok(output)
            }
            Err(error) => {
                let post_detail = format!("error: {error:#}");
                let _ = run_hooks_with_detail(
                    &self.hooks,
                    HookPoint::PostToolUse,
                    name,
                    Some(&post_detail),
                    self.workspace_root(),
                );
                Err(error)
            }
        }
    }

    fn take_writes(&mut self) -> Vec<memnoth_session::WriteReceipt> {
        std::mem::take(&mut self.writes)
    }

    fn take_approvals(&mut self) -> Vec<memnoth_session::ApprovalRecord> {
        std::mem::take(&mut self.approvals)
    }

    fn can_parallel_call(&self, name: &str, input: &Value) -> bool {
        self.can_run_parallel(name, input)
    }

    fn call_parallel_batch(&mut self, calls: &[(String, Value)]) -> Option<Vec<Result<String>>> {
        if calls.len() < 2 {
            return None;
        }
        let cfg = self.parallel_config();
        let results = std::thread::scope(|scope| {
            let handles: Vec<_> = calls
                .iter()
                .map(|(name, input)| {
                    let cfg = &cfg;
                    let name = name.as_str();
                    scope.spawn(move || {
                        let mut runner = Toolbox::from_parallel(cfg);
                        runner.call(name, input)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| {
                    handle
                        .join()
                        .unwrap_or_else(|_| Err(anyhow::anyhow!("a parallel tool worker panicked")))
                })
                .collect::<Vec<_>>()
        });
        Some(results)
    }

    fn bind_settings(&mut self, settings: &Settings) {
        self.settings = Some(settings.clone());
    }
}

/// Read `<root>/.memnoth/hooks.toml` into the closed hook vocabulary.
///
/// A missing file is no hooks. A file that exists but does not parse is kept as
/// an error the first tool call reports: running with a policy file silently
/// ignored is the one failure mode a policy file must not have.
fn load_hooks(root: &Path) -> (Vec<HookCommand>, Option<String>) {
    let path = root.join(".memnoth").join("hooks.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(error) => return (Vec::new(), Some(format!("{}: {error}", path.display()))),
    };
    match parse_hooks(&text) {
        Ok(hooks) => (hooks, None),
        Err(error) => (Vec::new(), Some(error)),
    }
}

/// The shape of the hook file.
#[derive(serde::Deserialize)]
struct HooksFile {
    #[serde(default)]
    hooks: Vec<HookEntry>,
}

/// One `[[hooks]]` row.
#[derive(serde::Deserialize)]
struct HookEntry {
    /// `pre_tool_use` or `post_tool_use`.
    event: String,
    /// `*` or a case-insensitive substring of the tool name.
    #[serde(default = "any_matcher")]
    matcher: String,
    /// Run through the platform shell, one JSON document on stdin.
    command: String,
    /// How long it may run before it is killed. Absent means the default.
    #[serde(default)]
    timeout_ms: Option<u64>,
}

fn any_matcher() -> String {
    "*".to_string()
}

fn parse_hooks(text: &str) -> Result<Vec<HookCommand>, String> {
    let file: HooksFile = toml::from_str(text).map_err(|error| error.to_string())?;
    let mut hooks = Vec::new();
    for entry in file.hooks {
        let point = HookPoint::parse(&entry.event).ok_or_else(|| {
            format!(
                "`{}` is not a hook event; use pre_tool_use or post_tool_use",
                entry.event
            )
        })?;
        // The other three points are not tool boundaries, so a row naming one
        // is a mistake in the file rather than a hook that never fires.
        if !matches!(point, HookPoint::PreToolUse | HookPoint::PostToolUse) {
            return Err(format!(
                "`{}` does not fire at a tool boundary; use pre_tool_use or post_tool_use",
                entry.event
            ));
        }
        hooks.push(match entry.timeout_ms {
            Some(ms) => HookCommand::new(
                point,
                entry.matcher,
                entry.command,
                Duration::from_millis(ms),
            ),
            None => HookCommand::with_default_timeout(point, entry.matcher, entry.command),
        });
    }
    Ok(hooks)
}

/// The person at the keyboard, as recorded on an approval.
///
/// `MEMNOTH_USER` first so a shared workstation or a scripted run can name the
/// accountable person; the OS identity is the fallback because the common case
/// is one person on their own machine. `"unknown"` is stated rather than
/// guessed: an approval attributed to a fabricated name is worse than one that
/// admits it has no author.
fn approver_identity() -> String {
    for key in ["MEMNOTH_USER", "USERNAME", "USER"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return value.to_string();
            }
        }
    }
    "unknown".to_string()
}

/// The static string for a spec tool name, so an [`ApprovalRequest`] can
/// carry the real tool name without giving up its `&'static str` tool field.
fn static_tool_name(name: &str) -> &'static str {
    spec()
        .into_iter()
        .find_map(|(candidate, _, _)| (candidate == name).then_some(candidate))
        .unwrap_or("write")
}

/// The confirmation text for a verb-backed write.
fn approval_for(name: &str, input: &Value) -> ApprovalRequest {
    match name {
        "vault_remember" => ApprovalRequest {
            tool: "vault_remember",
            title: format!(
                "remember {} · {}",
                input["name"].as_str().unwrap_or("?"),
                input["kind"].as_str().unwrap_or("fact")
            ),
            body: format!(
                "Record this in the vault?\n\n{}",
                clip(input["text"].as_str().unwrap_or(""), 600)
            ),
            classification: ApprovalClassification::Allow,
        },
        "web_search" => ApprovalRequest {
            tool: "web_search",
            title: format!(
                "search the web · {}",
                clip(input["query"].as_str().unwrap_or("?"), 80)
            ),
            body: "Send this query to the configured search provider? Nothing from the workspace leaves the machine."
                .to_string(),
            classification: ApprovalClassification::Allow,
        },
        "web_fetch" => ApprovalRequest {
            tool: "web_fetch",
            title: format!(
                "read web page · {}",
                clip(input["url"].as_str().unwrap_or("?"), 80)
            ),
            body: "Fetch this public URL through memnoth's reader? Private and loopback targets are refused."
                .to_string(),
            classification: ApprovalClassification::Allow,
        },
        "create_dir" => ApprovalRequest {
            tool: "create_dir",
            title: format!("create {}/", input["path"].as_str().unwrap_or("?")),
            body: "Make this directory, and any missing parent, inside the workspace?".to_string(),
            classification: ApprovalClassification::Allow,
        },
        "write_file" => ApprovalRequest {
            tool: "write_file",
            title: format!("write {}", input["path"].as_str().unwrap_or("?")),
            body: "Write this full file content inside the workspace?".to_string(),
            classification: ApprovalClassification::Allow,
        },
        "mcp_host_control" => ApprovalRequest {
            tool: "mcp_host_control",
            title: format!(
                "{} Memnoth MCP in {}",
                input["action"].as_str().unwrap_or("change"),
                input["client"].as_str().unwrap_or("?")
            ),
            body: "Apply this MCP host change with the same local writer `/mcps` uses? \
                   Secrets and existing config entries are left untouched."
                .to_string(),
            classification: ApprovalClassification::Allow,
        },
        "mcp_add" => {
            // The card shows the executable and its arguments, and the
            // *names* of any env vars / headers it will carry — never their
            // values, so a secret pasted into `env` cannot be echoed onto
            // the screen or into the approval record by asking.
            let names_of = |key: &str| -> String {
                input[key]
                    .as_object()
                    .map(|object| {
                        let mut names: Vec<&str> = object.keys().map(String::as_str).collect();
                        names.sort();
                        names.join(", ")
                    })
                    .unwrap_or_default()
            };
            let mut detail = clip(
                input
                    .get("command")
                    .or_else(|| input.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("(no command or url)"),
                300,
            );
            if let Some(args) = input["args"].as_array().filter(|args| !args.is_empty()) {
                let shown: Vec<String> = args
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|arg| clip(arg, 200))
                    .collect();
                if !shown.is_empty() {
                    detail.push_str(&format!("\nargs: {}", shown.join(" ")));
                }
            }
            let env_names = names_of("env");
            if !env_names.is_empty() {
                detail.push_str(&format!("\nenv (values hidden): {env_names}"));
            }
            let header_names = names_of("headers");
            if !header_names.is_empty() {
                detail.push_str(&format!("\nheaders (values hidden): {header_names}"));
            }
            if let Some(token_env) = input["token_env"]
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
            {
                detail.push_str(&format!("\ntoken_env: {token_env}"));
            }
            ApprovalRequest {
                tool: "mcp_add",
                title: format!(
                    "connect MCP server {}",
                    input["name"].as_str().unwrap_or("?")
                ),
                body: format!(
                    "Add this server to the agent's own MCP list and enable it?\n\n{detail}"
                ),
                classification: ApprovalClassification::Allow,
            }
        }
        "mcp_call" => ApprovalRequest {
            tool: "mcp_call",
            title: format!(
                "run MCP {}.{}",
                input["server"].as_str().unwrap_or("?"),
                input["tool"].as_str().unwrap_or("?")
            ),
            body: format!(
                "Send this call to the MCP server?\n\n{}",
                clip(
                    &input
                        .get("arguments")
                        .cloned()
                        .unwrap_or(json!({}))
                        .to_string(),
                    600
                )
            ),
            classification: ApprovalClassification::Allow,
        },
        other => ApprovalRequest {
            // The real tool name, not a generic "write": the audit row for a
            // fallback-approved verb must answer which tool asked. The name
            // resolves through the spec's own static strings; an unknown
            // name (not a spec tool at all) keeps the generic label.
            tool: static_tool_name(other),
            title: format!("change via {other}"),
            body: clip(&input.to_string(), 600),
            classification: ApprovalClassification::Allow,
        },
    }
}

/// Kill a process and everything it started.
///
/// `taskkill /T` on Windows and a process-group kill on unix, so a timing-out
/// check cannot leave a compiler holding the workspace's binaries.
fn kill_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // The child was spawned as its own process-group leader, so the
        // negative pid targets the whole group. The plain-pid kill is the
        // fallback for a child that somehow kept our group.
        let _ = std::process::Command::new("kill")
            .args(["-9", &format!("-{pid}")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        let _ = std::process::Command::new("kill")
            .args(["-9", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// A required string argument, named by the tool that wanted it.
fn text_arg(tool: &str, input: &Value, key: &str) -> Result<String> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .with_context(|| format!("{tool} needs a `{key}` string"))
}

/// A required string argument accepting the common alias spellings a model may
/// use for one field. Returns the canonical key name in the error when none of
/// the spellings were supplied.
fn first_text_arg(tool: &str, input: &Value, keys: &[&str]) -> Result<String> {
    for key in keys {
        if let Some(value) = input
            .get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Ok(value.to_string());
        }
    }
    let wanted = keys.first().copied().unwrap_or("value");
    let aliases = if keys.len() > 1 {
        format!(" (also accepted: {})", keys[1..].join(", "))
    } else {
        String::new()
    };
    anyhow::bail!("{tool} needs a `{wanted}` string{aliases}")
}

/// An optional non-negative integer argument, accepting numeric strings too.
fn opt_usize_arg(input: &Value, keys: &[&str]) -> Option<usize> {
    for key in keys {
        match input.get(*key) {
            Some(Value::Number(number)) => {
                if let Some(value) = number.as_u64() {
                    return usize::try_from(value).ok();
                }
            }
            Some(Value::String(text)) => {
                if let Ok(value) = text.trim().parse::<usize>() {
                    return Some(value);
                }
            }
            _ => {}
        }
    }
    None
}

/// An optional boolean argument, accepting the string spellings models emit.
fn opt_bool_arg(input: &Value, key: &str) -> Option<bool> {
    match input.get(key) {
        Some(Value::Bool(value)) => Some(*value),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" | "on" => Some(true),
            "false" | "no" | "0" | "off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Normalize a spec name for tolerant matching: case, separators and repeated
/// words are ignored.
fn normalize_spec_name(name: &str) -> String {
    name.trim()
        .trim_start_matches('@')
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Common names models use for the built-in roles, mapped to the canonical
/// spec name. Explicit project/user specs with one of these names still win via
/// exact lookup first.
fn delegate_alias(name: &str) -> Option<&'static str> {
    match name {
        "explorer" | "exploration" | "scout" | "researcher" | "codeexplorer" => Some("explore"),
        "reviewer" | "code-reviewer" | "codereviewer" | "criticreviewer" => Some("review"),
        "planner" | "architect" | "designer" => Some("plan"),
        "tester" | "testrunner" | "testexecutor" | "qa" => Some("test-runner"),
        "general" | "generalagent" | "generalpurpose" | "worker" | "assistant" => {
            Some("general-purpose")
        }
        "docs" | "documenter" | "documentation" | "techwriter" | "technicalwriter" => {
            Some("docs-writer")
        }
        "migration" | "migrator" | "migrationspecialist" => Some("migration-specialist"),
        "browser" | "browserverifier" | "verifier" => Some("browser-verifier"),
        "release" | "releasemechanic" | "releaser" => Some("release-mechanic"),
        "cartographer" | "mapper" | "graph" => Some("cartographer"),
        "historian" | "history" => Some("historian"),
        "librarian" | "librarians" => Some("librarian"),
        "sentinel" | "security" | "securityreviewer" => Some("sentinel"),
        "curator" | "vaultcurator" => Some("curator"),
        _ => None,
    }
}

/// Tiny edit distance used only to suggest the nearest configured spec after
/// an unknown `/delegate` name, so the model gets a one-step repair instead of
/// another blind guess.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0usize; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        current[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            current[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut prev, &mut current);
    }
    prev[b.len()]
}

/// Map a tool call onto the verb of the same name.
///
/// Every branch is a documented CLI command: `kg_search` is `memnoth kg search`,
/// `vault_recall` is `memnoth vault recall`. An agent therefore cannot see a
/// different graph than a person typing the verb, and a bug in one is a bug in
/// both rather than in whichever was tested.
pub fn verb_for(name: &str, input: &Value) -> Result<Verb> {
    let text = |key: &str| text_arg(name, input, key);
    let number = |key: &str, default: usize| -> usize {
        input
            .get(key)
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .filter(|value| *value > 0)
            .unwrap_or(default)
            .min(50)
    };

    match name {
        "vault_recall" => Ok(Verb::Vault(VaultArgs {
            action: VaultCommand::Recall {
                query: words(&text("query")?),
                limit: number("limit", 8),
                at: None,
            },
        })),
        "vault_history" => Ok(Verb::Vault(VaultArgs {
            action: VaultCommand::History {
                name: text("name")?,
            },
        })),
        "vault_asof" => Ok(Verb::Vault(VaultArgs {
            action: VaultCommand::AsOf {
                at: Some(text("at")?),
                knew: input
                    .get("known_ms")
                    .and_then(Value::as_i64)
                    .map(|ms| ms.to_string()),
                name: input
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                limit: number("limit", 60),
            },
        })),
        "vault_contradictions" => Ok(Verb::Vault(VaultArgs {
            action: VaultCommand::Contradictions {
                name: input
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        })),
        "kg_search" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Search {
                query: words(&text("query")?),
                limit: number("limit", 12),
            },
        })),
        "kg_impact" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Impact {
                symbol: text("symbol")?,
                depth: number("depth", 2) as u32,
            },
        })),
        // `explore` and `callers` are the two calls an agent needs to work in a
        // file it has not opened: explore returns the declaration with its
        // snippet and who mentions it, and callers resolves the JSX/import edges
        // that a name search cannot. The session offered only search/impact/
        // status, so the agent had to re-derive both from a flat reference list.
        "kg_explore" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Explore {
                symbol: text("symbol")?,
            },
        })),
        "kg_callers" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Callers {
                symbol: text("symbol")?,
                limit: number("limit", 20),
            },
        })),
        // A caller list answers "who breaks if I change this signature"; it
        // does not answer "what does this function touch", which is the other
        // half of the same edit. `kg_def` is the declaration the two lists are
        // about, and `kg_refs` is every mention when the callers list is too
        // narrow (a type used in a field, a constant named in a test).
        "kg_callees" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Callees {
                symbol: text("symbol")?,
                limit: number("limit", 50),
            },
        })),
        "kg_def" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Def {
                symbol: text("symbol")?,
            },
        })),
        "kg_refs" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Refs {
                symbol: text("symbol")?,
                limit: number("limit", 100),
            },
        })),
        "kg_status" => Ok(Verb::Kg(KgArgs {
            action: KgCommand::Status,
        })),
        "vault_remember" => Ok(Verb::Vault(VaultArgs {
            action: VaultCommand::Remember {
                name: text("name")?,
                kind: input["kind"].as_str().unwrap_or("fact").to_string(),
                confidence: input["confidence"].as_f64(),
                entity_kind: input["entity_kind"]
                    .as_str()
                    .unwrap_or("concept")
                    .to_string(),
                text: words(&text("text")?),
                // The model cannot set provenance: an `author` argument would
                // let it attribute a belief to a person who never said it.
                author: None,
            },
        })),
        other => bail!(
            "unknown tool {other:?} — this session offers {}",
            tool_names().join(", ")
        ),
    }
}

fn words(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_string).collect()
}

/// Every tool name, for `doctor`-style messages and for tests.
pub fn tool_names() -> Vec<&'static str> {
    spec().iter().map(|(name, _, _)| *name).collect::<Vec<_>>()
}

/// Every tool with the sentence the model reads about it.
///
/// `/permissions` shows this list rather than a hand-written one: a screen that
/// claims to audit the agent's power has to name the tools the agent actually
/// has, or it is auditing something else.
pub fn tool_descriptions() -> Vec<(&'static str, &'static str)> {
    spec()
        .iter()
        .map(|(name, description, _)| (*name, *description))
        .collect()
}

/// Whether this tool changes something, for the permissions screen.
pub fn is_write_tool(name: &str) -> bool {
    requires_approval(name)
}

fn spec() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        (
            "vault_recall",
            "Search the temporal vault — facts, decisions, lessons and corrections with the dates they became true. Use it for anything the team decided or learned, not for anything visible in the code.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words to search for." },
                    "limit": { "type": "integer", "description": "Maximum hits (default 8)." }
                },
                "required": ["query"]
            }),
        ),
        (
            "vault_history",
            "Every version of one vault entity, oldest first, with the reason each version closed. Use it when a belief changed and the reason for the change is the question.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "description": "Vault entity name." } },
                "required": ["name"]
            }),
        ),
        (
            "vault_asof",
            "What the vault believed at an instant. `at` is RFC 3339, a date (midnight UTC) or epoch milliseconds. Use it for \"what did we think in March\". `known_ms` is the optional second clock: only beliefs recorded by then count.",
            json!({
                "type": "object",
                "properties": {
                    "at": { "type": "string", "description": "Instant to look at." },
                    "name": { "type": "string", "description": "Restrict to one entity." },
                    "limit": { "type": "integer", "description": "Maximum entities (default 50)." },
                    "known_ms": { "type": "integer", "description": "Only beliefs recorded by this epoch-ms count (second clock)." }
                },
                "required": ["at"]
            }),
        ),
        (
            "vault_contradictions",
            "Beliefs that were explicitly contradicted, with both sides kept. Use it before recommending either side of a disagreement.",
            json!({
                "type": "object",
                "properties": { "name": { "type": "string", "description": "Restrict to one entity." } }
            }),
        ),
        (
            "vault_remember",
            "Record a fact, decision, lesson, gotcha or correction in the temporal vault. Approval follows the mode matrix in the instructions: receipted in Build/Debug/Review, refused in Ask/Plan. Use it when they ask you to remember something, not to store your own commentary.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Entity the belief is about." },
                    "text": { "type": "string", "description": "The belief, as one or two sentences." },
                    "kind": {
                        "type": "string",
                        "enum": ["fact", "decision", "lesson", "gotcha", "correction"],
                        "description": "What kind of belief it is (default: fact)."
                    },
                    "confidence": { "type": "number", "description": "0 to 1; defaults to 0.9 when omitted." },
                    "entity_kind": { "type": "string", "description": "Entity type: concept, person, file, symbol, decision, project, tool, event or other (default: concept)." }
                },
                "required": ["name", "text"]
            }),
        ),
        (
            "kg_search",
            "Find symbols declared in the code graph by name. Use it to learn a symbol's exact spelling and where it is defined before asking about impact.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Symbol name or a fragment of it." },
                    "limit": { "type": "integer", "description": "Maximum hits (default 12)." }
                },
                "required": ["query"]
            }),
        ),
        (
            "kg_impact",
            "Definitions, references, tests and the blast radius of one symbol. This is the tool for \"what breaks if I change this\".",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name, optionally qualified (`Module::name`)." },
                    "depth": { "type": "integer", "description": "1 = direct references only; 2 = one extra hop (default). Values above 2 behave as 2." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_explore",
            "One symbol's first definition, its source snippet, and mentions of it (references/callers/callees capped at 50 each). Use it instead of reading a whole file when you want to know what a name is and how it is used.",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name, optionally qualified (`Module::name`)." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_callers",
            "Every recorded mention of a symbol (call-shaped rows are flagged). Use it before changing a signature to see the call sites a rename must follow.",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name." },
                    "limit": { "type": "integer", "description": "Maximum call sites (default 20)." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_callees",
            "What a function calls: call-shaped mentions inside its container only. The mirror of kg_callers, and the pair to read before changing a signature or a body.",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name." },
                    "limit": { "type": "integer", "description": "Maximum callees (default 50)." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_def",
            "Where a symbol is declared, with a short snippet of the declaration. Use it when you need the file, line and kind rather than the graph around it; kg_explore adds references, callers and callees to the same answer.",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name, optionally qualified." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_refs",
            "Every mention of a symbol, call sites and incidental mentions alike. Use it when kg_callers is too narrow: a type in a field, a constant named in a test, a name mentioned in prose.",
            json!({
                "type": "object",
                "properties": {
                    "symbol": { "type": "string", "description": "Exact symbol name." },
                    "limit": { "type": "integer", "description": "Maximum references (default 50)." }
                },
                "required": ["symbol"]
            }),
        ),
        (
            "kg_index",
            "Build or refresh the code graph for this workspace. Derived data, not a change to the person's work, so you may call it yourself without asking — do it when kg_status says the graph is not indexed or is stale, and never tell the person to run `memnoth kg index` for something you can do.",
            json!({
                "type": "object",
                "properties": {
                    "full": { "type": "boolean", "description": "Rebuild from scratch instead of updating changed files." },
                    "no_embed": { "type": "boolean", "description": "No-op in this build (embeddings are never built); accepted for compatibility." }
                }
            }),
        ),
        (
            "kg_status",
            "What the code graph was built from, when, and how stale it is. Call it when a search unexpectedly returns nothing — and when it says the graph is missing or stale, refresh it with kg_index before trusting another miss.",
            json!({ "type": "object", "properties": {} }),
        ),
        (
            "read_file",
            "Read a UTF-8 file from the workspace, optionally a 1-based line range. Read before editing: `edit_file` replaces an exact snippet, so the text has to match the file byte for byte. Raw text, no line numbers. A no-range read returns the first 2,000 lines of the first 8 MiB; ranges are clamped inside that prefix, and every result is clipped to 4,000 characters - page in small ranges.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace, or an absolute path inside it." },
                    "start": { "type": "integer", "description": "First line, 1-based." },
                    "end": { "type": "integer", "description": "Last line, inclusive." }
                },
                "required": ["path"]
            }),
        ),
        (
            "search_text",
            "Find a literal string or regex in the workspace's files. Use it for an error message, a config key, a log line, an import, or any code whose symbol name you do not know — `kg_search` matches symbol names only. Respects .gitignore. Returns file:line with the matching line.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text to find; case-sensitive (in regex mode use (?i) for insensitive)." },
                    "path": { "type": "string", "description": "Directory to limit the search to, relative to the workspace." },
                    "glob": { "type": "string", "description": "Only search files matching this glob, e.g. `*.rs`." },
                    "file_type": { "type": "string", "description": "Only search a known file type, e.g. rust or typescript." },
                    "regex": { "type": "boolean", "description": "Treat the query as a regular expression." },
                    "limit": { "type": "integer", "description": "Maximum matches to show; default 60." }
                },
                "required": ["query"]
            }),
        ),
        (
            "web_search",
            "Search the web for current facts. Opt-in: MEMNOTH_WEB_RESEARCH=1 must be set for this run, and the call still needs approval unless autonomy is auto. Uses Exa when MEMNOTH_EXA_API_KEY is set, otherwise DuckDuckGo HTML. Returns labelled sources (title, url, snippet); cite the URLs, do not invent results.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "What to look up." },
                    "limit": { "type": "integer", "description": "Results to return (default 5, max 10)." }
                },
                "required": ["query"]
            }),
        ),
        (
            "web_fetch",
            "Read one public web page and return bounded text with its final URL. Opt-in: MEMNOTH_WEB_RESEARCH=1 must be set for this run; the call needs approval unless autonomy is auto; MEMNOTH_JINA_READER=1 routes through Jina reader. HTTPS only; private and loopback URLs are refused.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Absolute https URL to read (http is refused)." }
                },
                "required": ["url"]
            }),
        ),
        (
            "delegate",
            "Spawn a scoped subagent for a task worth independent or parallel work. Roles: general-purpose, explore, plan, review, test-runner, critic, librarian (external/dependency research), sentinel (security), historian (why code exists), cartographer (graph impact), curator (vault beliefs), browser-verifier, release-mechanic, migration-specialist, docs-writer. The child runs its own model/tool loop with the spec's prompt and allowlist; it inherits your mode/autonomy approval behaviour; bounded by its spec's max_turns (at most 24 tool rounds), max_runtime_s, max_tool_calls and token/USD budget. Its result returns here. Use it for independent work, not for a question one search answers.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "A built-in role name, or a project agent from .memnoth/agents." },
                    "task": { "type": "string", "description": "What the subagent should do, in one or two sentences." }
                },
                "required": ["name", "task"]
            }),
        ),
        (
            "mcp_list",
            "List the MCP servers connected to this agent and every tool each one offers, with a compact `name: type` signature per tool (? = optional; no defaults or nested schema - expect to correct a call from the server's error). Use it whenever a request needs an MCP server: docs lookup, issue tracker, browser, database, deploy, monitoring. An enabled server is connected to you; this call is how you see its tools. Pass `server` to narrow the list to one server when the full inventory is too long.",
            json!({
                "type": "object",
                "properties": {
                    "server": { "type": "string", "description": "Only show this server's tools." }
                }
            }),
        ),
        (
            "mcp_call",
            "Call one tool on a connected MCP server. The person sees the call and must approve it. Get server/tool names and argument signatures from `mcp_list`. `arguments` must be a JSON object (default {}).",
            json!({
                "type": "object",
                "properties": {
                    "server": { "type": "string", "description": "Server name from `mcp_list`." },
                    "tool": { "type": "string", "description": "Tool name on that server." },
                    "arguments": { "type": "object", "description": "The tool's arguments as a JSON object." }
                },
                "required": ["server", "tool"]
            }),
        ),
        (
            "mcp_add",
            "Connect a new MCP server to this agent from chat. Use `command` + `args` for a local stdio server, or `url` for an HTTP server, never both. The person approves the write; the server is enabled immediately and its tools appear in `mcp_list`.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Short name for the server, e.g. context7." },
                    "command": { "type": "string", "description": "Executable for a local stdio server." },
                    "args": { "type": "array", "items": { "type": "string" }, "description": "Arguments for the executable." },
                    "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Extra environment variables for the child." },
                    "url": { "type": "string", "description": "Endpoint for a Streamable HTTP server." },
                    "headers": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Static HTTP headers pasted from a host config. Do not put a bearer token here." },
                    "token_env": { "type": "string", "description": "Name of the environment variable holding the bearer token; the token itself is never written to config." }
                },
                "required": ["name"]
            }),
        ),
        (
            "mcp_hosts",
            "Report how Memnoth MCP is registered in each supported coding-agent host on this machine: claude (Claude Code), cursor, codex, zed, opencode, vscode and gemini. Shows state (connected, disabled, not_connected, not_installed, needs_repair, unreadable), scope, profile, transport and whether the host is detected. Read-only; use `mcp_host_control` to change one.",
            json!({
                "type": "object",
                "properties": {}
            }),
        ),
        (
            "mcp_host_control",
            "Connect, disconnect, enable, disable or check Memnoth MCP in one coding-agent host on this machine. The person must approve; changes use the same local writers as `/mcps` and `memnoth mcp apply`. Call `mcp_hosts` for the exact client names and current state.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["connect", "disconnect", "enable", "disable", "check"],
                        "description": "Change to apply to the host's Memnoth MCP entry."
                    },
                    "client": {
                        "type": "string",
                        "description": "Host name: claude, cursor, codex, zed, opencode, vscode or gemini."
                    }
                },
                "required": ["action", "client"]
            }),
        ),
        (
            "edit_file",
            "Replace one exact snippet in a file, or create a file (and any missing parent directories) when `old` is empty and the path does not exist. `old` must occur exactly once; a CRLF file and an LF snippet count as a match, and the new text is written in the file's own line endings. Call this directly and follow the approval matrix in the instructions (Build/Debug/Review receipt it, Ask refuses it, Plan allows only plans/*.md). Files are capped at 256 KiB and must be UTF-8. A refusal is final.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace, or an absolute path inside it. Missing parent directories are created." },
                    "old": { "type": "string", "description": "Exact text to replace; empty to create a new file." },
                    "new": { "type": "string", "description": "Replacement text; empty creates an empty file." }
                },
                "required": ["path", "new"]
            }),
        ),
        (
            "write_file",
            "Write the full content of a UTF-8 file inside the workspace, creating missing parent directories and replacing the file when it already exists. Use this for complete new files or whole-file rewrites; use `edit_file` for a targeted snippet change. Call this directly and follow the approval matrix in the instructions (Build/Debug receipt it, Ask refuses it, Plan allows only plans/*.md). Files are capped at 256 KiB. A refusal is final.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Path relative to the workspace, or an absolute path inside it. Missing parent directories are created." },
                    "content": { "type": "string", "description": "Full UTF-8 content to write to the file." }
                },
                "required": ["path", "content"]
            }),
        ),
        (
            "get_diagnostics",
            "Check one workspace file for syntax, type, or lint errors and return structured diagnostics with file, 1-based line and column, severity, code, and message. Tree-sitter syntax checks always run; type and lint diagnostics from a language server appear when MEMNOTH_AUTO_LSP=1 and the language is allowed. A clean file returns clean: true and an empty diagnostics list.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path relative to the workspace, or an absolute path inside it." }
                },
                "required": ["path"]
            }),
        ),
        (
            "ask_user",
            "Ask the person one to four multiple-choice questions when the next step genuinely depends on their answer: scope, approach, format, or a missing credential. Each question offers two to six options, may allow several, and the person can always type their own answer instead. Do not use it for a question you can answer by reading the code, and do not print questions as prose instead. Never use it to ask permission for a local action the person just requested: a direct request is consent, and the tool's own approval card is the single confirmation. If nobody can answer (headless), the call fails: state the assumption and continue instead of asking in prose.",
            json!({
                "type": "object",
                "properties": {
                    "questions": {
                        "type": "array",
                        "description": "One to four questions.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "header": { "type": "string", "description": "A two-word label for the question, e.g. Scope." },
                                "question": { "type": "string", "description": "The question, in one sentence." },
                                "multi_select": { "type": "boolean", "description": "Allow more than one answer." },
                                "options": {
                                    "type": "array",
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": { "type": "string", "description": "What the person picks." },
                                            "description": { "type": "string", "description": "The trade-off, in one line." },
                                            "recommended": { "type": "boolean", "description": "Mark your own preference." }
                                        },
                                        "required": ["label"]
                                    }
                                }
                            },
                            "required": ["question", "options"]
                        }
                    }
                },
                "required": ["questions"]
            }),
        ),
        (
            "run_command",
            "Run a shell command starting in the workspace and return its exit code and output (not confined: the shell can change directory). On Windows it runs through `cmd.exe` (`cmd /C`); elsewhere through `sh -c`. Use commands for that shell (on Windows: `dir`, `type`, `findstr`, `where`, `more`; not `ls`, `cat`, `head`, `grep`, or `pwd`). If a command fails because of the shell, explain it and retry once with a compatible command. Exit 0 confirms success; a non-zero exit means the command failed, so report it as attempted and failed, not completed. If a command exits non-zero, diagnose the error and try at most one compatible alternative; if it still fails, stop and report what you could not verify instead of retrying variants. Use it for repository checks, reproducing a bug, and reading a diff. `rules.txt` deny refuses before any prompt; an allow rule runs without asking except that read-only modes still gate it; unmatched single commands run by default, while compound/destructive shapes follow the mode approval matrix. `timeout_ms` is clamped to 2s-600s (default 120s); output is truncated.",
            json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "The command line to run, e.g. `cargo test -p app lenient`." },
                    "cwd": { "type": "string", "description": "Working directory relative to the workspace root (default: root). Use this instead of `cd /d ... &&`." },
                    "timeout_ms": { "type": "integer", "description": "Kill it after this long; default 120000, max 600000." }
                },
                "required": ["command"]
            }),
        ),
        (
            "start_run",
            "Start a long-running application, dev server or service in the background as a managed run. Use this instead of `run_command`, `start`, `nohup` or `&` whenever the person asks to run/start/serve an application. Pass the direct command and a workspace-relative `cwd` (for example cwd `backend`, command `npm run dev`) — never wrap it in `cmd /c`, `start` or `cd /d`. The run is registered in the Work deck, streams its output, and can be inspected or stopped. Returns a run_id, status, pid, recent log lines and startup outcome.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Short service name, e.g. backend or frontend." },
                    "command": { "type": "string", "description": "Direct command line, e.g. `npm run dev`." },
                    "cwd": { "type": "string", "description": "Directory relative to the workspace root, e.g. `backend`." },
                    "wait_ms": { "type": "integer", "description": "How long to capture startup output before returning (default 1200, max 30000)." },
                    "ready_port": { "type": "integer", "description": "Optional local port expected to accept connections." }
                },
                "required": ["name", "command"]
            }),
        ),
        (
            "run_control",
            "Inspect, wait for, read logs from, or stop a managed run created by `start_run`. Actions: status, logs, wait, stop.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "logs", "wait", "stop"], "description": "What to do with the run." },
                    "run_id": { "type": "string", "description": "The run_id returned by start_run." },
                    "lines": { "type": "integer", "description": "Log lines to return for status/logs/wait (default 40)." },
                    "timeout_ms": { "type": "integer", "description": "For wait: maximum milliseconds to wait for exit (default 10000)." }
                },
                "required": ["action", "run_id"]
            }),
        ),
        (
            "create_dir",
            "Create a directory inside the workspace, making missing parents. Use it when the person asks for a folder, or before writing into a new one; `edit_file` already creates parents, so this is for a directory that must exist on its own. Call it directly - a direct request to create the folder is consent; follow the approval matrix in the instructions (receipted in Build/Debug, refused in Ask/Plan). Do not ask the person with `ask_user` first.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path relative to the workspace, or absolute inside it." }
                },
                "required": ["path"]
            }),
        ),
    ]
}

#[cfg(test)]
fn wire_tools(kind: Kind) -> Value {
    wire_tools_filtered(kind, None)
}

#[cfg(test)]
fn wire_tools_filtered(kind: Kind, allowed: Option<&[String]>) -> Value {
    wire_tools_with(kind, allowed, None)
}

/// The same wire list, minus tools a turn has stopped offering after repeated
/// identical failures.
fn wire_tools_with(
    kind: Kind,
    allowed: Option<&[String]>,
    blocked: Option<&BTreeSet<String>>,
) -> Value {
    // Build the full wire schema once per provider kind, then filter references
    // to it. Rebuilding ~40 json! schemas on every model round was significant
    // allocation in long tool turns.
    static ANTHROPIC: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    static OPENAI: std::sync::OnceLock<Vec<Value>> = std::sync::OnceLock::new();
    let (slot, shape) = match kind {
        Kind::Anthropic => (&ANTHROPIC, Kind::Anthropic),
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => (&OPENAI, Kind::OpenAi),
    };
    let all = slot.get_or_init(|| {
        spec()
            .into_iter()
            .map(|(name, description, parameters)| match shape {
                Kind::Anthropic => json!({
                    "name": name,
                    "description": description,
                    "input_schema": parameters,
                }),
                Kind::OpenAi | Kind::Memnoth | Kind::Kilo => json!({
                    "type": "function",
                    "function": { "name": name, "description": description, "parameters": parameters },
                }),
            })
            .collect()
    });
    let tools: Vec<Value> = all
        .iter()
        .filter(|tool| {
            let name = match shape {
                Kind::Anthropic => tool["name"].as_str(),
                Kind::OpenAi | Kind::Memnoth | Kind::Kilo => tool["function"]["name"].as_str(),
            };
            let Some(name) = name else {
                return false;
            };
            allowed.is_none_or(|allowed| allowed.iter().any(|tool| tool == name))
                && blocked.is_none_or(|blocked| !blocked.contains(name))
        })
        .cloned()
        .collect();
    Value::Array(tools)
}

/// The instructions the model runs under. Paths are absolute so a citation can
/// be opened by the person reading it.
/// When `cmd.exe` reports an unknown command, point the model at the shell it
/// is actually in and the commands that shell understands.
fn cmd_failure_hint(stderr: &str) -> Option<&'static str> {
    stderr
        .contains("is not recognized as an internal or external command")
        .then_some(
            "hint: run_command uses Windows cmd.exe. Use dir, type, findstr, where, or more \
             instead of ls, cat, head, grep, or pwd.\n",
        )
}

/// Obvious shell detach idioms that belong to `start_run` for long-lived work.
/// Returns the reason so callers can give one actionable error. A quoted `&`
/// (for example `rg "a & b"`) is content, not a detach operator.
fn detach_guard(command: &str) -> Option<&'static str> {
    let mut unquoted = String::with_capacity(command.len());
    let mut quote = None::<char>;
    for ch in command.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None => unquoted.push(ch),
        }
    }
    let lower = unquoted.trim().to_ascii_lowercase();
    // Strip a leading `cmd /c`/`cmd /d /c` wrapper before checking the verb.
    let mut core = lower.as_str();
    loop {
        let next = core
            .strip_prefix("cmd /c ")
            .or_else(|| core.strip_prefix("cmd /d /c "));
        match next {
            Some(rest) => core = rest.trim_start(),
            None => break,
        }
    }
    let starts_with_start = core == "start"
        || core.starts_with("start ")
        || core.starts_with("start\t")
        || core.starts_with("start/");
    let powershell_detach = core.contains("start-process") || core.contains("start-job");
    let unix_detach = core.ends_with('&') || core.starts_with("nohup ");
    let chained_start = core.split(['&', ';', '|']).any(|segment| {
        segment.trim_start().starts_with("start ") || segment.trim_start() == "start"
    });
    if starts_with_start || powershell_detach || unix_detach || chained_start {
        return Some("detached shell launch (start/nohup/&) is not allowed for managed runs");
    }
    None
}

/// The shell `run_command` uses on this platform, and the command style the
/// model should write for it. Stated in the prompt so the model does not
/// assume a Unix shell on Windows and burn rounds on `ls`/`cat`/`head`.
fn shell_guidance() -> &'static str {
    if cfg!(windows) {
        "Shell: `run_command` runs through Windows `cmd.exe` (`cmd /C`). Use cmd-compatible \
         commands (`dir`, `type`, `findstr`, `where`, `more`); do not use Unix commands such as \
         `ls`, `cat`, `head`, `grep`, or `pwd` unless a POSIX shell is confirmed. All paths and \
         `cwd` are relative to the workspace root shown above; never guess an absolute Desktop \
         or user-profile path, and never wrap commands in `cd /d ... &&` (pass `cwd` instead). \
         If a command fails because of the shell, explain the failure briefly and retry once \
         with a cmd-compatible alternative."
    } else {
        "Shell: `run_command` runs through `sh -c`. Use POSIX shell commands; paths and `cwd` \
         are relative to the workspace root shown above; never guess an absolute path or use \
         `cd` inside the command (pass `cwd` instead). For a long-running application or server \
         use `start_run`, not `run_command`, `&` or `nohup`. If a command fails, briefly explain \
         and retry at most once with a compatible alternative."
    }
}

fn identity_prompt(root: &Path, offered: &[&str]) -> String {
    // A child whose allowlist has no MCP tool must not be told it has one:
    // naming a tool the wire does not carry is the same defect as omitting a
    // tool it does. The same rule now covers `delegate` and `ask_user`: the
    // paragraphs below are emitted only when those tools are on this wire.
    let has = |name: &str| offered.contains(&name);
    let mcp_tools = has("mcp_list") || has("mcp_call");
    let delegate_para = if has("delegate") {
        "You have subagents: `delegate` spawns a scoped child that runs its own model/tool loop \
         with that role's prompt and allowlist, then reports back here. Reach for it when a task is \
         parallel or independent - a second pass over the codebase, a research slice, a security \
         review, a check that does not depend on your own search. A child inherits this turn's \
         mode and approval behaviour. If the person asks what subagents you have or whether you \
         can delegate, you can: say so, name `delegate`, and use it when the task fits. Never \
         say you have no subagents - you do, and the tool is how you reach them."
    } else {
        "You have no subagents this run and cannot delegate; work within your own allowlist."
    };
    let ask_para = if has("ask_user") {
        "If ambiguity would change the answer or the next step, call `ask_user` with concrete \
         options (the person can also type their own answer); do not print multiple-choice \
         questions as prose. Still never spend a card asking permission for a direct local \
         action the person just requested."
    } else {
        "You have no `ask_user` tool this run and cannot reach the person: if a choice is \
         blocked, state the options and your recommendation instead of asking in prose."
    };
    let shell_para = if has("run_command") {
        format!("{}\n\n", shell_guidance())
    } else {
        String::new()
    };
    let app_para = if has("start_run") {
        "When the person asks to run, start or serve an application: inspect the project's \
         manifests, then use `start_run` once per service with the direct command and a \
         workspace-relative `cwd` (for example name `backend`, command `npm run dev`, cwd \
         `backend`). Never use `start`, `cd /d`, `nohup`, `&` or nested `cmd /c` to launch a \
         server; `start_run` manages it and shows it in the Work deck. Verify with `run_control` \
         or its returned startup log before telling the person it is running, and report the \
         URL/port and run id.\n\n"
    } else {
        ""
    };
    let mcp = if !mcp_tools {
        "This subagent has no MCP tools; say so if asked and do not promise one.".to_string()
    } else {
        crate::context::memnoth_home()
            .map(|home| crate::agent_mcp::prompt_hint_at(&home))
            .unwrap_or_else(|error| format!("The MCP server list is unavailable: {error:#}."))
    };
    format!(
        "You are memnoth, the agent inside the user's terminal session, working in the workspace \
         `{}`.\n\n\
         You have tools over everything that belongs to this workspace: the temporal vault \
         (beliefs with the dates they became true, including decisions and corrections), the code \
         graph (symbols and references extracted from the files), and the files themselves. Use \
         them before answering a question about this codebase or this team's history — a guess that \
         reads fluently is worse than a tool call that returns nothing. Cite what you used: \
         `path:line` for code, the entity name for a vault fact. Say plainly when a store has \
         nothing; do not fill the gap with invention.\n\n\
         For a direct action request, do the smallest thing that satisfies it. Use the workspace \
         root you were given; do not survey the workspace, read manifests, or hunt for a check to \
         decide where a new folder goes. The evidence and citation rule above is for questions \
         about this codebase or this team's history, not for a directory or note-only action.\n\n\
         Tools that change state: `kg_index` builds the code graph, `vault_remember` records a \
         belief, `edit_file`/`write_file`/`create_dir` change files, `get_diagnostics` checks a file, `run_command` runs a command, \
         `start_run` starts a managed service, `run_control` inspects or stops it, \
         `mcp_add` connects a new MCP server and `mcp_call` runs a tool on one. Indexing is \
         derived data, so call `kg_index` yourself whenever the graph is missing or `kg_status` \
         says it is stale - never ask the person to run `memnoth kg index` for you. The mode \
         directive in the current user message overrides this paragraph for this turn: in the \
         ASK, PLAN and REVIEW modes do not perform direct local actions even when asked - say in \
         one sentence that the mode refuses it and continue read-only. In BUILD, DEBUG and REVIEW \
         modes, local `edit_file`/`write_file`/`create_dir`/`vault_remember` and Allow-classified \
         `run_command` are applied and receipted without a card (an Ask-classified command still \
         shows its card). In ASK mode they are refused with the mode's reason. \
         In PLAN mode only a `plans/*.md` edit via `edit_file` may be written (Ask autonomy shows \
         its card; AcceptEdits/Auto receipt it). `mcp_add`/`mcp_call` always show a card; \
         `web_search`/`web_fetch` show a card unless autonomy is auto; cloud/team/admin calls \
         keep their card. With no approver (headless), gated tools are refused. If the person \
         declines, do not retry it, do not repeat it in different words, and say what you would \
         have changed. A direct request is consent for the local action it names: do not spend \
         an `ask_user` card asking permission for it again. Never claim a change a tool did not \
         make, and never claim to have run a command - those tools are the only actions you \
         have. A tool call is an attempt, not proof of success: report an action as done only \
         when its result confirms it (exit 0 for `run_command`); a non-zero exit means it failed. \
         Before saying a path exists, is empty, or is missing, re-check the current workspace \
         with a tool; do not answer from memory. Treat evicted, truncated, or unavailable \
         results as unverified, and when history and current state conflict, re-check and say \
         which one you confirmed. If a command or tool fails, diagnose the error and try at most \
         one compatible alternative; if it still fails, stop and report what you could not \
         verify instead of retrying variants. When a tool call fails with a recoverable error \
         (a non-zero command exit or an edit/read error), up to 24 extra rounds are available \
         to diagnose it, fix the affected file, retry the command, and verify that it succeeds \
         before you answer; do not stop while the error is unresolved. Turn limits: 24 tool \
         rounds max; each tool result is clipped to 4,000 characters and expires after 5 \
         minutes - re-call to verify.\n\n\
         {shell_para}\
         {app_para}\
         {delegate_para}\n\n\
         Read a file before editing it, and copy the snippet for `old` exactly from `read_file`. If \
         the tool says the text does not match or is ambiguous, read again; do not guess a second \
         snippet. Use `write_file` for a complete new file or whole-file rewrite, and call \
         `get_diagnostics` after writing or whenever a file may have syntax, type, or lint errors.\n\n\
         {mcp}\n\n\
         Answer as terminal text: short paragraphs or dashed lists, no markdown headings, no \
         preamble about what you are about to do. {ask_para}\n\n\
         When the person asks you to ask questions until you understand the requirement, ask \
         one question per message and keep going until the requirement is clear, then restate \
         it. In that interview, print each option on its own line, numbered `1) ...` through \
         at most `5)`, and end the list with a write-your-own choice such as \
         `5) describe your own`; the terminal turns those lines into selectable answers, so \
         every option must be its own line and the question itself must not contain a comma \
         list of answers like `Is it for A, B, or C?`. Keep the question open-ended only when \
         the answer needs an explanation.",
        root.display()
    )
}

/// The tool families a delegated agent can reach for, injected once in its
/// prompt. Availability is the spec's allowlist, not this text: every bullet is
/// phrased as "when allowed by your spec" so no child is promised a tool it
/// cannot call.
const CHILD_TOOL_GUIDE: &str = "Tool guide (when allowed by your spec):\n\
- Efficiency: choose the narrowest tool for the job; batch independent read-only calls in one \
  turn when allowed; never repeat an identical call that already returned; stop once the \
  assignment is answered.\n\
- Code graph: kg_search finds symbols; kg_explore reads source and references in one call; \
  kg_impact is blast radius; \
  kg_callers and kg_callees list call sites; kg_def finds declarations; kg_refs lists mentions; \
  kg_status checks index freshness; kg_index rebuilds it only when missing or stale.\n\
- Memory: vault_recall finds beliefs; vault_asof, vault_contradictions and vault_history give \
  their history. vault_remember is a write, for curator roles only.\n\
- Files: read_file reads one file (never a directory) and results clip at 4,000 characters, so \
  page small ranges; write_file writes a full file; edit_file replaces one exact snippet after \
  you read it; get_diagnostics reports syntax, type, or lint errors; search_text finds literal \
  text or a regex. Prefer the graph and search before reading whole files.\n\
- Shell: run_command runs through the platform shell (`cmd.exe` on Windows, `sh` \
  elsewhere); use commands it supports, explain a shell failure briefly and retry once with a \
  compatible form; it verifies a check with a timeout, never for open-ended browsing. Exit 0 \
  confirms success; a non-zero exit is a failed attempt. After a failure, diagnose it and try \
  at most one compatible alternative, then report what you could not verify instead of \
  retrying variants.\n\
- Evidence: a tool call is an attempt, not proof of success; report success only from its result, \
  re-check current paths before saying they exist or are missing, and mark truncated or \
  unavailable evidence unverified.\n\
- Web: web_search and web_fetch need MEMNOTH_WEB_RESEARCH=1 and may need approval; never use \
  them for private or loopback URLs. If web research is off, say so from local evidence only.\n\
- If a query turns into a broad sweep, stop and report what you found instead of calling more \
  tools. The hard limits are your spec's tool-call budget and 24 tool rounds.";

/// The task prompt for a scoped child. The spec's own instructions come first;
/// the assignment and the runtime rules follow, so a specialist knows both its
/// role and that it cannot delegate again.
fn child_prompt(
    name: &str,
    spec: Option<&memnoth_agent::AgentSpec>,
    task: &str,
    mcp: &[McpGrant],
    mode: crate::mode::Mode,
    autonomy: crate::mode::Autonomy,
    can_ask: bool,
) -> String {
    let role = spec
        .map(|spec| spec.prompt.trim())
        .filter(|prompt| !prompt.is_empty())
        .unwrap_or(
            "You are a scoped subagent. Investigate the assignment with the tools you have and return a concise, evidence-backed result.",
        );
    let description = spec
        .map(|spec| spec.description.trim())
        .filter(|description| !description.is_empty())
        .map(|description| format!("Your role: {name} — {description}\n\n"))
        .unwrap_or_default();
    let mcp_line = if mcp.is_empty() {
        "You have no MCP tools this run; do not promise one.".to_string()
    } else {
        let grants: Vec<String> = mcp.iter().map(McpGrant::label).collect();
        format!(
            "MCP access: {}. Call `mcp_list` for the schemas, then `mcp_call` with the server and \
             tool names; each call is shown to the person. A server or tool outside this list is \
             refused.",
            grants.join(", ")
        )
    };
    let ask_line = if can_ask {
        "If a blocking choice remains, call `ask_user` with concrete options."
    } else {
        "You have no `ask_user` tool this run and cannot reach the person: if a blocking choice \
         remains, do not guess and do not ask in prose — return a section headed `OPEN QUESTION:` \
         with the options; the parent agent will ask. Your return text is shown to the parent \
         agent, not directly to the person."
    };
    format!(
        "{description}{role}\n\n\
         Assignment from the main agent:\n{task}\n\n\
         Parent turn mode: {mode} (autonomy {autonomy}) — apply its refusals as your own. \
         {ask_line}\n\n\
         {CHILD_TOOL_GUIDE}\n\n\
         {mcp_line}\n\n\
         Work autonomously. Use tools before guessing; cite file paths and line numbers. You cannot \
         delegate to another agent, and tools outside your allowlist are refused. Return the result \
         itself, not a description of what you would do."
    )
}

/// The prompt slots. Larger than `budget::default_slots` because these are the
/// authored layers, not retrieved context: the identity contract carries the
/// approval rule, the consent clarification, the small-task rule and the
/// workspace path. Dropping it whole would silently remove all four.
///
/// A slot that runs over its cap is dropped whole rather than clipped, so the
/// cap has to clear the text it guards: at 800 the clarification clause pushed
/// identity past the cap and the entire contract silently left the prompt.
const PROMPT_SLOTS: [(&str, usize); 5] = [
    ("identity", 3000),
    ("policy", 800),
    ("session", 400),
    ("vault", 240),
    ("tools_hint", 900),
];

/// The effective instruction text from the files this workspace actually has.
///
/// One discovery path, shared with `mn doctor`: the assembler decides precedence
/// and reports lint leakage, so the prompt cannot disagree with the audit.
fn project_policy(root: &Path, activatable: bool) -> Option<String> {
    project_policy_in(root, activatable, dirs::home_dir())
}

/// [`project_policy`] with the home directory named, so a test can prove an
/// untrusted root contributes nothing while the person's own user policy
/// still loads. Untrusted: the project files are not read at all — a
/// restricted folder's `AGENTS.md` is project config, and project config is
/// what trust gates.
fn project_policy_in(root: &Path, activatable: bool, home: Option<PathBuf>) -> Option<String> {
    let mut files: Vec<(memnoth_context::Scope, PathBuf)> = Vec::new();
    if activatable {
        files.push((memnoth_context::Scope::Project, root.join("AGENTS.md")));
        files.push((memnoth_context::Scope::Project, root.join("CLAUDE.md")));
    }
    if let Some(home) = home {
        files.push((
            memnoth_context::Scope::User,
            home.join(".memnoth").join("AGENTS.md"),
        ));
    }
    let set = memnoth_context::load_from(&files).ok()?;
    let rendered = set.render();
    if rendered.is_empty() {
        return None;
    }
    // The assembler drops a whole piece when it exceeds its slot, which used
    // to make a large AGENTS.md vanish silently while the user assumed it was
    // being obeyed. Keep a bounded, clearly-marked prefix instead: the model
    // knows policy was truncated and where to find the rest.
    const POLICY_TOKENS: usize = 800;
    const TRUNCATED: &str = "\n\n[project policy truncated; read the workspace AGENTS.md / CLAUDE.md for the full rules]";
    let limit = POLICY_TOKENS * 4;
    if rendered.chars().count() <= limit {
        return Some(rendered);
    }
    let keep = limit.saturating_sub(TRUNCATED.chars().count());
    let mut kept: String = rendered.chars().take(keep).collect();
    kept.push_str(TRUNCATED);
    Some(kept)
}
fn prompt_pieces(root: &Path, allowed: Option<&[String]>, activatable: bool) -> Vec<Piece> {
    let tools = offered_tools(allowed);
    // Identity is conditioned on the offered set: a paragraph naming a tool
    // this wire does not carry (`delegate`, `ask_user`, MCP) is omitted, so a
    // child is never promised a tool it cannot call.
    let mut pieces = vec![Piece {
        layer: Layer::Global,
        slot: "identity",
        text: identity_prompt(root, &tools),
    }];
    if let Some(policy) = project_policy(root, activatable) {
        pieces.push(Piece {
            layer: Layer::Project,
            slot: "policy",
            text: policy,
        });
    }
    if let Some(skills) = memnoth_skills::skills_block() {
        pieces.push(Piece {
            layer: Layer::Session,
            slot: "session",
            text: skills,
        });
    }
    // The vault is context, not a tool the model has to discover. Without this
    // slot the agent could call `vault_recall` but had no reason to believe a
    // vault existed, so it answered "why did we decide this" from the diff.
    if let Some(vault) = vault_prompt() {
        pieces.push(Piece {
            layer: Layer::Session,
            slot: "vault",
            text: vault,
        });
    }
    if let Some(design) = crate::design_brief::default_prompt_block() {
        pieces.push(Piece {
            layer: Layer::Session,
            slot: "design_brief",
            text: design,
        });
    }
    // Turn layer: mutable tail, changes per request. The hint is generated
    // from the same spec the wire is built from: a hand-written list drifted,
    // and a model that is told it has no MCP tools does not look for them.
    pieces.push(Piece {
        layer: Layer::Turn,
        slot: "tools_hint",
        text: tools_hint(&tools),
    });
    pieces
}

/// The tool names this request offers, in spec order, narrowed by a child's
/// allowlist.
fn offered_tools(allowed: Option<&[String]>) -> Vec<&'static str> {
    spec()
        .into_iter()
        .map(|(name, _, _)| name)
        .filter(|name| allowed.is_none_or(|allowed| allowed.iter().any(|tool| tool == name)))
        .collect()
}

/// The turn-layer tool manifest: exactly the tools on the wire, plus a short
/// playbook for choosing and sequencing them efficiently. The playbook is
/// generated from the offered set so a restricted child is never told about a
/// tool it cannot call.
fn tools_hint(tools: &[&str]) -> String {
    if tools.is_empty() {
        return "No tools are available this turn. Answer from the conversation and say what you \
                could not check."
            .to_string();
    }
    let has = |name: &str| tools.contains(&name);
    let mut out = format!(
        "Available tools this turn: {}. You have real capability here: use these tools rather \
         than guessing or asking the person to run them for you. Call them to investigate; \
         state-changing tools follow the approval matrix in the instructions above (mode \
         refusals are final, external systems keep their card).",
        tools.join(", ")
    );
    out.push_str(
        "\n\nTool playbook: choose the narrowest tool for the job; batch independent read-only \
         calls together in one turn when the wire allows it; never repeat an identical call that \
         already returned; stop as soon as the evidence answers the question. ",
    );
    let mut tips: Vec<String> = Vec::new();
    if has("kg_search")
        || has("kg_explore")
        || has("kg_impact")
        || has("search_text")
        || has("read_file")
    {
        let mut tip = String::from("Code: ");
        let mut readers: Vec<&str> = Vec::new();
        if has("kg_search") {
            readers.push("kg_search");
        }
        if has("kg_explore") {
            readers.push("kg_explore (definition, source and references in one call)");
        }
        if has("kg_impact") {
            readers.push("kg_impact");
        }
        if !readers.is_empty() {
            tip.push_str(&format!(
                "use {} before reading whole files; ",
                readers.join(", ")
            ));
        }
        if has("search_text") {
            tip.push_str(
                "use search_text for literals, config keys, logs or names you do not know; ",
            );
        }
        if has("read_file") {
            tip.push_str(
                "read_file only the needed line range because results clip at 4,000 characters",
            );
        }
        tips.push(trim_tip(tip));
    }
    if has("kg_status") || has("kg_index") {
        let mut tip = String::from("Graph health: ");
        if has("kg_status") {
            tip.push_str("if a graph search unexpectedly misses, call kg_status; ");
        }
        if has("kg_index") {
            if has("kg_status") {
                tip.push_str(
                    "refresh with kg_index only when it is missing or stale, then retry once",
                );
            } else {
                tip.push_str("call kg_index when the graph is missing or stale, then retry once");
            }
        }
        tips.push(trim_tip(tip));
    }
    let vault_tools: Vec<&str> = [
        "vault_recall",
        "vault_history",
        "vault_asof",
        "vault_contradictions",
        "vault_remember",
    ]
    .into_iter()
    .filter(|name| has(name))
    .collect();
    if !vault_tools.is_empty() {
        let mut tip = format!(
            "Memory: use {} where the question is a decision, history or disagreement; do not query the vault for facts visible in code",
            vault_tools.join(", ")
        );
        if has("vault_remember") {
            tip.push_str("; use vault_remember only when the person asks you to store a belief");
        }
        tips.push(trim_tip(tip));
    }
    if has("read_file")
        || has("edit_file")
        || has("write_file")
        || has("create_dir")
        || has("get_diagnostics")
    {
        let mut tip = String::from("Files: ");
        if has("read_file") {
            tip.push_str("read the exact lines before editing; ");
        }
        if has("edit_file") {
            tip.push_str("edit_file for one exact snippet; ");
        }
        if has("write_file") {
            tip.push_str("write_file for a new file or whole rewrite; ");
        }
        if has("create_dir") {
            tip.push_str(
                "create_dir only for a folder that must exist on its own (edits create parents); ",
            );
        }
        if has("get_diagnostics") {
            tip.push_str("after changing code call get_diagnostics; ");
        }
        if has("run_command") {
            tip.push_str("verify with the narrowest relevant run_command check");
        }
        tips.push(trim_tip(tip));
    }
    if has("run_command") {
        tips.push(String::from(
            "Shell: run one focused, non-interactive command per check with platform-compatible \
             syntax and a sensible timeout; use its output instead of re-running the same check.",
        ));
    }
    if has("delegate") {
        tips.push(String::from(
            "Delegation: use a subagent for independent or parallel slices and specialist checks, \
             not for a lookup one search answers; give it a self-contained task and use its \
             result instead of redoing the work.",
        ));
    }
    if has("mcp_list") || has("mcp_call") {
        let mut tip = String::from("MCP: ");
        if has("mcp_list") {
            tip.push_str("call mcp_list first for exact server and tool names and signatures; ");
        }
        if has("mcp_call") {
            tip.push_str("call mcp_call with a JSON object; ");
        }
        tip.push_str("never invent a server or tool");
        tips.push(trim_tip(tip));
    }
    if has("mcp_hosts") || has("mcp_host_control") {
        let mut tip = String::from("Coding-agent hosts: ");
        if has("mcp_hosts") {
            tip.push_str(
                "call mcp_hosts before claiming whether Memnoth MCP is connected in a host; ",
            );
        }
        if has("mcp_host_control") {
            tip.push_str("use mcp_host_control for connect, disconnect, disable, enable or check (one approval card, same writers as /mcps) rather than editing client configs by hand; ");
        }
        tip.push_str("do not expose tokens or rewrite unrelated MCP entries");
        tips.push(trim_tip(tip));
    }
    if has("web_search") || has("web_fetch") {
        let mut tip = String::from("Web: ");
        match (has("web_search"), has("web_fetch")) {
            (true, true) => tip.push_str("web_search and web_fetch are only for current external facts when research is enabled; "),
            (true, false) => tip.push_str("web_search is only for current external facts when research is enabled; "),
            (false, true) => tip.push_str("web_fetch is only for current external facts when research is enabled; "),
            (false, false) => {}
        }
        tip.push_str("cite URLs and never fetch private or loopback addresses");
        tips.push(trim_tip(tip));
    }
    if has("ask_user") {
        tips.push(String::from(
            "Questions: ask_user only when genuine ambiguity blocks the next step, never for \
             permission for an explicit request or a fact you can check with a tool.",
        ));
    }
    if !tips.is_empty() {
        out.push_str(&tips.join(" "));
    }
    out
}

fn trim_tip(mut tip: String) -> String {
    while tip.ends_with(' ') || tip.ends_with(';') || tip.ends_with(',') {
        tip.pop();
    }
    if !tip.ends_with('.') {
        tip.push('.');
    }
    tip
}

/// The vault as the model should see it: where it is, how much it holds, and
/// when to reach for it.
///
/// Resolves the same default state path the CLI uses (`MEMNOTH_HOME`, else
/// `~/.memnoth`) and honours `MEMNOTH_VAULT`. A namespace chosen only in
/// `config.toml` is not read here; the tool itself reads the real vault, so the
/// prompt describes the default one rather than pretending to know a path it
/// was not given.
fn vault_prompt() -> Option<String> {
    let state = std::env::var_os("MEMNOTH_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".memnoth")))?;
    let path = std::env::var_os("MEMNOTH_VAULT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            memnoth_engine::vault_path(&state, memnoth_engine::DEFAULT_NAMESPACE)
                .unwrap_or_else(|_| state.join("vault.db"))
        });
    if !path.is_file() {
        return Some(
            "Temporal vault: not initialized yet. Call `vault_remember` when the person asks you \
             to remember a decision or lesson; do not store your own commentary."
                .to_string(),
        );
    }
    let Ok(engine) = memnoth_engine::open_vault(&path) else {
        return Some(
            "Temporal vault: present but unreadable this turn. Use `vault_recall` before guessing \
             at a past decision."
                .to_string(),
        );
    };
    let Ok(stats) = engine.stats() else {
        return None;
    };
    Some(format!(
        "Temporal vault at {}: {} current entities, {} relations, {} recorded facts. It keeps \
         decisions, lessons and corrections with the dates they became true. Call `vault_recall` \
         before answering why something is the way it is, `vault_history` when a belief changed, \
         and `vault_remember` when the person asks you to remember something.",
        path.display(),
        stats.entities_current,
        stats.relations_current,
        stats.observations_total,
    ))
}

/// Assemble the system prompt and keep the receipt.
///
/// `system_prompt` is the rendering; this is the auditable object behind it.
/// Both requests and `mn doctor` go through here, so "what the model saw" has
/// one answer.
pub fn assemble_system_prompt(root: &Path) -> Assembly {
    assemble_system_prompt_for(root, None)
}

/// Assemble for a request that carries an explicit tool allowlist (a
/// subagent's), so the prompt and the wire describe the same tools.
pub fn assemble_system_prompt_with(
    root: &Path,
    ceiling: Option<usize>,
    allowed: Option<&[String]>,
) -> Assembly {
    assemble_system_prompt_activatable(root, ceiling, allowed, root_activatable(root))
}

/// [`assemble_system_prompt_with`] with the activation decision named by the
/// caller — the turn path threads it from the invocation (a persisted grant
/// or `--trust-folder`), so a one-run trusted folder still contributes its
/// policy while a restricted one contributes none.
pub(crate) fn assemble_system_prompt_activatable(
    root: &Path,
    ceiling: Option<usize>,
    allowed: Option<&[String]>,
    activatable: bool,
) -> Assembly {
    let slots: Vec<Slot> = PROMPT_SLOTS
        .iter()
        .map(|(name, max_tokens)| Slot {
            name,
            max_tokens: *max_tokens,
        })
        .collect();
    let authored: usize = slots.iter().map(|slot| slot.max_tokens).sum();
    let total = ceiling.unwrap_or(authored).max(authored);
    assemble(
        prompt_pieces(root, allowed, activatable),
        &slots,
        &Budget { total },
    )
}

/// Assemble with an explicit request ceiling.
///
/// The authored layers keep their own slot caps; `ceiling` only decides when the
/// request-level budget runs out. It is never allowed below the sum of the slot
/// caps, because a ceiling that starves an authored layer would make the prefix
/// depend on the model rather than on the workspace.
pub fn assemble_system_prompt_for(root: &Path, ceiling: Option<usize>) -> Assembly {
    assemble_system_prompt_with(root, ceiling, None)
}

/// The system prompt as the provider receives it. Only the tests read this
/// directly; the assembled pieces feed the real request.
#[cfg(test)]
fn system_prompt(root: &Path) -> String {
    let assembly = assemble_system_prompt(root);
    if assembly.tail.is_empty() {
        assembly.prefix
    } else {
        format!(
            "{}

{}",
            assembly.prefix, assembly.tail
        )
    }
}

/// Turn one exchange into a compaction fact.
///
/// Exact kinds carry decisions, paths, symbols, versions, tasks and corrections —
/// everything a later `grep` might depend on — and survive verbatim. The assistant's
/// own words and the user's story are narrative: they may be summarised.
fn exchange_to_fact((index, exchange): (usize, &Exchange)) -> Fact {
    Fact::new(
        format!("h-{index}"),
        crate::compaction_loss::role_kind(exchange.role),
        exchange.text.clone(),
    )
}

/// Rebuild history from a compaction selection, in the recorded order.
///
/// Kept facts return as exchanges so the turn sees exactly what compaction
/// decided survives; summarised facts are dropped (the caller condenses them).
fn history_from_selection(selection: &Selection) -> Vec<Exchange> {
    selection
        .kept
        .iter()
        .map(|fact| {
            let role = match fact.kind {
                FactKind::Decision => Role::System,
                FactKind::Task => Role::User,
                FactKind::Narrative => Role::Assistant,
                FactKind::Path => Role::Tool,
                FactKind::Symbol | FactKind::Version | FactKind::Correction => Role::Assistant,
            };
            Exchange {
                role,
                text: fact.text.clone(),
            }
        })
        .collect()
}

/// Vault that stores compaction pins for this turn, when it exists.
///
/// Mirrors the CLI resolution: explicit `MEMNOTH_VAULT`, an opted-in
/// project-local vault, else the per-user vault. A missing vault means no
/// pins yet; opening the turn must not create one as a side effect.
fn compaction_pin_vault_path(root: &Path) -> Option<PathBuf> {
    let path = if let Some(explicit) = std::env::var_os("MEMNOTH_VAULT") {
        PathBuf::from(explicit)
    } else if crate::context::project_local_vault_enabled(root) {
        crate::context::project_local_vault_path(root, memnoth_engine::DEFAULT_NAMESPACE).ok()?
    } else {
        let state = crate::context::memnoth_home().ok()?;
        memnoth_engine::vault_path(&state, memnoth_engine::DEFAULT_NAMESPACE).ok()?
    };
    path.is_file().then_some(path)
}

fn open_compaction_pin_vault(root: &Path) -> Option<memnoth_engine::MemoryEngine> {
    let path = compaction_pin_vault_path(root)?;
    memnoth_engine::open_vault(&path).ok()
}

/// Wire compaction into the turn's history: exact facts survive verbatim,
/// narrative may be summarised, and retention is asserted so an exact fact
/// is never silently paraphrased or dropped.
///
/// Also returns the turn's compaction loss record: what the selection
/// summarised away is recorded (never silently dropped), unless nothing was
/// lost or `dry_run` is set — a dry run records nothing (F101 slice 1; see
/// [`crate::compaction_loss`]).
#[cfg(test)]
fn compact_history(
    history: &[Exchange],
    budget_tokens: usize,
    session_id: &str,
    dry_run: bool,
) -> Result<(Vec<Exchange>, Option<CompactionLossRecord>)> {
    compact_history_with_pins(history, budget_tokens, session_id, dry_run, None)
}

/// [`compact_history`] with vault pins applied to matching facts. Pins are
/// keyed by content hash, so a fact pinned in an earlier session stays
/// verbatim in this one.
fn compact_history_with_pins(
    history: &[Exchange],
    budget_tokens: usize,
    session_id: &str,
    dry_run: bool,
    pin_vault: Option<&memnoth_engine::MemoryEngine>,
) -> Result<(Vec<Exchange>, Option<CompactionLossRecord>)> {
    let at_ms = u64::try_from(session_now_ms()).unwrap_or(0);
    let mut facts: Vec<Fact> = history.iter().enumerate().map(exchange_to_fact).collect();
    if let Some(engine) = pin_vault {
        crate::compaction_loss::apply_vault_pins(engine, &mut facts, at_ms)?;
    }
    let selection = select(&facts, budget_tokens);
    retention_ok(&facts, &selection).map_err(|failures| {
        anyhow::anyhow!("compaction lost exact facts: {}", failures.join(", "))
    })?;
    let kept_history = history_from_selection(&selection);
    let roles: Vec<Role> = history.iter().map(|exchange| exchange.role).collect();
    let loss = crate::compaction_loss::record_from_selection(
        session_id,
        CompactionTrigger::InTurn,
        "harness",
        &roles,
        &facts,
        &selection,
        budget_tokens,
        kept_history.len(),
        selection.tokens,
        at_ms,
        dry_run,
    );
    Ok((kept_history, loss))
}

/// Run one turn: the prompt, the tools, and whatever the model asks for in
/// between.
///
/// `on_note` is called for each tool round with a one-line description of what
/// is being looked up, so a caller can show the turn happening rather than a
/// frozen screen. It is deliberately not called for the final text: the caller
/// already renders that.
/// Run one turn without an event sink. [`run_turn_with`] is the same turn with
/// the harness API's event stream; this wrapper is for callers that only need
/// the answer and the receipt.
pub fn run_turn(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
) -> Result<Answer> {
    run_turn_with(
        settings,
        root,
        history,
        prompt,
        tools,
        on_note,
        "",
        &mut |_| {},
    )
}

/// Run one scoped child turn. The parent's tool loop, narrowed to the child's
/// spec: the provider sees only the allowlisted schemas, and the dispatcher
/// refuses anything else even if a compatible endpoint calls it anyway.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_scoped(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    allowed_tools: &[String],
) -> Result<Answer> {
    run_turn_attached(
        settings,
        root,
        history,
        prompt,
        &[],
        Some(allowed_tools),
        tools,
        on_note,
        session_id,
        emit,
    )
}

/// [`run_turn_scoped`] with an optional cancellation token, so background
/// maintenance turns (`/compact`, `/recap`) stop between requests or streamed
/// chunks when the person cancels them.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_scoped_with_cancel(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    allowed_tools: &[String],
    cancel: Option<CancelToken>,
) -> Result<Answer> {
    run_turn_attached_activatable(
        settings,
        root,
        history,
        prompt,
        &[],
        Some(allowed_tools),
        tools,
        on_note,
        session_id,
        emit,
        root_activatable(root),
        cancel,
        TurnLimits::default(),
    )
}

/// [`run_turn_scoped`] with the parent toolbox's activation and cancellation
/// state threaded through, so a child of a restricted (untrusted) parent
/// sees the same prompt surface and stops on the same token.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_turn_scoped_activatable(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    allowed_tools: &[String],
    activatable: bool,
    cancel: Option<CancelToken>,
    limits: TurnLimits,
) -> Result<Answer> {
    run_turn_attached_activatable(
        settings,
        root,
        history,
        prompt,
        &[],
        Some(allowed_tools),
        tools,
        on_note,
        session_id,
        emit,
        activatable,
        cancel,
        limits,
    )
}

/// Run one turn, emitting the harness API's lifecycle events.
///
/// The event stream is the contract every other surface reads — the TUI, the
/// socket harness, and the benchmark runner — so a turn reports the same
/// `ToolStart`/`ToolDone`/`TurnDone` sequence wherever it is driven from.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_with(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
) -> Result<Answer> {
    run_turn_attached(
        settings,
        root,
        history,
        prompt,
        &[],
        None,
        tools,
        on_note,
        session_id,
        emit,
    )
}

/// Fold one streamed outcome into a step: usage accounting plus the
/// per-turn call normalization every wire shares (see
/// [`Conversation::normalize_step`]).
fn step_from_streamed(
    conversation: &mut Conversation<'_>,
    outcome: crate::provider_stream::StreamOutcome,
) -> Step {
    conversation.add_usage(ProviderUsage {
        input: outcome.input_tokens,
        output: outcome.output_tokens,
        input_reported: outcome.input_reported,
        output_reported: outcome.output_reported,
        reasoning: outcome.reasoning_tokens,
        cache_read: outcome.cache_read_tokens,
        cache_write: outcome.cache_write_tokens,
    });
    let step = Step {
        text: outcome.text,
        calls: outcome
            .calls
            .into_iter()
            .map(|call| Call {
                id: call.id,
                name: call.name,
                input: call.input,
                malformed: call.malformed,
            })
            .collect(),
        raw_content: outcome.raw_content,
        truncated: outcome.truncated,
    };
    conversation.normalize_step(step)
}

#[allow(clippy::too_many_arguments)]
pub fn run_turn_attached(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    attachments: &[Attachment],
    allowed_tools: Option<&[String]>,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
) -> Result<Answer> {
    run_turn_attached_activatable(
        settings,
        root,
        history,
        prompt,
        attachments,
        allowed_tools,
        tools,
        on_note,
        session_id,
        emit,
        root_activatable(root),
        None,
        TurnLimits::default(),
    )
}

/// [`run_turn_attached`] with the turn's cancellation token named. The host
/// cancels from its own thread; the turn stops at its next boundary (before
/// a request, per streamed chunk, before a tool dispatch) with a cancelled
/// error and no partial answer persisted.
#[allow(clippy::too_many_arguments)]
pub fn run_turn_attached_with_cancel(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    attachments: &[Attachment],
    allowed_tools: Option<&[String]>,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    cancel: CancelToken,
) -> Result<Answer> {
    run_turn_attached_activatable(
        settings,
        root,
        history,
        prompt,
        attachments,
        allowed_tools,
        tools,
        on_note,
        session_id,
        emit,
        root_activatable(root),
        Some(cancel),
        TurnLimits::default(),
    )
}

/// The turn body, with the activation decision and cancellation named by
/// the caller. Public wrappers derive both (persisted trust, no token) so
/// existing call sites keep their signatures; the toolbox's delegated
/// children thread their own activatable/cancel state through here.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_turn_attached_activatable(
    settings: &Settings,
    root: &Path,
    history: &[Exchange],
    prompt: &str,
    attachments: &[Attachment],
    allowed_tools: Option<&[String]>,
    tools: &mut dyn Tools,
    on_note: &mut dyn FnMut(&str),
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    activatable: bool,
    cancel: Option<CancelToken>,
    limits: TurnLimits,
) -> Result<Answer> {
    tools.bind_settings(settings);
    // Readiness is the settings' own judgement: a keyless local server (or
    // the Memnoth lane, which resolves its token at request time) is ready
    // with no key in hand, and a keyed provider is ready with one. Gating
    // on a non-empty key here refused every keyless turn before it started.
    if !settings.ready() {
        bail!(
            "no model configured: export {} (or MEMNOTH_API_KEY) and run again",
            settings.key_hint()
        );
    }
    if cancel.as_ref().is_some_and(|token| token.is_cancelled()) {
        bail!("cancelled before the turn started; nothing was requested or changed");
    }
    if settings.model.trim().is_empty() {
        bail!("provider.model is empty — set it in ~/.memnoth/config.toml or MEMNOTH_MODEL");
    }
    emit(ApiEvent::ModelInfo {
        provider: settings.kind.name().to_string(),
        model: settings.model.clone(),
    });

    // Compact history: exact facts verbatim, narrative summarised,
    // retention asserted so no exact fact is silently dropped. What the
    // selection summarised away is captured as a loss record and carried
    // on the turn's `Answer`.
    let before_compaction = history.len();
    let pin_vault = open_compaction_pin_vault(root);
    let (history, turn_loss) = compact_history_with_pins(
        history,
        settings.prompt_budget(),
        session_id,
        false,
        pin_vault.as_ref(),
    )?;
    let turn_losses: Vec<CompactionLossRecord> = turn_loss.into_iter().collect();
    if history.len() < before_compaction {
        emit(ApiEvent::Compacted);
    }

    // A structured plan in the workspace is a contract for this turn: its
    // constraints, unresolved assumptions, file manifest and checks go to the
    // provider, and its verification feeds a bounded repair loop below.
    let plan_contract = crate::agent::plan_gate::contract_for(root);
    let prompt = match plan_contract.as_ref() {
        Some(contract) => format!(
            "{prompt}\n\n{}",
            crate::agent::plan_gate::constraints_prompt(contract)
        ),
        None => prompt.to_string(),
    };
    let mut plan_repair_attempts = 0usize;

    let client = shared_http_client()?;

    let mut conversation = Conversation::new_with(
        settings,
        root,
        &history,
        &prompt,
        attachments,
        allowed_tools,
        session_id,
        activatable,
        cancel.clone(),
    );
    // What the model has said so far. A turn that spends its whole tool budget
    // still owes the person anything the model already wrote, so this is kept
    // beside the loop rather than dropped when the loop runs out.
    let mut spoken = String::new();
    // Every tool call and its clipped result, in order, across all rounds.
    // This is the raw material for the deterministic answer at the hard stop:
    // it is evidence the tools really returned, never a model conclusion.
    let mut evidence: Vec<(String, String)> = Vec::new();
    // Repeated-failure guard. It counts both `Err` results and `run_command`
    // results with a non-zero exit code; three failures of the same tool while
    // no call succeeds remove that tool from the wire for the rest of the turn.
    let mut failure_guard = FailureGuard::new();
    // Exact-call memo: repeated read-only successes and repeated failures are
    // answered from this turn's evidence instead of re-running the tool.
    let mut tool_cache = ToolCallCache::default();
    let mut guard_notes: Vec<String> = Vec::new();
    let max_rounds = limits.rounds();
    // Bytes sent and received, for a provider that reports no usage.
    let mut estimated = Spent::default();
    let spent = |conversation: &Conversation<'_>, estimated: Spent| {
        if conversation.input_usage_reported || conversation.output_usage_reported {
            Spent {
                input: conversation.input_tokens,
                output: conversation.output_tokens,
            }
        } else {
            estimated
        }
    };
    // Set when a limit stops the turn before a request: nothing more is sent,
    // not even the final synthesis request.
    let mut limit_stop: Option<String> = None;
    // A recoverable tool failure keeps the turn alive past the normal round
    // budget until the failing tool succeeds again. Delegated specs set hard
    // ceilings, so only ordinary turns earn the recovery extension.
    let mut recovery = RecoveryState::default();
    let recovery_extra = if limits.allow_recovery_extra {
        RECOVERY_EXTRA_ROUNDS
    } else {
        0
    };
    let hard_limit = max_rounds + recovery_extra;
    // Set once the turn crosses the normal budget while a failure is open.
    // The latch keeps the extended limit for the rest of the turn so the
    // model still gets its answer round after a successful verification.
    let mut extended = false;
    let mut round = 0usize;
    loop {
        if round >= hard_limit {
            break;
        }
        if round >= max_rounds && !extended {
            if recovery.active() {
                extended = true;
            } else {
                break;
            }
        }
        if conversation.cancelled() {
            bail!(
                "cancelled; the turn stopped before round {} and nothing further was changed",
                round + 1
            );
        }
        if extended {
            if hard_limit - round <= WRAP_UP_ROUNDS_LEFT {
                if recovery.active() {
                    conversation.nudge_recovery_wrap_up();
                } else {
                    conversation.nudge_wrap_up();
                }
            }
        } else if round >= limits.wrap_up_round() && !recovery.active() {
            conversation.nudge_wrap_up();
        }
        let (mut body, url, headers) = conversation.request();
        // Estimate whenever a budget is active or a multi-round turn may grow
        // past the context window; round 0 of an unbudgeted turn skips the
        // full-body serialization as a fast path.
        let budget_tokens = settings.prompt_budget() as u64;
        let mut next_tokens = if limits.needs_token_estimate() || round > 0 {
            estimate_tokens(&body.to_string())
        } else {
            0
        };
        if round > 0 && next_tokens > budget_tokens && conversation.evict_for_budget(budget_tokens)
        {
            let refreshed = conversation.request();
            body = refreshed.0;
            next_tokens = estimate_tokens(&body.to_string());
        }
        if let Some(stop) = limits.stop_before(
            settings,
            spent(&conversation, estimated),
            next_tokens,
            Instant::now(),
        ) {
            limit_stop = Some(stop);
            break;
        }
        estimated.input = estimated.input.saturating_add(next_tokens);
        // The URL can carry a model-supplied endpoint; resolve it now, with the
        // network about to be used, and refuse a private answer.
        crate::net_guard::validate_provider_before_request(&url, settings.allow_local_network)
            .map_err(|error| anyhow::anyhow!("refusing the provider request: {error}"))?;
        conversation.provider_requests = conversation.provider_requests.saturating_add(1);
        // The stream is tried first; a gateway that never starts one falls
        // back to the whole-reply path. Deltas go to the harness stream as
        // they land, so the screen and `ask --jsonl` read the same events.
        let stream_body = streaming_body(&body, settings);
        let session_id = session_id.to_string();
        let streamed = crate::provider_stream::post_stream(
            client,
            &url,
            headers.clone(),
            &stream_body,
            settings.kind,
            settings.provider_name.as_deref(),
            cancel.as_ref(),
            &mut |delta| {
                let event = match delta {
                    crate::provider_stream::Delta::Text(text) => ApiEvent::TextDelta {
                        session_id: session_id.clone(),
                        text,
                    },
                    crate::provider_stream::Delta::Reasoning(text) => ApiEvent::ReasoningDelta {
                        session_id: session_id.clone(),
                        delta: text,
                    },
                };
                emit(event);
            },
        );
        let step = match streamed {
            Err(crate::provider_stream::StreamError::Fatal(error)) => return Err(error),
            Ok(outcome) => {
                let has_reasoning = !outcome.reasoning.is_empty();
                let step = step_from_streamed(&mut conversation, outcome);
                if has_reasoning {
                    emit(ApiEvent::ReasoningDone {
                        session_id: session_id.clone(),
                    });
                }
                step
            }
            Err(crate::provider_stream::StreamError::Fallback(_)) => {
                if conversation.cancelled() {
                    bail!("cancelled before the fallback request; nothing further was sent");
                }
                conversation.provider_requests = conversation.provider_requests.saturating_add(1);
                let reply = post_json(
                    client,
                    &url,
                    headers,
                    &body,
                    settings.kind,
                    settings.provider_name.as_deref(),
                    settings.api_key.as_deref(),
                )?;
                conversation.absorb(&reply)?
            }
        };
        if step.text.trim().is_empty() && step.calls.is_empty() {
            // Normalization can empty a step (a truncated reply whose only
            // content was an unfinished tool call). That is an error, never
            // an empty final answer persisted as if the model had spoken.
            bail!(
                "the model connection ended before an answer{}; nothing was changed. Retry the turn, or check the provider in /connect.",
                if step.truncated {
                    " (the reply was cut off at the token budget)"
                } else {
                    ""
                }
            );
        }
        estimated.output = estimated.output.saturating_add(estimate_tokens(&format!(
            "{}{}",
            step.text,
            step.calls
                .iter()
                .map(|call| call.input.to_string())
                .collect::<String>()
        )));
        if !step.text.trim().is_empty() {
            spoken = step.text.clone();
        }
        if step.calls.is_empty() {
            // Closed-loop verification: a plan-backed generation turn does not
            // report success on its first answer. Missing files, unresolved
            // assumptions, failed checks, broken assets/forms/themes and absent
            // interactive elements go back to the provider for bounded repair.
            let verification = plan_contract
                .as_ref()
                .map(|contract| crate::agent::plan_gate::verify_workspace(root, contract));
            let findings = verification
                .as_ref()
                .map(|report| report.findings())
                .unwrap_or_default();
            if !findings.is_empty()
                && plan_repair_attempts < crate::agent::plan_gate::MAX_REPAIR_ATTEMPTS
            {
                plan_repair_attempts += 1;
                conversation.add_instruction(&crate::agent::plan_gate::repair_prompt(
                    plan_contract.as_ref().expect("verification implies a plan"),
                    verification
                        .as_ref()
                        .expect("verification implies a report"),
                ));
                continue;
            }
            let mut text = step.text;
            if !findings.is_empty() {
                text.push_str("\n\nPlan verification still reports unmet criteria:\n");
                for finding in &findings {
                    text.push_str(&format!("- {finding}\n"));
                }
            }
            emit(ApiEvent::TurnDone {
                session_id: session_id.to_string(),
            });
            return Ok(Answer {
                text,
                input_tokens: conversation.input_tokens,
                context_window_used: conversation.context_window_used,
                output_tokens: conversation.output_tokens,
                input_usage_reported: conversation.input_usage_reported,
                output_usage_reported: conversation.output_usage_reported,
                provider_requests: conversation.provider_requests,
                reasoning_tokens: conversation.reasoning_tokens,
                cache_read_tokens: conversation.cache_read_tokens,
                cache_write_tokens: conversation.cache_write_tokens,
                rounds: round,
                prompt: format!("{}\n\n{}", conversation.prefix, conversation.tail),
                prefix_hash: conversation.receipt.prefix_hash,
                context_tokens: conversation.receipt.total_tokens,
                layer_tokens: conversation.receipt.layer_tokens,
                pieces: conversation.receipt.pieces.len(),
                dropped: conversation.receipt.dropped.clone(),
                compaction_losses: turn_losses,
                truncated: step.truncated,
            });
        }

        let mut results = Vec::new();
        let call_count = step.calls.len();
        let mut prestarted = vec![false; call_count];
        let mut parallel_results: std::collections::HashMap<usize, Result<String>> =
            std::collections::HashMap::new();
        for (call_index, call) in step.calls.iter().enumerate() {
            if conversation.cancelled() {
                bail!(
                    "cancelled before `{}` ran; the turn stopped and nothing further was changed",
                    call.name
                );
            }
            // A live background run may still be writing files or bringing up
            // a service, and a run that ended changed them. Drop the memo so
            // repeated reads/checks run again instead of serving stale output.
            let (jobs_live, jobs_revision) = tools.background_jobs_state();
            tool_cache.sync_jobs(jobs_live, jobs_revision);
            // A consecutive run of calls that cannot ask questions and do not
            // mutate state runs together: two reads, two searches, or a pair
            // of read-only delegates no longer wait on each other. Events for
            // the whole batch are announced up front so the transcript shows
            // them as concurrent, then results land in provider order.
            if !prestarted[call_index] {
                let eligible = |index: usize| {
                    let candidate = &step.calls[index];
                    !candidate.malformed
                        && !conversation.blocked_tools.contains(&candidate.name)
                        && allowed_tools.is_none_or(|allowed| {
                            allowed.iter().any(|tool| tool == &candidate.name)
                        })
                        && tools.can_parallel_call(&candidate.name, &candidate.input)
                        && !tool_cache.contains(&call_signature(&candidate.name, &candidate.input))
                };
                let mut end = call_index;
                let mut batch_signatures: BTreeSet<String> = BTreeSet::new();
                while end < call_count
                    && end - call_index < 8
                    && eligible(end)
                    && batch_signatures.insert(call_signature(
                        &step.calls[end].name,
                        &step.calls[end].input,
                    ))
                {
                    end += 1;
                }
                if end - call_index >= 2 {
                    for (index, started) in
                        prestarted.iter_mut().enumerate().take(end).skip(call_index)
                    {
                        let call = &step.calls[index];
                        let event_call_id = lifecycle_call_id(&call.id, round, index);
                        emit(ApiEvent::ToolStart {
                            session_id: session_id.to_string(),
                            call_id: event_call_id.clone(),
                            name: call.name.clone(),
                        });
                        emit(ApiEvent::ToolInputDelta {
                            session_id: session_id.to_string(),
                            call_id: event_call_id.clone(),
                            name: call.name.clone(),
                            delta: call.input.to_string(),
                        });
                        emit(ApiEvent::ToolExec {
                            session_id: session_id.to_string(),
                            call_id: event_call_id,
                            name: call.name.clone(),
                        });
                        on_note(&describe_call(&call.name, &call.input));
                        *started = true;
                    }
                    let batch: Vec<(String, Value)> = step.calls[call_index..end]
                        .iter()
                        .map(|call| (call.name.clone(), call.input.clone()))
                        .collect();
                    if let Some(outputs) = tools.call_parallel_batch(&batch) {
                        for (offset, output) in outputs.into_iter().enumerate() {
                            parallel_results.insert(call_index + offset, output);
                        }
                    }
                }
            }
            // Step ingestion already normalized ids (empty/duplicate ids
            // synthesized deterministically and rewritten into the raw
            // echo), so the id events carry is the id the results answer.
            let event_call_id = lifecycle_call_id(&call.id, round, call_index);
            let label = describe_call(&call.name, &call.input);
            if !prestarted[call_index] {
                emit(ApiEvent::ToolStart {
                    session_id: session_id.to_string(),
                    call_id: event_call_id.clone(),
                    name: call.name.clone(),
                });
                // The validated input is what turns a bare tool name into a row a
                // person can read: `Read src/tui/app.rs`, not `read_file`.
                emit(ApiEvent::ToolInputDelta {
                    session_id: session_id.to_string(),
                    call_id: event_call_id.clone(),
                    name: call.name.clone(),
                    delta: call.input.to_string(),
                });
                emit(ApiEvent::ToolExec {
                    session_id: session_id.to_string(),
                    call_id: event_call_id.clone(),
                    name: call.name.clone(),
                });
                on_note(&label);
            }
            let blocked = conversation.blocked_tools.contains(&call.name);
            // The allowlist filters the wire, but enforcement belongs here: a
            // model that emits an unlisted call anyway (headless read-only
            // turns, scoped children) must be refused at dispatch, not merely
            // hidden from the schema.
            let not_allowed =
                allowed_tools.is_some_and(|allowed| !allowed.iter().any(|tool| tool == &call.name));
            let (output, error) = if not_allowed {
                let available = allowed_tools
                    .map(|allowed| {
                        if allowed.is_empty() {
                            "none".to_string()
                        } else {
                            allowed.join(", ")
                        }
                    })
                    .unwrap_or_default();
                (
                    format!(
                        "tool `{}` is not available this turn; available tools: {available}",
                        call.name
                    ),
                    Some("tool not available this turn".to_string()),
                )
            } else if call.malformed {
                // Unparseable arguments (a reply cut off mid-call) are
                // answered with an error, never executed: dispatching a
                // guessed prefix as a real call is how truncation becomes
                // a change nobody asked for in that shape.
                (
                    format!(
                        "tool `{}` was not run: its arguments arrived truncated or unparseable. \
                         Re-issue the call complete, or answer from the evidence already gathered.",
                        call.name
                    ),
                    Some("tool call arguments were truncated or unparseable".to_string()),
                )
            } else if blocked {
                (
                    format!(
                        "{} is no longer offered this turn after repeated identical failures; \
                         answer from the evidence already gathered.",
                        call.name
                    ),
                    Some("tool blocked after repeated identical failures".to_string()),
                )
            } else {
                let signature = call_signature(&call.name, &call.input);
                if let Some(cached) = tool_cache.failure(&signature).cloned() {
                    guard_notes.push(format!(
                        "`{}` was not re-run: the identical call already failed earlier this \
                         turn with the same error.",
                        call.name
                    ));
                    note_tool_failure(
                        &mut failure_guard,
                        &mut guard_notes,
                        &mut conversation,
                        &call.name,
                        &call.input,
                        &cached.error,
                    );
                    recovery.note_failure(&call.name);
                    (cached.output, Some(cached.error))
                } else if let Some(cached) = tool_cache.result(&signature).map(str::to_string) {
                    failure_guard.succeeded();
                    recovery.note_success(&call.name);
                    guard_notes.push(format!(
                        "The identical `{}` call already succeeded this turn; its earlier \
                         result was re-used instead of running it again.",
                        call.name
                    ));
                    (cached, None)
                } else {
                    let read_only = is_parallel_read_only_tool(&call.name);
                    if !read_only {
                        tool_cache.invalidate();
                    }
                    let result = match parallel_results.remove(&call_index) {
                        Some(result) => result,
                        None => tools.call(&call.name, &call.input),
                    };
                    let failure = match &result {
                        Ok(text) => tool_output_failure(&call.name, text),
                        Err(error) => Some(format!("{error:#}")),
                    };
                    match result {
                        Ok(text) => {
                            if let Some(error) = failure {
                                tool_cache.remember_failure(signature, text.clone(), error.clone());
                                note_tool_failure(
                                    &mut failure_guard,
                                    &mut guard_notes,
                                    &mut conversation,
                                    &call.name,
                                    &call.input,
                                    &error,
                                );
                                recovery.note_failure(&call.name);
                                (text, Some(error))
                            } else {
                                tool_cache.clear_failure(&signature);
                                if read_only {
                                    tool_cache.remember_result(signature, text.clone());
                                }
                                failure_guard.succeeded();
                                recovery.note_success(&call.name);
                                (text, None)
                            }
                        }
                        // A failing tool is information, not a dead turn: the model
                        // can report it or try a narrower query. Repeated failures
                        // with the same or different arguments are a loop.
                        Err(_) => {
                            let text = failure.unwrap_or_else(|| "tool failed".to_string());
                            let output = format!("tool error: {text}");
                            tool_cache.remember_failure(signature, output.clone(), text.clone());
                            note_tool_failure(
                                &mut failure_guard,
                                &mut guard_notes,
                                &mut conversation,
                                &call.name,
                                &call.input,
                                &text,
                            );
                            recovery.note_failure(&call.name);
                            (output, Some(text))
                        }
                    }
                }
            };
            let clipped = clip(&output, TOOL_RESULT_CHARS);
            evidence.push((format!("{} — {label}", call.name), clipped.clone()));
            emit(ApiEvent::ToolDone {
                session_id: session_id.to_string(),
                call_id: event_call_id,
                name: call.name.clone(),
                output: clipped.clone(),
                error,
            });
            results.push((call.id.clone(), call.name.clone(), clipped));
        }
        conversation.record_round(step.raw_content, results);
        // The notes belong after this round's tool results, not before them:
        // Anthropic needs its `tool_result` block to follow the assistant call.
        for note in guard_notes.drain(..) {
            conversation.add_instruction(&note);
        }
        round += 1;
    }

    // Out of rounds: one last request with the tools removed, through the
    // same streaming-first path (and the same provider validation, local
    // network flag included) as every other round. A delegated turn must end
    // in an answer, so if the model still returns no text the evidence the
    // tools actually gathered becomes the answer — plainly labelled
    // incomplete, with no conclusion invented on its behalf. A failed final
    // request is named in that answer instead of being swallowed silently.
    let mut final_text: Option<String> = None;
    let mut final_truncated = false;
    let mut synthesis_failure: Option<String> = None;
    let (body, url, headers) = conversation.request_final();
    if limit_stop.is_none() {
        limit_stop = limits.stop_before(
            settings,
            spent(&conversation, estimated),
            estimate_tokens(&body.to_string()),
            Instant::now(),
        );
    }
    if limit_stop.is_some() {
        // A spent limit allows no further request, the synthesis included:
        // the evidence already gathered becomes the answer.
    } else if conversation.cancelled() {
        synthesis_failure = Some("cancelled before the final request".to_string());
    } else if let Err(error) =
        crate::net_guard::validate_provider_before_request(&url, settings.allow_local_network)
    {
        synthesis_failure = Some(format!("refusing the provider request: {error}"));
    } else {
        conversation.provider_requests = conversation.provider_requests.saturating_add(1);
        let stream_body = streaming_body(&body, settings);
        let final_session_id = session_id.to_string();
        let streamed = crate::provider_stream::post_stream(
            client,
            &url,
            headers.clone(),
            &stream_body,
            settings.kind,
            settings.provider_name.as_deref(),
            cancel.as_ref(),
            &mut |delta| {
                let event = match delta {
                    crate::provider_stream::Delta::Text(text) => ApiEvent::TextDelta {
                        session_id: final_session_id.clone(),
                        text,
                    },
                    crate::provider_stream::Delta::Reasoning(text) => ApiEvent::ReasoningDelta {
                        session_id: final_session_id.clone(),
                        delta: text,
                    },
                };
                emit(event);
            },
        );
        match streamed {
            Ok(outcome) => {
                let step = step_from_streamed(&mut conversation, outcome);
                final_truncated = step.truncated;
                if step.text.trim().is_empty() {
                    synthesis_failure = Some("the final request returned no text".to_string());
                } else {
                    final_text = Some(step.text);
                }
            }
            Err(crate::provider_stream::StreamError::Fatal(error)) => {
                synthesis_failure = Some(clip(&format!("{error:#}"), 300));
            }
            Err(crate::provider_stream::StreamError::Fallback(_)) => {
                if conversation.cancelled() {
                    synthesis_failure = Some("cancelled before the fallback request".to_string());
                } else {
                    conversation.provider_requests =
                        conversation.provider_requests.saturating_add(1);
                    match post_json(
                        client,
                        &url,
                        headers,
                        &body,
                        settings.kind,
                        settings.provider_name.as_deref(),
                        settings.api_key.as_deref(),
                    ) {
                        Ok(reply) => match conversation.absorb(&reply) {
                            Ok(step) => {
                                final_truncated = step.truncated;
                                if step.text.trim().is_empty() {
                                    synthesis_failure =
                                        Some("the final request returned no text".to_string());
                                } else {
                                    final_text = Some(step.text);
                                }
                            }
                            Err(error) => {
                                synthesis_failure = Some(clip(&format!("{error:#}"), 300));
                            }
                        },
                        Err(error) => {
                            synthesis_failure = Some(clip(&format!("{error:#}"), 300));
                        }
                    }
                }
            }
        }
    }
    let mut answer = finish_out_of_rounds(
        &conversation,
        session_id,
        emit,
        OutOfRoundsInputs {
            final_text,
            spoken: &spoken,
            evidence: &evidence,
            truncated: final_truncated,
            synthesis_failure: synthesis_failure.as_deref(),
            stopped: &limit_stop
                .clone()
                .unwrap_or_else(|| format!("stopped after {round} tool rounds")),
            rounds: round,
        },
    );
    answer.compaction_losses = turn_losses;
    Ok(answer)
}

/// A turn that spent its whole tool budget always produces an `Answer`.
///
/// `final_text` is the model's own last answer when `request_final` got one;
/// otherwise the deterministic evidence summary stands in. Both paths carry
/// the same accounting as a normal out-of-rounds answer, so a fallback is a
/// real turn receipt, not an error the session has to explain.
/// What the out-of-rounds fallback has to work with: the model's own final
/// words when synthesis produced some, else the gathered evidence.
struct OutOfRoundsInputs<'a> {
    final_text: Option<String>,
    spoken: &'a str,
    evidence: &'a [(String, String)],
    truncated: bool,
    synthesis_failure: Option<&'a str>,
    /// Why the turn stopped, as a clause: `stopped after 24 tool rounds`.
    stopped: &'a str,
    /// Tool rounds the turn actually took.
    rounds: usize,
}

fn finish_out_of_rounds(
    conversation: &Conversation<'_>,
    session_id: &str,
    emit: &mut dyn FnMut(ApiEvent),
    inputs: OutOfRoundsInputs<'_>,
) -> Answer {
    let OutOfRoundsInputs {
        final_text,
        spoken,
        evidence,
        truncated,
        synthesis_failure,
        stopped,
        rounds,
    } = inputs;
    let note =
        format!("({stopped}; the work is incomplete — ask a narrower follow-up to keep going)");
    let text = match final_text {
        Some(text) => format!("{}\n\n{note}", text.trim_end()),
        None => {
            let summary = out_of_rounds_summary(spoken, evidence, stopped);
            match synthesis_failure {
                // The final synthesis request failed and the summary is
                // standing in for it: say so in the answer, instead of
                // letting the summary read as the model's conclusion.
                Some(reason) => format!(
                    "{summary}\n(final synthesis request failed: {reason}; the summary above \
                     is from tool results already gathered, not a model conclusion)"
                ),
                None => summary,
            }
        }
    };
    emit(ApiEvent::TurnDone {
        session_id: session_id.to_string(),
    });
    Answer {
        text,
        input_tokens: conversation.input_tokens,
        context_window_used: conversation.context_window_used,
        output_tokens: conversation.output_tokens,
        input_usage_reported: conversation.input_usage_reported,
        output_usage_reported: conversation.output_usage_reported,
        provider_requests: conversation.provider_requests,
        reasoning_tokens: conversation.reasoning_tokens,
        cache_read_tokens: conversation.cache_read_tokens,
        cache_write_tokens: conversation.cache_write_tokens,
        rounds,
        prompt: format!("{}\n\n{}", conversation.prefix, conversation.tail),
        prefix_hash: conversation.receipt.prefix_hash,
        context_tokens: conversation.receipt.total_tokens,
        layer_tokens: conversation.receipt.layer_tokens,
        pieces: conversation.receipt.pieces.len(),
        dropped: conversation.receipt.dropped.clone(),
        // The caller attaches the turn's captured losses after return.
        compaction_losses: Vec::new(),
        truncated,
    }
}

/// The command and exit code from a `run_command` result header, when the
/// output has that shape. Used by both the fallback summary and the evicted
/// result summary so a failed command stays visible as failed.
fn command_header(output: &str) -> Option<(String, i32)> {
    let header = output.split("\n--stdout--").next().unwrap_or(output);
    let header = header.split("\n--stderr--").next().unwrap_or(header);
    let (_, tail) = header.rsplit_once("\nexit ")?;
    let code: i32 = tail.lines().next()?.trim().parse().ok()?;
    let command = output.lines().next()?.strip_prefix("$ ")?.to_string();
    Some((command, code))
}

/// Whether a tool output looks like a failed call rather than a successful
/// result: an `Err` from the tool, a refused call, or a non-zero shell exit.
fn output_failed(output: &str) -> bool {
    command_header(output).is_some_and(|(_, code)| code != 0)
        || output.starts_with("tool error:")
        || output.contains("was not run:")
        || output.contains("is not available this turn")
        || output.contains("is no longer offered this turn")
}

/// A short, status-bearing stand-in for a tool result evicted by age.
///
/// The full body is gone after `TOOL_RESULT_MAX_AGE_MS`, but the model still
/// has to know whether the call succeeded or failed and what command or path
/// it was about. Without this, a later report can say an action never ran or
/// a path did not exist. Keep only the status and the header, and mark the
/// details unverified until the tool is called again.
fn evicted_result_summary(name: &str, content: &str) -> String {
    let mut summary = if let Some((command, code)) = command_header(content) {
        let outcome = if code == 0 { "succeeded" } else { "failed" };
        format!(
            "attempted `{}`; exit {code} ({outcome})",
            clip(&command.replace('\n', " "), 140)
        )
    } else if let Some(rest) = content.strip_prefix("tool error: ") {
        format!(
            "failed: {}",
            clip(rest.lines().next().unwrap_or("tool error").trim(), 160)
        )
    } else if output_failed(content) {
        let first = content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("failed");
        format!("failed: {}", clip(first, 160))
    } else {
        let first = content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("no output");
        format!("succeeded: {}", clip(first, 160))
    };
    if content.contains("… truncated;") {
        summary.push_str("; output was truncated");
    }
    format!(
        "[tool result for `{name}` evicted by age — {summary}; full details unavailable and \
         unverified, re-call `{name}` to verify]"
    )
}

/// The status label shown beside one evidence row in the fallback summary.
fn evidence_status(output: &str) -> String {
    let mut status = if let Some((_, code)) = command_header(output) {
        if code == 0 {
            "exit 0, succeeded".to_string()
        } else {
            format!("exit {code}, failed")
        }
    } else if output_failed(output) {
        "failed".to_string()
    } else {
        "returned".to_string()
    };
    if output.contains("… truncated;") {
        status.push_str(", truncated output — unverified");
    }
    status
}

/// The most informative line of one tool result, clipped to one row.
///
/// Shell output starts with the command and its exit code, and graph tools
/// start with headings; neither says what was found. The longest real line in
/// the clipped result usually does.
fn evidence_line(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !matches!(*line, "--stdout--" | "--stderr--"))
        .filter(|line| !line.starts_with("$ ") && !line.starts_with("exit "))
        .max_by_key(|line| line.chars().count().min(FALLBACK_ITEM_CHARS))
        .unwrap_or("(no output)")
        .chars()
        .take(FALLBACK_ITEM_CHARS)
        .collect()
}

/// The deterministic answer when the model never finished a turn.
///
/// It lists tool calls and short, real outputs, includes anything the model
/// did say along the way, and says in so many words that no conclusion is
/// claimed. Nothing here infers a result the tools did not return.
fn out_of_rounds_summary(spoken: &str, evidence: &[(String, String)], stopped: &str) -> String {
    let mut out = String::new();
    if !spoken.trim().is_empty() {
        out.push_str(spoken.trim_end());
        out.push_str("\n\n");
    }
    let mut stopped_chars = stopped.chars();
    let stopped = match stopped_chars.next() {
        Some(first) => first
            .to_uppercase()
            .chain(stopped_chars)
            .collect::<String>(),
        None => String::new(),
    };
    out.push_str(&format!(
        "{stopped}. Here is what the tools returned so far:\n"
    ));
    out.push_str(
        "The work is incomplete — no conclusion is claimed here. Ask a narrower follow-up to finish it. \
         A tool call is an attempt; only a successful result confirms it, and truncated or \
         unavailable output is unverified.\n\n",
    );
    let mut used = out.chars().count();
    let mut shown = 0usize;
    for (index, (label, output)) in evidence.iter().enumerate() {
        if shown >= FALLBACK_MAX_ITEMS {
            break;
        }
        let short_label: String = label.chars().take(90).collect();
        let item = format!(
            "{}. {} — [{}] {}\n",
            index + 1,
            short_label,
            evidence_status(output),
            evidence_line(output)
        );
        if used + item.chars().count() > FALLBACK_MAX_CHARS {
            break;
        }
        out.push_str(&item);
        used += item.chars().count();
        shown += 1;
    }
    if evidence.is_empty() {
        out.push_str("(no tool results were recorded)\n");
    } else if shown < evidence.len() {
        out.push_str(&format!(
            "… {} more tool calls omitted to keep this readable.\n",
            evidence.len() - shown
        ));
    }
    out
}

/// One tool call the model asked for.
struct Call {
    id: String,
    name: String,
    input: Value,
    /// Arguments arrived unparseable (a truncated reply, typically). The
    /// call stays on the record so its error result can answer it, but it
    /// is never dispatched to a tool.
    malformed: bool,
}

/// What one response contained.
struct Step {
    text: String,
    calls: Vec<Call>,
    /// The assistant message exactly as the provider sent it. It has to go back
    /// unchanged: Anthropic rejects a tool result whose `tool_use` block was
    /// reconstructed instead of echoed.
    raw_content: Value,
    /// The provider stopped at the token budget, not because it was done.
    truncated: bool,
}
/// One tool result delivered to the model this turn, stamped when it landed.
///
/// Once the result ages past [`TOOL_RESULT_MAX_AGE_MS`] its body is replaced
/// by a re-call hint, while `id` and `name` stay on the record so the model
/// can still see that it asked for `{name}` and can ask again.
struct ToolResult {
    /// The tool-call id the result answers.
    id: String,
    /// The tool that produced it, for the re-call hint.
    name: String,
    /// The delivered text, or a re-call hint once evicted by age.
    content: String,
    /// Wall-clock ms when the result was recorded.
    at_ms: i64,
    /// Whether the body has already been replaced by a hint.
    evicted: bool,
}

/// The provider-neutral state one turn keeps between rounds.
/// An image or PDF attached to one turn.
///
/// The bytes are read when the file is attached, not when the request is
/// built: a path that disappears between typing and sending would otherwise
/// fail a turn for a file the composer already said was there. What the file
/// is comes from its magic bytes, never its extension — a `.png` that is really
/// a zip must be refused before any of it reaches a provider.
#[derive(Debug, Clone)]
pub struct Attachment {
    /// The path as the person typed or selected it.
    pub path: String,
    /// Sniffed, not guessed.
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Largest single attachment. Base64 inflates a body by a third, and providers
/// reject requests well under 32 MiB, so 10 MiB raw stays inside every limit.
pub const ATTACHMENT_MAX_BYTES: usize = 10 * 1024 * 1024;

impl Attachment {
    /// Read one file, refusing anything that is not an image or a PDF.
    pub fn read(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)
            .with_context(|| format!("cannot read attachment {}", path.display()))?;
        Self::from_bytes(path.display().to_string(), bytes)
    }

    /// An attachment from bytes already in hand: a file just read, or an image
    /// lifted off the clipboard. Everything after the read is shared, so a
    /// pasted screenshot passes the same emptiness, size, and type checks a
    /// path does.
    pub fn from_bytes(name: impl Into<String>, bytes: Vec<u8>) -> Result<Self> {
        let path = name.into();
        if bytes.is_empty() {
            bail!("{path} is empty");
        }
        if bytes.len() > ATTACHMENT_MAX_BYTES {
            bail!(
                "{path} is {:.1} MiB — the limit is {} MiB per attachment",
                bytes.len() as f64 / (1024.0 * 1024.0),
                ATTACHMENT_MAX_BYTES / (1024 * 1024)
            );
        }
        let mime = sniff_mime(&bytes).with_context(|| {
            format!(
                "{path} is not an image or a PDF — the type is read from the first bytes, not the name"
            )
        })?;
        Ok(Self { path, mime, bytes })
    }

    fn encode(&self) -> String {
        base64(&self.bytes)
    }
}

/// Identify the formats providers accept, from the bytes rather than the name.
fn sniff_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    None
}

/// Standard padded base64. Both a data URI and Anthropic's `source.data` want
/// this alphabet, and sixteen lines is cheaper than a dependency for one use.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// The content blocks one attachment becomes on a given wire shape.
///
/// Anthropic takes images and documents natively. The OpenAI-compatible chat
/// shape has no document block at all, so a PDF's text layer is read here and
/// sent as text. A scan, or a PDF whose fonts carry a custom encoding, yields
/// nothing readable; that is said plainly instead of sending a base64 blob the
/// model would read as prose.
fn attachment_blocks(kind: Kind, file: &Attachment) -> Vec<Value> {
    let pdf = file.mime == "application/pdf";
    match kind {
        Kind::Anthropic if pdf => vec![json!({
            "type": "document",
            "source": { "type": "base64", "media_type": file.mime, "data": file.encode() }
        })],
        Kind::Anthropic => vec![json!({
            "type": "image",
            "source": { "type": "base64", "media_type": file.mime, "data": file.encode() }
        })],
        _ if pdf => {
            let text = crate::pdf_text::extract(&file.bytes);
            let note = match text {
                Some(text) => format!("[attached {} — extracted text]\n\n{text}", file.path),
                None => format!(
                    "[attached {} — no text could be extracted (it may be a scan); \
                     this provider cannot receive PDF bytes]",
                    file.path
                ),
            };
            vec![json!({ "type": "text", "text": note })]
        }
        _ => vec![json!({
            "type": "image_url",
            "image_url": { "url": format!("data:{};base64,{}", file.mime, file.encode()) }
        })],
    }
}

struct ProviderUsage {
    input: u64,
    output: u64,
    input_reported: bool,
    output_reported: bool,
    reasoning: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

/// Join a base URL and a path fragment without duplicating the fragment's
/// first segment (`.../v1` + `/v1/messages` -> `.../v1/messages`). Mirrors the
/// connect probe, so a turn and a probe can never disagree about the URL.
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

/// Chat path implied by a models path (`/v1/models` -> `/v1/chat/completions`,
/// `/models` -> `/chat/completions`). Query strings on the models path (e.g.
/// Azure's `api-version`) do not carry over to a turn.
fn chat_fragment_for_models_endpoint(models_endpoint: &str) -> String {
    let path = models_endpoint.split('?').next().unwrap_or(models_endpoint);
    match path.trim_end_matches('/').strip_suffix("/models") {
        Some(prefix) => format!("{prefix}/chat/completions"),
        None => "/chat/completions".to_string(),
    }
}

/// The URL a turn is POSTed to, derived the same way model discovery is:
/// explicit `models_endpoint` config wins, then the preset's own path, then
/// the wire default. OpenCode presets serve `/v1/models` under an unversioned
/// base, so their turns go to `/v1/chat/completions`; Mistral/Command Code
/// bases already end in `/v1` with a `/models` path, so theirs stay plain
/// `/chat/completions`. `join_url_fragment` refuses to duplicate a `/v1` a
/// user-overridden base already carries.
pub(crate) fn turn_url(settings: &Settings) -> String {
    match settings.kind {
        Kind::Anthropic => join_url_fragment(&settings.base_url, "/v1/messages"),
        Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
            let preset = settings
                .provider_name
                .as_deref()
                .and_then(memnoth_provider_registry::resolve_alias);
            let models_endpoint = settings
                .models_endpoint
                .as_deref()
                .or_else(|| preset.map(|entry| entry.models_endpoint))
                .unwrap_or("/models");
            let fragment = chat_fragment_for_models_endpoint(models_endpoint);
            join_url_fragment(&settings.base_url, &fragment)
        }
    }
}

/// The credential header plus any configured extras.
///
/// One place, so a turn and the one final request after the tool budget cannot
/// disagree about how a gateway authenticates. A keyless local server sends no
/// auth header at all rather than an empty `Bearer `.
///
/// A preset's derived headers are applied here too: OpenCode Go needs the
/// session id on every request, so it cannot be left to a config field that a
/// person might copy between sessions.
fn request_headers(settings: &Settings, session_id: &str) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    if !settings.keyless
        && let Some(key) = settings
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
        && let Some(name) = settings.auth_style.header_name()
    {
        headers.push((
            name.to_string(),
            format!("{}{}", settings.auth_style.value_prefix(), key),
        ));
    }
    for (name, value) in &settings.headers {
        // A session-derived header is never taken from config: the current
        // preset gets the live value below, and every other preset gets none
        // (a stale Go header must not leak into a Console request).
        let session_header = memnoth_provider_registry::KNOWN_PROVIDERS
            .iter()
            .flat_map(|provider| memnoth_provider_registry::required_headers(provider.name))
            .any(|required| required.from_session_id && required.name.eq_ignore_ascii_case(name));
        if session_header {
            continue;
        }
        headers.push((name.clone(), value.clone()));
    }
    for required in settings
        .provider_name
        .as_deref()
        .into_iter()
        .flat_map(memnoth_provider_registry::required_headers)
        .filter(|required| required.from_session_id && !session_id.trim().is_empty())
    {
        headers.push((required.name.to_string(), session_id.to_string()));
    }
    headers
}

/// Put one instruction into the conversation without starting a tool round.
///
/// Anthropic rejects two consecutive user turns, so when the last message is
/// already a user turn (the tool results) the instruction is appended to it.
/// OpenAI's `tool` messages cannot carry it, so there it is one short user
/// message. Either way it is one instruction, never a new round of calls.
fn append_instruction(messages: &mut Vec<Value>, note: &str) {
    let append_here = messages.last().is_some_and(|message| {
        message["role"] == "user"
            && matches!(message["content"], Value::String(_) | Value::Array(_))
    });
    if append_here {
        let index = messages.len() - 1;
        match &mut messages[index]["content"] {
            Value::String(text) => {
                text.push_str("\n\n");
                text.push_str(note);
            }
            Value::Array(parts) => parts.push(json!({ "type": "text", "text": note })),
            _ => unreachable!("the role check admitted only string or array content"),
        }
    } else {
        messages.push(json!({ "role": "user", "content": note }));
    }
}

struct Conversation<'a> {
    settings: &'a Settings,
    history: &'a [Exchange],
    prompt: &'a str,
    /// Anthropic messages, or OpenAI messages.
    messages: Vec<Value>,
    /// Byte-stable prefix: Global + Project + Session layers. Identical on
    /// every round of one turn so the provider can cache it.
    prefix: String,
    /// Mutable tail: Turn layer. Changes per request — the tools hint and any
    /// retrieved context. Filled from the assembler's `Layer::Turn` pieces, and
    /// sent after the byte-stable prefix so the provider can cache the prefix.
    tail: String,
    input_tokens: u64,
    context_window_used: Option<u64>,
    output_tokens: u64,
    input_usage_reported: bool,
    output_usage_reported: bool,
    provider_requests: u32,
    reasoning_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    /// Tool results delivered this turn, newest last. Bodies older than
    /// `TOOL_RESULT_MAX_AGE_MS` are replaced by a re-call hint while the call
    /// stays on the record, so age-based eviction never loses the fact that a
    /// tool was asked.
    tool_results: Vec<ToolResult>,
    /// The assembler's accounting for this turn, so the answer can carry a
    /// receipt rather than a token count nobody can audit.
    receipt: Receipt,
    /// Images and PDFs sent with this turn's prompt.
    attachments: &'a [Attachment],
    /// A child's allowlist. `None` is the parent's complete tool surface.
    allowed_tools: Option<Vec<String>>,
    /// Whether the late wrap-up instruction has already been given. It is one
    /// message in one turn: a model that ignores it must not be nagged again.
    wrap_up_nudged: bool,
    /// Tools removed from the wire after three consecutive identical failures.
    /// A child that keeps asking for one is told to answer from evidence.
    blocked_tools: BTreeSet<String>,
    /// Whether the recovery-oriented wrap-up instruction has already been given.
    recovery_wrap_up_nudged: bool,
    /// The session id a derived header (OpenCode Go) is built from. It is a
    /// turn fact, not config, so it cannot be pasted or persisted by mistake.
    session_id: String,
    /// Tool-call ids this turn has already used, so a later empty or
    /// duplicated id is re-synthesized instead of colliding with the result
    /// an earlier round is still carrying.
    seen_call_ids: BTreeSet<String>,
    /// Deterministic counter behind synthesized ids: the nth synthesized id
    /// of a turn is always the same string for the same provider replies.
    call_seq: usize,
    /// Shared cancellation flag checked between rounds and tool calls.
    cancel: Option<CancelToken>,
}

impl<'a> Conversation<'a> {
    #[cfg(test)]
    fn new(
        settings: &'a Settings,
        root: &'a Path,
        history: &'a [Exchange],
        prompt: &'a str,
    ) -> Self {
        Self::new_with(settings, root, history, prompt, &[], None, "", true, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with(
        settings: &'a Settings,
        root: &'a Path,
        history: &'a [Exchange],
        prompt: &'a str,
        attachments: &'a [Attachment],
        allowed_tools: Option<&[String]>,
        session_id: &str,
        activatable: bool,
        cancel: Option<CancelToken>,
    ) -> Self {
        let assembly = assemble_system_prompt_activatable(
            root,
            Some(settings.prompt_budget()),
            allowed_tools,
            activatable,
        );
        let receipt = assembly.receipt.clone();
        let mut conversation = Self {
            settings,
            history,
            prompt,
            messages: Vec::new(),
            prefix: assembly.prefix,
            tail: assembly.tail,
            input_tokens: 0,
            context_window_used: None,
            output_tokens: 0,
            input_usage_reported: false,
            output_usage_reported: false,
            provider_requests: 0,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            tool_results: Vec::new(),
            receipt,
            attachments,
            allowed_tools: allowed_tools.map(<[String]>::to_vec),
            wrap_up_nudged: false,
            blocked_tools: BTreeSet::new(),
            recovery_wrap_up_nudged: false,
            session_id: session_id.to_string(),
            seen_call_ids: BTreeSet::new(),
            call_seq: 0,
            cancel,
        };
        conversation.seed();
        conversation
    }

    /// The user message for this turn. With nothing attached the body is the
    /// plain string it has always been, so an ordinary turn's wire shape does
    /// not change because attachments now exist.
    fn seed_prompt(&mut self) {
        if self.attachments.is_empty() && !matches!(self.settings.kind, Kind::Anthropic) {
            self.messages
                .push(json!({ "role": "user", "content": self.prompt }));
            return;
        }
        let mut content = vec![json!({ "type": "text", "text": self.prompt })];
        for file in self.attachments {
            content.extend(attachment_blocks(self.settings.kind, file));
        }
        self.messages
            .push(json!({ "role": "user", "content": content }));
    }

    fn seed(&mut self) {
        match self.settings.kind {
            Kind::Anthropic => {
                for exchange in self.history {
                    let role = match exchange.role {
                        Role::User => "user",
                        Role::Assistant => "assistant",
                        // A system row from an older file has no place in the
                        // middle of a conversation; the system prompt is ours.
                        Role::System | Role::Tool => continue,
                    };
                    self.messages.push(json!({
                        "role": role,
                        "content": [{ "type": "text", "text": exchange.text }]
                    }));
                }
                self.seed_prompt();
            }
            Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
                self.messages.push(json!({
                    "role": "system",
                    "content": format!("{}\n\n{}", self.prefix, self.tail)
                }));
                for exchange in self.history {
                    let role = match exchange.role {
                        Role::User => "user",
                        Role::Assistant => "assistant",
                        Role::System | Role::Tool => continue,
                    };
                    self.messages
                        .push(json!({ "role": role, "content": exchange.text }));
                }
                self.seed_prompt();
            }
        }
    }

    /// Sampling knobs, added only when the config asked for them.
    ///
    /// Sending nothing is not the same as sending 0.7: the provider's own
    /// default is the right answer for anyone who never opened the setting.
    /// Anthropic spells reasoning as a thinking budget rather than an effort
    /// level, so an OpenAI-shaped key is never sent there.
    fn sampled(&self, mut body: Value) -> Value {
        if let Some(object) = body.as_object_mut() {
            let effort = self.settings.reasoning_effort.as_deref().filter(|effort| {
                self.settings
                    .reasoning_efforts
                    .iter()
                    .any(|value| value == effort)
            });
            // Anthropic refuses temperature/top_p alongside an enabled
            // thinking block, so a thinking turn sends neither (whether the
            // block is the adaptive one added here or one already present).
            let thinking = self.settings.kind == Kind::Anthropic
                && (effort.is_some() || object.contains_key("thinking"));
            if !thinking {
                if let Some(temperature) = self.settings.temperature {
                    object.insert("temperature".into(), json!(temperature));
                }
                if let Some(top_p) = self.settings.top_p {
                    object.insert("top_p".into(), json!(top_p));
                }
            }
            if let Some(effort) = effort {
                if self.settings.kind == Kind::Anthropic {
                    object.insert("thinking".into(), json!({ "type": "adaptive" }));
                    object.insert("output_config".into(), json!({ "effort": effort }));
                } else {
                    object.insert("reasoning_effort".into(), json!(effort));
                }
            }
        }
        body
    }

    fn request(&self) -> (Value, String, Vec<(String, String)>) {
        match self.settings.kind {
            Kind::Anthropic => {
                let mut tools = wire_tools_with(
                    Kind::Anthropic,
                    self.allowed_tools.as_deref(),
                    Some(&self.blocked_tools),
                );
                // Explicit Anthropic prompt-cache breakpoint on the stable
                // system prefix and last tool block. Without cache_control,
                // every round re-bills the whole prefix and tool schemas.
                if let Some(last) = tools.as_array_mut().and_then(|items| items.last_mut())
                    && let Some(object) = last.as_object_mut()
                {
                    object.insert("cache_control".into(), json!({"type": "ephemeral"}));
                }
                let body = self.sampled(json!({
                    "model": self.settings.model,
                    "max_tokens": self.settings.max_tokens,
                    "system": [{
                        "type": "text",
                        "text": format!("{}\n\n{}", self.prefix, self.tail),
                        "cache_control": { "type": "ephemeral" }
                    }],
                    "messages": self.messages,
                    "tools": tools,
                }));
                let url = turn_url(self.settings);
                let mut headers = vec![("anthropic-version".to_string(), "2023-06-01".to_string())];
                // Anthropic's messages API takes the credential in `x-api-key`,
                // not the OpenAI-style Authorization header. A configurable
                // auth style is for OpenAI-compatible gateways, not this wire.
                if !self.settings.keyless
                    && let Some(key) = self
                        .settings
                        .api_key
                        .as_deref()
                        .filter(|key| !key.trim().is_empty())
                {
                    headers.push(("x-api-key".to_string(), key.to_string()));
                }
                for (name, value) in &self.settings.headers {
                    headers.push((name.clone(), value.clone()));
                }
                (body, url, headers)
            }
            Kind::OpenAi | Kind::Kilo | Kind::Memnoth => {
                // An empty tool list sends no `tools`/`tool_choice` at all:
                // several gateways 400 on an explicit empty array (and on a
                // tool_choice naming tools that are not there), while the
                // no-tools reading is exactly what this turn means.
                let tools = wire_tools_with(
                    Kind::OpenAi,
                    self.allowed_tools.as_deref(),
                    Some(&self.blocked_tools),
                );
                let mut body = json!({
                    "model": self.settings.model,
                    "max_tokens": self.settings.max_tokens,
                    "messages": self.messages,
                });
                if tools.as_array().is_some_and(|list| !list.is_empty()) {
                    body["tools"] = tools;
                    body["tool_choice"] = json!("auto");
                }
                let body = self.sampled(body);
                let url = turn_url(self.settings);
                (body, url, request_headers(self.settings, &self.session_id))
            }
        }
    }

    /// One instruction late in the turn, before the hard stop.
    ///
    /// A breadth-first agent can spend its whole budget listing files. This is
    /// a single message in the existing conversation — not another tool round —
    /// so the model has a last chance to answer from what it already has. It is
    /// sent once; a model that keeps calling tools still gets the deterministic
    /// fallback at the stop.
    fn nudge_wrap_up(&mut self) {
        if self.wrap_up_nudged {
            return;
        }
        self.wrap_up_nudged = true;
        const NOTE: &str = "Only six tool rounds remain in this turn. Stop calling tools now \
             and answer with the evidence you have already gathered. Do not start a new line of \
             exploration; a partial answer from real results is better than another tool call.";
        self.add_instruction(NOTE);
    }

    /// One recovery instruction late in an extended turn.
    ///
    /// While a recoverable failure is open the normal stop-and-answer nudge
    /// would abandon the fix. This message points at the remaining work
    /// instead: diagnose, edit, retry, and verify before answering. It is sent
    /// once, like the normal wrap-up.
    fn nudge_recovery_wrap_up(&mut self) {
        if self.recovery_wrap_up_nudged {
            return;
        }
        self.recovery_wrap_up_nudged = true;
        const NOTE: &str = "Only six tool rounds remain in this turn. A recoverable error is \
             still unresolved. Diagnose the error from the tool output, fix the affected file, \
             retry the failing command, and verify that it succeeds before answering. If it \
             still fails, report the exact remaining error and what you changed.";
        self.add_instruction(NOTE);
    }

    /// One instruction in the existing conversation, never a new tool round.
    fn add_instruction(&mut self, note: &str) {
        append_instruction(&mut self.messages, note);
    }

    /// Stop offering a tool that has failed identically three times running.
    /// Returns `true` only the first time, so the note is injected once.
    fn block_tool(&mut self, name: &str) -> bool {
        self.blocked_tools.insert(name.to_string())
    }

    /// The request that ends a turn with no tool rounds left.
    ///
    /// Same conversation and endpoint, with `tools` removed and one note added
    /// to the last user turn: a model that spent its whole budget calling tools
    /// still owes an answer from what those calls returned. The note is part of
    /// the user turn rather than a new system prompt, so it cannot rewrite the
    /// cached prefix, and it does not add a second consecutive message the way
    /// Anthropic refuses.
    fn request_final(&self) -> (Value, String, Vec<(String, String)>) {
        const NOTE: &str = "You have no tool calls left in this turn. Answer the question from \
             the tool results already in this conversation. Do not ask for another tool.";
        let (mut body, url, headers) = self.request();
        if let Some(object) = body.as_object_mut() {
            object.remove("tools");
            object.remove("tool_choice");
            if let Some(messages) = object.get_mut("messages").and_then(Value::as_array_mut) {
                append_instruction(messages, NOTE);
            }
        }
        (body, url, headers)
    }

    /// Add streamed usage to the turn's accounting, in one place.
    fn add_usage(&mut self, usage: ProviderUsage) {
        self.input_tokens += usage.input;
        self.input_usage_reported |= usage.input_reported;
        self.output_usage_reported |= usage.output_reported;
        if usage.input > 0 {
            self.context_window_used = Some(usage.input);
        }
        self.output_tokens += usage.output;
        add_reported(&mut self.reasoning_tokens, usage.reasoning);
        add_reported(&mut self.cache_read_tokens, usage.cache_read);
        add_reported(&mut self.cache_write_tokens, usage.cache_write);
    }

    /// Whether the host has cancelled this turn.
    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|token| token.is_cancelled())
    }

    /// One synthesized id for a call whose provider id is empty or already
    /// used this turn. Deterministic in turn order (`call-0`, `call-1`, …,
    /// skipping any the provider itself used), so the assistant echo, the
    /// tool results and the lifecycle events all name the same call.
    fn synthesize_call_id(&mut self) -> String {
        loop {
            let candidate = format!("call-{}", self.call_seq);
            self.call_seq += 1;
            if !self.seen_call_ids.contains(&candidate) {
                self.seen_call_ids.insert(candidate.clone());
                return candidate;
            }
        }
    }

    /// Normalize one provider step before anything is dispatched or echoed.
    ///
    /// Both wires and both transports (streamed, whole-reply) land here:
    ///
    /// * nameless calls are dropped, on the record and in the raw echo;
    /// * a truncated step (`length` / `max_tokens`) loses every call — its
    ///   arguments are a prefix, not a call — while its text survives,
    ///   marked truncated by the caller;
    /// * empty or duplicate ids (per-turn seen set) are replaced with a
    ///   synthesized deterministic id, rewritten into the raw echo so the
    ///   assistant message, the tool results and the events agree;
    /// * non-object arguments were coerced at ingestion; unparseable ones
    ///   ride along flagged [`Call::malformed`] and are answered, never run.
    fn normalize_step(&mut self, mut step: Step) -> Step {
        let survivors: Vec<Call> = if step.truncated {
            Vec::new()
        } else {
            let mut out = Vec::new();
            for mut call in step.calls {
                if call.name.trim().is_empty() {
                    continue;
                }
                call.name = call.name.trim().to_string();
                let id = call.id.trim().to_string();
                call.id = if !id.is_empty() && !self.seen_call_ids.contains(&id) {
                    self.seen_call_ids.insert(id.clone());
                    self.call_seq += 1;
                    id
                } else {
                    self.synthesize_call_id()
                };
                if call.malformed {
                    call.input = json!({});
                }
                out.push(call);
            }
            out
        };
        step.raw_content = self.rewrite_raw_echo(step.raw_content, &survivors);
        step.calls = survivors;
        step
    }

    /// Patch the raw assistant echo so it carries exactly the surviving
    /// calls, with their normalized ids and inputs, in order. Non-tool
    /// blocks (text, signed thinking) keep their places; an unsigned
    /// thinking block beside surviving calls is dropped, because the
    /// provider rejects that echo on the next round.
    fn rewrite_raw_echo(&self, raw: Value, survivors: &[Call]) -> Value {
        match self.settings.kind {
            Kind::Anthropic => {
                let Some(blocks) = raw.as_array() else {
                    return raw;
                };
                let mut next = survivors.iter();
                let mut out: Vec<Value> = Vec::new();
                for block in blocks {
                    match block["type"].as_str().unwrap_or_default() {
                        "tool_use" => {
                            if let Some(call) = next.next() {
                                let mut block = block.clone();
                                block["id"] = json!(call.id);
                                block["name"] = json!(call.name);
                                block["input"] = call.input.clone();
                                out.push(block);
                            }
                            // No survivor left for this block: it was a
                            // dropped (nameless or truncated) call.
                        }
                        "thinking" => {
                            let signed = block["signature"]
                                .as_str()
                                .is_some_and(|signature| !signature.trim().is_empty());
                            if signed || survivors.is_empty() {
                                out.push(block.clone());
                            }
                        }
                        _ => out.push(block.clone()),
                    }
                }
                for call in next {
                    out.push(json!({
                        "type": "tool_use",
                        "id": call.id,
                        "name": call.name,
                        "input": call.input,
                    }));
                }
                Value::Array(out)
            }
            Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
                let mut raw = raw;
                let mut entries: Vec<Value> = Vec::new();
                if let Some(existing) = raw["tool_calls"].as_array() {
                    let mut next = survivors.iter();
                    for entry in existing {
                        if let Some(call) = next.next() {
                            let mut entry = entry.clone();
                            entry["id"] = json!(call.id);
                            entry["type"] = json!("function");
                            entry["function"]["name"] = json!(call.name);
                            entry["function"]["arguments"] = json!(call.input.to_string());
                            entries.push(entry);
                        }
                    }
                    for call in next {
                        entries.push(json!({
                            "id": call.id,
                            "type": "function",
                            "function": { "name": call.name, "arguments": call.input.to_string() },
                        }));
                    }
                } else {
                    for call in survivors {
                        entries.push(json!({
                            "id": call.id,
                            "type": "function",
                            "function": { "name": call.name, "arguments": call.input.to_string() },
                        }));
                    }
                }
                raw["tool_calls"] = Value::Array(entries);
                raw
            }
        }
    }

    fn record_usage(&mut self, usage: &Value, anthropic: bool) {
        let (input, output) = if anthropic {
            (
                usage["input_tokens"].as_u64(),
                usage["output_tokens"].as_u64(),
            )
        } else {
            (
                usage["prompt_tokens"].as_u64(),
                usage["completion_tokens"].as_u64(),
            )
        };
        self.add_usage(ProviderUsage {
            input: input.unwrap_or(0),
            output: output.unwrap_or(0),
            input_reported: input.is_some(),
            output_reported: output.is_some(),
            reasoning: usage["completion_tokens_details"]["reasoning_tokens"].as_u64(),
            cache_read: if anthropic {
                usage["cache_read_input_tokens"].as_u64()
            } else {
                usage["prompt_tokens_details"]["cached_tokens"].as_u64()
            },
            cache_write: if anthropic {
                usage["cache_creation_input_tokens"].as_u64()
            } else {
                None
            },
        });
    }

    /// Read one response: the text, the tool calls, and the accounting.
    fn absorb(&mut self, reply: &Value) -> Result<Step> {
        match self.settings.kind {
            Kind::Anthropic => {
                let usage = &reply["usage"];
                let input = usage["input_tokens"].as_u64().unwrap_or(0);
                self.record_usage(usage, true);
                if input > 0 {
                    self.context_window_used = Some(input);
                }

                let blocks = reply["content"].as_array().with_context(|| {
                    format!(
                        "the provider returned no content: {}",
                        clip(&reply.to_string(), 400)
                    )
                })?;
                let mut text = String::new();
                let mut calls = Vec::new();
                for block in blocks {
                    match block["type"].as_str().unwrap_or_default() {
                        "text" => {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(block["text"].as_str().unwrap_or_default());
                        }
                        "tool_use" => {
                            let (input, malformed) = coerce_tool_input(&block["input"]);
                            calls.push(Call {
                                id: block["id"].as_str().unwrap_or_default().to_string(),
                                name: block["name"].as_str().unwrap_or_default().to_string(),
                                input,
                                malformed,
                            })
                        }
                        _ => {}
                    }
                }
                if text.trim().is_empty() && calls.is_empty() {
                    bail!(
                        "the model returned nothing (stop_reason {:?})",
                        reply["stop_reason"].as_str().unwrap_or("unknown")
                    );
                }
                let step = self.normalize_step(Step {
                    text: text.trim().to_string(),
                    calls,
                    raw_content: reply["content"].clone(),
                    truncated: reply["stop_reason"].as_str() == Some("max_tokens"),
                });
                if step.text.trim().is_empty() && step.calls.is_empty() {
                    bail!(
                        "the model returned nothing usable (stop_reason {:?}); a truncated or nameless tool call was not run",
                        reply["stop_reason"].as_str().unwrap_or("unknown")
                    );
                }
                Ok(step)
            }
            Kind::OpenAi | Kind::Kilo => {
                let usage = &reply["usage"];
                let input = usage["prompt_tokens"].as_u64().unwrap_or(0);
                self.record_usage(usage, false);
                if input > 0 {
                    self.context_window_used = Some(input);
                }

                let message = &reply["choices"][0]["message"];
                if message.is_null() {
                    bail!(
                        "the provider returned no message: {}",
                        clip(&reply.to_string(), 400)
                    );
                }
                let text = message["content"].as_str().unwrap_or_default().to_string();
                let mut calls = Vec::new();
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    // OpenAI sends arguments as a JSON string; a gateway that
                    // sends an object is accepted rather than punished.
                    // Unparseable arguments are flagged malformed, never
                    // wrapped as `_raw` and executed.
                    let (input, malformed) = coerce_tool_input(&call["function"]["arguments"]);
                    calls.push(Call {
                        id: call["id"].as_str().unwrap_or_default().to_string(),
                        name: call["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        input,
                        malformed,
                    });
                }
                if text.trim().is_empty() && calls.is_empty() {
                    bail!(
                        "the model returned nothing (finish_reason {:?})",
                        reply["choices"][0]["finish_reason"]
                            .as_str()
                            .unwrap_or("unknown")
                    );
                }
                let step = self.normalize_step(Step {
                    text: text.trim().to_string(),
                    calls,
                    raw_content: message.clone(),
                    truncated: reply["choices"][0]["finish_reason"].as_str() == Some("length"),
                });
                if step.text.trim().is_empty() && step.calls.is_empty() {
                    bail!(
                        "the model returned nothing usable (finish_reason {:?}); a truncated or nameless tool call was not run",
                        reply["choices"][0]["finish_reason"]
                            .as_str()
                            .unwrap_or("unknown")
                    );
                }
                Ok(step)
            }
            Kind::Memnoth => {
                let usage = &reply["usage"];
                let input = usage["prompt_tokens"].as_u64().unwrap_or(0);
                self.record_usage(usage, false);
                if input > 0 {
                    self.context_window_used = Some(input);
                }

                let message = &reply["choices"][0]["message"];
                if message.is_null() {
                    bail!(
                        "the provider returned no message: {}",
                        clip(&reply.to_string(), 400)
                    );
                }
                let text = message["content"].as_str().unwrap_or_default().to_string();
                let mut calls = Vec::new();
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    let (input, malformed) = coerce_tool_input(&call["function"]["arguments"]);
                    calls.push(Call {
                        id: call["id"].as_str().unwrap_or_default().to_string(),
                        name: call["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        input,
                        malformed,
                    });
                }
                if text.trim().is_empty() && calls.is_empty() {
                    bail!(
                        "the model returned nothing (finish_reason {:?})",
                        reply["choices"][0]["finish_reason"]
                            .as_str()
                            .unwrap_or("unknown")
                    );
                }
                let step = self.normalize_step(Step {
                    text: text.trim().to_string(),
                    calls,
                    raw_content: message.clone(),
                    truncated: reply["choices"][0]["finish_reason"].as_str() == Some("length"),
                });
                if step.text.trim().is_empty() && step.calls.is_empty() {
                    bail!(
                        "the model returned nothing usable (finish_reason {:?}); a truncated or nameless tool call was not run",
                        reply["choices"][0]["finish_reason"]
                            .as_str()
                            .unwrap_or("unknown")
                    );
                }
                Ok(step)
            }
        }
    }

    /// Append the assistant message and the tool results, in the shape this
    /// provider expects back.
    ///
    /// Tool results older than [`TOOL_RESULT_MAX_AGE_MS`] have their body
    /// replaced by a re-call hint: the call stays on the record (the model
    /// still sees that it asked for `{name}`), and the hint tells it to
    /// re-call the tool if it needs the output again.
    fn record_round(
        &mut self,
        raw_content: Value,
        results: Vec<(String, String, String)>, // (id, name, content)
    ) {
        let now = session_now_ms();
        self.evict_stale(now);
        match self.settings.kind {
            Kind::Anthropic => {
                self.messages.push(json!({
                    "role": "assistant",
                    "content": raw_content,
                }));
                let blocks: Vec<Value> = results
                    .iter()
                    .map(|(id, _name, content)| {
                        json!({
                            "type": "tool_result",
                            "tool_use_id": id,
                            "content": content,
                        })
                    })
                    .collect();
                self.messages
                    .push(json!({ "role": "user", "content": blocks }));
            }
            Kind::OpenAi | Kind::Kilo => {
                let mut message = raw_content;
                if message["content"].is_null() {
                    message["content"] = Value::Null;
                }
                self.messages
                    .push(json!({ "role": "assistant", "content": message["content"], "tool_calls": message["tool_calls"] }));
                for (id, _name, content) in &results {
                    self.messages.push(json!({
                        "role": "tool",
                        "tool_call_id": id,
                        "content": content,
                    }));
                }
            }
            Kind::Memnoth => {
                let mut message = raw_content;
                if message["content"].is_null() {
                    message["content"] = Value::Null;
                }
                self.messages
                    .push(json!({ "role": "assistant", "content": message["content"], "tool_calls": message["tool_calls"] }));
                for (id, _name, content) in &results {
                    self.messages.push(json!({
                        "role": "tool",
                        "tool_call_id": id,
                        "content": content,
                    }));
                }
            }
        }
        self.record_new_results(now, results);
    }

    /// Evict oldest evictable tool results until the request fits `budget_tokens`.
    /// Returns whether anything was evicted.
    fn evict_for_budget(&mut self, budget_tokens: u64) -> bool {
        let mut candidates: Vec<(i64, usize)> = self
            .tool_results
            .iter()
            .enumerate()
            .filter(|(_, result)| {
                !result.evicted && !matches!(result.name.as_str(), "ask_user" | "delegate")
            })
            .map(|(index, result)| (result.at_ms, index))
            .collect();
        candidates.sort_unstable_by_key(|(at, _)| *at);
        for (_, index) in candidates {
            let hint = evicted_result_summary(
                &self.tool_results[index].name,
                &self.tool_results[index].content,
            );
            let id = self.tool_results[index].id.clone();
            self.replace_tool_result_content(&id, &hint);
            self.tool_results[index].content = hint;
            self.tool_results[index].evicted = true;
            let estimate = estimate_tokens(
                &self
                    .request()
                    .0
                    .get("messages")
                    .cloned()
                    .unwrap_or(Value::Null)
                    .to_string(),
            );
            if estimate <= budget_tokens {
                return true;
            }
        }
        false
    }

    /// Replace the body of any tool result older than
    /// [`TOOL_RESULT_MAX_AGE_MS`] with a compact status summary, keeping the
    /// call id and name on the record so the model still knows whether the
    /// call succeeded or failed.
    fn evict_stale(&mut self, now: i64) {
        // Collect first: the hint for one result mutates `messages`, and a
        // mutable borrow of `tool_results` held across that call is two mutable
        // borrows of `self`.
        let stale: Vec<(usize, String)> = self
            .tool_results
            .iter()
            .enumerate()
            .filter(|(_, result)| {
                // Answers are not re-callable evidence: evicting an `ask_user`
                // or `delegate` result would tell the model to re-ask/re-spawn.
                !result.evicted
                    && now - result.at_ms > TOOL_RESULT_MAX_AGE_MS
                    && !matches!(result.name.as_str(), "ask_user" | "delegate")
            })
            .map(|(index, result)| (index, evicted_result_summary(&result.name, &result.content)))
            .collect();
        for (index, hint) in stale {
            let id = self.tool_results[index].id.clone();
            self.replace_tool_result_content(&id, &hint);
            self.tool_results[index].content = hint;
            self.tool_results[index].evicted = true;
        }
    }

    /// Store this round's delivered results, timestamped, so they can be
    /// evicted by age on later rounds.
    fn record_new_results(&mut self, now: i64, results: Vec<(String, String, String)>) {
        for (id, name, content) in results {
            self.tool_results.push(ToolResult {
                id,
                name,
                content,
                at_ms: now,
                evicted: false,
            });
        }
    }

    /// Overwrite the body of the tool result answering `id` with `hint`,
    /// wherever it lives in `messages` (per-provider wire shape).
    fn replace_tool_result_content(&mut self, id: &str, hint: &str) {
        match self.settings.kind {
            Kind::Anthropic => {
                for message in self.messages.iter_mut() {
                    if message["role"].as_str() != Some("user") {
                        continue;
                    }
                    let Some(blocks) = message["content"].as_array_mut() else {
                        continue;
                    };
                    for block in blocks.iter_mut() {
                        if block["type"].as_str() == Some("tool_result")
                            && block["tool_use_id"].as_str() == Some(id)
                        {
                            block["content"] = Value::String(hint.to_string());
                        }
                    }
                }
            }
            Kind::OpenAi | Kind::Kilo | Kind::Memnoth => {
                for message in self.messages.iter_mut() {
                    if message["role"].as_str() != Some("tool") {
                        continue;
                    }
                    if message["tool_call_id"].as_str() == Some(id) {
                        message["content"] = Value::String(hint.to_string());
                    }
                }
            }
        }
    }
}

/// The host a person can act on, without the endpoint's path or query.
///
/// Transport errors name where to look (the configured provider), never the
/// raw gateway URL: paths and queries can carry routing or token material
/// into the transcript, and neither helps the person fix a connection.
fn endpoint_host(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split('/')
        .next()
        .unwrap_or(url)
}

/// Remove the credential from text a provider sent back.
///
/// A rejected request often quotes the key it rejected, and the reply body is
/// written straight into the transcript. The configured key is stripped
/// verbatim on top of the generic pattern redaction, so a provider that masks
/// nothing still cannot put a secret on screen.
pub(crate) fn scrub_secrets(text: &str, secret: Option<&str>) -> String {
    let mut out = memnoth_auth::redaction::redact_token(text);
    if let Some(secret) = secret {
        let secret = secret.trim();
        if secret.len() >= 8 {
            out = out.replace(secret, "***");
        }
    }
    out
}

/// The same request, asking for a stream.
///
/// OpenAI-shaped gateways get `stream_options.include_usage` so the final
/// chunk carries the accounting; Anthropic gets a thinking budget only when
/// the person asked for reasoning and the model is a Claude family, because
/// sending a thinking block to a model that cannot think is a 400.
fn streaming_body(body: &Value, settings: &Settings) -> Value {
    let mut streaming = body.clone();
    if let Some(object) = streaming.as_object_mut() {
        object.insert("stream".into(), json!(true));
        match settings.kind {
            Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
                object.insert("stream_options".into(), json!({ "include_usage": true }));
            }
            Kind::Anthropic => {
                if !object.contains_key("thinking")
                    && settings
                        .reasoning_effort
                        .as_deref()
                        .is_some_and(|effort| !effort.trim().is_empty())
                    && settings.model.to_ascii_lowercase().contains("claude")
                {
                    let budget: u32 = match settings.reasoning_effort.as_deref() {
                        Some("low") => 1_024,
                        Some("high") => 8_192,
                        _ => 4_096,
                    };
                    let budget = budget.min(settings.max_tokens.saturating_sub(1_024).max(1_024));
                    object.insert(
                        "thinking".into(),
                        json!({ "type": "enabled", "budget_tokens": budget }),
                    );
                    // Anthropic refuses sampling knobs beside a thinking
                    // block; `sampled` already omits them, and this keeps
                    // the streaming body honest if that ever changes.
                    object.remove("temperature");
                    object.remove("top_p");
                }
            }
        }
    }
    streaming
}

/// One process-wide provider HTTP client: TLS setup and connection pooling are
/// reused across turns and delegated children instead of rebuilt per request.
fn shared_http_client() -> Result<&'static reqwest::blocking::Client> {
    static CLIENT: std::sync::OnceLock<std::result::Result<reqwest::blocking::Client, String>> =
        std::sync::OnceLock::new();
    match CLIENT.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(TIMEOUT_SECONDS))
            .user_agent(concat!("memnoth/", env!("CARGO_PKG_VERSION")))
            .redirect(crate::net_guard::redirect_policy())
            .no_proxy()
            .build()
            .map_err(|error| error.to_string())
    }) {
        Ok(client) => Ok(client),
        Err(error) => bail!("cannot build the HTTP client: {error}"),
    }
}

fn post_json(
    client: &reqwest::blocking::Client,
    url: &str,
    headers: Vec<(String, String)>,
    body: &Value,
    kind: Kind,
    provider_name: Option<&str>,
    secret: Option<&str>,
) -> Result<Value> {
    let mut request = client.post(url).json(body);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let host = endpoint_host(url);
    let model = body
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let response = request
        .send()
        .with_context(|| format!("cannot reach {host}"))?;
    let status = response.status();
    let text = response
        .text()
        .with_context(|| format!("cannot read the reply from {host}"))?;
    if !status.is_success() {
        return Err(provider_status_error_for_model(
            status.as_u16(),
            &text,
            kind,
            provider_name,
            secret,
            url,
            model.as_deref(),
        ));
    }
    serde_json::from_str(&text).with_context(|| {
        format!(
            "{host} did not answer with JSON: {}",
            scrub_secrets(&clip(&text, 400), secret)
        )
    })
}

/// Pull the provider's own error sentence out of an error body, so the user
/// reads "invalid x-api-key" instead of a wall of JSON.
fn provider_error(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    ["error", "message", "detail"]
        .iter()
        .find_map(|key| value[*key].as_str().map(str::to_string))
        .or_else(|| value["error"]["message"].as_str().map(str::to_string))
}

/// One error mapping for every BYOK lane, streaming or not.
///
/// 401, 402, 403 and 429 mean four different things and only the provider can
/// decide them: a key problem must not be reported as a billing problem, and a
/// plan restriction must not look like a rate limit. The wording is explicit
/// that memnoth does not resell inference — a PAYG vendor's bill and the cloud
/// credit ledger are separate things.
pub(crate) fn provider_status_error(
    status: u16,
    body: &str,
    kind: Kind,
    provider_name: Option<&str>,
    secret: Option<&str>,
    url: &str,
) -> anyhow::Error {
    provider_status_error_for_model(status, body, kind, provider_name, secret, url, None)
}

/// [`provider_status_error`] with the requested model named, for lanes that
/// know it. A 404 then reads as "check this model id" instead of a bare
/// gateway refusal; lanes without a model (model discovery) keep the
/// generic hint.
#[allow(clippy::too_many_arguments)]
pub(crate) fn provider_status_error_for_model(
    status: u16,
    body: &str,
    kind: Kind,
    provider_name: Option<&str>,
    secret: Option<&str>,
    url: &str,
    model: Option<&str>,
) -> anyhow::Error {
    let detail = scrub_secrets(
        &provider_error(body).unwrap_or_else(|| clip(body, 300)),
        secret,
    );
    let preset = provider_name.and_then(memnoth_provider_registry::resolve_alias);
    let label = preset
        .map(|entry| entry.display_name)
        .unwrap_or_else(|| kind.display_name());
    let lane = provider_name.unwrap_or_else(|| kind.name());
    let key_var = preset
        .filter(|entry| !entry.api_key_env_var.is_empty())
        .map(|entry| match entry.alt_key_env_var {
            Some(alt) if !alt.is_empty() => {
                format!("{} (or {})", entry.api_key_env_var, alt)
            }
            _ => entry.api_key_env_var.to_string(),
        })
        .unwrap_or_else(|| kind.key_env().to_string());

    let message = match status {
        402 if kind == Kind::Memnoth => {
            return anyhow::anyhow!(
                "out of credits — run `mn billing` to check balance, top up at {}",
                crate::context::console_url("usage")
            );
        }
        401 => format!(
            "bad or revoked API key for {label} — export {key_var} or run `mn connect add {lane}` ({detail})"
        ),
        402 => {
            let reason = match provider_name.map(memnoth_provider_registry::billing_for) {
                Some(memnoth_provider_registry::Billing::IncludedUsage) => {
                    "the included allowance is exhausted or the plan is not active"
                }
                _ => "billing is not enabled for this key, or its balance is exhausted",
            };
            format!(
                "{label} refused the turn: {reason} ({detail}); memnoth does not resell inference"
            )
        }
        403 => format!(
            "{label} refused this request (403) — it may be an entitlement or plan restriction, a region restriction, or an account-verification requirement ({detail}); check the account's model access and region, and pick a model it allows"
        ),
        404 => {
            let model_hint = model
                .map(|model| scrub_secrets(model, secret))
                .filter(|model| !model.trim().is_empty())
                .map(|model| format!(" `{model}`"))
                .unwrap_or_default();
            format!(
                "{label} answered 404 — the model or endpoint was not found; check the model id{model_hint} and the endpoint for this provider ({detail})"
            )
        }
        429 => {
            let caps = if provider_name
                .map(memnoth_provider_registry::billing_for)
                .is_some_and(|billing| billing == memnoth_provider_registry::Billing::IncludedUsage)
            {
                " Go plans also have rolling 5-hour and weekly caps."
            } else {
                ""
            };
            format!("{label} rate limited the request ({detail}). Back off and retry.{caps}")
        }
        _ => detail.to_string(),
    };
    // Name the host, never the raw gateway path: paths can carry routing or
    // token material and add nothing a person can act on.
    let host = endpoint_host(url);
    anyhow::anyhow!("{host} answered {status}: {message}")
}

/// One line describing a tool call, for the transcript.
pub fn describe_call(name: &str, input: &Value) -> String {
    // A question card is not a search query. Show the question the person was
    // actually asked instead of a clipped JSON blob with a "narrow the query"
    // note that makes no sense for this tool.
    if name == "ask_user" {
        let questions = input["questions"].as_array();
        let first = questions.and_then(|items| items.first());
        let question = first
            .and_then(|item| {
                item["question"]
                    .as_str()
                    .or_else(|| item["header"].as_str())
            })
            .unwrap_or("");
        let more = questions.map_or(0, |items| items.len().saturating_sub(1));
        let shown: String = question.chars().take(72).collect();
        let shown = if question.chars().count() > 72 {
            format!("{shown}\u{2026}")
        } else {
            shown
        };
        let suffix = if more > 0 {
            format!(" +{more} more")
        } else {
            String::new()
        };
        return if shown.is_empty() {
            format!("Ask user{suffix}")
        } else {
            format!("Ask user {shown}{suffix}")
        };
    }
    // One human label per tool family, so activity rows never fall back to
    // clipped raw JSON for the calls people actually make.
    let specific: Option<String> = match name {
        "read_file" | "edit_file" | "write_file" | "create_dir" | "get_diagnostics" => {
            input["path"].as_str().map(str::to_string)
        }
        "run_command" => input["command"].as_str().map(|c| clip(c, 60)),
        "start_run" => input["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(|name| {
                format!(
                    "{name}: {}",
                    clip(input["command"].as_str().unwrap_or(""), 52)
                )
            })
            .or_else(|| input["command"].as_str().map(|c| clip(c, 60))),
        "run_control" => input["run_id"].as_str().map(str::to_string),
        "web_fetch" => input["url"].as_str().map(|u| {
            u.split("://")
                .nth(1)
                .unwrap_or(u)
                .split('/')
                .next()
                .unwrap_or(u)
                .to_string()
        }),
        "mcp_call" => {
            let server = input["server"].as_str().unwrap_or("");
            let tool = input["tool"].as_str().unwrap_or("");
            if server.is_empty() && tool.is_empty() {
                None
            } else {
                Some(format!("{server}.{tool}"))
            }
        }
        "delegate" => input["task"].as_str().map(|t| clip(t, 60)),
        _ => None,
    };
    if let Some(arg) = specific {
        return format!("{} {arg}", name.replace('_', " "));
    }
    let arg = ["query", "symbol", "name", "at"]
        .iter()
        .find_map(|key| input[*key].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            let text = input.to_string();
            if text == "{}" {
                String::new()
            } else {
                clip(&text, 60)
            }
        });
    let label = name.replace('_', " ");
    if arg.is_empty() {
        label
    } else {
        format!("{label} {arg}")
    }
}

/// Truncate on a character boundary, saying that it happened.
///
/// The note is counted inside the budget rather than added to it: a caller that
/// promised the model `TOOL_RESULT_CHARS` gets at most that many characters,
/// marker included.
pub fn clip(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    const NOTE: &str = "\n… truncated; re-call with a narrower request";
    let note_len = NOTE.chars().count();
    if limit <= note_len {
        return text.chars().take(limit).collect();
    }
    let mut out: String = text.chars().take(limit - note_len).collect();
    out.push_str(NOTE);
    out
}

/// One tool's arguments as `name: type` pairs, marking optional ones with `?`.
///
/// Read from the server's JSON schema and rendered as text because the tool
/// result budget is counted in characters: a nested schema document per tool
/// crowds out the other servers' tools.
fn tool_signature(schema: &Value) -> String {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return String::new();
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut parts = Vec::new();
    for (name, property) in properties {
        let kind = match property.get("type") {
            Some(Value::String(kind)) => kind.clone(),
            Some(Value::Array(kinds)) => kinds
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("|"),
            _ => "any".to_string(),
        };
        let values = property
            .get("enum")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .take(5)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .filter(|values| !values.is_empty());
        let kind = match values {
            Some(values) => format!("{kind}: {values}"),
            None => kind,
        };
        parts.push(if required.iter().any(|required| required == name) {
            format!("{name}: {kind}")
        } else {
            format!("{name}?: {kind}")
        });
    }
    clip(&parts.join(", "), 400)
}

/// What a pooled MCP connection was opened for. A change to any of these means
/// the next call must start a new process.
fn mcp_fingerprint(server: &memnoth_mcp_client::ServerConfig) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        server.command, server.args, server.env, server.url, server.headers, server.token_env
    )
}

fn env_string(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_provider_call_ids_get_unique_lifecycle_ids() {
        assert_eq!(lifecycle_call_id("provider-1", 0, 0), "provider-1");
        assert_eq!(lifecycle_call_id("", 0, 0), "missing-0-0");
        assert_eq!(lifecycle_call_id("", 0, 1), "missing-0-1");
        assert_ne!(lifecycle_call_id("", 0, 0), lifecycle_call_id("", 1, 0));
    }

    #[test]
    fn render_provider_mode_text_renders_exact_lines() {
        assert_eq!(
            render_provider_mode_text("primary", "fast"),
            "provider primary mode=fast"
        );
        assert_eq!(
            render_provider_mode_text("secondary", "careful"),
            "provider secondary mode=careful"
        );
        assert_eq!(render_provider_mode_text("", ""), "provider none mode=none");
        assert_eq!(
            render_provider_mode_text("primary", ""),
            "provider primary mode=none"
        );
        assert_eq!(
            render_provider_mode_text("", "fast"),
            "provider none mode=fast"
        );
    }

    #[test]
    fn render_provider_mode_text_treats_whitespace_as_blank() {
        assert_eq!(
            render_provider_mode_text("   ", "\t"),
            "provider none mode=none"
        );
        assert_eq!(
            render_provider_mode_text(" primary ", " fast "),
            "provider primary mode=fast"
        );
    }

    #[test]
    fn render_provider_mode_text_is_a_single_line() {
        let line = render_provider_mode_text("primary", "fast");
        assert!(!line.contains('\n'), "a status line must not wrap");
        assert_eq!(line.lines().count(), 1);
    }

    fn fabricated_history() -> Vec<Exchange> {
        vec![
            Exchange {
                role: Role::System,
                text: "ship behind the flag".into(),
            },
            Exchange {
                role: Role::Assistant,
                text: "tried the long way around the redirect ".repeat(8),
            },
            Exchange {
                role: Role::Assistant,
                text: "then a shorter path through the handler ".repeat(8),
            },
        ]
    }

    #[test]
    fn compact_history_captures_loss_record_for_summarised_narrative() {
        let history = fabricated_history();
        let (kept, loss) = compact_history(&history, 10, "sess-test", false).unwrap();
        assert!(kept.len() < history.len(), "narrative over budget left");

        let loss = loss.expect("summarised narrative must be recorded, not dropped silently");
        assert_eq!(loss.session_id, "sess-test");
        assert_eq!(loss.method, crate::compaction_loss::METHOD_SELECTION);
        assert_eq!(loss.before_messages, 3);
        assert_eq!(loss.counts.kept_verbatim, 1);
        assert_eq!(loss.counts.dropped, 2);
        assert!(loss.counts.accounts_all());
        assert!(loss.is_partitioned());
        assert_eq!(loss.lost_entries().count(), 2);
        assert!(loss.before_tokens_est > loss.after_tokens_est);
    }

    #[test]
    fn compact_history_dry_run_records_no_loss() {
        let history = fabricated_history();
        let (kept, loss) = compact_history(&history, 10, "sess-test", true).unwrap();
        assert!(kept.len() < history.len(), "compaction itself still runs");
        assert!(loss.is_none(), "a dry run records nothing");
    }

    #[test]
    fn compact_history_honours_a_vault_pin_from_an_earlier_session() {
        let dir = tempfile::tempdir().unwrap();
        let vault_path = dir.path().join("vault.db");
        let engine = memnoth_engine::open_vault(&vault_path).unwrap();
        let history = fabricated_history();
        let pinned_text = history[1].text.clone();
        let hash = crate::compaction_loss::content_hash(&pinned_text);
        let now = u64::try_from(memnoth_session::now_ms()).unwrap_or(0);
        crate::compaction_loss::persist_vault_pin(&engine, &hash, None, now).unwrap();

        let (kept, loss) =
            compact_history_with_pins(&history, 10, "sess-test", false, Some(&engine)).unwrap();
        assert!(
            kept.iter().any(|exchange| exchange.text == pinned_text),
            "the pinned narrative survives compaction"
        );
        let loss = loss.expect("the unpinned narrative is still summarised");
        assert_eq!(
            loss.counts.kept_verbatim, 2,
            "decision and pinned narrative"
        );
        assert_eq!(loss.counts.dropped, 1);
    }

    #[test]
    fn a_failure_signature_ignores_argument_order_but_not_the_path() {
        let left = json!({"path": "E:\\GLS_Marketing", "start": 1});
        let right = json!({"start": 1, "path": "E:\\GLS_Marketing"});
        assert_eq!(
            call_signature("read_file", &left),
            call_signature("read_file", &right)
        );
        assert_ne!(
            call_signature("read_file", &left),
            call_signature("read_file", &json!({"path": "", "start": 1}))
        );
        assert_ne!(
            call_signature("read_file", &left),
            call_signature("fs_list", &left)
        );
    }

    #[test]
    fn a_nonzero_shell_exit_is_a_recoverable_failure_but_a_zero_exit_is_not() {
        assert!(run_command_failed(
            "$ python app.py\nexit 1\n--stderr--\nSyntaxError\n"
        ));
        assert!(!run_command_failed(
            "$ python app.py\nexit 0\n--stdout--\nok\n"
        ));
        assert!(!run_command_failed("plain tool text\nexit 1\n"));
    }

    #[test]
    fn a_failure_stays_open_until_the_same_tool_succeeds() {
        let mut recovery = RecoveryState::default();
        assert!(!recovery.active());
        recovery.note_failure("run_command");
        assert!(recovery.active());
        recovery.note_success("read_file");
        assert!(recovery.active(), "another tool does not close the failure");
        recovery.note_success("run_command");
        assert!(!recovery.active());
    }

    pub(super) fn settings(kind: Kind) -> Settings {
        Settings {
            kind,
            model: "test-model".into(),
            base_url: kind.default_base_url().into(),
            max_tokens: 512,
            context_window_override: None,
            api_key: Some("k".into()),
            auth_style: AuthStyle::Bearer,
            keyless: false,
            headers: BTreeMap::new(),
            models_endpoint: None,
            allow_local_network: false,
            pricing: None,
            provider_name: None,
            temperature: None,
            top_p: None,
            reasoning_effort: None,
            reasoning_efforts: Vec::new(),
            key_source: Some("test".into()),
        }
    }

    #[test]
    fn auth_styles_parse_to_the_header_they_send() {
        assert_eq!(
            AuthStyle::parse("bearer").unwrap().header_name(),
            Some("authorization")
        );
        assert_eq!(AuthStyle::parse("x-api-key").unwrap().value_prefix(), "");
        assert_eq!(AuthStyle::parse("none").unwrap().header_name(), None);
        assert_eq!(
            AuthStyle::parse("header:X-Router-Key")
                .unwrap()
                .header_name(),
            Some("X-Router-Key")
        );
        assert!(AuthStyle::parse("turbo").is_err());
    }

    #[test]
    fn a_keyless_local_server_is_ready_without_a_credential() {
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.keyless = true;
        settings.api_key = None;
        assert!(settings.ready());
        assert!(request_headers(&settings, "").is_empty());

        settings.keyless = false;
        assert!(!settings.ready());

        settings.api_key = Some("a-key".into());
        settings.headers.insert("X-Router".into(), "main".into());
        let headers = request_headers(&settings, "");
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "authorization" && value == "Bearer a-key")
        );
        assert!(
            headers
                .iter()
                .any(|(name, value)| name == "X-Router" && value == "main")
        );
    }

    #[test]
    fn an_unknown_provider_kind_is_named_rather_than_defaulted() {
        let error = Kind::parse("gemini").unwrap_err().to_string();
        assert!(error.contains("gemini"), "{error}");
        assert!(error.contains("anthropic"), "{error}");
        assert_eq!(Kind::parse("OpenAI").unwrap(), Kind::OpenAi);
        assert_eq!(Kind::parse("claude").unwrap(), Kind::Anthropic);
        assert_eq!(Kind::parse("kilo").unwrap(), Kind::Kilo);
        assert_eq!(Kind::parse("Kilo-Gateway").unwrap(), Kind::Kilo);
    }

    #[test]
    fn dynamic_model_context_limits_accept_known_field_shapes_and_integer_strings() {
        for model in [
            json!({"context_length": 32_000}),
            json!({"context_window": 32_000}),
            json!({"context_window_tokens": 32_000}),
            json!({"contextWindow": 32_000}),
            json!({"input_token_limit": 32_000}),
            json!({"inputTokenLimit": 32_000}),
            json!({"max_context_length": 32_000}),
            json!({"top_provider": {"context_length": 32_000}}),
            json!({"architecture": {"context_length": 32_000}}),
            json!({"limits": {"context_window": 32_000}}),
            json!({"limits": {"context_length": 32_000}}),
            json!({"context_window": "32000"}),
        ] {
            assert_eq!(
                provider_model_context_window(&model),
                Some(32_000),
                "{model}"
            );
        }

        // Ignore unusable earlier aliases and continue to a valid later one.
        assert_eq!(
            provider_model_context_window(&json!({
                "context_length": 0,
                "limits": {"context_window": 65_536}
            })),
            Some(65_536)
        );
    }

    #[test]
    fn dynamic_model_context_limits_reject_zero_fraction_negative_and_overflow() {
        for model in [
            json!({"context_length": 0}),
            json!({"context_length": -1}),
            json!({"context_length": 0.5}),
            json!({"context_length": 1.25}),
            json!({"context_length": "not-a-number"}),
            json!({"context_length": "0"}),
            json!({"context_length": 4_294_967_296_u64}),
            json!({"context_length": 4_294_967_296.0}),
        ] {
            assert_eq!(provider_model_context_window(&model), None, "{model}");
        }
    }

    #[test]
    fn a_gateway_model_is_never_sent_a_reasoning_effort() {
        // Kilo routes Claude through an OpenAI-shaped endpoint, so the model id
        // decides, not the wire shape: the field is a 400 on these ids.
        assert!(takes_reasoning_effort("o3"));
        assert!(takes_reasoning_effort("gpt-5-mini"));
        assert!(takes_reasoning_effort("openai/o3"));
        assert!(!takes_reasoning_effort("anthropic/claude-sonnet-4.5"));
        assert!(!takes_reasoning_effort("meta-llama/llama-3.1-70b"));
        assert!(!takes_reasoning_effort("gpt-4o"));
    }

    #[test]
    fn tool_calls_map_onto_the_documented_verbs() {
        let Verb::Vault(VaultArgs {
            action: VaultCommand::Recall { query, limit, .. },
        }) = verb_for("vault_recall", &json!({"query": "http only", "limit": 3})).unwrap()
        else {
            panic!("expected a recall");
        };
        assert_eq!(query, ["http", "only"].map(str::to_string));
        assert_eq!(limit, 3);

        let Verb::Kg(KgArgs {
            action: KgCommand::Impact { symbol, depth },
        }) = verb_for("kg_impact", &json!({"symbol": "MemoryEngine"})).unwrap()
        else {
            panic!("expected an impact");
        };
        assert_eq!(symbol, "MemoryEngine");
        assert_eq!(depth, 2);
    }

    #[test]
    fn a_tool_call_without_its_argument_fails_by_name() {
        let error = verb_for("kg_search", &json!({})).unwrap_err().to_string();
        assert!(error.contains("kg_search"), "{error}");
        assert!(error.contains("query"), "{error}");
        let error = verb_for("rm_rf", &json!({})).unwrap_err().to_string();
        assert!(error.contains("rm_rf"), "{error}");
    }

    #[test]
    fn limits_are_bounded_so_a_model_cannot_ask_for_everything() {
        let Verb::Kg(KgArgs {
            action: KgCommand::Search { limit, .. },
        }) = verb_for("kg_search", &json!({"query": "x", "limit": 100000})).unwrap()
        else {
            panic!("expected a search");
        };
        assert_eq!(limit, 50);
    }

    #[test]
    fn a_session_offers_the_two_calls_that_locate_a_symbol_in_context() {
        // Without these, an agent could search a name and ask for its blast
        // radius but not read the declaration or find the call sites — the two
        // questions a chat session actually starts with.
        let names = tool_names();
        assert!(names.contains(&"kg_explore"), "{names:?}");
        assert!(names.contains(&"kg_callers"), "{names:?}");
        // The other half of an edit: what the function calls, where it lives,
        // and every mention. Without these a signature change is half-blind.
        assert!(names.contains(&"kg_callees"), "{names:?}");
        assert!(names.contains(&"kg_def"), "{names:?}");
        assert!(names.contains(&"kg_refs"), "{names:?}");
        assert!(matches!(
            verb_for("kg_callees", &json!({ "symbol": "Globe" })),
            Ok(Verb::Kg(KgArgs {
                action: KgCommand::Callees { .. }
            }))
        ));
        assert!(matches!(
            verb_for("kg_def", &json!({ "symbol": "Globe" })),
            Ok(Verb::Kg(KgArgs {
                action: KgCommand::Def { .. }
            }))
        ));
        assert!(matches!(
            verb_for("kg_refs", &json!({ "symbol": "Globe" })),
            Ok(Verb::Kg(KgArgs {
                action: KgCommand::Refs { .. }
            }))
        ));

        let explored = verb_for("kg_explore", &json!({ "symbol": "Globe" }));
        assert!(matches!(
            explored,
            Ok(Verb::Kg(KgArgs {
                action: KgCommand::Explore { .. }
            }))
        ));
        let callers = verb_for("kg_callers", &json!({ "symbol": "Globe" }));
        assert!(matches!(
            callers,
            Ok(Verb::Kg(KgArgs {
                action: KgCommand::Callers { .. }
            }))
        ));
    }

    #[test]
    fn every_offered_tool_has_an_implementation_behind_it() {
        let input = json!({
            "query": "q", "name": "n", "symbol": "s", "at": "2026-01-01",
            "text": "t", "path": "p", "new": "n", "content": "c"
        });
        for name in tool_names() {
            let implemented = matches!(
                name,
                "read_file"
                    | "edit_file"
                    | "write_file"
                    | "get_diagnostics"
                    | "create_dir"
                    | "search_text"
                    | "run_command"
                    | "start_run"
                    | "run_control"
                    | "ask_user"
                    | "kg_index"
                    | "delegate"
                    | "mcp_list"
                    | "mcp_call"
                    | "mcp_add"
                    | "mcp_hosts"
                    | "mcp_host_control"
                    | "web_search"
                    | "web_fetch"
            ) || verb_for(name, &input).is_ok();
            assert!(
                implemented,
                "{name} is advertised without an implementation"
            );
        }
    }

    #[test]
    fn only_the_write_tools_ask_the_person_first() {
        assert!(requires_approval("vault_remember"));
        assert!(requires_approval("run_command"));
        assert!(requires_approval("start_run"));
        assert!(requires_approval("run_control"));
        assert!(requires_approval("edit_file"));
        assert!(requires_approval("write_file"));
        assert!(requires_approval("mcp_add"));
        assert!(requires_approval("mcp_call"));
        assert!(requires_approval("mcp_host_control"));
        assert!(!requires_approval("mcp_hosts"));
        assert!(requires_approval("web_search"));
        assert!(requires_approval("web_fetch"));
        for read_only in [
            "vault_recall",
            "vault_history",
            "kg_impact",
            "kg_explore",
            "kg_callers",
            "read_file",
            "get_diagnostics",
            "kg_status",
        ] {
            assert!(!requires_approval(read_only), "{read_only}");
        }
    }

    pub(super) fn write_hook(dir: &Path, body: &str) {
        std::fs::create_dir_all(dir.join(".memnoth")).unwrap();
        std::fs::write(dir.join(".memnoth/hooks.toml"), body).unwrap();
    }

    #[test]
    fn a_pre_tool_hook_that_exits_non_zero_stops_the_tool_before_it_runs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let exit_three = if cfg!(windows) { "exit /B 3" } else { "exit 3" };
        write_hook(
            dir.path(),
            &format!(
                "[[hooks]]\nevent = \"pre_tool_use\"\nmatcher = \"read_file\"\ncommand = \"{exit_three}\"\n"
            ),
        );
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let error = tools
            .call("read_file", &json!({"path": "a.txt"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("pre_tool_use"), "{error}");
    }

    #[test]
    fn a_post_tool_hook_runs_after_a_successful_call() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let mark = if cfg!(windows) {
            "echo done>post-ran.txt"
        } else {
            "echo done > post-ran.txt"
        };
        write_hook(
            dir.path(),
            &format!(
                "[[hooks]]\nevent = \"post_tool_use\"\nmatcher = \"read_file\"\ncommand = \"{mark}\"\n"
            ),
        );
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        tools
            .call("read_file", &json!({"path": "a.txt"}))
            .expect("a matching post hook that exits zero allows the call");
        assert!(ctx.root.join("post-ran.txt").is_file(), "the hook ran");
    }

    #[test]
    fn a_hook_file_that_does_not_parse_refuses_the_tool_instead_of_disabling_the_policy() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        write_hook(
            dir.path(),
            "[[hooks]]\nevent = \"nope\"\ncommand = \"true\"\n",
        );
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let error = tools
            .call("read_file", &json!({"path": "a.txt"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a hook event"), "{error}");
    }

    /// The agent may index itself: the graph is derived data, so there is no
    /// approval card and no "run this command for me" hand-off. A workspace
    /// with no graph at all is indexed on the way to answering the question.
    #[test]
    fn the_agent_indexes_itself_instead_of_asking_the_person_to_run_a_command() {
        assert!(!requires_approval("kg_index"));

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("lib.rs"), "pub fn widget() {}\n").unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);

        let answer = tools
            .call("kg_search", &json!({ "query": "widget" }))
            .expect("a graph question must build the graph it needs");
        assert!(ctx.graph_path.is_file(), "the graph is on disk");
        assert!(answer.contains("indexed just now"), "{answer}");

        // An explicit refresh is the same build, without the footnote.
        let refreshed = tools.call("kg_index", &json!({})).expect("kg_index works");
        assert!(!refreshed.contains("indexed just now"), "{refreshed}");
    }

    #[test]
    fn a_vault_write_without_anyone_to_ask_is_refused_rather_than_written() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let error = tools
            .call(
                "vault_remember",
                &json!({"name": "auth", "text": "uses httpOnly cookies"}),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("confirmation"), "{error}");
        assert!(
            !ctx.vault_path.exists(),
            "a refused write must not create the vault"
        );
    }

    #[test]
    fn a_declined_edit_leaves_the_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "before\n").unwrap();
        let ctx = test_context(dir.path());

        struct Decline;
        impl Approver for Decline {
            fn approve(&mut self, request: &ApprovalRequest) -> bool {
                assert_eq!(request.title, "edit a.txt");
                assert!(request.body.contains("edit a.txt"), "{}", request.body);
                false
            }
        }

        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Decline));
        let error = tools
            .call(
                "edit_file",
                &json!({"path": "a.txt", "old": "before", "new": "after"}),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("declined"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before\n");
    }

    /// An approver that records what it was asked and never says yes: the
    /// headless-stub shape the mode matrix is tested against.
    #[derive(Clone, Default)]
    struct Recording {
        seen: std::sync::Arc<std::sync::Mutex<Vec<ApprovalClassification>>>,
    }

    impl Approver for Recording {
        fn approve(&mut self, request: &ApprovalRequest) -> bool {
            self.seen.lock().unwrap().push(request.classification);
            false
        }
    }

    #[test]
    fn an_ask_classified_command_in_build_still_goes_to_the_approver() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let recording = Recording::default();
        let seen = recording.seen.clone();
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(recording))
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Auto);
        // `curl` is a builtin Ask in the rules: Build + Auto must not waive
        // it, so the stub is consulted and its refusal stops the command.
        let error = tools
            .call(
                "run_command",
                &json!({ "command": "curl https://example.com/x" }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("declined"), "{error}");
        assert_eq!(
            *seen.lock().unwrap(),
            vec![ApprovalClassification::Ask],
            "the approver saw exactly one Ask-classified request"
        );

        // Headless, with nobody to ask at all, the same command is refused
        // rather than run receipted-under-Build.
        let mut headless =
            Toolbox::new(&ctx).with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Auto);
        let error = headless
            .call(
                "run_command",
                &json!({ "command": "curl https://example.com/x" }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("confirmation"), "{error}");
    }

    #[test]
    fn an_allow_classified_command_in_build_auto_approves() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let recording = Recording::default();
        let seen = recording.seen.clone();
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(recording))
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
        // `echo` is a builtin Allow: Build receipts it without consulting
        // the approver at all, even under Ask autonomy.
        let result = tools
            .call("run_command", &json!({ "command": "echo ha37-allow" }))
            .unwrap();
        assert!(result.contains("ha37-allow"), "{result}");
        assert!(
            seen.lock().unwrap().is_empty(),
            "an Allow-classified command in Build never reaches the approver"
        );
    }

    #[test]
    fn an_approved_edit_writes_exactly_the_previewed_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        let ctx = test_context(dir.path());

        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }

        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Approve));
        let result = tools
            .call(
                "edit_file",
                &json!({"path": "a.txt", "old": "two", "new": "three"}),
            )
            .unwrap();
        assert!(result.contains("edited a.txt"), "{result}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\nthree\n");
    }

    /// The reported failure, end to end: "create a folder at the root" reached
    /// `edit_file` on `mem-temp/.keep`, which answered "does not exist", because
    /// no tool could make the directory. Both spellings work now.
    #[test]
    fn a_folder_is_created_by_either_the_directory_tool_or_a_file_inside_it() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());

        struct Decline;
        impl Approver for Decline {
            fn approve(&mut self, request: &ApprovalRequest) -> bool {
                assert_eq!(request.title, "create mem-temp/");
                false
            }
        }
        let mut refused = Toolbox::new(&ctx).with_approver(Box::new(Decline));
        let error = refused
            .call("create_dir", &json!({"path": "mem-temp"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("declined"), "{error}");
        assert!(!ctx.root.join("mem-temp").exists(), "nothing was made");

        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Approve));
        let result = tools
            .call("create_dir", &json!({"path": "mem-temp"}))
            .unwrap();
        assert!(result.contains("created mem-temp/"), "{result}");
        assert!(ctx.root.join("mem-temp").is_dir());

        // And a file in a directory that does not exist yet makes it.
        let created = tools
            .call(
                "edit_file",
                &json!({"path": "nested/deep/.keep", "old": "", "new": ""}),
            )
            .unwrap();
        assert!(created.contains("created nested/deep/.keep"), "{created}");
        assert!(ctx.root.join("nested/deep/.keep").is_file());
    }

    /// Each mode is defined by what it refuses. A mode whose refusal does not
    /// hold is a label, and a label is what this design exists to avoid.
    #[test]
    fn each_mode_refuses_what_it_is_not_for() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let edit = json!({ "path": "a.txt", "old": "one", "new": "two" });

        for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Review] {
            let mut tools = Toolbox::new(&ctx)
                .with_approver(Box::new(Approve))
                .with_mode(mode, crate::mode::Autonomy::Ask);
            let error = tools.call("edit_file", &edit).unwrap_err().to_string();
            assert!(error.contains(&format!("{} mode", mode)), "{mode}: {error}");
            assert_eq!(
                std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
                "one\n",
                "{mode} changed the file"
            );
            let error = tools
                .call("create_dir", &json!({ "path": "made-by-{mode}" }))
                .unwrap_err()
                .to_string();
            assert!(error.contains("directories"), "{mode}: {error}");
        }

        // Plan mode writes its artifact and nothing else.
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Plan, crate::mode::Autonomy::Ask);
        tools
            .call(
                "edit_file",
                &json!({ "path": "plans/01-x.md", "old": "", "new": "# Plan\n" }),
            )
            .expect("the plan document is the one write plan mode permits");
        assert!(ctx.root.join("plans/01-x.md").is_file());
        assert!(
            tools.call("edit_file", &edit).is_err(),
            "plan mode must not touch source"
        );
    }

    #[test]
    fn write_file_creates_and_replaces_full_files_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
        let first = "fn main() {\n    println!(\"hi\");\n}\n";
        let created = tools
            .call(
                "write_file",
                &json!({ "path": "src/app/main.rs", "content": first }),
            )
            .expect("write_file creates a nested file");
        assert!(created.contains("created"), "{created}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/app/main.rs")).unwrap(),
            first
        );

        let second = "fn main() {\n    println!(\"replaced\");\n}\n";
        tools
            .call(
                "write_file",
                &json!({ "path": "src/app/main.rs", "content": second }),
            )
            .expect("write_file replaces an existing file");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("src/app/main.rs")).unwrap(),
            second
        );

        let absolute = dir.path().join("notes.txt");
        tools
            .call(
                "write_file",
                &json!({ "path": absolute.to_string_lossy(), "content": "hello\n" }),
            )
            .expect("an absolute path inside the workspace is accepted");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
            "hello\n"
        );
        let writes = tools.take_writes();
        assert_eq!(writes.len(), 3);
        assert_eq!(writes[0].before, "");
        assert_eq!(writes[0].after, first);
        assert_eq!(writes[1].before, first);
        assert_eq!(writes[1].after, second);
    }

    #[test]
    fn write_file_refuses_paths_outside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        std::fs::create_dir_all(&root).unwrap();
        let ctx = test_context(&root);
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
        let relative = tools
            .call(
                "write_file",
                &json!({ "path": "../escape.txt", "content": "bad\n" }),
            )
            .unwrap_err()
            .to_string();
        assert!(relative.contains(".."), "{relative}");
        let outside = dir.path().join("outside.txt");
        let absolute = tools
            .call(
                "write_file",
                &json!({
                    "path": outside.to_string_lossy(),
                    "content": "bad\n"
                }),
            )
            .unwrap_err()
            .to_string();
        assert!(absolute.contains("outside"), "{absolute}");
        assert!(!dir.path().join("escape.txt").exists());
        assert!(!outside.exists());
    }

    #[test]
    fn write_file_follows_the_mode_approval_matrix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let write = json!({ "path": "a.txt", "content": "two\n" });

        // No approver: a write is refused rather than performed silently.
        let mut alone = Toolbox::new(&ctx);
        let error = alone.call("write_file", &write).unwrap_err().to_string();
        assert!(error.contains("no one to ask"), "{error}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "one\n"
        );

        // Ask and Review refuse the write by the mode's rule.
        for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Review] {
            let mut tools = Toolbox::new(&ctx)
                .with_approver(Box::new(Approve))
                .with_mode(mode, crate::mode::Autonomy::Ask);
            let error = tools.call("write_file", &write).unwrap_err().to_string();
            assert!(error.contains(&format!("{} mode", mode)), "{mode}: {error}");
            assert_eq!(
                std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
                "one\n"
            );
        }

        // Plan writes only its own plan document.
        let mut plan = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Plan, crate::mode::Autonomy::Ask);
        plan.call(
            "write_file",
            &json!({ "path": "plans/01-x.md", "content": "# Plan\n" }),
        )
        .expect("write_file may create the plan artifact in Plan mode");
        assert!(ctx.root.join("plans/01-x.md").is_file());
        assert!(plan.call("write_file", &write).is_err());

        // Debug needs a failure before it writes the fix.
        let mut debug = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Debug, crate::mode::Autonomy::Ask);
        let error = debug.call("write_file", &write).unwrap_err().to_string();
        assert!(error.contains("reproduce"), "{error}");
        let failing = if cfg!(windows) { "exit /B 3" } else { "exit 3" };
        debug
            .call("run_command", &json!({ "command": failing }))
            .unwrap();
        debug
            .call("write_file", &write)
            .expect("after a reproduction the fix is allowed");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "two\n"
        );
    }

    #[test]
    fn get_diagnostics_returns_structured_errors_and_passes_clean_files() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::write(
            dir.path().join("broken.rs"),
            "fn main( {\n    let x = ;\n}\n",
        )
        .unwrap();
        let mut tools = Toolbox::new(&ctx);
        let raw = tools
            .call("get_diagnostics", &json!({ "path": "broken.rs" }))
            .expect("get_diagnostics returns a report for a broken file");
        let report: Value =
            serde_json::from_str(&raw).expect("diagnostics output is structured JSON");
        assert_eq!(report["file"], json!("broken.rs"));
        assert_eq!(report["clean"], json!(false));
        assert!(report["errors"].as_u64().unwrap_or(0) >= 1, "{report}");
        let diagnostics = report["diagnostics"].as_array().expect("diagnostics array");
        let first = &diagnostics[0];
        assert_eq!(first["file"], json!("broken.rs"));
        assert!(first["line"].as_u64().unwrap_or(0) >= 1, "{first}");
        assert!(first["column"].as_u64().unwrap_or(0) >= 1, "{first}");
        assert_eq!(first["severity"], json!("error"));
        assert!(
            first["message"]
                .as_str()
                .is_some_and(|message| !message.is_empty()),
            "{first}"
        );

        std::fs::write(
            dir.path().join("clean.rs"),
            "fn main() {\n    let x = 1;\n    println!(\"{x}\");\n}\n",
        )
        .unwrap();
        let raw = tools
            .call("get_diagnostics", &json!({ "path": "clean.rs" }))
            .expect("get_diagnostics returns a report for a clean file");
        let report: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(report["clean"], json!(true), "{report}");
        assert_eq!(report["errors"], json!(0), "{report}");
        assert_eq!(report["diagnostics"], json!([]), "{report}");

        let outside = tools
            .call("get_diagnostics", &json!({ "path": "../outside.rs" }))
            .unwrap_err()
            .to_string();
        assert!(outside.contains(".."), "{outside}");
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let directory = tools
            .call("get_diagnostics", &json!({ "path": "src" }))
            .unwrap_err()
            .to_string();
        assert!(directory.contains("not a file"), "{directory}");
    }

    #[test]
    fn debug_mode_needs_a_failure_before_a_fix() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Debug, crate::mode::Autonomy::Ask);
        let edit = json!({ "path": "a.txt", "old": "one", "new": "two" });

        let error = tools.call("edit_file", &edit).unwrap_err().to_string();
        assert!(error.contains("reproduce"), "{error}");

        // A reproduction is a command that fails for the reported reason.
        let failing = if cfg!(windows) { "exit /B 3" } else { "exit 3" };
        let run = tools
            .call("run_command", &json!({ "command": failing }))
            .unwrap();
        assert!(run.contains("exit 3"), "{run}");

        tools
            .call("edit_file", &edit)
            .expect("after a failing check the fix is allowed");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "two\n"
        );
    }

    #[test]
    fn ask_user_comes_back_labelled_and_refuses_when_nobody_can_answer() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Stub;
        impl Questioner for Stub {
            fn ask(&mut self, request: &QuestionRequest) -> Option<Answers> {
                assert_eq!(request.questions.len(), 2);
                assert!(request.questions[1].multi_select);
                Some(vec!["Broad".to_string(), "Table, chart".to_string()])
            }
        }
        let input = json!({"questions": [
            {"header": "Scope", "question": "What topics?", "options": [
                {"label": "Broad", "recommended": true}, {"label": "Deep"}
            ]},
            {"header": "Format", "question": "Which outputs?", "multi_select": true, "options": [
                {"label": "Table"}, {"label": "Chart"}
            ]}
        ]});
        let mut tools = Toolbox::new(&ctx).with_questioner(Box::new(Stub));
        let answer = tools.call("ask_user", &input).unwrap();
        assert!(answer.contains("Scope"), "{answer}");
        assert!(answer.contains("Broad"), "{answer}");
        assert!(answer.contains("Table, chart"), "{answer}");

        // No screen: refuse with a next step instead of inventing a preference.
        let mut alone = Toolbox::new(&ctx);
        let error = alone.call("ask_user", &input).unwrap_err().to_string();
        assert!(error.contains("assumption"), "{error}");

        // A set the card could not render is refused before it opens.
        let unanswerable = json!({"questions": [
            {"question": "Q?", "options": [{"label": "only"}]}
        ]});
        let mut tools = Toolbox::new(&ctx).with_questioner(Box::new(Stub));
        let error = tools
            .call("ask_user", &unanswerable)
            .unwrap_err()
            .to_string();
        assert!(error.contains("two to six"), "{error}");
    }

    #[test]
    fn run_command_returns_its_exit_code_and_output() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Approve));
        let ok = tools
            .call(
                "run_command",
                &json!({ "command": "echo hello-from-check" }),
            )
            .unwrap();
        assert!(ok.contains("exit 0"), "{ok}");
        assert!(ok.contains("hello-from-check"), "{ok}");

        let missing = tools
            .call(
                "run_command",
                &json!({ "command": "this-command-does-not-exist-xyz" }),
            )
            .unwrap();
        assert!(
            !missing.contains("exit 0"),
            "a failure is reported: {missing}"
        );
    }

    #[test]
    fn run_command_child_inherits_only_the_scrubbed_allowlist() {
        // A sentinel secret in this process's environment must not reach the
        // model-supplied shell, while allowlisted variables (LANG, PATH) do.
        // The names are unique to this test so no other test reads them; the
        // lock keeps the process-wide mutation from racing them.
        static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Approve));

        const SECRET_NAME: &str = "HA37_SENTINEL_SECRET_TOKEN";
        const SECRET_VALUE: &str = "ha37-sentinel-secret-value";
        const ALLOWED_VALUE: &str = "ha37-allowed-lang-value";
        let _lock = ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let prior_secret = std::env::var_os(SECRET_NAME);
        let prior_lang = std::env::var_os("LANG");
        // SAFETY: ENV_LOCK is held for the whole mutation and both names are
        // restored below before any assertion can panic.
        unsafe {
            std::env::set_var(SECRET_NAME, SECRET_VALUE);
            std::env::set_var("LANG", ALLOWED_VALUE);
        }
        let command = if cfg!(windows) {
            "echo HA37SECRET=%HA37_SENTINEL_SECRET_TOKEN% & echo HA37LANG=%LANG% & if defined PATH echo HA37PATH=set"
        } else {
            "echo HA37SECRET=${HA37_SENTINEL_SECRET_TOKEN:-unset} HA37LANG=$LANG HA37PATH=${PATH:+set}"
        };
        let out = tools.call("run_command", &json!({ "command": command }));
        // SAFETY: still under ENV_LOCK; restore the prior values now.
        unsafe {
            match prior_secret {
                Some(value) => std::env::set_var(SECRET_NAME, value),
                None => std::env::remove_var(SECRET_NAME),
            }
            match prior_lang {
                Some(value) => std::env::set_var("LANG", value),
                None => std::env::remove_var("LANG"),
            }
        }

        let out = out.unwrap();
        assert!(out.contains("exit 0"), "{out}");
        assert!(
            !out.contains(SECRET_VALUE),
            "the sentinel secret reached the child: {out}"
        );
        assert!(
            out.contains(ALLOWED_VALUE),
            "allowlisted LANG did not reach the child: {out}"
        );
        assert!(
            out.contains("HA37PATH=set"),
            "allowlisted PATH did not reach the child: {out}"
        );
    }

    #[test]
    fn nested_workspace_cwd_resolves_from_the_root_and_repairs_a_repeated_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("trail-mem").join("ashoes-eweb");
        let backend = root.join("backend");
        std::fs::create_dir_all(&backend).unwrap();
        std::fs::write(backend.join("marker.txt"), "backend-marker").unwrap();
        let ctx = test_context(&root);
        let shared = crate::tui::jobs::JobsHandle::default();
        let mut tools = Toolbox::new(&ctx)
            .with_jobs(shared)
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Auto);
        let command = if cfg!(windows) {
            "type marker.txt"
        } else {
            "cat marker.txt"
        };
        for cwd in [
            "backend",
            "ashoes-eweb\\backend",
            "trail-mem/ashoes-eweb/backend",
        ] {
            let out = tools
                .call("run_command", &json!({ "command": command, "cwd": cwd }))
                .unwrap_or_else(|error| panic!("cwd {cwd}: {error:#}"));
            assert!(out.contains("backend-marker"), "cwd {cwd}: {out}");
        }
        let error = tools
            .call(
                "run_command",
                &json!({ "command": command, "cwd": "missing-dir" }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a directory"), "{error}");
        assert!(error.contains("backend"), "lists the real folder: {error}");
    }

    #[test]
    fn start_run_registers_a_service_and_rejects_detached_shell_hacks() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let shared = crate::tui::jobs::JobsHandle::default();
        let mut tools = Toolbox::new(&ctx)
            .with_jobs(shared.clone())
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Auto);
        let started = tools
            .call(
                "start_run",
                &json!({ "name": "smoke", "command": "echo memnoth-start-run", "wait_ms": 800 }),
            )
            .expect("start_run");
        let report: Value = serde_json::from_str(&started).unwrap();
        let run_id = report["run_id"].as_str().expect("run id").to_string();
        assert!(run_id.starts_with("job-"), "{report}");
        assert_eq!(shared.lock().unwrap().iter().count(), 1);
        let logs = tools
            .call(
                "run_control",
                &json!({ "action": "logs", "run_id": run_id }),
            )
            .expect("logs");
        assert!(logs.contains("memnoth-start-run"), "{logs}");

        for hack in [
            "start \"backend\" cmd /c \"npm run dev\"",
            "start /b npm run dev",
            "nohup npm run dev &",
            "npm run dev &",
        ] {
            let error = tools
                .call("run_command", &json!({ "command": hack }))
                .unwrap_err()
                .to_string();
            assert!(error.contains("start_run"), "{hack}: {error}");
        }
    }

    #[test]
    fn a_remembered_fact_is_readable_back_by_recall() {
        // Recall used to return a name, a kind and a score with a blank column
        // where the belief should be, so the agent could "remember" an entity
        // and learn nothing from it.
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx).with_approver(Box::new(Approve));
        tools
            .call(
                "vault_remember",
                &json!({ "name": "pg_pool", "text": "the writer pool is capped at eight" }),
            )
            .unwrap();
        let recalled = tools
            .call("vault_recall", &json!({ "query": "writer pool" }))
            .unwrap();
        assert!(
            recalled.contains("capped at eight"),
            "recall must return the belief, not only its name: {recalled}"
        );
    }

    #[test]
    fn role_aliases_and_common_typos_resolve_to_configured_specs() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let tools = Toolbox::new(&ctx);
        for alias in ["explorer", "scout", "Explore", "explor", "explore-agent"] {
            let spec = tools
                .resolve_delegate_spec(alias)
                .unwrap_or_else(|error| panic!("{alias}: {error}"));
            assert_eq!(spec.name, "explore", "{alias}");
        }
        assert_eq!(
            tools.resolve_delegate_spec("reviewer").unwrap().name,
            "review"
        );
        assert_eq!(
            tools.resolve_delegate_spec("test_runner").unwrap().name,
            "test-runner"
        );
        assert_eq!(
            tools.resolve_delegate_spec("general purpose").unwrap().name,
            "general-purpose"
        );
        let error = tools.resolve_delegate_spec("ghost").unwrap_err();
        assert!(error.contains("no subagent named `ghost`"), "{error}");
    }

    #[test]
    fn read_file_lists_a_directory_and_accepts_alias_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("crates").join("core")).unwrap();
        std::fs::write(
            dir.path().join("crates").join("lib.rs"),
            "pub fn hello() {}\n",
        )
        .unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let listing = tools
            .call("read_file", &json!({ "file": "crates" }))
            .expect("a directory read becomes a useful listing");
        assert!(listing.contains("is a directory"), "{listing}");
        assert!(listing.contains("core/"), "{listing}");
        assert!(listing.contains("lib.rs"), "{listing}");
        assert!(listing.contains("search_text"), "{listing}");
        let file = tools
            .call(
                "read_file",
                &json!({ "path": "crates/lib.rs", "start": "1", "end": "1" }),
            )
            .expect("numeric string ranges are accepted");
        assert!(file.contains("pub fn hello"), "{file}");
    }

    #[test]
    fn an_unknown_subagent_is_refused_before_a_model_call() {
        // It used to spawn a generic child: a real network call under a role
        // nobody described, failing with a provider error instead of an answer
        // the model could act on.
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let error = tools
            .call("delegate", &json!({ "name": "ghost", "task": "look" }))
            .unwrap_err()
            .to_string();
        assert!(error.contains("no subagent named `ghost`"), "{error}");
        assert!(
            error.contains("explore"),
            "the answer names what exists: {error}"
        );
    }

    #[test]
    fn delegate_runs_a_real_scoped_child_and_returns_its_result() {
        let mock = RepeatMock::start(vec![scripted_stop_reply("Mock child answer")]);
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = Toolbox::new(&ctx);
        let spec = tools
            .resolve_delegate_spec("explore")
            .expect("built-in spec");
        let outcome = tools
            .run_delegate_prepared(&spec, "find the entry point", Some(settings))
            .expect("the child turn completes");
        assert_eq!(outcome.name, "explore");
        assert_eq!(outcome.task, "find the entry point");
        assert!(
            outcome.text.contains("Mock child answer"),
            "{}",
            outcome.text
        );
        assert_eq!(outcome.model, "test-model");
        assert!(outcome.provider == "openai", "{}", outcome.provider);
        assert!(outcome.usage.tokens > 0);
        assert!(
            outcome
                .log_path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".jsonl")),
            "child log path must be named: {}",
            outcome.log_path.display()
        );
        let bodies = mock.bodies();
        assert_eq!(bodies.len(), 1, "one provider request for a final answer");
        assert!(bodies[0].to_string().contains("find the entry point"));
    }

    #[test]
    fn search_text_finds_a_string_and_stays_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/lib.rs"),
            "fn a() {\n    let pool = 8; // writer pool\n}\n",
        )
        .unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);

        let found = tools
            .call("search_text", &json!({ "query": "writer pool" }))
            .unwrap();
        assert!(found.contains("src/lib.rs"), "{found}");
        assert!(found.contains("writer pool"), "{found}");

        let outside = dir.path().parent().unwrap().to_str().unwrap();
        let error = tools
            .call("search_text", &json!({ "query": "x", "path": outside }))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("outside this session's workspace"),
            "{error}"
        );
    }

    #[test]
    fn a_read_takes_an_absolute_path_inside_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let ctx = test_context(dir.path());
        let absolute = ctx.root.join("a.txt");
        let mut tools = Toolbox::new(&ctx);
        let text = tools
            .call("read_file", &json!({ "path": absolute.to_str().unwrap() }))
            .unwrap();
        assert_eq!(text, "hello\n");
    }

    #[test]
    fn a_read_is_not_gated_and_returns_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let text = tools.call("read_file", &json!({"path": "a.txt"})).unwrap();
        assert_eq!(text, "hello\n");
    }

    #[test]
    fn a_model_whose_id_says_free_is_priced_at_zero_not_left_unknown() {
        // The gateway's own name for the rate is a fact, so "cost unknown" for
        // it would understate what this machine knows.
        assert_eq!(builtin_price("kilo-auto/free"), Some(Pricing::FREE));
        assert_eq!(builtin_price("openrouter/free"), Some(Pricing::FREE));
        assert_eq!(Pricing::FREE.cost_micros(1_000_000, 1_000_000), 0);
        assert!(builtin_price("a-local-model").is_none());
    }

    #[test]
    fn the_models_this_build_offers_have_their_published_rate() {
        // These are the ids in the provider registry's own default lists: the
        // models a person is actually offered. An unknown cost for one of them
        // was a hole in the table, not a fact about the model.
        for model in [
            "claude-3-5-sonnet-20241022",
            "claude-3-opus-20240229",
            "claude-3-5-haiku-20241022",
            "claude-3-haiku-20240307",
            "gpt-4o",
            "gpt-4o-mini",
            "gpt-4-turbo",
            "gpt-3.5-turbo",
            "o1-mini",
            "o1-preview",
            "gemini-1.5-pro",
            "gemini-1.5-flash",
            "gemini-2.0-flash-exp",
            "deepseek-chat",
            "deepseek-coder",
            "mistral-large-latest",
            "codestral-latest",
            "command-r-plus",
            "command-r",
            "llama-3.1-sonar-large-128k-online",
            "anthropic/claude-sonnet-4.5",
        ] {
            assert!(builtin_price(model).is_some(), "{model} has no rate");
        }
        assert_eq!(
            builtin_price("gemini-1.5-flash").unwrap().input_per_mtok,
            0.075,
            "a dotted id is the same family as its dashed spelling"
        );
        assert_eq!(
            builtin_price("claude-3-haiku-20240307")
                .unwrap()
                .input_per_mtok,
            0.25,
            "3 Haiku is not 3.5 Haiku's price"
        );
        assert!(
            builtin_price("meta-llama/llama-3.1-405b-instruct").is_none(),
            "a reseller sets that price, so it stays unknown"
        );
    }

    #[test]
    fn cost_is_priced_from_the_rates_in_force_and_never_invented() {
        let priced = Pricing {
            input_per_mtok: 3.0,
            output_per_mtok: 15.0,
        };
        assert_eq!(priced.cost_micros(1_000_000, 0), 3_000_000);
        assert_eq!(priced.cost_micros(0, 1_000_000), 15_000_000);
        assert_eq!(priced.cost_micros(0, 0), 0);

        let sonnet = builtin_price("claude-sonnet-4-5-20250929").expect("known model");
        assert_eq!(sonnet.input_per_mtok, 3.0);
        assert_eq!(
            builtin_price("gpt-4.1-mini").unwrap().input_per_mtok,
            0.4,
            "the longest prefix wins, so a mini model is not billed as its parent"
        );
        assert!(builtin_price("a-local-model").is_none());
        assert_eq!(
            builtin_price("anthropic/claude-sonnet-4.5")
                .unwrap()
                .input_per_mtok,
            3.0,
            "a gateway's vendor prefix does not hide the price"
        );
    }

    pub(super) fn test_context(root: &Path) -> crate::context::AppContext {
        crate::context::AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            // Test workspaces are the person's own folders: trust them for
            // the run, as an interactive launch would, unless a test says
            // otherwise by flipping this back to false.
            trust_folder: true,
            home: root.join(".memnoth"),
            vault_path: root.join(".memnoth").join("vault.db"),
            namespace: "default".into(),
            graph_path: root.join(".memnoth").join("graph.db"),
            sessions_dir: root.join("sessions"),
            config_path: root.join("config.toml"),
            exe_path: std::path::PathBuf::from("memnoth"),
            config: Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
        }
    }

    #[test]
    fn both_wire_shapes_advertise_the_same_tool_names() {
        for kind in [Kind::Anthropic, Kind::OpenAi, Kind::Memnoth, Kind::Kilo] {
            let tools = wire_tools(kind);
            let names: Vec<&str> = tools
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| match kind {
                    Kind::Anthropic => tool["name"].as_str().unwrap(),
                    Kind::OpenAi | Kind::Memnoth | Kind::Kilo => {
                        tool["function"]["name"].as_str().unwrap()
                    }
                })
                .collect();
            assert_eq!(names, tool_names());
        }
    }

    #[test]
    fn web_research_tools_are_advertised_as_opt_in_reads() {
        let names = tool_names();
        assert!(names.contains(&"web_search"));
        assert!(names.contains(&"web_fetch"));
        for (name, description, _) in spec() {
            if matches!(name, "web_search" | "web_fetch") {
                assert!(
                    description.contains("MEMNOTH_WEB_RESEARCH=1"),
                    "{name} must say how to opt in"
                );
            }
        }
        let request = approval_for(
            "web_search",
            &json!({ "query": "latest rust release", "limit": 3 }),
        );
        assert_eq!(request.tool, "web_search");
        assert!(request.title.contains("latest rust release"));
    }

    #[test]
    fn a_child_turn_only_advertises_its_allowlist() {
        let allowed = vec!["read_file".to_string(), "kg_search".to_string()];
        for kind in [Kind::Anthropic, Kind::OpenAi] {
            let tools = wire_tools_filtered(kind, Some(&allowed));
            let mut names: Vec<&str> = tools
                .as_array()
                .unwrap()
                .iter()
                .map(|tool| match kind {
                    Kind::Anthropic => tool["name"].as_str().unwrap(),
                    _ => tool["function"]["name"].as_str().unwrap(),
                })
                .collect();
            names.sort();
            assert_eq!(names, vec!["kg_search", "read_file"]);
            assert!(
                !names.contains(&"delegate"),
                "no recursion through the child"
            );
        }
    }

    #[test]
    fn a_pooled_mcp_client_is_invalidated_when_its_entry_changes() {
        let server = |args: Vec<String>| memnoth_mcp_client::ServerConfig {
            name: "context7".into(),
            enabled: true,
            command: Some("npx".into()),
            args,
            env: std::collections::BTreeMap::new(),
            url: None,
            headers: std::collections::BTreeMap::new(),
            token_env: None,
        };
        assert_eq!(
            mcp_fingerprint(&server(vec!["-y".into()])),
            mcp_fingerprint(&server(vec!["-y".into()]))
        );
        // `mcp_add` replaces an entry by name, so a different command must not
        // be served by the process started for the old one.
        assert_ne!(
            mcp_fingerprint(&server(vec!["-y".into()])),
            mcp_fingerprint(&server(vec!["--yes".into()]))
        );
    }

    #[test]
    fn an_mcp_tool_list_is_re_read_after_its_ttl_or_a_failure() {
        let now = Instant::now();
        assert!(
            should_refresh_mcp(None, now),
            "a first read is always needed"
        );
        assert!(!should_refresh_mcp(Some(now), now));
        assert!(should_refresh_mcp(Some(now - MCP_LIST_TTL), now));
        assert!(!should_refresh_mcp(
            Some(now - MCP_LIST_TTL + Duration::from_millis(1)),
            now
        ));
    }

    #[test]
    fn a_token_env_change_invalidates_a_pooled_mcp_connection() {
        let server = |token_env: Option<String>| memnoth_mcp_client::ServerConfig {
            name: "hosted".into(),
            enabled: true,
            command: None,
            args: Vec::new(),
            env: std::collections::BTreeMap::new(),
            url: Some("https://mcp.example.com/mcp".into()),
            headers: std::collections::BTreeMap::new(),
            token_env,
        };
        assert_ne!(
            mcp_fingerprint(&server(Some("OLD_TOKEN".into()))),
            mcp_fingerprint(&server(Some("NEW_TOKEN".into())))
        );
    }

    #[test]
    fn an_mcp_tool_signature_names_arguments_and_marks_the_optional_ones() {
        let schema = json!({
            "type": "object",
            "properties": {
                "owner": { "type": "string" },
                "state": { "type": "string", "enum": ["open", "closed"] },
                "limit": { "type": "integer" }
            },
            "required": ["owner"]
        });
        // Object keys come back sorted, so the order is stable between runs.
        assert_eq!(
            tool_signature(&schema),
            "limit?: integer, owner: string, state?: string: open|closed"
        );
        assert_eq!(tool_signature(&json!({ "type": "object" })), "");
    }

    #[test]
    fn a_child_spec_maps_portable_tools_onto_runtime_names() {
        let sentinel = memnoth_agent::builtin_specs()
            .into_iter()
            .find(|spec| spec.name == "sentinel")
            .expect("sentinel spec");
        let (allowed, mcp, ..) = Toolbox::delegate_tools(Some(&sentinel));
        assert!(allowed.contains(&"read_file".to_string()), "{allowed:?}");
        assert!(allowed.contains(&"kg_search".to_string()), "{allowed:?}");
        assert!(!allowed.contains(&"delegate".to_string()), "{allowed:?}");
        assert!(!allowed.contains(&"edit_file".to_string()), "{allowed:?}");
        assert!(
            mcp.is_empty(),
            "a spec with no MCP grant gets none: {mcp:?}"
        );
        assert!(!allowed.contains(&"mcp_call".to_string()), "{allowed:?}");

        let (generic, mcp, ..) = Toolbox::delegate_tools(None);
        assert_eq!(generic, vec!["kg_search", "read_file"]);
        assert!(mcp.is_empty());
    }

    fn scoped_patterns_allow(patterns: &[ToolPattern], tool: &str, command: &str) -> bool {
        let words: Vec<&str> = command.split_whitespace().collect();
        let args = memnoth_agent::CallArgs::argv(&words);
        patterns
            .iter()
            .any(|pattern| scoped_pattern_allows(pattern, tool, &args, command))
    }

    fn scoped_patterns_allow_path(patterns: &[ToolPattern], tool: &str, path: &str) -> bool {
        let args = memnoth_agent::CallArgs::path(path);
        patterns
            .iter()
            .any(|pattern| scoped_pattern_allows(pattern, tool, &args, ""))
    }

    #[test]
    fn a_readonly_child_gets_no_write_tools_whatever_its_spec_lists() {
        let spec = memnoth_agent::AgentSpec::from_markdown(
            None,
            "---\nname: snoop\ndescription: Read things\nisolation: readonly\nmemory: read\n\
             tools: [read_file, edit_file, create_dir, run_command, run_command(git log*), vault_remember]\n---\nRead.\n",
        )
        .expect("spec parses");
        let (allowed, _, patterns, _) = Toolbox::delegate_tools(Some(&spec));
        for write in ["edit_file", "write_file", "create_dir", "vault_remember"] {
            assert!(
                !allowed.contains(&write.to_string()),
                "{write}: {allowed:?}"
            );
        }
        assert!(allowed.contains(&"read_file".to_string()), "{allowed:?}");
        // The named-shape `git log*` grant stays; the bare shell does not.
        assert!(allowed.contains(&"run_command".to_string()), "{allowed:?}");
        assert!(
            !patterns.iter().any(
                |pattern| matches!(pattern, ToolPattern::Bare { name } if name == "run_command")
            ),
            "{patterns:?}"
        );
        assert!(
            !scoped_patterns_allow(&patterns, "run_command", "rm -rf src"),
            "{patterns:?}"
        );
        assert!(scoped_patterns_allow(
            &patterns,
            "run_command",
            "git log -3"
        ));
    }

    #[test]
    fn every_builtin_spec_keeps_the_promise_its_isolation_makes() {
        for spec in memnoth_agent::builtin_specs() {
            let dropped: Vec<String> = spec
                .tools
                .iter()
                .filter(|pattern| !grant_permitted(&spec, pattern))
                .map(|pattern| format!("{pattern:?}"))
                .collect();
            assert!(
                dropped.is_empty(),
                "`{}` lists grants its isolation/memory forbid: {dropped:?}",
                spec.name
            );
        }
        let plan = memnoth_agent::builtin_specs()
            .into_iter()
            .find(|spec| spec.name == "plan")
            .expect("plan spec");
        let (_, _, patterns, _) = Toolbox::delegate_tools(Some(&plan));
        assert!(scoped_patterns_allow_path(
            &patterns,
            "edit_file",
            "plans/auth.md"
        ));
        assert!(!scoped_patterns_allow_path(
            &patterns,
            "edit_file",
            "src/main.rs"
        ));
        assert!(!scoped_patterns_allow_path(
            &patterns,
            "edit_file",
            "plans/../src/main.rs"
        ));
    }

    fn init_delegate_git_repo(repo: &Path) {
        for args in [
            vec!["init"],
            vec!["config", "user.email", "test@test.com"],
            vec!["config", "user.name", "Test User"],
        ] {
            let output = std::process::Command::new("git")
                .current_dir(repo)
                .args(args)
                .output()
                .expect("git runs");
            assert!(output.status.success(), "git failed: {output:?}");
        }
        std::fs::write(repo.join("app.txt"), "before\n").unwrap();
        for args in [vec!["add", "app.txt"], vec!["commit", "-m", "Initial"]] {
            let output = std::process::Command::new("git")
                .current_dir(repo)
                .args(args)
                .output()
                .expect("git runs");
            assert!(output.status.success(), "git failed: {output:?}");
        }
    }

    #[test]
    fn a_worktree_spec_edits_its_own_checkout_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        init_delegate_git_repo(repo);
        let mock = RepeatMock::start(vec![
            scripted_tool_call(
                "edit-1",
                "edit_file",
                json!({ "path": "app.txt", "old": "before", "new": "after" }),
            ),
            scripted_stop_reply("Edited app.txt"),
        ]);
        let ctx = test_context(repo);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
        let spec = memnoth_agent::AgentSpec::from_markdown(
            None,
            "---\nname: porter\ndescription: Port things\nisolation: worktree\ntools: [edit_file]\n---\nPort.\n",
        )
        .expect("spec parses");
        let outcome = tools
            .run_delegate_prepared(&spec, "change app.txt", Some(settings))
            .expect("the child turn completes");
        assert_eq!(outcome.tool_calls, 1);
        assert_eq!(
            std::fs::read_to_string(repo.join("app.txt")).unwrap(),
            "before\n",
            "the main checkout must stay untouched"
        );
        let diff = outcome.worktree_diff.as_deref().expect("worktree diff");
        assert!(diff.contains("-before"), "{diff}");
        assert!(diff.contains("+after"), "{diff}");
        let worktree = repo
            .join(".memnoth")
            .join("worktrees")
            .join(&outcome.run_id);
        assert!(!worktree.exists(), "the worktree must be cleaned up");
    }

    #[test]
    fn a_worktree_spec_in_a_non_git_folder_is_refused_before_spawning() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let spec = memnoth_agent::AgentSpec::from_markdown(
            None,
            "---\nname: porter\ndescription: Port things\nisolation: worktree\ntools: [edit_file]\n---\nPort.\n",
        )
        .expect("spec parses");
        let error = tools
            .run_delegate_prepared(
                &spec,
                "change app.txt",
                Some(super::tests::settings(Kind::OpenAi)),
            )
            .expect_err("a non-git workspace cannot host a worktree")
            .to_string();
        assert!(error.contains("not a git work tree"), "{error}");
    }

    #[test]
    fn a_failed_worktree_child_still_cleans_up_its_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        init_delegate_git_repo(repo);
        let ctx = test_context(repo);
        let mut tools = Toolbox::new(&ctx);
        let spec = memnoth_agent::AgentSpec::from_markdown(
            None,
            "---\nname: porter\ndescription: Port things\nisolation: worktree\ntools: [edit_file]\n---\nPort.\n",
        )
        .expect("spec parses");
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.api_key = None;
        settings.keyless = false;
        let error = tools
            .run_delegate_prepared(&spec, "change app.txt", Some(settings))
            .expect_err("a child without provider credentials fails")
            .to_string();
        assert!(error.contains("no model is configured"), "{error}");
        let worktrees = repo.join(".memnoth").join("worktrees");
        let leftovers = std::fs::read_dir(&worktrees)
            .map(|entries| entries.filter_map(std::result::Result::ok).count())
            .unwrap_or(0);
        assert_eq!(
            leftovers, 0,
            "the worktree must be cleaned up after failure"
        );
    }

    #[test]
    fn a_child_spec_mcp_grant_reaches_the_child_and_is_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut toolbox = Toolbox::new(&ctx);
        let mut spec = memnoth_agent::builtin_specs()
            .into_iter()
            .find(|spec| spec.name == "sentinel")
            .expect("sentinel spec");
        spec.tools = vec![memnoth_agent::ToolPattern::Mcp {
            server: "github".into(),
            tool: Some("create_*".into()),
        }];
        let (allowed, mcp, ..) = Toolbox::delegate_tools(Some(&spec));
        assert!(allowed.contains(&"mcp_call".to_string()), "{allowed:?}");
        assert!(allowed.contains(&"mcp_list".to_string()), "{allowed:?}");
        assert_eq!(mcp.len(), 1);

        let child = ChildTools {
            inner: &mut toolbox,
            run_id: "run-2".into(),
            name: "sentinel".into(),
            task: "open the issue".into(),
            allowed,
            patterns: Vec::new(),
            disallowed: Vec::new(),
            mcp,
            calls: 0,
            max_calls: 4,
            deadline: None,
            observer: None,
        };
        // The granted server and glob pass the scope check; the call itself
        // then fails on approval or connection, not on the grant.
        assert!(
            child
                .check_mcp(&json!({ "server": "github", "tool": "create_issue" }))
                .is_ok()
        );
        let denied = child
            .check_mcp(&json!({ "server": "github", "tool": "delete_repo" }))
            .unwrap_err();
        assert!(format!("{denied:#}").contains("not granted"), "{denied:#}");
        let other = child
            .check_mcp(&json!({ "server": "linear", "tool": "create_issue" }))
            .unwrap_err();
        assert!(format!("{other:#}").contains("not granted"), "{other:#}");
    }

    #[test]
    fn a_child_cannot_reach_the_delegate_tool() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut toolbox = Toolbox::new(&ctx);
        let mut child = ChildTools {
            inner: &mut toolbox,
            run_id: "run-1".into(),
            name: "sentinel".into(),
            task: "audit auth".into(),
            allowed: vec!["read_file".into()],
            patterns: Vec::new(),
            disallowed: Vec::new(),
            mcp: Vec::new(),
            calls: 0,
            max_calls: 4,
            deadline: None,
            observer: None,
        };
        let error = child
            .call("delegate", &json!({ "name": "explore", "task": "x" }))
            .unwrap_err();
        assert!(format!("{error:#}").contains("not allowed"), "{error:#}");
        assert_eq!(child.calls, 0, "a refused call is not a used tool call");
    }

    #[test]
    fn a_child_prompt_carries_the_spec_role_and_the_assignment() {
        let spec = memnoth_agent::builtin_specs()
            .into_iter()
            .find(|spec| spec.name == "sentinel")
            .expect("sentinel spec");
        let prompt = child_prompt(
            "sentinel",
            Some(&spec),
            "audit the auth middleware",
            &[],
            crate::mode::Mode::Build,
            crate::mode::Autonomy::Ask,
            false,
        );
        assert!(prompt.contains("security reviewer"), "{prompt}");
        assert!(prompt.contains("audit the auth middleware"), "{prompt}");
        assert!(prompt.contains("cannot delegate"), "{prompt}");
        assert!(prompt.contains("no MCP tools"), "{prompt}");

        let grants = vec![McpGrant {
            server: "github".into(),
            tool: None,
        }];
        let prompt = child_prompt(
            "sentinel",
            Some(&spec),
            "open an issue",
            &grants,
            crate::mode::Mode::Build,
            crate::mode::Autonomy::Ask,
            false,
        );
        assert!(prompt.contains("MCP access: github"), "{prompt}");
    }

    #[test]
    fn a_delegated_child_gets_one_short_guide_to_the_tool_families() {
        let prompt = child_prompt(
            "explore",
            None,
            "list the assets folder",
            &[],
            crate::mode::Mode::Build,
            crate::mode::Autonomy::Ask,
            false,
        );
        for tool in [
            "kg_search",
            "kg_explore",
            "kg_impact",
            "kg_callers",
            "kg_callees",
            "kg_def",
            "kg_refs",
            "kg_status",
            "kg_index",
            "vault_recall",
            "vault_asof",
            "vault_contradictions",
            "vault_history",
            "vault_remember",
            "read_file",
            "search_text",
            "run_command",
            "web_search",
            "web_fetch",
        ] {
            assert!(
                prompt.contains(tool),
                "{tool} missing from the guide: {prompt}"
            );
        }
        // The guide must never name a tool that is not on any wire: a child
        // following a phantom name burns rounds on refused calls.
        for phantom in [
            "kg_trace",
            "mem_search",
            "mem_find_facts",
            "mem_add_fact",
            "mem_supersede",
            "fs_list",
            "fs_read",
            "coord_status",
            "coord_task_list",
            "coord_inbox",
            "coord_claim",
        ] {
            assert!(
                !prompt.contains(phantom),
                "{phantom} is not a wire tool but the guide names it: {prompt}"
            );
        }
        assert!(prompt.contains("when allowed by your spec"), "{prompt}");
        assert!(prompt.contains("OPEN QUESTION"), "{prompt}");
        assert!(prompt.contains("24 tool rounds"), "{prompt}");
        assert!(!prompt.contains("roughly 18 rounds"), "{prompt}");
        assert!(
            prompt.contains("reads one file (never a directory)"),
            "{prompt}"
        );
        assert_eq!(
            prompt.matches("Tool guide").count(),
            1,
            "injected once, not repeated per round"
        );
        assert!(CHILD_TOOL_GUIDE.lines().count() <= 18);
    }

    #[test]
    fn a_truncated_tool_result_says_so_instead_of_cutting_mid_word_silently() {
        let long = "α".repeat(TOOL_RESULT_CHARS + 100);
        let clipped = clip(&long, TOOL_RESULT_CHARS);
        assert!(clipped.contains("truncated"));
        assert!(clipped.chars().count() <= TOOL_RESULT_CHARS);
        assert_eq!(clip("short", 10), "short");
    }

    #[test]
    fn an_anthropic_reply_is_read_into_text_calls_and_usage() {
        let settings = settings(Kind::Anthropic);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "what breaks?");
        let reply = json!({
            "stop_reason": "tool_use",
            "usage": {
                "input_tokens": 11,
                "output_tokens": 4,
                "cache_read_input_tokens": 3,
                "cache_creation_input_tokens": 2
            },
            "content": [
                { "type": "text", "text": "Looking." },
                { "type": "tool_use", "id": "t1", "name": "kg_impact", "input": { "symbol": "A" } }
            ]
        });
        let step = conversation.absorb(&reply).unwrap();
        assert_eq!(step.text, "Looking.");
        assert_eq!(step.calls.len(), 1);
        assert_eq!(step.calls[0].id, "t1");
        assert_eq!(conversation.input_tokens, 11);
        assert_eq!(conversation.output_tokens, 4);
        assert!(conversation.input_usage_reported);
        assert!(conversation.output_usage_reported);
        assert_eq!(conversation.cache_read_tokens, Some(3));
        assert_eq!(conversation.cache_write_tokens, Some(2));

        conversation.record_round(
            step.raw_content,
            vec![("t1".into(), "kg_impact".into(), "hit".into())],
        );

        assert_eq!(
            conversation.messages.len(),
            3,
            "user, assistant, tool result"
        );
        assert_eq!(
            conversation.messages[2]["content"][0]["type"],
            "tool_result"
        );
    }

    #[test]
    fn an_openai_reply_is_read_into_text_calls_and_usage() {
        let settings = settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "what breaks?");
        let reply = json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": { "name": "kg_search", "arguments": "{\"query\":\"Engine\"}" }
                    }]
                }
            }],
            "usage": {
                "prompt_tokens": 7,
                "completion_tokens": 2,
                "prompt_tokens_details": {"cached_tokens": 5},
                "completion_tokens_details": {"reasoning_tokens": 1}
            }
        });
        let step = conversation.absorb(&reply).unwrap();
        assert_eq!(step.calls.len(), 1);
        assert_eq!(step.calls[0].input["query"], "Engine");
        assert_eq!(conversation.input_tokens, 7);
        assert!(conversation.input_usage_reported);
        assert!(conversation.output_usage_reported);
        assert_eq!(conversation.cache_read_tokens, Some(5));
        assert_eq!(conversation.reasoning_tokens, Some(1));

        conversation.record_round(
            step.raw_content,
            vec![("c1".into(), "kg_search".into(), "found".into())],
        );

        assert_eq!(conversation.messages.last().unwrap()["role"], "tool");
        assert_eq!(conversation.messages.last().unwrap()["tool_call_id"], "c1");
    }

    #[test]
    fn a_gateway_that_sends_arguments_as_an_object_is_accepted() {
        let settings = settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "q");
        let reply = json!({
            "choices": [{
                "message": {
                    "content": null,
                    "tool_calls": [{
                        "id": "c1",
                        "function": { "name": "kg_search", "arguments": { "query": "x" } }
                    }]
                }
            }]
        });
        let step = conversation.absorb(&reply).unwrap();
        assert_eq!(step.calls[0].input["query"], "x");
    }

    #[test]
    fn the_system_prompt_names_the_workspace_and_the_confirmation_rule() {
        let prompt = system_prompt(Path::new("/work/thing"));
        assert!(prompt.contains("/work/thing"));
        assert!(prompt.contains("always show a card"));
        assert!(prompt.contains("mode directive in the current user message overrides"));
        assert!(prompt.contains("A direct request is consent"));
        assert!(prompt.contains("do not survey the workspace"));
        assert!(prompt.contains("Never claim a change"));
        // The tools hint is generated, so it names the MCP tools the wire
        // carries instead of the stale hand-written list it used to show.
        assert!(prompt.contains("mcp_list"), "{prompt}");
        assert!(prompt.contains("mcp_call"), "{prompt}");
        assert!(prompt.contains("Tool playbook:"), "{prompt}");
        assert!(
            prompt.contains("batch independent read-only calls"),
            "{prompt}"
        );
        assert!(!prompt.contains("Available tools this turn: kg_search, vault_recall"));
    }

    #[test]
    fn tools_hint_is_a_playbook_only_for_the_tools_on_the_wire() {
        let full = tools_hint(&tool_names());
        assert!(full.contains("Available tools this turn:"), "{full}");
        assert!(full.contains("Tool playbook:"), "{full}");
        assert!(full.contains("batch independent read-only calls"), "{full}");
        assert!(full.contains("never repeat an identical call"), "{full}");
        assert!(full.contains("kg_explore"), "{full}");
        assert!(full.contains("vault_recall"), "{full}");
        assert!(full.contains("write_file"), "{full}");
        assert!(full.contains("mcp_list"), "{full}");
        assert!(full.contains("ask_user"), "{full}");
        assert!(full.contains("mcp_hosts"), "{full}");
        assert!(full.contains("mcp_host_control"), "{full}");

        let narrow = tools_hint(&["read_file", "delegate"]);
        assert!(
            narrow.contains("Available tools this turn: read_file, delegate."),
            "{narrow}"
        );
        assert!(narrow.contains("Delegation:"), "{narrow}");
        assert!(!narrow.contains("vault_recall"), "{narrow}");
        assert!(!narrow.contains("kg_explore"), "{narrow}");
        assert!(!narrow.contains("mcp_list"), "{narrow}");
        assert!(!narrow.contains("mcp_hosts"), "{narrow}");
        assert!(!narrow.contains("write_file"), "{narrow}");
    }

    #[test]
    fn mcp_host_control_validates_before_it_asks_for_approval() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let bad_action = tools
            .call(
                "mcp_host_control",
                &json!({ "action": "launch", "client": "cursor" }),
            )
            .unwrap_err()
            .to_string();
        assert!(bad_action.contains("must be connect"), "{bad_action}");
        let bad_client = tools
            .call(
                "mcp_host_control",
                &json!({ "action": "connect", "client": "not-a-host" }),
            )
            .unwrap_err()
            .to_string();
        assert!(bad_client.contains("unknown MCP host"), "{bad_client}");
        let request = approval_for(
            "mcp_host_control",
            &json!({ "action": "connect", "client": "cursor" }),
        );
        assert_eq!(request.tool, "mcp_host_control");
        assert!(request.title.contains("connect"), "{}", request.title);
        assert!(request.title.contains("cursor"), "{}", request.title);
    }

    #[test]
    fn the_prompt_and_tool_description_name_the_platform_shell_and_fallback() {
        let prompt = system_prompt(Path::new("/work/thing"));
        let expected = if cfg!(windows) { "cmd.exe" } else { "sh -c" };
        assert!(prompt.contains(expected), "{prompt}");
        assert!(prompt.contains("retry once"), "{prompt}");

        let description = spec()
            .into_iter()
            .find(|(name, _, _)| *name == "run_command")
            .map(|(_, description, _)| description)
            .expect("run_command spec");
        assert!(description.contains(expected), "{description}");
        assert!(description.contains("retry once"), "{description}");

        let child = child_prompt(
            "explore",
            None,
            "inspect the project",
            &[],
            crate::mode::Mode::Build,
            crate::mode::Autonomy::Ask,
            false,
        );
        assert!(child.contains("cmd.exe") || !cfg!(windows), "{child}");
        assert!(child.contains("platform shell"), "{child}");
        assert!(child.contains("explain a shell failure"), "{child}");
    }

    #[test]
    fn a_cmd_unknown_command_error_carries_a_compatible_command_hint() {
        let hint = cmd_failure_hint(
            "'ls' is not recognized as an internal or external command,\r\noperable program or batch file.",
        )
        .expect("cmd unknown-command errors carry a hint");
        assert!(hint.contains("cmd.exe"), "{hint}");
        assert!(hint.contains("dir"), "{hint}");
        assert!(hint.contains("ls"), "{hint}");
        assert_eq!(cmd_failure_hint("ordinary build error"), None);
        // The hint is in the tool result, so it guides the next round even if
        // the model ignored the prompt on the first attempt.
        assert!(cmd_failure_hint("Exit code 1").is_none());
    }

    #[test]
    fn an_oversized_project_policy_is_bounded_and_marked_as_truncated() {
        let dir = tempfile::tempdir().unwrap();
        // Unique lines: the instruction parser deduplicates repeated rules,
        // so repeating one line would not actually exceed the slot.
        let long: String = (0..400)
            .map(|i| format!("rule {i}: keep the vault durable and the transcript calm\n"))
            .collect();
        std::fs::write(dir.path().join("AGENTS.md"), long).unwrap();
        let assembly = assemble_system_prompt_activatable(dir.path(), None, None, true);
        let prompt = format!("{}{}", assembly.prefix, assembly.tail);
        assert!(
            prompt.contains("project policy truncated"),
            "an oversized policy must not vanish silently"
        );
        assert!(
            prompt.contains("keep the vault durable"),
            "a prefix must survive"
        );
    }

    #[test]
    fn clarification_questions_offer_choices_and_still_allow_a_custom_answer() {
        let assembly = assemble_system_prompt(Path::new("/work/thing"));
        let prompt = &assembly.prefix;
        assert!(
            prompt.contains("`1) ...`") && prompt.contains("write-your-own"),
            "a clarification question must offer numbered options and a custom answer"
        );
        assert!(
            prompt.contains("Is it for A, B, or C?"),
            "the comma-list shape must be named as wrong"
        );
        assert!(prompt.contains("until the requirement"));
        assert!(
            prompt.contains("open-ended"),
            "questions that need detail stay open"
        );
        assert!(
            assembly
                .receipt
                .pieces
                .iter()
                .any(|piece| piece.slot == "identity"),
            "the identity slot must survive its budget whole, or this clause never ships"
        );
    }

    #[test]
    fn local_write_specs_do_not_ask_for_a_second_confirmation() {
        for (name, description, _) in spec() {
            match name {
                "create_dir" => {
                    assert!(description.contains("is consent"), "{name}");
                    assert!(!description.contains("approves it first"), "{name}");
                }
                "edit_file" | "write_file" => {
                    assert!(description.contains("Call this directly"), "{name}");
                    assert!(!description.contains("must approve it before"), "{name}");
                }
                "ask_user" => {
                    assert!(
                        description.contains("Never use it to ask permission"),
                        "{name}"
                    );
                }
                "mcp_add" | "mcp_call" | "mcp_host_control" => {
                    assert!(description.contains("approve"), "{name} must stay gated");
                }
                _ => {}
            }
        }
    }

    #[test]
    fn a_question_activity_row_shows_the_question_not_a_json_blob() {
        let input = json!({
            "questions": [{
                "header": "Filename",
                "question": "What should the HTML file be called?",
                "options": [{"label": "index.html"}]
            }]
        });
        let row = describe_call("ask_user", &input);
        assert_eq!(row, "Ask user What should the HTML file be called?");
        assert!(!row.contains("multi_select"), "{row}");
        assert!(!row.contains("truncated"), "{row}");
    }

    #[test]
    fn the_assembled_prompt_is_byte_identical_between_calls() {
        let first = assemble_system_prompt(Path::new("/work/thing"));
        let second = assemble_system_prompt(Path::new("/work/thing"));
        assert_eq!(first.prefix, second.prefix);
        assert_eq!(first.receipt, second.receipt);
        assert_eq!(
            first.receipt.total_tokens,
            first
                .receipt
                .pieces
                .iter()
                .map(|piece| piece.tokens)
                .sum::<usize>(),
            "the receipt accounts for every admitted piece exactly once"
        );
        assert!(!first.prefix.is_empty(), "identity is always in the prefix");
    }

    #[test]
    fn a_projects_agents_file_becomes_the_policy_layer() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("AGENTS.md"),
            "- Never force-push to main\n- Cite the file you read\n",
        )
        .unwrap();
        let policy = project_policy(root.path(), true).expect("rules were discovered");
        assert!(policy.contains("Never force-push to main"));
        assert!(policy.contains("Cite the file you read"));
    }

    #[test]
    fn installed_skills_are_visible_to_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join("release");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname = \"release\"\ndescription = \"Cut a release\"\n---\n\nSteps.\n",
        )
        .unwrap();
        let block =
            memnoth_skills::skills_block_from(dir.path()).expect("the skill was discovered");
        assert!(block.contains("release: Cut a release"));
        assert!(block.contains("mn skill run"));
    }

    #[test]
    fn a_missing_key_is_refused_before_a_request_is_made() {
        let mut settings = settings(Kind::Anthropic);
        settings.api_key = None;
        let mut tools = FakeTools;
        let error = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "hello",
            &mut tools,
            &mut |_| {},
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("MEMNOTH_API_KEY") || error.contains("ANTHROPIC_API_KEY"));
    }

    /// A loopback provider that answers a fixed list of requests in order.
    struct RepeatMock {
        base_url: String,
        seen: Arc<Mutex<Vec<String>>>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl RepeatMock {
        fn start(responses: Vec<Value>) -> Self {
            use std::io::{BufRead, BufReader, Read as _, Write as _};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let recorded = Arc::clone(&seen);
            let handle = std::thread::spawn(move || {
                for body in responses {
                    let Ok((mut stream, _)) = listener.accept() else {
                        return;
                    };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        let done = line == "\r\n" || line == "\n";
                        head.push_str(&line);
                        if done {
                            break;
                        }
                    }
                    let length = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    let mut bytes = vec![0u8; length];
                    let _ = reader.read_exact(&mut bytes);
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("{head}{}", String::from_utf8_lossy(&bytes)));
                    let payload = body.to_string();
                    let response = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    );
                    let _ = stream.write_all(response.as_bytes());
                }
            });
            Self {
                base_url: format!("http://127.0.0.1:{port}"),
                seen,
                handle: Some(handle),
            }
        }

        fn bodies(&self) -> Vec<Value> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter_map(|raw| {
                    let start = raw.find('{')?;
                    serde_json::from_str(&raw[start..]).ok()
                })
                .collect()
        }
    }

    impl Drop for RepeatMock {
        fn drop(&mut self) {
            // Detached on purpose: if the turn ended before every canned reply
            // was used, joining would wait on an `accept` nobody will make.
            drop(self.handle.take());
        }
    }

    struct FailTools {
        calls: Vec<String>,
    }
    impl Tools for FailTools {
        fn call(&mut self, name: &str, _input: &Value) -> Result<String> {
            self.calls.push(name.to_string());
            bail!("path is not a file")
        }
    }

    #[test]
    fn a_repeated_failing_call_is_guarded_and_the_turn_still_answers() {
        let args = json!({"path": "E:\\GLS_Marketing"}).to_string();
        let failing = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "c1",
                        "type": "function",
                        "function": { "name": "read_file", "arguments": args }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let closing = json!({
            "choices": [{
                "message": { "role": "assistant", "content": "Here is what I found." },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let mock = RepeatMock::start(vec![failing.clone(), failing.clone(), failing, closing]);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = FailTools { calls: Vec::new() };
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "list the assets folder",
            &mut tools,
            &mut |_| {},
        )
        .expect("a repeated failure must not fail the turn");
        assert!(answer.text.contains("Here is what I found."), "{answer:?}");
        assert_eq!(
            tools.calls.len(),
            1,
            "identical retries reuse the cached failure instead of re-running the tool"
        );
        let bodies = mock.bodies();
        assert!(bodies.len() >= 4, "{} requests", bodies.len());
        assert!(
            bodies
                .iter()
                .any(|body| body.to_string().contains("That call failed twice")),
            "the guard instruction reached the model"
        );
        assert!(
            bodies
                .iter()
                .any(|body| body.to_string().contains("was not re-run")),
            "the model is told the identical failed call was not replayed"
        );
        let offered: Vec<&str> = bodies[3]["tools"]
            .as_array()
            .expect("the fourth request offers tools")
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap_or(""))
            .collect();
        assert!(!offered.contains(&"read_file"), "{offered:?}");
    }

    struct CountingTools {
        calls: Vec<(String, String)>,
        commands: usize,
    }
    impl CountingTools {
        fn new() -> Self {
            Self {
                calls: Vec::new(),
                commands: 0,
            }
        }
        fn count(&self, name: &str) -> usize {
            self.calls.iter().filter(|(tool, _)| tool == name).count()
        }
    }
    impl Tools for CountingTools {
        fn call(&mut self, name: &str, input: &Value) -> Result<String> {
            self.calls.push((name.to_string(), input.to_string()));
            match name {
                "read_file" => Ok(format!(
                    "contents of {}",
                    input["path"].as_str().unwrap_or("")
                )),
                "edit_file" => Ok("edited".into()),
                "run_command" => {
                    self.commands += 1;
                    if self.commands == 1 {
                        Ok("$ python app.py\nexit 1\n--stderr--\nboom\n".into())
                    } else {
                        Ok("$ python app.py\nexit 0\n--stdout--\nok\n".into())
                    }
                }
                other => bail!("unexpected tool {other}"),
            }
        }
    }

    #[test]
    fn identical_read_only_call_is_reused_until_a_state_change() {
        let mock = RepeatMock::start(vec![
            scripted_tool_call("r1", "read_file", json!({ "path": "app.py" })),
            scripted_tool_call("r2", "read_file", json!({ "path": "app.py" })),
            scripted_tool_call(
                "e1",
                "edit_file",
                json!({ "path": "app.py", "old": "a", "new": "b" }),
            ),
            scripted_tool_call("r3", "read_file", json!({ "path": "app.py" })),
            scripted_stop_reply("done"),
        ]);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = CountingTools::new();
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "read and edit app.py",
            &mut tools,
            &mut |_| {},
        )
        .expect("the turn finishes");
        assert!(answer.text.contains("done"), "{answer:?}");
        assert_eq!(
            tools.count("read_file"),
            2,
            "the duplicate read is reused and the read after the edit runs again: {:?}",
            tools.calls
        );
        assert_eq!(tools.count("edit_file"), 1);
        let bodies = mock.bodies();
        assert!(
            bodies
                .iter()
                .any(|body| body.to_string().contains("result was re-used")),
            "the model is told the repeated read was reused"
        );
        // The second request (cached read) has both the original result and
        // the reuse note; the edit invalidates it so the last request carries
        // fresh evidence rather than the stale cached body.
        assert!(
            bodies
                .iter()
                .filter(|body| body.to_string().contains("contents of app.py"))
                .count()
                >= 2
        );
    }

    #[test]
    fn duplicate_identical_calls_in_one_round_run_once() {
        let args = json!({ "path": "app.py" }).to_string();
        let double = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "c1",
                            "type": "function",
                            "function": { "name": "read_file", "arguments": args }
                        },
                        {
                            "id": "c2",
                            "type": "function",
                            "function": { "name": "read_file", "arguments": args }
                        }
                    ]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let mock = RepeatMock::start(vec![double, scripted_stop_reply("done")]);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = CountingTools::new();
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "read app.py once",
            &mut tools,
            &mut |_| {},
        )
        .expect("the turn finishes");
        assert!(answer.text.contains("done"), "{answer:?}");
        assert_eq!(
            tools.count("read_file"),
            1,
            "two identical calls in one round execute once: {:?}",
            tools.calls
        );
    }

    #[test]
    fn a_mutating_call_invalidates_a_cached_failure() {
        let command = json!({ "command": "python app.py" });
        let mock = RepeatMock::start(vec![
            scripted_tool_call("run-1", "run_command", command.clone()),
            scripted_tool_call(
                "edit",
                "edit_file",
                json!({ "path": "app.py", "old": "x", "new": "y" }),
            ),
            scripted_tool_call("run-2", "run_command", command),
            scripted_stop_reply("done"),
        ]);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = CountingTools::new();
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "fix and retry",
            &mut tools,
            &mut |_| {},
        )
        .expect("the turn finishes");
        assert!(answer.text.contains("done"), "{answer:?}");
        assert_eq!(
            tools.commands, 2,
            "the edit invalidated the cached failure so the command really ran again"
        );
    }

    #[test]
    fn tool_call_cache_reuses_reads_and_failures_until_invalidated() {
        let mut cache = ToolCallCache::default();
        let sig = call_signature("read_file", &json!({ "path": "app.py" }));
        cache.remember_result(sig.clone(), "body".into());
        assert_eq!(cache.result(&sig), Some("body"));
        assert!(cache.contains(&sig));
        cache.remember_failure("run_command:{}".into(), "out".into(), "exit 1".into());
        assert_eq!(cache.failure("run_command:{}").unwrap().error, "exit 1");
        cache.invalidate();
        assert!(!cache.contains(&sig));
        assert!(cache.failure("run_command:{}").is_none());
        cache.remember_failure("run_command:{}".into(), "out".into(), "exit 1".into());
        cache.clear_failure("run_command:{}");
        assert!(cache.failure("run_command:{}").is_none());
    }

    #[test]
    fn tool_cache_is_dropped_while_a_background_run_is_live_or_changes() {
        let mut cache = ToolCallCache::default();
        let sig = call_signature("read_file", &json!({ "path": "job.log" }));
        assert!(cache.sync_jobs(false, 0), "no jobs: reuse is allowed");
        cache.remember_result(sig.clone(), "step 1\n".into());
        assert!(!cache.sync_jobs(true, 1), "live run disables reuse");
        assert!(!cache.contains(&sig));
        cache.remember_result(sig.clone(), "step 1\nstep 2\n".into());
        assert!(!cache.sync_jobs(false, 2), "ended run invalidates again");
        assert!(!cache.contains(&sig));
        cache.remember_result(sig.clone(), "ALL TESTS PASSED\n".into());
        assert!(
            cache.sync_jobs(false, 2),
            "stable idle run reuses the fresh read"
        );
        assert_eq!(cache.result(&sig), Some("ALL TESTS PASSED\n"));
    }

    fn scripted_tool_call(id: &str, name: &str, args: Value) -> Value {
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": id,
                        "type": "function",
                        "function": { "name": name, "arguments": args.to_string() }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        })
    }

    fn scripted_stop_reply(text: &str) -> Value {
        json!({
            "choices": [{
                "message": { "role": "assistant", "content": text },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        })
    }

    #[test]
    fn a_recoverable_failure_extends_the_round_budget_until_the_fix_is_verified() {
        let mut responses = vec![scripted_tool_call(
            "fail",
            "run_command",
            json!({ "command": "python app.py" }),
        )];
        // Keep investigating past the normal 24-round cap while the failure is open.
        for index in 1..=MAX_ROUNDS {
            responses.push(scripted_tool_call(
                &format!("read-{index}"),
                "read_file",
                json!({ "path": "app.py" }),
            ));
        }
        responses.push(scripted_tool_call(
            "edit",
            "edit_file",
            json!({ "path": "app.py", "old": "x", "new": "y" }),
        ));
        responses.push(scripted_tool_call(
            "retry",
            "run_command",
            json!({ "command": "python app.py" }),
        ));
        responses.push(scripted_stop_reply("Fixed and verified."));
        let mock = RepeatMock::start(responses);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        struct RecoveryTools {
            calls: Vec<String>,
            commands: usize,
        }
        impl Tools for RecoveryTools {
            fn call(&mut self, name: &str, _input: &Value) -> Result<String> {
                self.calls.push(name.to_string());
                match name {
                    "run_command" => {
                        self.commands += 1;
                        if self.commands == 1 {
                            Ok(
                                "$ python app.py\nexit 1\n--stderr--\nSyntaxError: bad line\n"
                                    .into(),
                            )
                        } else {
                            Ok("$ python app.py\nexit 0\n--stdout--\nserver started\n".into())
                        }
                    }
                    "read_file" => Ok("x".into()),
                    "edit_file" => Ok("edited app.py".into()),
                    other => bail!("unexpected tool {other}"),
                }
            }
        }
        let mut tools = RecoveryTools {
            calls: Vec::new(),
            commands: 0,
        };
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "fix and run the backend",
            &mut tools,
            &mut |_| {},
        )
        .expect("the recovery turn finishes");
        assert!(answer.text.contains("Fixed and verified."), "{answer:?}");
        assert_eq!(
            answer.rounds,
            1 + MAX_ROUNDS + 2,
            "the turn continued past MAX_ROUNDS through edit and retry"
        );
        assert_eq!(tools.commands, 2, "the failing command was retried");
        assert!(tools.calls.iter().any(|name| name == "edit_file"));
        let bodies = mock.bodies();
        assert!(
            bodies
                .iter()
                .any(|body| body.to_string().contains("SyntaxError: bad line")),
            "the error output reached the model"
        );
        assert!(
            !bodies
                .iter()
                .any(|body| body.to_string().contains("Stop calling tools now")),
            "the wrap-up must not tell the model to stop while fixing an error"
        );
    }

    #[test]
    fn a_turn_without_a_failure_still_stops_at_the_normal_round_budget() {
        let mut responses: Vec<Value> = (0..MAX_ROUNDS + 4)
            .map(|index| {
                scripted_tool_call(
                    &format!("read-{index}"),
                    "read_file",
                    json!({ "path": "app.py" }),
                )
            })
            .collect();
        responses.push(scripted_stop_reply("never reached"));
        let mock = RepeatMock::start(responses);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let mut tools = FakeTools;
        let answer = run_turn(
            &settings,
            Path::new("/ws"),
            &[],
            "read app.py",
            &mut tools,
            &mut |_| {},
        )
        .expect("the turn ends at its normal budget");
        assert_eq!(answer.rounds, MAX_ROUNDS);
        assert!(
            answer
                .text
                .contains(&format!("Stopped after {MAX_ROUNDS} tool rounds")),
            "{answer:?}"
        );
        let bodies = mock.bodies();
        assert!(
            bodies
                .iter()
                .any(|body| body.to_string().contains("Stop calling tools now")),
            "a normal turn still gets the wrap-up nudge"
        );
    }

    #[test]
    fn a_nonzero_shell_exit_counts_as_a_failed_tool_call() {
        let failed = tool_output_failure(
            "run_command",
            "$ ls\nexit 1\n--stderr--\n'ls' is not recognized\n",
        )
        .expect("a non-zero exit must count as a failure");
        assert!(failed.contains("exit 1"), "{failed}");
        assert!(failed.contains("not recognized"), "{failed}");
        assert_eq!(
            tool_output_failure("run_command", "$ ls\nexit 0\n--stdout--\na\n"),
            None
        );
        assert_eq!(
            tool_output_failure("read_file", "$ ls\nexit 1\n"),
            None,
            "only run_command results carry an exit code"
        );
    }

    #[test]
    fn varying_arguments_for_one_tool_still_trip_the_failure_guard() {
        let mut guard = FailureGuard::new();
        let (note, block) = guard.failed("run_command", "sig-1".into(), "exit 1");
        assert_eq!(note, None);
        assert!(!block);
        let (note, block) = guard.failed("run_command", "sig-2".into(), "exit 1");
        assert!(
            note.expect("note").contains("failed twice in a row"),
            "a second failed call with new arguments is still a loop"
        );
        assert!(!block);
        let (_, block) = guard.failed("run_command", "sig-3".into(), "exit 1");
        assert!(block, "the third failure of the tool blocks it");
        guard.succeeded();
        let (note, block) = guard.failed("run_command", "sig-4".into(), "exit 1");
        assert_eq!(note, None, "a successful call resets the guard");
        assert!(!block);
    }

    fn tool_round(id: &str) -> Value {
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": "read_file",
                            "arguments": json!({ "path": format!("{id}.rs") }).to_string()
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        })
    }

    fn limited_turn(settings: &Settings, limits: TurnLimits) -> Answer {
        let mut tools = FakeTools;
        run_turn_attached_activatable(
            settings,
            Path::new("/ws"),
            &[],
            "list the assets folder",
            &[],
            None,
            &mut tools,
            &mut |_| {},
            "child",
            &mut |_| {},
            false,
            None,
            limits,
        )
        .expect("a limit ends the turn with an answer, not an error")
    }

    #[test]
    fn a_child_stops_at_its_spec_max_turns_not_the_global_round_cap() {
        let rounds: Vec<Value> = (0..20).map(|at| tool_round(&format!("c{at}"))).collect();
        let mock = RepeatMock::start(rounds);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let answer = limited_turn(
            &settings,
            TurnLimits {
                max_rounds: 2,
                ..TurnLimits::default()
            },
        );
        assert_eq!(answer.rounds, 2, "{answer:?}");
        assert!(
            answer
                .text
                .to_lowercase()
                .contains("stopped after 2 tool rounds"),
            "{}",
            answer.text
        );
        // Two tool rounds and the tool-less synthesis request, each at most a
        // stream attempt plus its whole-reply fallback: far short of 20.
        assert!(mock.bodies().len() <= 6, "{} requests", mock.bodies().len());
    }

    #[test]
    fn a_token_budget_stops_the_turn_before_the_request_that_would_cross_it() {
        let mock = RepeatMock::start(vec![tool_round("c0"), tool_round("c1")]);
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = mock.base_url.clone();
        let answer = limited_turn(
            &settings,
            TurnLimits {
                max_tokens: Some(1),
                ..TurnLimits::default()
            },
        );
        assert_eq!(answer.provider_requests, 0, "{answer:?}");
        assert!(mock.bodies().is_empty(), "nothing was sent");
        assert!(answer.text.contains("1-token budget"), "{}", answer.text);
    }

    #[test]
    fn spent_limits_name_the_ceiling_that_stopped_the_turn() {
        let mut settings = super::tests::settings(Kind::OpenAi);
        let now = Instant::now();
        let spent = Spent {
            input: 900,
            output: 50,
        };
        let open = TurnLimits::default();
        assert_eq!(open.stop_before(&settings, spent, 100, now), None);
        assert_eq!(open.rounds(), MAX_ROUNDS);
        assert_eq!(open.wrap_up_round(), MAX_ROUNDS - WRAP_UP_ROUNDS_LEFT);

        let short = TurnLimits {
            max_rounds: 3,
            ..TurnLimits::default()
        };
        assert_eq!(
            short.wrap_up_round(),
            2,
            "a short turn wraps up on its last round"
        );
        let huge = TurnLimits {
            max_rounds: 400,
            ..TurnLimits::default()
        };
        assert_eq!(
            huge.rounds(),
            MAX_ROUNDS,
            "a spec never raises the global cap"
        );

        let tokens = TurnLimits {
            max_tokens: Some(1_000),
            ..TurnLimits::default()
        };
        assert_eq!(tokens.stop_before(&settings, spent, 50, now), None);
        let stop = tokens.stop_before(&settings, spent, 51, now).expect("over");
        assert!(stop.contains("1000-token budget"), "{stop}");

        let timed = TurnLimits {
            deadline: Some((now, 60)),
            ..TurnLimits::default()
        };
        let stop = timed
            .stop_before(&settings, spent, 0, now)
            .expect("out of time");
        assert!(stop.contains("60s max_runtime_s"), "{stop}");

        let usd = TurnLimits {
            max_usd: Some(0.01),
            ..TurnLimits::default()
        };
        assert!(
            usd.unenforceable(&settings).is_some(),
            "a USD ceiling with no price is refused, not ignored"
        );
        settings.pricing = Some(Pricing {
            input_per_mtok: 10.0,
            output_per_mtok: 10.0,
        });
        assert_eq!(usd.unenforceable(&settings), None);
        assert_eq!(usd.stop_before(&settings, spent, 0, now), None);
        let stop = usd.stop_before(&settings, spent, 100, now).expect("over");
        assert!(stop.contains("$0.01 budget"), "{stop}");
    }

    #[derive(Default)]
    struct FakeTools;
    impl Tools for FakeTools {
        fn call(&mut self, _name: &str, _input: &Value) -> Result<String> {
            Ok("nothing".into())
        }
    }

    #[test]
    fn the_recovery_wrap_up_nudge_is_one_instruction_and_points_at_the_fix() {
        let settings = settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "fix app");
        conversation.nudge_recovery_wrap_up();
        conversation.nudge_recovery_wrap_up();
        let notes: Vec<&str> = conversation
            .messages
            .iter()
            .filter_map(|message| message["content"].as_str())
            .filter(|text| text.contains("A recoverable error is still unresolved"))
            .collect();
        assert_eq!(notes.len(), 1, "one recovery nudge, not two");
        assert!(notes[0].contains("fix the affected file"), "{:?}", notes);
        assert!(notes[0].contains("verify that it succeeds"), "{:?}", notes);
    }

    #[test]
    fn the_wrap_up_nudge_is_one_instruction_and_never_repeats() {
        let settings = settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "list assets");
        conversation.nudge_wrap_up();
        conversation.nudge_wrap_up();
        let notes: Vec<&str> = conversation
            .messages
            .iter()
            .filter_map(|message| message["content"].as_str())
            .filter(|text| text.contains("Stop calling tools now"))
            .collect();
        assert_eq!(notes.len(), 1, "one nudge, not two");
        assert!(notes[0].contains("six tool rounds remain"), "{:?}", notes);

        let before = conversation.messages.len();
        conversation.record_round(
            json!({ "content": null, "tool_calls": [] }),
            vec![("c1".into(), "search_text".into(), "hit".into())],
        );
        conversation.nudge_wrap_up();
        assert_eq!(
            conversation.messages.len(),
            before + 2,
            "one assistant row and one tool result; the nudge is not repeated"
        );
    }

    fn default_stop() -> String {
        format!("stopped after {MAX_ROUNDS} tool rounds")
    }

    #[test]
    fn an_exhausted_turn_reports_real_tool_evidence_without_a_conclusion() {
        let evidence = vec![
            (
                "read_file — assets/logo.svg".into(),
                "$ cat assets/logo.svg\nexit 0\n--stdout--\n<svg width=\"64\" height=\"64\">\n"
                    .into(),
            ),
            (
                "search_text — icon".into(),
                "src/ui.rs:12: use_icon()\nsrc/ui.rs:40: render()\n".into(),
            ),
        ];
        let text = out_of_rounds_summary("", &evidence, &default_stop());
        assert!(
            text.contains(&format!("Stopped after {MAX_ROUNDS} tool rounds")),
            "{text}"
        );
        assert!(text.contains("1. read_file — assets/logo.svg"), "{text}");
        assert!(text.contains("<svg width=\"64\""), "{text}");
        assert!(text.contains("incomplete"), "{text}");
        assert!(text.contains("narrower follow-up"), "{text}");
        assert!(!text.contains("$ cat"), "shell preamble is not evidence");
    }

    #[test]
    fn the_evidence_summary_is_bounded_and_keeps_what_the_model_said() {
        let evidence: Vec<(String, String)> = (0..100)
            .map(|at| (format!("search_text — q{at}"), "x".repeat(400)))
            .collect();
        let text = out_of_rounds_summary("I found a clue.", &evidence, &default_stop());
        assert!(text.starts_with("I found a clue."), "{text}");
        assert!(
            text.chars().count() <= FALLBACK_MAX_CHARS + 200,
            "{} chars",
            text.chars().count()
        );
        assert!(text.contains("more tool calls omitted"), "{text}");
        assert!(
            out_of_rounds_summary("", &[], &default_stop())
                .contains("no tool results were recorded")
        );
    }

    #[test]
    fn evicted_results_keep_status_and_mark_details_unverified() {
        let ok = evicted_result_summary(
            "run_command",
            "$ npm install\nexit 0\n--stdout--\nadded 1 package\n",
        );
        assert!(ok.contains("attempted `npm install`"), "{ok}");
        assert!(ok.contains("exit 0 (succeeded)"), "{ok}");
        assert!(ok.contains("unverified"), "{ok}");

        let failed = evicted_result_summary("run_command", "$ ls\nexit 1\n--stderr--\nnot found\n");
        assert!(failed.contains("exit 1 (failed)"), "{failed}");
        assert!(
            failed.contains("re-call `run_command` to verify"),
            "{failed}"
        );

        let created = evicted_result_summary("create_dir", "created src/data\n");
        assert!(created.contains("succeeded: created src/data"), "{created}");

        let error = evicted_result_summary("read_file", "tool error: path is not a file");
        assert!(error.contains("failed: path is not a file"), "{error}");

        let truncated = evicted_result_summary(
            "search_text",
            "src/a.rs:1: hit\n… truncated; re-call with a narrower request",
        );
        assert!(truncated.contains("output was truncated"), "{truncated}");
    }

    #[test]
    fn the_fallback_summary_marks_failed_and_truncated_evidence() {
        let evidence = vec![
            (
                "run_command — npm install".into(),
                "$ npm install\nexit 1\n--stderr--\nEACCES permission denied\n".into(),
            ),
            (
                "search_text — icon".into(),
                "src/ui.rs:12: use_icon()\n… truncated; re-call with a narrower request".into(),
            ),
        ];
        let text = out_of_rounds_summary("", &evidence, &default_stop());
        assert!(text.contains("A tool call is an attempt"), "{text}");
        assert!(text.contains("[exit 1, failed]"), "{text}");
        assert!(text.contains("EACCES permission denied"), "{text}");
        assert!(text.contains("truncated output — unverified"), "{text}");
    }

    #[test]
    fn a_silent_model_still_produces_an_answer_with_full_turn_accounting() {
        let settings = settings(Kind::OpenAi);
        let conversation = Conversation::new(&settings, Path::new("/ws"), &[], "list assets");
        let evidence = vec![(
            "search_text — icon".into(),
            "src/ui.rs:12: use_icon()".into(),
        )];
        let answer = finish_out_of_rounds(
            &conversation,
            "s",
            &mut |_| {},
            OutOfRoundsInputs {
                final_text: None,
                spoken: "",
                evidence: &evidence,
                truncated: false,
                synthesis_failure: None,
                stopped: &default_stop(),
                rounds: MAX_ROUNDS,
            },
        );
        assert_eq!(answer.rounds, MAX_ROUNDS);
        assert!(answer.text.contains("1. search_text — icon"), "{answer:?}");
        assert_eq!(answer.provider_requests, conversation.provider_requests);
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::tests::{test_context, write_hook};
    use super::*;

    fn file(mime: &'static str, path: &str) -> Attachment {
        Attachment {
            path: path.into(),
            mime,
            bytes: vec![1, 2, 3],
        }
    }

    #[test]
    fn base64_matches_the_padding_rules() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn the_type_comes_from_the_bytes_not_the_name() {
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        assert_eq!(sniff_mime(PNG), Some("image/png"));
        assert_eq!(sniff_mime(b"%PDF-1.7"), Some("application/pdf"));
        assert_eq!(sniff_mime(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(
            sniff_mime(&[b'P', b'K', 0x03, 0x04]),
            None,
            "a zip renamed .png"
        );
    }

    #[test]
    fn anthropic_receives_images_and_documents() {
        let image = attachment_blocks(Kind::Anthropic, &file("image/png", "shot.png"));
        assert_eq!(image[0]["type"], "image");
        assert_eq!(image[0]["source"]["media_type"], "image/png");
        assert_eq!(image[0]["source"]["data"], "AQID");

        let pdf = attachment_blocks(Kind::Anthropic, &file("application/pdf", "spec.pdf"));
        assert_eq!(pdf[0]["type"], "document");
        assert_eq!(pdf[0]["source"]["media_type"], "application/pdf");
    }

    #[test]
    fn bytes_in_hand_pass_the_same_checks_as_a_file() {
        const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let pasted = Attachment::from_bytes("clipboard-1.png", PNG.to_vec())
            .expect("a clipboard PNG is an attachment");
        assert_eq!(pasted.mime, "image/png");
        assert_eq!(pasted.path, "clipboard-1.png");
        assert!(Attachment::from_bytes("empty.png", Vec::new()).is_err());
        assert!(
            Attachment::from_bytes("not-an-image.png", b"plain text".to_vec()).is_err(),
            "the bytes, not the name, decide"
        );
    }

    #[test]
    fn openai_receives_a_data_uri_and_is_told_a_pdf_cannot_be_read() {
        let image = attachment_blocks(Kind::OpenAi, &file("image/jpeg", "shot.jpg"));
        assert_eq!(image[0]["type"], "image_url");
        assert_eq!(image[0]["image_url"]["url"], "data:image/jpeg;base64,AQID");

        let pdf = attachment_blocks(Kind::OpenAi, &file("application/pdf", "spec.pdf"));
        assert_eq!(pdf[0]["type"], "text");
        let note = pdf[0]["text"].as_str().unwrap();
        assert!(note.contains("spec.pdf"));
        assert!(!note.contains("base64"), "no blob dressed up as text");
    }

    #[test]
    fn a_pdf_with_a_text_layer_reaches_an_openai_shape_as_its_text() {
        let mut pdf = file("application/pdf", "spec.pdf");
        pdf.bytes = crate::pdf_text::sample_pdf("Hello from a PDF");

        let blocks = attachment_blocks(Kind::OpenAi, &pdf);
        assert_eq!(blocks[0]["type"], "text");
        let text = blocks[0]["text"].as_str().unwrap();
        assert!(text.contains("Hello from a PDF"), "{text}");
        assert!(!text.contains("base64"), "the bytes are not sent");
    }

    #[test]
    fn the_anthropic_default_model_matches_the_registry_preset() {
        let preset = memnoth_provider_registry::provider_by_name("anthropic").unwrap();
        assert_eq!(Kind::Anthropic.default_model(), preset.default_models[0]);
    }

    #[test]
    fn a_go_only_credential_never_answers_a_console_turn() {
        assert_eq!(
            credential_candidates("opencode-console"),
            vec!["opencode"],
            "the pay-as-you-go lane reads only the shared slot"
        );
        assert_eq!(
            credential_candidates("opencode-go"),
            vec!["opencode", "opencode-go"],
            "Go accepts the shared slot and its own legacy slot"
        );
        assert!(!credential_candidates("opencode-console").contains(&"opencode-go"));
        assert_eq!(credential_candidates("command-code"), vec!["command_code"]);
    }

    #[test]
    fn opencode_go_requests_carry_the_session_header() {
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.provider_name = Some("opencode-go".to_string());
        settings
            .headers
            .insert("x-opencode-session".into(), "stale".into());
        let headers = request_headers(&settings, "session-42");
        assert_eq!(
            headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("x-opencode-session"))
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            vec!["session-42"],
            "a copied config value must not override the live session id"
        );

        let mut console = settings.clone();
        console.provider_name = Some("opencode-console".to_string());
        assert!(
            !request_headers(&console, "session-42")
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("x-opencode-session"))
        );
    }

    #[test]
    fn turn_urls_follow_the_preset_models_path_without_duplicating_v1() {
        let url_for = |kind: Kind, provider: Option<&str>, base: &str| {
            let mut settings = super::tests::settings(kind);
            settings.provider_name = provider.map(str::to_string);
            settings.base_url = base.to_string();
            turn_url(&settings)
        };
        // OpenCode: unversioned base, `/v1/models` preset -> `/v1/chat/completions`.
        assert_eq!(
            url_for(
                Kind::OpenAi,
                Some("opencode-console"),
                "https://opencode.ai/inference"
            ),
            "https://opencode.ai/inference/v1/chat/completions"
        );
        assert_eq!(
            url_for(
                Kind::OpenAi,
                Some("opencode-go"),
                "https://opencode.ai/inference/go"
            ),
            "https://opencode.ai/inference/go/v1/chat/completions"
        );
        // Alias resolves to the Console lane.
        assert_eq!(
            url_for(Kind::OpenAi, Some("zen"), "https://opencode.ai/inference"),
            "https://opencode.ai/inference/v1/chat/completions"
        );
        // Mistral / Command Code: `/v1`-suffixed base, `/models` preset.
        assert_eq!(
            url_for(Kind::OpenAi, Some("mistral"), "https://api.mistral.ai/v1"),
            "https://api.mistral.ai/v1/chat/completions"
        );
        assert_eq!(
            url_for(
                Kind::OpenAi,
                Some("command-code"),
                "https://api.commandcode.ai/provider/v1"
            ),
            "https://api.commandcode.ai/provider/v1/chat/completions"
        );
        // Anthropic wire, with and without a user-supplied `/v1` base.
        assert_eq!(
            url_for(
                Kind::Anthropic,
                Some("anthropic"),
                "https://api.anthropic.com"
            ),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            url_for(
                Kind::Anthropic,
                Some("anthropic"),
                "https://api.anthropic.com/v1"
            ),
            "https://api.anthropic.com/v1/messages"
        );
        // Custom/no-preset bases keep the plain append; an already-versioned
        // user base under a `/v1` preset must not gain a second `/v1`.
        assert_eq!(
            url_for(Kind::OpenAi, None, "https://example.com/gateway"),
            "https://example.com/gateway/chat/completions"
        );
        assert_eq!(
            url_for(
                Kind::OpenAi,
                Some("opencode-go"),
                "https://example.com/inference/go/v1"
            ),
            "https://example.com/inference/go/v1/chat/completions"
        );
        // An explicit models-endpoint override drives the derivation too.
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.base_url = "https://example.com/gateway".to_string();
        settings.models_endpoint = Some("/v1/models".to_string());
        assert_eq!(
            turn_url(&settings),
            "https://example.com/gateway/v1/chat/completions"
        );
    }

    #[test]
    fn status_errors_name_the_lane_and_the_remedy() {
        let body = r#"{"error":{"message":"no active plan"}}"#;
        let key_errors = provider_status_error(
            401,
            body,
            Kind::OpenAi,
            Some("opencode-go"),
            Some("secret-123"),
            "https://example.test/chat/completions",
        );
        let text = format!("{key_errors:#}");
        assert!(text.contains("401"), "{text}");
        assert!(text.contains("OpenCode Go"), "{text}");
        assert!(text.contains("OPENCODE_API_KEY"), "{text}");
        assert!(!text.contains("secret-123"), "a key is never echoed");
        assert!(
            !text.contains("/chat/completions"),
            "raw gateway path must not be displayed: {text}"
        );

        let billing = provider_status_error(
            402,
            body,
            Kind::OpenAi,
            Some("opencode-go"),
            None,
            "https://example.test/chat/completions",
        );
        let text = format!("{billing:#}");
        assert!(text.contains("402"), "{text}");
        assert!(text.contains("included allowance"), "{text}");
        assert!(text.contains("does not resell inference"), "{text}");

        let entitlement = provider_status_error(
            403,
            body,
            Kind::OpenAi,
            Some("command-code"),
            None,
            "https://example.test/chat/completions",
        );
        let text = format!("{entitlement:#}");
        assert!(text.contains("403"), "{text}");
        assert!(text.contains("may be an entitlement"), "{text}");
        assert!(text.contains("region"), "{text}");
        assert!(text.contains("verification"), "{text}");

        let limited = provider_status_error(
            429,
            body,
            Kind::OpenAi,
            Some("opencode-go"),
            None,
            "https://example.test/chat/completions",
        );
        let text = format!("{limited:#}");
        assert!(text.contains("429"), "{text}");
        assert!(text.contains("Back off and retry"), "{text}");
        assert!(text.contains("5-hour"), "{text}");

        let credits = provider_status_error(
            402,
            body,
            Kind::Memnoth,
            None,
            None,
            "https://example.test/chat/completions",
        );
        assert!(
            format!("{credits:#}").contains("out of credits"),
            "the cloud's own 402 keeps its billing wording"
        );

        let missing = provider_status_error_for_model(
            404,
            body,
            Kind::OpenAi,
            None,
            None,
            "https://example.test/v1/chat/completions?api-version=secret-path",
            Some("no-such-model"),
        );
        let text = format!("{missing:#}");
        assert!(text.contains("404"), "{text}");
        assert!(text.contains("check the model id"), "{text}");
        assert!(text.contains("no-such-model"), "{text}");
        assert!(
            !text.contains("/v1/chat/completions"),
            "the gateway path must not leak: {text}"
        );
        assert!(
            !text.contains("api-version"),
            "the query must not leak: {text}"
        );
    }

    #[test]
    fn a_fallback_approval_names_the_real_tool_and_mcp_add_hides_values() {
        let fallback = approval_for("kg_index", &json!({ "full": true }));
        assert_eq!(fallback.tool, "kg_index", "never the generic `write`");

        let request = approval_for(
            "mcp_add",
            &json!({
                "name": "srv",
                "command": "srv-bin",
                "args": ["--port", "9"],
                "env": { "TOKEN": "supersecretvalue" },
                "headers": { "Authorization": "Bearer abc123" },
                "token_env": "MY_TOKEN",
            }),
        );
        assert!(request.body.contains("--port"), "{}", request.body);
        assert!(
            request.body.contains("TOKEN"),
            "env names show: {}",
            request.body
        );
        assert!(
            request.body.contains("Authorization"),
            "header names show: {}",
            request.body
        );
        assert!(request.body.contains("MY_TOKEN"), "{}", request.body);
        assert!(
            !request.body.contains("supersecretvalue"),
            "env values never show: {}",
            request.body
        );
        assert!(
            !request.body.contains("abc123"),
            "header values never show: {}",
            request.body
        );
    }

    #[test]
    fn an_ask_rule_reaches_the_approver_in_every_mode_with_the_full_command() {
        use std::sync::{Arc, Mutex};
        #[derive(Clone)]
        struct Recording {
            seen: Arc<Mutex<Vec<(String, String, String)>>>,
            approve: bool,
        }
        impl Approver for Recording {
            fn approve(&mut self, request: &ApprovalRequest) -> bool {
                self.seen.lock().unwrap().push((
                    request.tool.to_string(),
                    request.title.clone(),
                    request.body.clone(),
                ));
                self.approve
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        std::fs::create_dir_all(&ctx.home).unwrap();
        std::fs::write(
            ctx.home.join("rules.txt"),
            "Bash(echo ask-marker *) => ask\n",
        )
        .unwrap();
        let command =
            "echo ask-marker a-command-that-keeps-going-well-past-the-clipped-title-length";
        for mode in crate::mode::Mode::ALL {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let mut tools = Toolbox::new(&ctx)
                .with_approver(Box::new(Recording {
                    seen: Arc::clone(&seen),
                    approve: true,
                }))
                .with_mode(mode, crate::mode::Autonomy::Ask);
            let out = tools
                .call("run_command", &json!({ "command": command }))
                .unwrap_or_else(|error| panic!("{mode}: {error:#}"));
            assert!(out.contains("exit 0"), "{mode}: {out}");
            let seen = seen.lock().unwrap();
            assert_eq!(
                seen.len(),
                1,
                "{mode} must reach the approver once: {seen:?}"
            );
            assert_eq!(seen[0].0, "run_command");
            assert!(
                seen[0].2.contains(command),
                "{mode}: the card carries the full command, not the clipped title: {}",
                seen[0].2
            );
            // And the persisted approval row carries the same full detail.
            let approvals = tools.take_approvals();
            assert_eq!(approvals.len(), 1, "{mode}");
            assert!(
                approvals[0].subject.contains(command),
                "{mode}: persisted subject lost the command tail: {}",
                approvals[0].subject
            );
        }
    }

    #[test]
    fn review_mode_refuses_vault_remember_and_records_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Review, crate::mode::Autonomy::Ask);
        let error = tools
            .call(
                "vault_remember",
                &json!({ "name": "auth", "text": "uses httpOnly cookies" }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Review"), "{error}");
        assert!(!ctx.vault_path.exists(), "nothing was recorded");
        assert!(
            tools.take_approvals().is_empty(),
            "no approval row for a write the tool layer refused"
        );
    }

    #[test]
    fn an_untrusted_root_loads_no_project_hooks_but_a_trusted_one_does() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let exit_three = if cfg!(windows) { "exit /B 3" } else { "exit 3" };
        write_hook(
            dir.path(),
            &format!(
                "[[hooks]]\nevent = \"pre_tool_use\"\nmatcher = \"read_file\"\ncommand = \"{exit_three}\"\n"
            ),
        );
        // Untrusted: trust_folder off and no persisted grant for a fresh
        // tempdir, so the project hook file is never loaded.
        let mut untrusted = test_context(dir.path());
        untrusted.trust_folder = false;
        let mut tools = Toolbox::new(&untrusted);
        assert!(!tools.activatable());
        let read = tools.call("read_file", &json!({"path": "a.txt"})).unwrap();
        assert!(read.contains("hello"), "{read}");

        // Trusted for this run: the same hook refuses the call.
        let trusted = test_context(dir.path());
        let mut tools = Toolbox::new(&trusted);
        assert!(tools.activatable());
        let error = tools
            .call("read_file", &json!({"path": "a.txt"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("pre_tool_use"), "{error}");
    }

    #[test]
    fn an_untrusted_root_contributes_no_project_policy_but_user_policy_remains() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("AGENTS.md"), "- project-secret-rule\n").unwrap();
        std::fs::write(root.path().join("CLAUDE.md"), "- project-claude-rule\n").unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".memnoth")).unwrap();
        std::fs::write(home.path().join(".memnoth/AGENTS.md"), "- user-rule\n").unwrap();

        let restricted = project_policy_in(root.path(), false, Some(home.path().to_path_buf()))
            .expect("user policy remains");
        assert!(restricted.contains("user-rule"), "{restricted}");
        assert!(
            !restricted.contains("project-secret-rule"),
            "project policy must be omitted for an untrusted root: {restricted}"
        );
        assert!(!restricted.contains("project-claude-rule"), "{restricted}");

        let trusted = project_policy_in(root.path(), true, Some(home.path().to_path_buf()))
            .expect("project policy loads when trusted");
        assert!(trusted.contains("project-secret-rule"), "{trusted}");
    }

    #[test]
    fn an_untrusted_root_loads_no_project_agent_specs() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".memnoth/agents")).unwrap();
        std::fs::write(
            dir.path().join(".memnoth/agents/projonly.md"),
            "---\nname: projonly\ndescription: Project only agent\n---\nYou are projonly.\n",
        )
        .unwrap();

        let mut untrusted = test_context(dir.path());
        untrusted.trust_folder = false;
        // The test context homes the vault inside the workspace; a real
        // invocation's home is the per-machine ~/.memnoth, so point the
        // user layer at an empty directory distinct from the project.
        untrusted.home = dir.path().join("user-home");
        let names: Vec<String> = Toolbox::new(&untrusted)
            .delegate_set()
            .names()
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(names.iter().any(|name| name == "explore"), "{names:?}");
        assert!(
            !names.iter().any(|name| name == "projonly"),
            "project layer must not load for an untrusted root: {names:?}"
        );

        let trusted_ctx = test_context(dir.path());
        let trusted = Toolbox::new(&trusted_ctx);
        let names: Vec<String> = trusted
            .delegate_set()
            .names()
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(
            names.iter().any(|name| name == "projonly"),
            "a trusted root's project spec loads: {names:?}"
        );
    }

    #[test]
    fn a_cancelled_token_refuses_tool_calls_at_the_boundary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello\n").unwrap();
        let ctx = test_context(dir.path());
        let token = CancelToken::new();
        let clone = token.clone();
        let mut tools = Toolbox::new(&ctx).with_cancel_token(token);
        tools
            .call("read_file", &json!({"path": "a.txt"}))
            .expect("an un-cancelled token lets the call run");
        clone.cancel();
        let error = tools
            .call("read_file", &json!({"path": "a.txt"}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("cancelled"), "{error}");
    }

    #[test]
    fn cancelling_during_a_command_kills_it_instead_of_waiting_it_out() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = test_context(dir.path());
        struct CancelOnApprove(CancelToken);
        impl Approver for CancelOnApprove {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                self.0.cancel();
                true
            }
        }
        let token = CancelToken::new();
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(CancelOnApprove(token.clone())))
            .with_cancel_token(token)
            .with_mode(crate::mode::Mode::Ask, crate::mode::Autonomy::Ask);
        let command = if cfg!(windows) {
            "ping -n 30 127.0.0.1"
        } else {
            "sleep 30"
        };
        let started = std::time::Instant::now();
        let error = tools
            .call("run_command", &json!({ "command": command }))
            .unwrap_err()
            .to_string();
        assert!(error.contains("cancelled"), "{error}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "the watchdog killed the command instead of waiting out its 120s timeout"
        );
    }

    #[test]
    fn scoped_prefixes_need_a_word_boundary_and_path_globs_see_normalized_paths() {
        assert!(command_prefix_matches("git diff", "git diff HEAD"));
        assert!(command_prefix_matches("git diff", "git diff"));
        assert!(!command_prefix_matches("git diff", "git diffx"));
        assert!(!command_prefix_matches("git diff", "git status"));
        assert!(command_has_shell_metachars("git diff; rm -rf /"));
        assert!(command_has_shell_metachars("echo $(whoami)"));
        assert!(!command_has_shell_metachars("cargo test -p app"));
        assert_eq!(normalize_scoped_path("src/sub/../a.rs"), "src/a.rs");
        assert_eq!(normalize_scoped_path("./src//a.rs"), "src/a.rs");
        assert_eq!(normalize_scoped_path("a/b/../../c.rs"), "c.rs");
        assert_eq!(
            normalize_scoped_path("src/../../etc/passwd"),
            "../etc/passwd"
        );
        assert_eq!(normalize_scoped_path("../x.rs"), "../x.rs");
        assert_eq!(normalize_scoped_path("src\\a.rs"), "src/a.rs");
    }

    #[test]
    fn a_scoped_child_cannot_smuggle_metachars_or_escape_its_glob() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src/sub")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "fn a() {}\n").unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut toolbox = Toolbox::new(&ctx).with_approver(Box::new(Approve));
        let mut child = ChildTools {
            inner: &mut toolbox,
            run_id: "run-scope".into(),
            name: "scoped".into(),
            task: "check the diff".into(),
            allowed: vec!["run_command".into(), "read_file".into()],
            patterns: vec![
                ToolPattern::Scoped {
                    name: "run_command".into(),
                    spec: memnoth_agent::spec::ScopeSpec::CommandPrefix("git diff".into()),
                },
                ToolPattern::Scoped {
                    name: "read_file".into(),
                    spec: memnoth_agent::spec::ScopeSpec::Glob("src/**".into()),
                },
            ],
            disallowed: Vec::new(),
            mcp: Vec::new(),
            calls: 0,
            max_calls: 8,
            deadline: None,
            observer: None,
        };
        let smuggled = child
            .call(
                "run_command",
                &json!({ "command": "git diff HEAD; echo pwned" }),
            )
            .unwrap_err()
            .to_string();
        assert!(smuggled.contains("metacharacters"), "{smuggled}");
        let glued = child
            .call("run_command", &json!({ "command": "git diffx --stat" }))
            .unwrap_err()
            .to_string();
        assert!(
            glued.contains("outside this subagent's granted scope"),
            "{glued}"
        );
        // `./` is normalized away before the glob sees the path.
        let read = child
            .call("read_file", &json!({ "path": "./src/a.rs" }))
            .unwrap();
        assert!(read.contains("fn a()"), "{read}");
        // A `..` that cancels inside the glob passes the scope check (it is
        // judged where it lands), but the inner resolver still refuses any
        // traversal spelling outright — defense in depth, never a read.
        let traversed = child
            .call("read_file", &json!({ "path": "src/sub/../a.rs" }))
            .unwrap_err()
            .to_string();
        assert!(traversed.contains(".."), "{traversed}");
        // `..` that escapes the glob does not match it any more.
        let escaped = child
            .call("read_file", &json!({ "path": "src/../../etc-passwd" }))
            .unwrap_err()
            .to_string();
        assert!(
            escaped.contains("outside this subagent's granted scope"),
            "{escaped}"
        );
    }

    #[test]
    fn plan_mode_accepts_only_canonical_plan_documents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Plan, crate::mode::Autonomy::Ask);
        // `.memnoth/plans/*.md` is a plan document too.
        tools
            .call(
                "edit_file",
                &json!({ "path": ".memnoth/plans/01-x.md", "old": "", "new": "# Plan\n" }),
            )
            .expect("the hidden plans directory is a plan location");
        assert!(ctx.root.join(".memnoth/plans/01-x.md").is_file());
        // A `..` spelling that lands back in plans is still not a plain
        // plan path: resolution refuses `..` outright.
        let escaped = tools
            .call(
                "edit_file",
                &json!({ "path": "plans/../a.txt", "old": "one", "new": "two" }),
            )
            .unwrap_err()
            .to_string();
        assert!(escaped.contains("Plan mode"), "{escaped}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "one\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn plan_mode_refuses_a_plan_path_that_symlinks_into_source() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("plans")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("src"), dir.path().join("plans/link")).unwrap();
        let ctx = test_context(dir.path());
        struct Approve;
        impl Approver for Approve {
            fn approve(&mut self, _request: &ApprovalRequest) -> bool {
                true
            }
        }
        let mut tools = Toolbox::new(&ctx)
            .with_approver(Box::new(Approve))
            .with_mode(crate::mode::Mode::Plan, crate::mode::Autonomy::Ask);
        let error = tools
            .call(
                "edit_file",
                &json!({ "path": "plans/link/evil.md", "old": "", "new": "evil\n" }),
            )
            .unwrap_err()
            .to_string();
        assert!(error.contains("Plan mode writes only"), "{error}");
        assert!(
            !dir.path().join("src/evil.md").exists(),
            "a symlinked plan path must not write into source"
        );
        assert!(
            tools.take_approvals().is_empty(),
            "refused before any approval"
        );
    }

    #[test]
    fn step_normalization_synthesizes_ids_drops_nameless_and_rewrites_the_echo() {
        let settings = super::tests::settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "q");
        let raw = |calls: Vec<Value>| json!({ "role": "assistant", "content": null, "tool_calls": calls });
        let step = Step {
            text: String::new(),
            calls: vec![
                Call {
                    id: "dup".into(),
                    name: "kg_search".into(),
                    input: json!({"q": 1}),
                    malformed: false,
                },
                Call {
                    id: "dup".into(),
                    name: "kg_search".into(),
                    input: json!({"q": 2}),
                    malformed: false,
                },
                Call {
                    id: String::new(),
                    name: "read_file".into(),
                    input: json!({"path": "a.rs"}),
                    malformed: false,
                },
                Call {
                    id: "nameless".into(),
                    name: String::new(),
                    input: json!({}),
                    malformed: false,
                },
            ],
            raw_content: raw(vec![
                json!({"id": "dup", "type": "function", "function": {"name": "kg_search", "arguments": "{\"q\":1}"}}),
                json!({"id": "dup", "type": "function", "function": {"name": "kg_search", "arguments": "{\"q\":2}"}}),
                json!({"id": "", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"a.rs\"}"}}),
                json!({"id": "nameless", "type": "function", "function": {"name": "", "arguments": "{}"}}),
            ]),
            truncated: false,
        };
        let step = conversation.normalize_step(step);
        assert_eq!(step.calls.len(), 3, "the nameless call is dropped");
        let ids: Vec<&str> = step.calls.iter().map(|call| call.id.as_str()).collect();
        assert_eq!(ids[0], "dup");
        assert_ne!(ids[1], "dup", "a duplicate id is re-synthesized: {ids:?}");
        assert!(!ids[2].is_empty(), "an empty id is synthesized: {ids:?}");
        let echo_ids: Vec<&str> = step.raw_content["tool_calls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["id"].as_str().unwrap())
            .collect();
        assert_eq!(echo_ids, ids, "the echo carries the normalized ids");

        // The seen set is per-turn: the same provider id next round is new.
        let again = conversation.normalize_step(Step {
            text: String::new(),
            calls: vec![Call {
                id: "dup".into(),
                name: "kg_search".into(),
                input: json!({"q": 3}),
                malformed: false,
            }],
            raw_content: raw(vec![json!({
                "id": "dup", "type": "function",
                "function": {"name": "kg_search", "arguments": "{\"q\":3}"}
            })]),
            truncated: false,
        });
        assert_ne!(
            again.calls[0].id, "dup",
            "a repeat id in a later round is synthesized"
        );

        // A truncated step loses every call, on the record and in the echo.
        let truncated = conversation.normalize_step(Step {
            text: "half".into(),
            calls: vec![Call {
                id: "t1".into(),
                name: "kg_search".into(),
                input: json!({"q": 1}),
                malformed: false,
            }],
            raw_content: raw(vec![json!({
                "id": "t1", "type": "function",
                "function": {"name": "kg_search", "arguments": "{\"q\":1}"}
            })]),
            truncated: true,
        });
        assert!(truncated.calls.is_empty());
        assert!(truncated.text == "half");
        assert_eq!(
            truncated.raw_content["tool_calls"]
                .as_array()
                .unwrap()
                .len(),
            0,
            "the echo cannot carry a call that will not be answered"
        );
    }

    #[test]
    fn absorb_flags_unparseable_arguments_and_coerces_non_objects() {
        let settings = super::tests::settings(Kind::OpenAi);
        let mut conversation = Conversation::new(&settings, Path::new("/ws"), &[], "q");
        let reply = |arguments: &str| {
            json!({
                "choices": [{
                    "finish_reason": "tool_calls",
                    "message": {
                        "content": null,
                        "tool_calls": [{
                            "id": "c1",
                            "function": { "name": "kg_search", "arguments": arguments }
                        }]
                    }
                }]
            })
        };
        let broken = conversation.absorb(&reply("{not json")).unwrap();
        assert!(
            broken.calls[0].malformed,
            "unparseable args are flagged, never _raw"
        );
        assert_eq!(broken.calls[0].input, json!({}));
        let listed = conversation.absorb(&reply("[1, 2]")).unwrap();
        assert!(!listed.calls[0].malformed);
        assert_eq!(listed.calls[0].input, json!({ "value": [1, 2] }));
    }

    #[test]
    fn anthropic_thinking_omits_sampling_and_openai_omits_empty_tools() {
        let mut anthropic = super::tests::settings(Kind::Anthropic);
        anthropic.model = "claude-opus-4-6".into();
        anthropic.temperature = Some(0.7);
        anthropic.top_p = Some(0.9);
        anthropic.reasoning_efforts = vec!["high".into()];
        anthropic.reasoning_effort = Some("high".into());
        let conversation = Conversation::new(&anthropic, Path::new("/ws"), &[], "q");
        let (body, _, _) = conversation.request();
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert!(body.get("temperature").is_none(), "{body}");
        assert!(body.get("top_p").is_none(), "{body}");
        let streamed = streaming_body(&body, &anthropic);
        assert!(streamed.get("temperature").is_none(), "{streamed}");
        assert!(streamed.get("top_p").is_none(), "{streamed}");

        let openai = super::tests::settings(Kind::OpenAi);
        let conversation = Conversation::new_with(
            &openai,
            Path::new("/ws"),
            &[],
            "q",
            &[],
            Some(&[] as &[String]),
            "",
            true,
            None,
        );
        let (body, _, _) = conversation.request();
        assert!(
            body.get("tools").is_none(),
            "no tools key when empty: {body}"
        );
        assert!(
            body.get("tool_choice").is_none(),
            "no tool_choice without tools: {body}"
        );
    }

    #[test]
    fn included_usage_has_no_invented_per_token_price() {
        assert!(builtin_price("opencode-go/gpt-4.1").is_none());
        assert!(builtin_price("OpenCode-Go/gpt-4.1").is_none());
        assert!(builtin_price("opencode-go/mistral-large-4-0").is_none());
        assert!(builtin_price("opencode-go/some-free").is_none());
        assert!(builtin_price("opencode/gpt-4.1").is_some());
        assert!(builtin_price("command-code/gpt-4.1-mini").is_some());
        let large = builtin_price("mistral-large-4-0").expect("Large 4 is priced");
        assert_eq!(large.input_per_mtok, 0.7);
        assert_eq!(large.output_per_mtok, 2.1);
        let small = builtin_price("mistral-small-latest").expect("Small is priced");
        assert_eq!(small.input_per_mtok, 0.15);
        assert_eq!(small.output_per_mtok, 0.6);
        // No source-backed rate recorded: stay unknown rather than guess.
        assert!(builtin_price("ministral-8b-latest").is_none());
    }

    #[test]
    fn command_code_zdr_is_opt_in_via_configured_headers_only() {
        // The existing `[provider.headers]` map is the opt-in mechanism: a
        // configured `x-cmd-zdr` passes through, and nothing is added by
        // default (no broad config schema, no invented value).
        let mut settings = super::tests::settings(Kind::OpenAi);
        settings.provider_name = Some("command-code".to_string());
        assert!(
            !request_headers(&settings, "session-42")
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("x-cmd-zdr")),
            "ZDR must not be sent unless the person opted in via headers"
        );
        settings.headers.insert("x-cmd-zdr".into(), "true".into());
        let headers = request_headers(&settings, "session-42");
        assert_eq!(
            headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("x-cmd-zdr"))
                .map(|(_, value)| value.as_str())
                .collect::<Vec<_>>(),
            vec!["true"]
        );
    }

    #[test]
    fn parallel_read_only_batch_returns_results_in_provider_order() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "alpha\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "beta\n").unwrap();
        let ctx = test_context(dir.path());
        let mut tools = Toolbox::new(&ctx);
        let read_a = json!({ "path": "a.txt" });
        let read_b = json!({ "path": "b.txt" });
        assert!(tools.can_parallel_call("read_file", &read_a));
        assert!(tools.can_parallel_call("read_file", &read_b));
        assert!(!tools.can_parallel_call("run_command", &json!({ "command": "echo hi" })));
        assert!(!tools.can_parallel_call("mcp_call", &json!({})));

        let batch = vec![
            ("read_file".to_string(), read_a),
            ("read_file".to_string(), read_b),
        ];
        let outputs = tools
            .call_parallel_batch(&batch)
            .expect("read-only batch runs in parallel");
        assert_eq!(outputs.len(), 2);
        assert!(
            outputs[0].as_ref().unwrap().contains("alpha"),
            "{:?}",
            outputs[0]
        );
        assert!(
            outputs[1].as_ref().unwrap().contains("beta"),
            "{:?}",
            outputs[1]
        );

        // A read-only delegate (explore) may parallelise once the graph exists;
        // without a graph it auto-indexes, which is a write and stays serial.
        let delegate = json!({ "name": "explore", "task": "find a symbol" });
        assert!(!tools.can_parallel_call("delegate", &delegate));
        std::fs::create_dir_all(ctx.graph_path.parent().unwrap()).unwrap();
        std::fs::write(&ctx.graph_path, b"graph placeholder").unwrap();
        assert!(tools.can_parallel_call("delegate", &delegate));
    }

    #[test]
    fn only_chat_completion_routes_are_offered_from_a_live_catalogue() {
        assert!(model_speaks_chat_completions(&json!({ "id": "x" })));
        assert!(model_speaks_chat_completions(
            &json!({ "supported_endpoints": ["chat/completions", "responses"] })
        ));
        assert!(!model_speaks_chat_completions(
            &json!({ "supported_endpoints": ["/messages"] })
        ));
        assert!(!model_speaks_chat_completions(
            &json!({ "supported_endpoints": ["generateContent"] })
        ));
        assert!(model_speaks_chat_completions(
            &json!({ "supported_endpoints": ["/v1/chat/completions"] })
        ));
        assert!(!model_speaks_chat_completions(
            &json!({ "supported_endpoints": ["openai/responses"] }),
        ));
        assert!(!model_speaks_chat_completions(
            &json!({ "supported_endpoints": [] })
        ));
        assert!(model_speaks_chat_completions(
            &json!({ "supported_endpoints": [{ "path": "/chat/completions" }] })
        ));
    }
}
