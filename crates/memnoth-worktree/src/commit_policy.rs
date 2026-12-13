//! Clean commit policy: remove AI attribution, keep human trailers, advise on
//! Conventional Commits.
//!
//! The rule this module implements is deliberately narrow: a commit message is
//! the change and why it was made, so an AI tool, model or vendor name is
//! removed from the subject, body and trailer block alike. Human co-authors,
//! DCO sign-offs (`Signed-off-by`), reviews, issue references and every other
//! legitimate trailer survive untouched.
//!
//! [`sanitize_message`] is pure: it never reads the environment, never runs
//! Git, and never touches author or committer identity. The caller owns the
//! file and decides whether a removal blocks a commit; by default it does not.
//!
//! Conventional Commits are *classified*, not rewritten. The verdict is
//! advisory because merge commits, reverts, fixups and a person's own wording
//! are all legitimate and must never fail a commit.

/// One line removed from the message, kept so the caller can report it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedAttribution {
    /// The line as it appeared, with trailing whitespace trimmed.
    pub line: String,
    /// Why the line was removed, for an audit log or a hook's stderr.
    pub reason: &'static str,
}

/// The result of checking the subject against Conventional Commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConventionalVerdict {
    /// The subject is `type(scope)!: description` with a known type.
    Conforming,
    /// The subject is a form that is exempt by convention (merge, revert,
    /// fixup, squash).
    Exempt(&'static str),
    /// The subject does not follow Conventional Commits, but this is advisory.
    NonConforming {
        /// The subject that was checked, so the caller can quote it.
        subject: String,
    },
}

impl ConventionalVerdict {
    /// A sentence to print when the verdict is worth mentioning, or `None`.
    ///
    /// Exempt and conforming subjects say nothing: a hook that congratulates
    /// every commit is noise.
    pub fn advisory(&self) -> Option<String> {
        match self {
            Self::NonConforming { subject } => Some(format!(
                "commit subject is not Conventional Commits (advisory): {subject:?}"
            )),
            Self::Conforming | Self::Exempt(_) => None,
        }
    }

    /// A stable machine-readable spelling for JSON output.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Conforming => "conforming",
            Self::Exempt(_) => "exempt",
            Self::NonConforming { .. } => "non_conforming",
        }
    }
}

/// A sanitized commit message and what was removed to produce it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanitized {
    /// The cleaned message, ending in a single newline unless it is empty.
    pub message: String,
    /// Lines removed because they attributed the commit to an AI tool.
    pub removed: Vec<RemovedAttribution>,
    /// The advisory Conventional Commits verdict for the cleaned subject.
    pub conventional: ConventionalVerdict,
}

impl Sanitized {
    /// Whether the message differs from its input.
    pub fn changed(&self) -> bool {
        !self.removed.is_empty()
    }
}

/// Trailer tokens that may carry an author attribution. These are only
/// removed when their *value* names an AI tool, model or vendor.
const ATTRIBUTION_TOKENS: &[&str] = &[
    "co-authored-by",
    "co-developed-by",
    "generated-by",
    "assisted-by",
    "authored-by",
    "written-by",
];

/// Product and vendor names strong enough to identify an AI co-author in a
/// trailer value.
///
/// Bare human first names are deliberately absent. `Co-authored-by: Devin
/// Smith` and `Co-authored-by: Claude Martin` are real people, and removing
/// them would violate the rule this module exists to protect: attribute the
/// work to the human who did it. Vendor domains are matched separately so a
/// bare `Claude <noreply@anthropic.com>` is still caught.
const AI_TRAILER_MARKERS: &[&str] = &[
    "anthropic",
    "claude code",
    "claude ai",
    "claude assistant",
    "openai",
    "chatgpt",
    "gpt-",
    "github copilot",
    "copilot",
    "gemini",
    "codex",
    "codebuff",
    "cursor",
    "windsurf",
    "aider",
    "devin ai",
    "cognition",
    "memnoth",
    "tabnine",
    "codeium",
    "sourcegraph cody",
    "amazon q",
    "jetbrains ai",
    "replit ai",
    "continue.dev",
    "deepseek",
    "qwen",
    "mistral",
    "llama",
    "grok",
    "perplexity",
];

/// Mail domains that belong to AI vendors. A trailer value naming one is an
/// AI attribution even when the display name is a person-like word.
const AI_VENDOR_DOMAINS: &[&str] = &[
    "@anthropic.com",
    "@openai.com",
    "@cognition.ai",
    "@codeium.com",
    "@tabnine.com",
    "@sourcegraph.com",
    "@cursor.com",
    "@windsurf.com",
    "@aider.chat",
    "@codebuff.com",
    "@devin.ai",
    "@memnoth.ai",
];

/// Substrings that identify an AI attribution in a signature line.
///
/// This list is broader than [`AI_TRAILER_MARKERS`] on purpose: a line such as
/// `Written by Claude` makes the attribution explicit, while the same word in
/// a trailer may be a person's name.
const AI_SIGNATURE_MARKERS: &[&str] = &[
    "anthropic",
    "claude",
    "devin",
    "openai",
    "chatgpt",
    "gpt-",
    "copilot",
    "gemini",
    "codex",
    "windsurf",
    "aider",
    "codebuff",
    "memnoth",
    "large language model",
    "llm",
    "ai assistant",
    "ai agent",
    "ai-agent",
    "ai-assisted",
    "ai assisted",
    "generated by ai",
    "ai-generated",
];

/// Commit types accepted by Conventional Commits, including the set this
/// repository documents in `CONTRIBUTING.md`.
const CONVENTIONAL_TYPES: &[&str] = &[
    "build", "chore", "ci", "docs", "feat", "fix", "perf", "refactor", "revert", "style", "test",
];

/// Sanitize a commit message.
///
/// Removes AI attribution anywhere in the message: attribution trailers whose
/// value names an AI tool, bot signature lines (`🤖 Generated with …`), and
/// "generated by AI" style signatures. Human `Co-authored-by`, `Signed-off-by`
/// and all other trailers are kept. Trailing blank lines are collapsed so the
/// message ends at its own last line, and the result is idempotent.
///
/// The Conventional Commits verdict is advisory; this function never rewrites
/// the subject.
pub fn sanitize_message(raw: &str) -> Sanitized {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut kept: Vec<String> = Vec::new();
    let mut removed: Vec<RemovedAttribution> = Vec::new();

    for line in normalized.split('\n') {
        let line = line.trim_end();
        if line.trim().is_empty() {
            kept.push(String::new());
            continue;
        }
        if let Some(reason) = attribution_reason(line) {
            removed.push(RemovedAttribution {
                line: line.trim().to_string(),
                reason,
            });
            continue;
        }
        kept.push(line.to_string());
    }

    // A commit message ends at its own last line: no trailing blank lines, no
    // appended block.
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }

    let mut message = kept.join("\n");
    if !message.is_empty() {
        message.push('\n');
    }

    let subject = kept
        .iter()
        .find(|line| !line.trim().is_empty())
        .map(String::as_str)
        .unwrap_or("");

    Sanitized {
        message,
        removed,
        conventional: classify_subject(subject),
    }
}

/// Classify a subject against Conventional Commits.
///
/// `Merge …`, `Revert "…"`, `fixup! …` and `squash! …` are exempt. Everything
/// else must be `type(scope)!: description` with a known type and a non-empty
/// description. The verdict is advisory by design.
pub fn classify_subject(subject: &str) -> ConventionalVerdict {
    let subject = subject.trim();
    if subject.is_empty() {
        return ConventionalVerdict::NonConforming {
            subject: subject.to_string(),
        };
    }

    for (prefix, kind) in [
        ("Merge ", "merge commit"),
        ("Revert \"", "revert commit"),
        ("fixup! ", "fixup commit"),
        ("squash! ", "squash commit"),
    ] {
        if subject.starts_with(prefix) {
            return ConventionalVerdict::Exempt(kind);
        }
    }

    let Some((head, description)) = subject.split_once(':') else {
        return ConventionalVerdict::NonConforming {
            subject: subject.to_string(),
        };
    };
    if description.trim().is_empty() {
        return ConventionalVerdict::NonConforming {
            subject: subject.to_string(),
        };
    }

    let mut head = head.trim();
    if let Some(stripped) = head.strip_suffix('!') {
        head = stripped.trim_end();
    }

    let kind = match head.split_once('(') {
        Some((kind, scope)) => {
            let Some(scope) = scope.strip_suffix(')') else {
                return ConventionalVerdict::NonConforming {
                    subject: subject.to_string(),
                };
            };
            if scope.trim().is_empty() {
                return ConventionalVerdict::NonConforming {
                    subject: subject.to_string(),
                };
            }
            kind
        }
        None => head,
    };

    if CONVENTIONAL_TYPES.contains(&kind.trim().to_ascii_lowercase().as_str()) {
        ConventionalVerdict::Conforming
    } else {
        ConventionalVerdict::NonConforming {
            subject: subject.to_string(),
        }
    }
}

/// Whether a single line attributes the commit to an AI tool or model.
///
/// Public so a shell wrapper or a future tool boundary can reuse the same
/// rules instead of growing a second, drifting list.
pub fn is_ai_attribution(line: &str) -> bool {
    attribution_reason(line).is_some()
}

fn attribution_reason(line: &str) -> Option<&'static str> {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();

    if let Some((token, value)) = split_trailer(trimmed)
        && ATTRIBUTION_TOKENS.contains(&token.to_ascii_lowercase().as_str())
        && is_ai_trailer_value(value)
    {
        return Some("AI attribution trailer");
    }

    if trimmed.starts_with('\u{1F916}') {
        return Some("bot signature");
    }

    if lower.contains("noreply@anthropic.com") || lower.contains("noreply@openai.com") {
        return Some("AI vendor email");
    }

    if lower.contains("generated by ai")
        || lower.contains("ai-generated")
        || lower.contains("ai-assisted")
        || lower.contains("ai assisted")
    {
        return Some("AI signature");
    }

    if (lower.contains("generated with")
        || lower.contains("made with")
        || lower.contains("written by"))
        && contains_signature_marker(&lower)
    {
        return Some("AI signature");
    }

    if lower.starts_with("this commit was generated") {
        return Some("AI signature");
    }

    None
}

/// Split a line into `Token: value` when it looks like a Git trailer.
///
/// The token must be a single identifier-like word, which keeps prose such as
/// `Note: generated by AI` out of trailer handling while still letting the
/// signature checks below catch it.
fn split_trailer(line: &str) -> Option<(&str, &str)> {
    let (token, value) = line.split_once(':')?;
    let token = token.trim();
    if token.is_empty() || token.len() > 40 {
        return None;
    }
    if !token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    Some((token, value.trim()))
}

/// Whether a trailer value names an AI vendor, by domain or product name.
fn is_ai_trailer_value(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    AI_VENDOR_DOMAINS
        .iter()
        .any(|domain| lower.contains(domain))
        || AI_TRAILER_MARKERS
            .iter()
            .any(|marker| lower.contains(marker))
}

fn contains_signature_marker(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    AI_SIGNATURE_MARKERS
        .iter()
        .any(|marker| lower.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_ai_coauthor_trailer() {
        let raw = "feat(policy): add the sanitizer\n\nBody stays here.\n\nCo-Authored-By: Claude <noreply@anthropic.com>\n";
        let out = sanitize_message(raw);
        assert_eq!(
            out.message,
            "feat(policy): add the sanitizer\n\nBody stays here.\n"
        );
        assert_eq!(out.removed.len(), 1);
        assert_eq!(out.removed[0].reason, "AI attribution trailer");
    }

    #[test]
    fn removes_generated_with_signature() {
        let raw = "fix(update): verify the archive\n\n🤖 Generated with [Claude Code](https://claude.ai/code)\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, "fix(update): verify the archive\n");
        assert_eq!(out.removed.len(), 1);
    }

    #[test]
    fn keeps_human_coauthor_and_dco_signoff() {
        let raw = "feat(kg): resolve cross-file references\n\nCo-authored-by: Grace Hopper <grace@example.com>\nSigned-off-by: Ada Human <ada@example.com>\nReviewed-by: Alan Turing <alan@example.com>\nFixes: #42\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, raw);
        assert!(out.removed.is_empty());
    }

    #[test]
    fn keeps_body_prose_that_mentions_a_vendor() {
        let raw =
            "docs(providers): compare transport adapters\n\nThe OpenAI adapter retries on 429.\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, raw);
        assert!(out.removed.is_empty());
    }

    #[test]
    fn removes_vendor_email_and_generated_by_ai() {
        let raw = "chore: tidy\n\nGenerated by AI.\nCo-authored-by: assistant <bot@openai.com>\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, "chore: tidy\n");
        assert_eq!(out.removed.len(), 2);
    }

    #[test]
    fn trims_trailing_blank_lines() {
        let raw = "feat: x\n\nbody\n\n\n\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, "feat: x\n\nbody\n");
    }

    #[test]
    fn is_idempotent() {
        let raw =
            "feat: x\n\n🤖 Generated with Codebuff\nCo-authored-by: Codex <codex@openai.com>\n";
        let once = sanitize_message(raw);
        let twice = sanitize_message(&once.message);
        assert_eq!(twice.message, once.message);
        assert!(twice.removed.is_empty());
    }

    #[test]
    fn does_not_touch_subject_or_body() {
        let raw = "feat(mcp): add git_log bounds\n\nBounds were unbounded, so a large repo could stall a turn.\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, raw);
        assert_eq!(out.conventional, ConventionalVerdict::Conforming);
    }

    #[test]
    fn classifies_conventional_forms() {
        assert_eq!(
            classify_subject("feat(vault): keep facts after merge"),
            ConventionalVerdict::Conforming
        );
        assert_eq!(
            classify_subject("fix!: drop the old wire format"),
            ConventionalVerdict::Conforming
        );
        assert_eq!(
            classify_subject("chore: bump deps"),
            ConventionalVerdict::Conforming
        );
        assert_eq!(
            classify_subject("Merge branch 'main' into feature"),
            ConventionalVerdict::Exempt("merge commit")
        );
        assert_eq!(
            classify_subject("Revert \"feat: x\""),
            ConventionalVerdict::Exempt("revert commit")
        );
        assert_eq!(
            classify_subject("fixup! feat: x"),
            ConventionalVerdict::Exempt("fixup commit")
        );
        assert_eq!(
            classify_subject("update the thing"),
            ConventionalVerdict::NonConforming {
                subject: "update the thing".into()
            }
        );
        assert_eq!(
            classify_subject("feature: not a known type"),
            ConventionalVerdict::NonConforming {
                subject: "feature: not a known type".into()
            }
        );
    }

    #[test]
    fn advisory_is_silent_for_exempt_and_conforming() {
        assert!(classify_subject("feat: x").advisory().is_none());
        assert!(classify_subject("Merge branch 'x'").advisory().is_none());
        assert!(classify_subject("random words").advisory().is_some());
    }

    #[test]
    fn keeps_human_coauthors_with_model_like_names() {
        // Both names are real people. A trailer is not AI attribution just
        // because part of the display name matches a model's name.
        let raw = "feat: x\n\nCo-authored-by: Devin Smith <devin@example.com>\nCo-authored-by: Claude Martin <claude@example.com>\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, raw);
        assert!(out.removed.is_empty());
    }

    #[test]
    fn removes_trailers_from_more_model_vendors() {
        for value in [
            "DeepSeek <bot@deepseek.com>",
            "Qwen <qwen@example.com>",
            "Tabnine <support@tabnine.com>",
            "Claude <noreply@anthropic.com>",
        ] {
            let raw = format!("feat: x\n\nCo-authored-by: {value}\n");
            let out = sanitize_message(&raw);
            assert_eq!(out.message, "feat: x\n", "not removed: {value}");
            assert_eq!(out.removed.len(), 1, "not removed: {value}");
        }
    }

    #[test]
    fn removes_a_signature_that_names_a_person_like_model() {
        let raw = "feat: x\n\nWritten by Claude.\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, "feat: x\n");
    }

    #[test]
    fn normalizes_crlf_messages() {
        let raw = "feat: x\r\n\r\nBody.\r\n\r\nCo-Authored-By: Codex <codex@openai.com>\r\n";
        let out = sanitize_message(raw);
        assert_eq!(out.message, "feat: x\n\nBody.\n");
        assert!(!out.message.contains('\r'));
    }
}
