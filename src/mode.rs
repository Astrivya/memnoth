//! What a turn is for, and how much it may do unasked.
//!
//! Two axes, kept apart on purpose. **Mode** says which artifact the turn must
//! produce — an answer, a plan, a change, a proven fix, or findings — and what
//! it therefore refuses. **Autonomy** says how much of that runs without a
//! prompt. Fusing them (a single "plan mode" that is also "read-only") is what
//! makes people get stuck in the wrong state and forget which one they are in.
//!
//! Every mode is defined by a refusal, because a refusal is the only part a
//! prompt change cannot erode:
//!
//! | mode | refuses | must produce |
//! |---|---|---|
//! | Ask | writes and plans | an answer with citations |
//! | Plan | writes except the plan file | options, then a plan |
//! | Build | nothing | the change, verified |
//! | Debug | a fix before a reproduction | a failing run, then a passing one |
//! | Review | any edit to what it reviews | evidenced findings |

use std::fmt;

/// What the turn must produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Answer the question and change nothing.
    Ask,
    /// Produce options and a persisted plan, and change no source.
    Plan,
    /// Make the change.
    #[default]
    Build,
    /// Reproduce, fix the cause, prove it with the same check.
    Debug,
    /// Report evidenced findings on work already done.
    Review,
}

impl Mode {
    /// Every mode, in cycle order: read, think, do, prove, judge.
    pub const ALL: [Mode; 5] = [
        Mode::Ask,
        Mode::Plan,
        Mode::Build,
        Mode::Debug,
        Mode::Review,
    ];

    /// The word the screen shows and the config stores.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Plan => "plan",
            Mode::Build => "build",
            Mode::Debug => "debug",
            Mode::Review => "review",
        }
    }

    /// The same word, upper case, for a title bar that has one line.
    pub fn heading(self) -> &'static str {
        match self {
            Mode::Ask => "ASK",
            Mode::Plan => "PLAN",
            Mode::Build => "BUILD",
            Mode::Debug => "DEBUG",
            Mode::Review => "REVIEW",
        }
    }

    /// Read a mode from a config value or a slash command.
    ///
    /// The aliases are the words other tools used for the same state, because a
    /// person arriving from one of them will type that word first.
    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "ask" | "question" | "explain" => Ok(Mode::Ask),
            "plan" | "architect" => Ok(Mode::Plan),
            "build" | "code" | "act" | "agent" => Ok(Mode::Build),
            "debug" | "fix" => Ok(Mode::Debug),
            "review" | "audit" => Ok(Mode::Review),
            other => Err(format!(
                "unknown mode {other:?}; use ask, plan, build, debug or review"
            )),
        }
    }

    /// The next mode, so one key walks the whole surface in a stable order.
    pub fn cycle(self) -> Self {
        let at = Self::ALL.iter().position(|mode| *mode == self).unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// Whether a turn in this mode may change source at all.
    pub fn allows_writes(self) -> bool {
        matches!(self, Mode::Build | Mode::Debug)
    }

    /// Whether writes are limited to the plan document.
    ///
    /// Plan mode is not read-only: its artifact *is* a file. Allowing exactly
    /// that one file is what lets a plan survive the turn — the most common
    /// complaint about architect-style modes is that the plan is lost when the
    /// coder takes over.
    pub fn plan_only(self) -> bool {
        matches!(self, Mode::Plan)
    }

    /// The short phrase a confirmation row shows: what this mode won't do.
    pub fn refusal(self) -> &'static str {
        match self {
            Mode::Ask => "no writes, no plans",
            Mode::Plan => "writes only plans/*.md",
            Mode::Build => "nothing",
            Mode::Debug => "a fix before a reproduction",
            Mode::Review => "edits to what it reviews",
        }
    }

    /// Whether `path` is the plan artifact this mode may write.
    pub fn is_plan_doc(path: &str) -> bool {
        let path = path.trim().trim_start_matches("./").replace('\\', "/");
        (path.starts_with("plans/") || path.starts_with(".memnoth/plans/"))
            && path.ends_with(".md")
            && !path.contains("..")
    }

    /// The instruction that gives the mode its shape.
    ///
    /// These are contracts, not suggestions: each one names what the mode
    /// refuses and what it must show, so the transcript can be checked against
    /// the mode rather than trusted.
    pub fn directive(self) -> &'static str {
        match self {
            Mode::Ask => {
                "Mode: ASK. Answer the question. Do not edit files, do not write a plan, and do \
                 not start work that was not asked for. Cite file:line for every claim about the \
                 code. If the person wants a change made, say that Build mode does it and stop."
            }
            Mode::Plan => {
                "Mode: PLAN. Do not change source. Read what you need, then answer in three parts: \
                 (1) two or three approaches, each with its trade-off and your recommendation; (2) \
                 a plan file at plans/<slug>.md holding the chosen approach as checkbox steps, \
                 where every step names the file it touches and how it will be checked — writing \
                 that one file is the only write this mode permits; (3) open questions. Do not \
                 begin implementing."
            }
            Mode::Build => {
                "Mode: BUILD. Make the change. If a plan file for this work exists under plans/, \
                 follow it and tick each step as it is completed. Before claiming success, run the \
                 repository's own check through run_command and report the command, its exit code \
                 and what it printed."
            }
            Mode::Debug => {
                "Mode: DEBUG. Do not change source until the failure is reproduced: run a command \
                 that fails for the reported reason and quote its output. Then make the smallest \
                 change that fixes the cause, and run that same command again. Report both runs \
                 with their commands and exit codes. A fix without a passing re-run is not a fix."
            }
            Mode::Review => {
                "Mode: REVIEW. Do not change the code under review. Read the diff with run_command \
                 (git diff, git log) and report findings only. Each finding names the changed \
                 file:line, the invariant it breaks, and the evidence: a command output, a test, a \
                 type error, or a concrete input. Severity is consequence, confidence is evidence. \
                 If it cannot be evidenced, it is not a finding."
            }
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much runs without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Autonomy {
    /// Every change is shown and needs a yes. The safest, and the default,
    /// because the product's promise is that a person approved the change.
    #[default]
    Ask,
    /// Writes inside the workspace are applied and receipted without asking;
    /// commands and anything outside the root still ask.
    AcceptEdits,
    /// Accept-edits, plus commands whose target the mode already authorised:
    /// reads in every mode, and a plan step's named file in Build.
    Auto,
}

impl Autonomy {
    pub const ALL: [Autonomy; 3] = [Autonomy::Ask, Autonomy::AcceptEdits, Autonomy::Auto];

    pub fn as_str(self) -> &'static str {
        match self {
            Autonomy::Ask => "ask",
            Autonomy::AcceptEdits => "accept-edits",
            Autonomy::Auto => "auto",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Autonomy::Ask => "every change asks",
            Autonomy::AcceptEdits => "edits inside the workspace are receipted, not prompted",
            Autonomy::Auto => "edits and authorised commands run unasked",
        }
    }

    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ask" | "manual" | "prompt" => Ok(Autonomy::Ask),
            "accept-edits" | "acceptedits" | "accept_edits" | "edits" => Ok(Autonomy::AcceptEdits),
            "auto" | "automatic" => Ok(Autonomy::Auto),
            other => Err(format!(
                "unknown autonomy {other:?}; use ask, accept-edits or auto"
            )),
        }
    }

    pub fn cycle(self) -> Self {
        let at = Self::ALL
            .iter()
            .position(|level| *level == self)
            .unwrap_or(0);
        Self::ALL[(at + 1) % Self::ALL.len()]
    }

    /// The sentence appended to the mode directive.
    pub fn directive(self) -> &'static str {
        match self {
            Autonomy::Ask => "Autonomy: every change is shown to the person and needs their yes.",
            Autonomy::AcceptEdits => {
                "Autonomy: changes inside the workspace are applied and receipted without asking; \
                 commands and anything outside the workspace still ask."
            }
            Autonomy::Auto => {
                "Autonomy: changes inside the workspace are applied and receipted without asking; \
                 a command still asks unless a rules.txt rule allows it."
            }
        }
    }
}

impl fmt::Display for Autonomy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The full instruction prefix for a turn.
pub fn directive(mode: Mode, autonomy: Autonomy) -> String {
    format!("{}\n\n{}", mode.directive(), autonomy.directive())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_refuses_something_and_says_so() {
        for mode in Mode::ALL {
            assert!(!mode.directive().is_empty(), "{mode} has no directive");
            assert!(
                mode.directive()
                    .to_ascii_uppercase()
                    .contains(mode.heading()),
                "{mode}'s directive must name the mode it enforces"
            );
        }
        assert!(!Mode::Ask.allows_writes());
        assert!(!Mode::Plan.allows_writes());
        assert!(Mode::Build.allows_writes());
        assert!(Mode::Debug.allows_writes());
        assert!(!Mode::Review.allows_writes());
    }

    #[test]
    fn cycling_visits_every_mode_and_returns() {
        let mut mode = Mode::Ask;
        let mut seen = vec![mode];
        for _ in 0..Mode::ALL.len() - 1 {
            mode = mode.cycle();
            seen.push(mode);
        }
        assert_eq!(mode.cycle(), Mode::Ask, "the cycle closes");
        assert_eq!(seen.len(), Mode::ALL.len(), "and visits each once");
    }

    #[test]
    fn parsing_accepts_the_words_other_tools_use() {
        assert_eq!(Mode::parse("architect").unwrap(), Mode::Plan);
        assert_eq!(Mode::parse("code").unwrap(), Mode::Build);
        assert_eq!(Mode::parse("AUDIT").unwrap(), Mode::Review);
        assert!(Mode::parse("turbo").is_err());
        assert_eq!(Autonomy::parse("manual").unwrap(), Autonomy::Ask);
        assert_eq!(Autonomy::parse("auto").unwrap(), Autonomy::Auto);
        assert!(Autonomy::parse("yolo").is_err());
    }

    #[test]
    fn only_the_plan_document_is_a_plan_mode_write() {
        assert!(Mode::is_plan_doc("plans/01-thing.md"));
        assert!(Mode::is_plan_doc("./plans/01-thing.md"));
        assert!(Mode::is_plan_doc("plans\\01-thing.md"));
        assert!(Mode::is_plan_doc(".memnoth/plans/x.md"));
        assert!(!Mode::is_plan_doc("src/lib.rs"));
        assert!(!Mode::is_plan_doc("plans/notes.txt"));
        assert!(!Mode::is_plan_doc("plans/../src/lib.rs"));
        assert!(!Mode::is_plan_doc("src/plans/x.md"));
    }
}
