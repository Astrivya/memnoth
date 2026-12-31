//! Design briefs: a project brief stored once and reused by plans, code
//! generation, the code graph and the model's standing context.
//!
//! The canonical copy lives in the project state directory
//! (`.memnoth/design-brief.md`) so `kg index` can index it without the vault,
//! and structured design beliefs are recorded in the temporal vault so the
//! provider's context and `vault_recall` / `vault_asof` can see them.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::json;

use crate::context::AppContext;

/// Human-readable brief file inside the project state directory.
pub fn brief_path(root: &Path) -> PathBuf {
    crate::context::project_state_dir(root).join("design-brief.md")
}

/// Save the brief in the project state directory so indexing and later
/// sessions can find it even without the vault.
pub fn save_brief_file(root: &Path, brief: &str) -> Result<PathBuf> {
    let path = brief_path(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    std::fs::write(&path, brief.trim().to_string() + "\n")
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// The project's stored brief, when one was saved.
pub fn stored_brief(root: &Path) -> Option<String> {
    std::fs::read_to_string(brief_path(root))
        .ok()
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Extract the structured design facts from a prose brief. Deterministic and
/// conservative: categories only appear when the brief mentions them.
pub fn brief_facts(brief: &str) -> Vec<String> {
    let brief = brief.trim();
    if brief.is_empty() {
        return Vec::new();
    }
    let lower = brief.to_ascii_lowercase();
    let sentences: Vec<&str> = brief
        .split(['.', ';', '\n'])
        .map(str::trim)
        .filter(|sentence| !sentence.is_empty())
        .collect();
    let mut facts = vec![format!("design brief: {brief}")];

    let hex: Vec<&str> = brief
        .split_whitespace()
        .map(|word| word.trim_matches(|ch: char| !ch.is_ascii_alphanumeric() && ch != '#'))
        .filter(|word| {
            word.starts_with('#')
                && (4..=9).contains(&word.len())
                && word[1..].chars().all(|ch| ch.is_ascii_hexdigit())
        })
        .collect();
    if !hex.is_empty() {
        facts.push(format!("brand colors: {}", hex.join(", ")));
    } else if lower.contains("color") || lower.contains("colour") || lower.contains("palette") {
        let relevant: Vec<&str> = sentences
            .iter()
            .copied()
            .filter(|sentence| {
                let s = sentence.to_ascii_lowercase();
                s.contains("color")
                    || s.contains("colour")
                    || s.contains("palette")
                    || s.contains("black")
                    || s.contains("green")
                    || s.contains("red")
            })
            .collect();
        if !relevant.is_empty() {
            facts.push(format!("brand colors: {}", relevant.join("; ")));
        }
    }
    if lower.contains("font")
        || lower.contains("typography")
        || lower.contains("typeface")
        || lower.contains("heading")
    {
        let relevant: Vec<&str> = sentences
            .iter()
            .copied()
            .filter(|sentence| {
                let s = sentence.to_ascii_lowercase();
                s.contains("font")
                    || s.contains("typography")
                    || s.contains("typeface")
                    || s.contains("heading")
            })
            .collect();
        if !relevant.is_empty() {
            facts.push(format!("typography: {}", relevant.join("; ")));
        }
    }
    if lower.contains("seo")
        || lower.contains("meta title")
        || lower.contains("metadata")
        || lower.contains("search engine")
    {
        let relevant: Vec<&str> = sentences
            .iter()
            .copied()
            .filter(|sentence| {
                let s = sentence.to_ascii_lowercase();
                s.contains("seo")
                    || s.contains("metadata")
                    || s.contains("meta")
                    || s.contains("search engine")
            })
            .collect();
        if !relevant.is_empty() {
            facts.push(format!("seo metadata: {}", relevant.join("; ")));
        }
    }
    facts
}

/// Persist the brief as vault decisions and update the project brief file.
/// Returns the facts recorded.
pub fn store(ctx: &AppContext, brief: &str) -> Result<Vec<String>, String> {
    let brief = brief.trim();
    if brief.is_empty() {
        return Err("the design brief is empty".to_string());
    }
    save_brief_file(&ctx.root, brief).map_err(|error| format!("{error:#}"))?;
    let engine = ctx
        .open_vault()
        .map_err(|error| format!("cannot open vault to store the brief: {error:#}"))?;
    let now = memnoth_engine::now_ms();
    let facts = brief_facts(brief);
    let existing = engine
        .find_entities_by_name("design-brief", now)
        .map_err(|error| format!("cannot read vault: {error}"))?
        .into_iter()
        .next();
    let entity_id = match existing {
        Some(entity) => entity.id,
        None => engine
            .add_entity_full(
                memnoth_engine::EntityKind::Decision,
                "design-brief",
                Some(&facts[0]),
                0.95,
                now,
                None,
                "{}",
            )
            .map_err(|error| format!("cannot create design-brief entity: {error}"))?,
    };
    let provenance = json!({
        "agent": "design-brief",
        "source": "design brief",
        "reason": "captured by plan generate / kg index --brief",
    })
    .to_string();
    for fact in &facts {
        engine
            .ingest_observation_attributed(
                entity_id,
                fact,
                "decision",
                0.95,
                now,
                &provenance,
                Some(now),
            )
            .map_err(|error| format!("cannot record design belief: {error}"))?;
    }
    Ok(facts)
}

/// Standing context block for model turns: current design brief beliefs from
/// the vault, or an empty string when the project has none.
pub fn prompt_block_for_vault(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let engine = memnoth_engine::open_vault(path).ok()?;
    let mut statement = engine
        .connection()
        .prepare(
            "SELECT e.name, o.content FROM observations o
             JOIN entities e ON e.id = o.entity_id
             WHERE o.valid_to IS NULL AND e.valid_to IS NULL
             ORDER BY o.valid_from DESC, o.id DESC LIMIT 80",
        )
        .ok()?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .ok()?;
    let mut lines: Vec<String> = Vec::new();
    for row in rows.flatten() {
        let (name, content) = row;
        let lower_name = name.to_ascii_lowercase();
        let lower_content = content.to_ascii_lowercase();
        let is_design = lower_name.contains("design")
            || lower_content.starts_with("design brief:")
            || lower_content.starts_with("brand colors:")
            || lower_content.starts_with("typography:")
            || lower_content.starts_with("seo metadata:");
        if is_design && !lines.iter().any(|line| line.ends_with(&content)) {
            lines.push(format!("- {name}: {}", content.trim()));
        }
        if lines.len() >= 10 {
            break;
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "Design brief beliefs from the vault (follow these for code generation and review):\n{}",
        lines.join("\n")
    ))
}

/// Resolve the vault the same way the provider context does.
pub fn default_prompt_block() -> Option<String> {
    let state = std::env::var_os("MEMNOTH_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".memnoth")))?;
    let path = std::env::var_os("MEMNOTH_VAULT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            memnoth_engine::vault_path(&state, memnoth_engine::DEFAULT_NAMESPACE)
                .unwrap_or_else(|_| state.join("vault.db"))
        });
    prompt_block_for_vault(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_facts_separate_colors_typography_and_seo() {
        let facts = brief_facts(
            "Bold portfolio with black/green/red palette and #123abc accents. Use Inter typography. Add SEO metadata for every page.",
        );
        assert!(facts.iter().any(|fact| fact.starts_with("brand colors:")));
        assert!(facts.iter().any(|fact| fact.contains("#123abc")));
        assert!(facts.iter().any(|fact| fact.starts_with("typography:")));
        assert!(facts.iter().any(|fact| fact.starts_with("seo metadata:")));
    }

    #[test]
    fn brief_file_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        save_brief_file(dir.path(), "bold colors").unwrap();
        assert_eq!(stored_brief(dir.path()).as_deref(), Some("bold colors"));
    }

    #[test]
    fn stored_brief_is_recorded_in_vault_and_injected_into_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join(".memnoth");
        let ctx = AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: true,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".into(),
            graph_path: home.join("graph.db"),
            sessions_dir: dir.path().join("sessions"),
            config_path: dir.path().join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        store(
            &ctx,
            "Bold palette #22c55e. Use Inter typography. Add SEO metadata.",
        )
        .unwrap();
        let prompt = prompt_block_for_vault(&ctx.vault_path).expect("design prompt present");
        assert!(prompt.contains("design brief"), "{prompt}");
        assert!(prompt.contains("brand colors"), "{prompt}");
    }
}
