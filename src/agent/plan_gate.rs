//! Deterministic plan-to-workspace verification for code-generation turns.
//!
//! A structured plan (`Goals / Core Functionalities`, `Assumptions / To-Confirm`,
//! `Expected File Structure`, `Checks / Verification`) is a contract, not
//! background prose. This module parses it, injects its constraints into the
//! provider turn, checks the generated workspace against it, and produces
//! actionable repair feedback for the bounded self-repair loop in
//! [`super::provider`].
//!
//! Everything here is deterministic and local: no model call and no network.
//! Verification runs only when the workspace actually carries a structured
//! plan, so ordinary chat turns are untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How many verify → diagnose → repair rounds a turn may spend on a plan.
pub const MAX_REPAIR_ATTEMPTS: usize = 3;

/// The structured requirements extracted from a plan document.
#[derive(Debug, Clone, Default)]
pub struct PlanContract {
    pub path: Option<PathBuf>,
    pub goals: Vec<String>,
    pub assumptions: Vec<String>,
    pub expected_files: Vec<String>,
    pub checks: Vec<String>,
}

impl PlanContract {
    /// Whether this document looks like a structured generation plan at all.
    pub fn is_actionable(&self) -> bool {
        !self.checks.is_empty()
            || !self.expected_files.is_empty()
            || (!self.goals.is_empty() && !self.assumptions.is_empty())
    }

    /// Open items in `Assumptions / To-Confirm` that still need a decision.
    pub fn unresolved_assumptions(&self) -> Vec<String> {
        self.assumptions
            .iter()
            .filter(|item| {
                let lower = item.to_ascii_lowercase();
                let marked_open = lower.contains("[ ]") || lower.contains("to-confirm");
                let undecided =
                    lower.contains(" vs ") || lower.contains(" vs.") || lower.contains(" or ");
                let settled = lower.contains("resolved")
                    || lower.contains("decided")
                    || lower.contains("chosen")
                    || lower.contains("[x]");
                (marked_open || undecided) && !settled
            })
            .cloned()
            .collect()
    }
}

/// One executed verification command and its outcome.
#[derive(Debug, Clone)]
pub struct CheckResult {
    pub command: String,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CheckResult {
    pub fn passed(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// Everything the generated workspace still owes the plan.
#[derive(Debug, Clone, Default)]
pub struct PlanVerification {
    pub missing_files: Vec<String>,
    pub unresolved_assumptions: Vec<String>,
    pub failed_checks: Vec<CheckResult>,
    pub ui_issues: Vec<String>,
    pub asset_issues: Vec<String>,
    pub theme_issues: Vec<String>,
    pub form_issues: Vec<String>,
}

impl PlanVerification {
    pub fn is_clean(&self) -> bool {
        self.missing_files.is_empty()
            && self.unresolved_assumptions.is_empty()
            && self.failed_checks.is_empty()
            && self.ui_issues.is_empty()
            && self.asset_issues.is_empty()
            && self.theme_issues.is_empty()
            && self.form_issues.is_empty()
    }

    /// One human- and model-readable line per outstanding criterion.
    pub fn findings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for item in &self.unresolved_assumptions {
            out.push(format!("unresolved assumption: {item}"));
        }
        for item in &self.missing_files {
            out.push(format!("missing planned file: {item}"));
        }
        for check in &self.failed_checks {
            let detail = if check.stderr.trim().is_empty() {
                check.stdout.trim()
            } else {
                check.stderr.trim()
            };
            out.push(format!(
                "failed check `{}` (exit {}): {}",
                check.command,
                check
                    .exit_code
                    .map_or("terminated".to_string(), |c| c.to_string()),
                truncate(detail, 1200)
            ));
        }
        for item in &self.ui_issues {
            out.push(format!("UI verification: {item}"));
        }
        for item in &self.asset_issues {
            out.push(format!("asset verification: {item}"));
        }
        for item in &self.theme_issues {
            out.push(format!("theme verification: {item}"));
        }
        for item in &self.form_issues {
            out.push(format!("form verification: {item}"));
        }
        out
    }
}

/// Parse a plan document into structured constraints.
pub fn parse_plan(text: &str) -> PlanContract {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Goals,
        Assumptions,
        Files,
        Checks,
        Other,
    }
    let mut section = Section::Other;
    let mut in_files_fence = false;
    let mut tree_lines: Vec<String> = Vec::new();
    let mut contract = PlanContract::default();

    for raw in text.lines() {
        let line = raw.trim();
        if let Some(heading) = line.strip_prefix('#') {
            let heading = heading.trim_start_matches('#').trim().to_ascii_lowercase();
            in_files_fence = false;
            section = if heading.contains("assumption") || heading.contains("to-confirm") {
                Section::Assumptions
            } else if heading.contains("expected file")
                || heading.contains("file structure")
                || heading.contains("file tree")
                || heading == "files"
            {
                Section::Files
            } else if heading.contains("check")
                || heading.contains("verification")
                || heading.contains("acceptance")
            {
                Section::Checks
            } else if heading.contains("goal")
                || heading.contains("core functionalit")
                || heading.contains("requirement")
            {
                Section::Goals
            } else {
                Section::Other
            };
            continue;
        }
        if line.starts_with("```") {
            if in_files_fence {
                for path in resolve_tree_paths(&tree_lines) {
                    push_unique(&mut contract.expected_files, path);
                }
                tree_lines.clear();
                in_files_fence = false;
            } else {
                in_files_fence = section == Section::Files;
            }
            continue;
        }
        match section {
            Section::Goals => {
                if let Some(item) = bullet_item(line) {
                    push_unique(&mut contract.goals, item);
                }
            }
            Section::Assumptions => {
                if let Some(item) = bullet_item(line) {
                    push_unique(&mut contract.assumptions, item);
                }
            }
            Section::Checks => {
                if let Some(item) = bullet_item(line) {
                    for command in extract_commands(&item) {
                        push_unique(&mut contract.checks, command);
                    }
                }
            }
            Section::Files => {
                if in_files_fence {
                    tree_lines.push(raw.to_string());
                } else if let Some(item) = bullet_item(line) {
                    for path in inline_paths(&item) {
                        push_unique(&mut contract.expected_files, path);
                    }
                }
            }
            Section::Other => {}
        }
    }
    if in_files_fence {
        for path in resolve_tree_paths(&tree_lines) {
            push_unique(&mut contract.expected_files, path);
        }
    }
    contract
}

/// Find and parse the structured plan in a workspace, if one exists.
pub fn contract_for(root: &Path) -> Option<PlanContract> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for name in ["website-plan.md", "PLAN.md", "plan.md"] {
        let path = root.join(name);
        if path.is_file() {
            candidates.push(path);
        }
    }
    for dir in [root.join("plans"), root.join(".memnoth/plans")] {
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md"))
                .collect();
            found.sort();
            candidates.extend(found.into_iter().take(20));
        }
    }
    candidates
        .into_iter()
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            let mut contract = parse_plan(&text);
            if contract.is_actionable() {
                contract.path = Some(path);
                Some(contract)
            } else {
                None
            }
        })
        .next()
}

/// Mandatory constraints for the provider turn, derived only from the plan.
pub fn constraints_prompt(contract: &PlanContract) -> String {
    let mut out = String::from(
        "Plan contract (mandatory): satisfy every requirement below before reporting completion.\n",
    );
    if !contract.goals.is_empty() {
        out.push_str("Goals / Core Functionalities:\n");
        for item in &contract.goals {
            out.push_str(&format!("- {item}\n"));
        }
    }
    let unresolved = contract.unresolved_assumptions();
    if !unresolved.is_empty() {
        out.push_str(
            "Unresolved Assumptions / To-Confirm (blocking): call ask_user with concrete options or record an explicit chosen default in the plan before generating dependent files.\n",
        );
        for item in &unresolved {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !contract.expected_files.is_empty() {
        out.push_str("Expected file structure (generation manifest — create every path or explicitly flag it missing/deferred):\n");
        for item in &contract.expected_files {
            out.push_str(&format!("- {item}\n"));
        }
    }
    if !contract.checks.is_empty() {
        out.push_str(
            "Verification checks (run after writing files; a failure is not completion):\n",
        );
        for item in &contract.checks {
            out.push_str(&format!("- {item}\n"));
        }
    }
    out.push_str(
        "Generated local asset references must exist or carry a fallback; forms must have a working submission path; theme utilities must exist in the theme configuration.",
    );
    out
}

/// Verify the workspace with the real command runner.
pub fn verify_workspace(root: &Path, contract: &PlanContract) -> PlanVerification {
    verify_workspace_with(root, contract, &run_check)
}

/// Verify the workspace with an injected command runner (for deterministic tests).
pub fn verify_workspace_with(
    root: &Path,
    contract: &PlanContract,
    run_check: &dyn Fn(&Path, &str) -> CheckResult,
) -> PlanVerification {
    let mut verification = PlanVerification {
        unresolved_assumptions: contract.unresolved_assumptions(),
        ..PlanVerification::default()
    };
    for path in &contract.expected_files {
        let clean = path.trim_start_matches("./").replace('\\', "/");
        if !root.join(&clean).exists() {
            push_unique(&mut verification.missing_files, clean);
        }
    }
    for command in &contract.checks {
        let result = run_check(root, command);
        if !result.passed() {
            verification.failed_checks.push(result);
        }
    }
    inspect_generated_sources(root, contract, &mut verification);
    verification
}

/// Feedback for one bounded repair round.
pub fn repair_prompt(contract: &PlanContract, verification: &PlanVerification) -> String {
    let mut out = format!(
        "Post-generation verification found {} unmet plan criteria. Repair them before answering:\n",
        verification.findings().len()
    );
    for (index, finding) in verification.findings().iter().enumerate() {
        out.push_str(&format!("{}. {finding}\n", index + 1));
    }
    out.push_str(
        "Fix the affected files, re-run the failing checks, and do not report completion until verification is clean. If an assumption is still unresolved, call ask_user or record the chosen default explicitly.",
    );
    let _ = contract;
    out
}

/// Only allow verification commands we can execute without a shell.
fn run_check(root: &Path, command: &str) -> CheckResult {
    let trimmed = command.trim();
    let mut parts = trimmed.split_whitespace();
    let program = parts.next().unwrap_or_default();
    let args: Vec<&str> = parts.collect();
    let allowed = match program {
        "npm" if args.len() == 2 && args[0] == "run" => {
            Some((npm_program(), vec![args[0], args[1]]))
        }
        "cargo" if matches!(args.first(), Some(&"check" | &"test" | &"clippy" | &"fmt")) => {
            Some(("cargo".to_string(), args))
        }
        "pytest" => Some(("pytest".to_string(), args)),
        "go" if args.first() == Some(&"test") => Some(("go".to_string(), args)),
        _ => None,
    };
    let Some((program, args)) = allowed else {
        return CheckResult {
            command: trimmed.to_string(),
            exit_code: None,
            stdout: String::new(),
            stderr: format!("unsupported verification command: {trimmed}"),
        };
    };
    match Command::new(program).args(args).current_dir(root).output() {
        Ok(output) => CheckResult {
            command: trimmed.to_string(),
            exit_code: Some(output.status.code().unwrap_or(-1)),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => CheckResult {
            command: trimmed.to_string(),
            exit_code: None,
            stdout: String::new(),
            stderr: error.to_string(),
        },
    }
}

fn npm_program() -> String {
    if cfg!(windows) {
        "npm.cmd".to_string()
    } else {
        "npm".to_string()
    }
}

fn inspect_generated_sources(root: &Path, contract: &PlanContract, out: &mut PlanVerification) {
    let mut sources: Vec<PathBuf> = Vec::new();
    collect_sources(root, &mut sources, 0);
    let joined = || {
        sources
            .iter()
            .filter_map(|path| {
                fs::read_to_string(path)
                    .ok()
                    .map(|text| (path.clone(), text))
            })
            .collect::<Vec<_>>()
    };
    let contents = joined();
    let goals = contract.goals.join(" ").to_ascii_lowercase();
    let wants_form = goals.contains("form") || goals.contains("contact");
    let wants_lightbox = goals.contains("lightbox") || goals.contains("gallery");

    let flat_tokens = flat_tailwind_tokens(root);
    for (path, text) in &contents {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        for img in text.split("<img").skip(1) {
            let tag = img.split('>').next().unwrap_or_default();
            if !tag.contains("onError") {
                push_unique(
                    &mut out.asset_issues,
                    format!("{rel}: <img> has no onError fallback"),
                );
            }
            if !(tag.contains("width=")
                || tag.contains("height=")
                || tag.contains("aspect-")
                || tag.contains("cls-0"))
            {
                push_unique(
                    &mut out.asset_issues,
                    format!("{rel}: <img> has no explicit dimensions"),
                );
            }
            if let Some(src) = quoted_attr(tag, "src")
                && let Some(local) = src.strip_prefix('/')
                && !local.is_empty()
                && !root.join("public").join(local).exists()
                && !tag.contains("onError")
            {
                push_unique(
                    &mut out.asset_issues,
                    format!(
                        "{rel}: local asset `{src}` does not exist under public/ and has no fallback"
                    ),
                );
            }
        }
        for (token, hex) in &flat_tokens {
            for shade in [
                "50", "100", "200", "300", "400", "500", "600", "700", "800", "900", "950",
            ] {
                let utility = format!("{token}-{shade}");
                if text
                    .to_ascii_lowercase()
                    .contains(&utility.to_ascii_lowercase())
                {
                    push_unique(
                        &mut out.theme_issues,
                        format!(
                            "{rel}: uses `{utility}` but tailwind.config defines `{token}` as flat hex `{hex}`"
                        ),
                    );
                }
            }
        }
        if wants_form && text.contains("<form") {
            let form = text
                .split("<form")
                .skip(1)
                .collect::<Vec<_>>()
                .join("<form");
            let noop = form.contains("preventDefault()")
                && !(form.contains("fetch(")
                    || form.contains("emailjs")
                    || form.contains("formspree")
                    || form.contains("action=")
                    || form.contains("mailto:"));
            let no_handler = !form.contains("onSubmit") && !form.contains("action=");
            if noop || no_handler {
                push_unique(
                    &mut out.form_issues,
                    format!(
                        "{rel}: form has a no-op submit handler; implement the planned backend-free integration or an explicit documented stub"
                    ),
                );
            }
        }
    }
    if wants_lightbox {
        let has_handler = contents.iter().any(|(_, text)| text.contains("onClick"));
        let has_modal = contents.iter().any(|(_, text)| {
            text.to_ascii_lowercase().contains("lightbox")
                || text.contains("<dialog")
                || text.to_ascii_lowercase().contains("modal")
        });
        let has_caption = contents
            .iter()
            .any(|(_, text)| text.contains("caption") || text.contains("alt="));
        if !has_handler {
            out.ui_issues
                .push("planned lightbox/gallery has no onClick handler".to_string());
        }
        if !has_modal {
            out.ui_issues
                .push("planned lightbox/gallery has no lightbox modal element".to_string());
        }
        if !has_caption {
            out.ui_issues
                .push("planned lightbox/gallery has no captions or alt text".to_string());
        }
    }
}

fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 || out.len() >= 2000 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if matches!(
            name.as_str(),
            "node_modules" | ".git" | ".memnoth" | "target" | "dist" | ".next" | "build"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_sources(&path, out, depth + 1);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("tsx" | "jsx" | "ts" | "js" | "html" | "css")
        ) {
            out.push(path);
        }
    }
}

fn flat_tailwind_tokens(root: &Path) -> Vec<(String, String)> {
    let mut tokens = Vec::new();
    for name in [
        "tailwind.config.ts",
        "tailwind.config.js",
        "tailwind.config.mjs",
    ] {
        let path = root.join(name);
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] != b'"' && bytes[i] != b'\'' {
                i += 1;
                continue;
            }
            let quote = bytes[i];
            let vstart = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let value = &text[vstart..i.min(bytes.len())];
            if !value.starts_with('#') {
                i += 1;
                continue;
            }
            let before = text[..vstart - 1].trim_end();
            let Some(before_colon) = before.strip_suffix(':') else {
                i += 1;
                continue;
            };
            let key = before_colon
                .trim_end()
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .next()
                .unwrap_or_default();
            if !key.is_empty() {
                tokens.push((key.to_string(), value.to_string()));
            }
            i += 1;
        }
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

fn quoted_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let index = tag.find(&needle)? + needle.len();
    let rest = tag[index..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let end = rest[1..].find(quote)? + 1;
    Some(rest[1..end].to_string())
}

fn truncate(text: &str, max: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if out.len() + ch.len_utf8() > max {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn bullet_item(line: &str) -> Option<String> {
    let stripped = line.trim_start();
    let item = stripped
        .strip_prefix("- [ ] ")
        .or_else(|| stripped.strip_prefix("- [x] "))
        .or_else(|| stripped.strip_prefix("- "))
        .or_else(|| stripped.strip_prefix("* "))
        .or_else(|| {
            stripped
                .split_once('.')
                .filter(|(num, _)| !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()))
                .map(|(_, rest)| rest.trim_start())
        })?;
    let item = item.trim();
    if item.is_empty() {
        None
    } else {
        Some(item.to_string())
    }
}

fn extract_commands(item: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = item;
    while let Some(start) = rest.find('`') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('`') else {
            break;
        };
        let candidate = after[..end].trim();
        if looks_like_command(candidate) {
            out.push(candidate.to_string());
        }
        rest = &after[end + 1..];
    }
    if out.is_empty() && looks_like_command(item) {
        out.push(item.to_string());
    }
    out
}

fn looks_like_command(text: &str) -> bool {
    matches!(
        text.split_whitespace().next().unwrap_or_default(),
        "npm" | "cargo" | "pytest" | "go"
    )
}

fn resolve_tree_paths(lines: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, String)> = Vec::new();
    for raw in lines {
        let indent = raw
            .chars()
            .take_while(|c| matches!(c, '│' | '├' | '└' | '─' | ' ' | '\t'))
            .count();
        let cleaned = raw
            .trim_start_matches(['│', '├', '└', '─', ' ', '\t'])
            .trim();
        let cleaned = cleaned.split("  #").next().unwrap_or(cleaned).trim();
        let is_dir = cleaned.ends_with('/');
        let name = if is_dir {
            cleaned.trim_end_matches('/').trim().to_string()
        } else {
            match inline_paths(cleaned).into_iter().next() {
                Some(name) => name,
                None => continue,
            }
        };
        while stack.last().is_some_and(|(level, _)| *level >= indent) {
            stack.pop();
        }
        let path = match stack.last() {
            Some((_, parent)) => format!("{parent}/{name}"),
            None => name,
        };
        if is_dir {
            push_unique(&mut out, path.clone());
            stack.push((indent, path));
        } else {
            push_unique(&mut out, path);
        }
    }
    out
}

fn inline_paths(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut Vec<String>| {
        let candidate = token
            .trim_matches(|c: char| matches!(c, '`' | '"' | '\'' | ',' | ';' | '(' | ')' | '.'))
            .trim_end_matches('/');
        if looks_like_path(candidate) {
            out.push(candidate.replace('\\', "/"));
        }
        token.clear();
    };
    for ch in text.chars() {
        if ch.is_whitespace() || matches!(ch, ',' | ';' | '(' | ')') {
            flush(&mut token, &mut out);
        } else {
            token.push(ch);
        }
    }
    flush(&mut token, &mut out);
    out
}

fn looks_like_path(token: &str) -> bool {
    if token.is_empty() || token.starts_with("http://") || token.starts_with("https://") {
        return false;
    }
    let has_ext = token
        .rsplit('/')
        .next()
        .is_some_and(|name| name.contains('.'));
    (token.contains('/') || has_ext)
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | '@'))
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.contains(&value) {
        list.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"
# Website Plan

## Goals / Core Functionalities
- Contact form handling (backend-free: email-js or similar)
- Image gallery with lightbox
- Gallery images load without layout shift (use cls-0 or placeholder)

## Assumptions / To-Confirm
- [ ] Decision on contact-form service (EmailJS vs. Formspree vs. custom API)

## Expected File Structure
```
app/
  ├── contact.tsx
  └── gallery.tsx
components/
  └── GalleryGrid.tsx
lib/
  └── utils.ts
```

## Checks / Verification
- Run `npm run lint`
- Run `npm run build`
"#;

    #[test]
    fn parses_a_structured_plan_into_a_contract() {
        let contract = parse_plan(PLAN);
        assert_eq!(contract.goals.len(), 3);
        assert_eq!(
            contract.unresolved_assumptions(),
            vec!["Decision on contact-form service (EmailJS vs. Formspree vs. custom API)"]
        );
        assert!(
            contract
                .expected_files
                .contains(&"components/GalleryGrid.tsx".to_string())
        );
        assert!(
            contract
                .expected_files
                .contains(&"lib/utils.ts".to_string())
        );
        assert_eq!(contract.checks, vec!["npm run lint", "npm run build"]);
        let prompt = constraints_prompt(&contract);
        assert!(prompt.contains("ask_user"));
        assert!(prompt.contains("components/GalleryGrid.tsx"));
        assert!(prompt.contains("npm run build"));
    }

    #[test]
    fn verification_reports_missing_files_assumptions_and_failed_checks() {
        let dir = std::env::temp_dir().join(format!("mn-plan-gate-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let contract = parse_plan(PLAN);
        let verification = verify_workspace_with(&dir, &contract, &|_, command| CheckResult {
            command: command.to_string(),
            exit_code: Some(1),
            stdout: "error TS2322".to_string(),
            stderr: String::new(),
        });
        assert!(
            verification
                .missing_files
                .contains(&"lib/utils.ts".to_string())
        );
        assert_eq!(verification.unresolved_assumptions.len(), 1);
        assert_eq!(verification.failed_checks.len(), 2);
        assert!(verification.ui_issues.iter().any(|i| i.contains("onClick")));
        assert!(
            repair_prompt(&contract, &verification).contains("missing planned file: lib/utils.ts")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_workspace_passes_verification() {
        let dir = std::env::temp_dir().join(format!("mn-plan-gate-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("components")).unwrap();
        fs::create_dir_all(dir.join("lib")).unwrap();
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::create_dir_all(dir.join("public")).unwrap();
        fs::write(
            dir.join("tailwind.config.ts"),
            "export default { theme: { extend: { colors: { primary: \"#8B5A2B\" } } } }",
        )
        .unwrap();
        let gallery = "<div onClick={open}><img src=\"/placeholder-1.jpg\" onError={fallback} width={400} height={300} alt=\"one\" /><span className=\"caption\">one</span><div className=\"lightbox\" /></div>";
        fs::write(dir.join("app/gallery.tsx"), gallery).unwrap();
        fs::write(
            dir.join("components/GalleryGrid.tsx"),
            "export const GalleryGrid = () => null;",
        )
        .unwrap();
        fs::write(
            dir.join("lib/utils.ts"),
            "export const id = (x: string) => x;",
        )
        .unwrap();
        fs::write(
            dir.join("app/contact.tsx"),
            "<form onSubmit={async (e) => { e.preventDefault(); await fetch('/api/contact', { method: 'POST' }); }}><input /></form>",
        )
        .unwrap();
        fs::write(dir.join("public/placeholder-1.jpg"), "placeholder").unwrap();
        let contract = parse_plan(
            "## Goals / Core Functionalities\n- Image gallery with lightbox\n- Gallery images load without layout shift (use cls-0 or placeholder)\n\n## Expected File Structure\n```\napp/gallery.tsx\ncomponents/GalleryGrid.tsx\nlib/utils.ts\n```\n",
        );
        let verification = verify_workspace_with(&dir, &contract, &|_, command| CheckResult {
            command: command.to_string(),
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        });
        assert!(verification.is_clean(), "{:?}", verification.findings());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_broken_assets_noop_forms_and_undefined_shade_tokens() {
        let dir = std::env::temp_dir().join(format!("mn-plan-gate-ui-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::write(
            dir.join("tailwind.config.ts"),
            "export default { theme: { colors: { primary: \"#8B5A2B\" } } }",
        )
        .unwrap();
        fs::write(
            dir.join("app/contact.tsx"),
            "<form onSubmit={(e) => e.preventDefault()}><button className=\"focus:ring-primary-500\">Send</button></form><img src=\"/missing.png\" />",
        )
        .unwrap();
        let contract =
            parse_plan("## Goals / Core Functionalities\n- Contact form handling (backend-free)\n");
        let verification = verify_workspace_with(&dir, &contract, &|_, _| CheckResult {
            command: String::new(),
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        });
        assert!(
            verification
                .asset_issues
                .iter()
                .any(|i| i.contains("/missing.png"))
        );
        assert!(verification.form_issues.iter().any(|i| i.contains("no-op")));
        assert!(
            verification
                .theme_issues
                .iter()
                .any(|i| i.contains("primary-500"))
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn contract_for_ignores_plain_markdown() {
        let dir = std::env::temp_dir().join(format!("mn-plan-gate-plain-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("README.md"), "# Hello\nJust notes.\n").unwrap();
        assert!(contract_for(&dir).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
