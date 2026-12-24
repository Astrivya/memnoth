//! Cloud commands: sync, profile, billing.

use anyhow::{Context, Result};
use serde_json::json;

use crate::cli::{
    BillingArgs, CloudArgs, CloudCommand, ProfileArgs, ProfileCommand, ProfileSetArgs,
    ProfileShowArgs, SyncArgs,
};
use crate::context::AppContext;
use crate::output::Outcome;
use memnoth_cloud_client::CloudClient;

/// Run the cloud command.
pub fn run(ctx: &AppContext, args: &CloudArgs) -> Result<Outcome> {
    match &args.action {
        CloudCommand::Sync(args) => sync(ctx, args),
        CloudCommand::Profile(args) => profile(ctx, args),
        CloudCommand::Billing(args) => billing(ctx, args),
        CloudCommand::Credits(args) => credits(ctx, args),
    }
}

/// JSON form of a credits response: every field the wire carried, not just the
/// headline balance. The text view stays compact; scripts get grants, ledger,
/// expiry window and totals.
fn credits_json(credits: &memnoth_cloud_client::CreditsResponse) -> serde_json::Value {
    serde_json::to_value(credits)
        .unwrap_or_else(|_| json!({ "balance_micros": credits.balance_micros }))
}

/// `mn cloud credits` — balance, grants and expiry.
fn credits(ctx: &AppContext, _args: &crate::cli::CreditsArgs) -> Result<Outcome> {
    let client = get_cloud_client(ctx)?;
    let credits = client.credits().context("Failed to fetch credits info")?;
    let data = credits_json(&credits);
    let text = format!(
        "Credits: ${:.4} USD\n",
        credits.balance_micros as f64 / 1_000_000.0
    );
    Ok(Outcome::new("cloud.credits", text, data))
}

/// Get authenticated cloud client.
/// The client every command that *requires* an account uses.
///
/// Same token sources as [`get_cloud_client`] — an exported key wins over the
/// stored one — but a machine with no credential is refused here rather than
/// answering 401 on the first request. A write command that cannot say "sign
/// in first" is a command that looks broken.
pub fn signed_in_client(_ctx: &AppContext) -> Result<CloudClient> {
    let mut client = CloudClient::from_env().context("Failed to create cloud client")?;

    let token = memnoth_auth::account_key_sync().ok_or_else(|| {
        // These verbs answer as `/projects` and friends inside the session, so
        // the sign-in they name has to be the one that exists where the person is.
        anyhow::anyhow!(
            "not signed in. Run `/login` in the session, `mn auth login` in a shell, \
                 or set MEMNOTH_API_KEY"
        )
    })?;

    client.set_auth_token(token);
    Ok(client)
}

fn get_cloud_client(_ctx: &AppContext) -> Result<CloudClient> {
    let mut client = CloudClient::from_env().context("Failed to create cloud client")?;

    // `account_key_sync` excludes hosted-MCP bearer tokens and ignores blank
    // environment overrides before falling back to the stored account key.
    if let Some(token) = memnoth_auth::account_key_sync() {
        client.set_auth_token(token);
    }

    Ok(client)
}

/// `mn cloud sync` — the same sync `mn sync` runs.
///
/// This used to build an empty batch and post it, so every run answered
/// "Synced 0 items to cloud" against a server that was never asked to do
/// anything. The collection, the privacy gate, the retry queue and the
/// heartbeat all live in [`crate::sync`]; delegating is what makes the number a
/// real number instead of a hard-coded zero.
pub fn sync(ctx: &AppContext, args: &SyncArgs) -> Result<Outcome> {
    crate::sync::run_sync(ctx, args)
}

/// `mn cloud profile` - manage cloud profile in config.toml
fn profile(ctx: &AppContext, args: &ProfileArgs) -> Result<Outcome> {
    match &args.action {
        ProfileCommand::Show(args) => profile_show(ctx, args),
        ProfileCommand::Set(args) => profile_set(ctx, args),
    }
}

/// `mn cloud profile show`
fn profile_show(ctx: &AppContext, _args: &ProfileShowArgs) -> Result<Outcome> {
    let config = &ctx.config;

    // `mcp_url` and `profile` are resolved the same way every other verb
    // resolves them, so this view never disagrees with `mcp add`.
    let mcp_url = ctx.mcp_url();
    let profile = ctx.profile();

    let data = json!({
        "mcp_url": mcp_url,
        "profile": profile,
        "vault": config.vault.as_deref(),
        "provider": config.provider.as_ref().map(|p| json!({
            "base_url": p.base_url,
            "model": p.model,
            "kind": p.kind,
        })),
    });

    let text = format!(
        "Cloud profile:\n  mcp_url: {}\n  profile: {}\n  vault: {}\n  provider: {}",
        mcp_url,
        profile,
        config.vault.as_deref().unwrap_or("default"),
        config
            .provider
            .as_ref()
            .map(|p| format!(
                "{} ({})",
                p.base_url.as_deref().unwrap_or("default endpoint"),
                p.model.as_deref().unwrap_or("default model")
            ))
            .unwrap_or_else(|| "not configured".to_string())
    );

    Ok(Outcome::new("cloud.profile.show", text, data))
}

/// `mn cloud profile set`
fn profile_set(ctx: &AppContext, args: &ProfileSetArgs) -> Result<Outcome> {
    let mut config = ctx.config.clone();

    match args.key.as_str() {
        "mcp_url" => config.mcp_url = Some(args.value.clone()),
        "profile" => config.profile = Some(args.value.clone()),
        "vault" => config.vault = Some(args.value.clone()),
        _ => {
            return Err(anyhow::anyhow!(
                "Unknown profile key: {}. Valid keys: mcp_url, profile, vault",
                args.key
            ));
        }
    }

    config
        .save(&ctx.config_path)
        .context("Failed to save config")?;

    let data = json!({
        "key": args.key,
        "value": args.value,
    });

    let text = format!("Set {} = {}", args.key, args.value);

    Ok(Outcome::new("cloud.profile.set", text, data))
}

/// `mn cloud billing` — the credit summary and the org it belongs to.
///
/// This view is `GET /credits` plus `GET /org` plus `GET /billing/entitlements`,
/// the reads the control plane actually serves.
fn billing(ctx: &AppContext, _args: &BillingArgs) -> Result<Outcome> {
    let client = get_cloud_client(ctx)?;

    let credits = client.credits().context("Failed to fetch credits info")?;
    // Live entitlement round-trip: what this org may do, per the resolver.
    let entitlements = client
        .entitlements()
        .ok()
        .map(|e| serde_json::to_value(&e).unwrap_or_default());
    // The org is context, not the subject: a failure to read it must not hide
    // the balance, which is what the command was asked for.
    let org = client.org().ok();

    let data = json!({
        "org": org.as_ref().map(|org| json!({
            "slug": org.slug,
            "name": org.name,
            "plan": org.plan,
        })),
        "entitlements": entitlements,
        "credits": credits_json(&credits),
    });

    let mut text = format!(
        "Billing:\n  Credits: ${:.4} USD",
        credits.balance_micros as f64 / 1_000_000.0
    );
    if let Some(org) = &org {
        text.push_str(&format!(
            "\n  Organization: {} (plan {})",
            org.name, org.plan
        ));
    }
    if credits.window_days > 0 {
        text.push_str(&format!(
            "\n  Spent (last {} days): ${:.4}",
            credits.window_days,
            credits.burned_micros as f64 / 1_000_000.0
        ));
    }
    if credits.expiring_micros > 0 {
        text.push_str(&format!(
            "\n  Expiring within {} days: ${:.4} across {} grant(s)",
            credits.expiry_warning_days,
            credits.expiring_micros as f64 / 1_000_000.0,
            credits.expiring_grants
        ));
    }

    Ok(Outcome::new("cloud.billing", text, data))
}

/// Render the compact cloud status line.
///
/// Pure: the caller decides what "configured" and "signed in" mean and passes
/// the two booleans in. Rust's `bool` formatting is lowercase, so the output is
/// exactly `cloud configured=<bool> signed_in=<bool>`.
pub fn render_cloud_status_text(configured: bool, signed_in: bool) -> String {
    format!("cloud configured={configured} signed_in={signed_in}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_text_reports_configured_and_signed_in() {
        assert_eq!(
            render_cloud_status_text(true, true),
            "cloud configured=true signed_in=true"
        );
    }

    #[test]
    fn status_text_reports_configured_but_signed_out() {
        assert_eq!(
            render_cloud_status_text(true, false),
            "cloud configured=true signed_in=false"
        );
    }

    #[test]
    fn status_text_reports_unconfigured_but_signed_in() {
        assert_eq!(
            render_cloud_status_text(false, true),
            "cloud configured=false signed_in=true"
        );
    }

    #[test]
    fn status_text_reports_unconfigured_and_signed_out() {
        assert_eq!(
            render_cloud_status_text(false, false),
            "cloud configured=false signed_in=false"
        );
    }

    #[test]
    fn credits_json_keeps_grants_and_ledger_beside_balance() {
        let credits: memnoth_cloud_client::CreditsResponse = serde_json::from_value(json!({
            "balance_micros": 1_250_000,
            "burned_micros": 200,
            "window_days": 30,
            "grants": [{ "id": "grant_1", "amount_micros": 1_250_000 }],
            "ledger": [{ "id": "entry_1", "kind": "debit", "amount_micros": -200 }]
        }))
        .expect("credits response");
        let data = credits_json(&credits);
        assert_eq!(data["balance_micros"], 1_250_000);
        assert_eq!(data["grants"][0]["id"], "grant_1");
        assert_eq!(data["ledger"][0]["kind"], "debit");
        assert!(data.get("expiring_micros").is_some());
    }
}
