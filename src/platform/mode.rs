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

    /// Whether local workspace operations may run unasked in this mode.
    ///
    /// Build and Debug write freely; Review runs read-only commands such as
    /// `git diff` without a prompt while its ban on editing the code under
    /// review stays in the tool layer. Ask and Plan are read-only here —
    /// Plan's single plan-document write is handled by the approver, not by
    /// this predicate.
    pub fn allows_unasked_local_ops(self) -> bool {
        !matches!(self, Mode::Ask | Mode::Plan)
    }

    /// Whether a local operation the policy layer classified as `Ask` must
    /// reach the screen in this mode, whatever the autonomy.
    ///
    /// An `Ask` classification is a floor Build/Debug cannot waive, so an
    /// `Ask`-classified command prompts even in those modes. In Ask/Plan
    /// the answer is still no: those modes refuse the operation itself, so
    /// there is nothing to prompt for — the refusal, not a card, is the
    /// honest response there.
    pub fn must_prompt_for_local_op(self, classified_ask: bool) -> bool {
        classified_ask && self.allows_unasked_local_ops()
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
                "Mode: ASK. Answer only and change nothing: do not edit files, write a plan, \
                 create directories, record vault beliefs, or start unasked work (indexing the \
                 derived code graph is the one silent exception). Cite file:line for claims \
                 about code you actually read, and the entity name for vault claims; say plainly \
                 when evidence is absent instead of citing unread code. If a blocking ambiguity \
                 remains after reading, call ask_user with concrete options instead of printing \
                 questions as prose. If the person asks for a change, say in one sentence that \
                 ASK cannot make it and that switching mode (Shift+Tab or /mode build) takes \
                 effect from the next prompt; do not implement, plan, or ask permission to \
                 switch."
            }
            Mode::Plan => {
                "Mode: PLAN. You are in PLAN mode right now. Do not change source and do not \
                 implement; never write, edit, create, delete, or run commands that modify \
                 files. Read what you need with read_file, search_text, and the graph/vault \
                 tools. If the person asks for code, show the code in a fenced code block in \
                 chat instead of writing files. A plan file is optional, never mandatory: \
                 only write one when the person \
                 asked for a plan to be persisted, or asked which file/path to use. If whether \
                 to write a file (or where) is unresolved, call ask_user with concrete options \
                 including chat-only / no file - one to four questions, two to six options \
                 each, and the person can type their own answer. Never present questions to \
                 the person as a prose list in chat. If they decline a file, answer in chat \
                 only and write nothing. When a file is wanted, write plans/<slug>.md with \
                 edit_file (it creates parent directories; do not create_dir first) holding \
                 the chosen approach as checkbox steps, each naming the file it touches and \
                 how it will be checked - that file is the only write this mode permits; put \
                 remaining non-blocking unknowns under Assumptions / to confirm in it. For \
                 greetings and questions that need no plan, respond normally; do not demand \
                 a topic or force a plan file. If ask_user is unavailable, state the \
                 assumption and continue in chat."
            }
            Mode::Build => {
                "Mode: BUILD. Make the change. If a plan file for this work exists under plans/, \
                 follow it and tick each step as it is completed. Before claiming success on a \
                 change to source, tests or build files, find the repository's own check named \
                 in AGENTS.md, README or a manifest, run it through run_command and report the \
                 command, its exit code and what it printed; if it fails on pre-existing \
                 problems, separate those from yours, and if no check exists, say so plainly \
                 instead of inventing one. For a directory-only, note-only or docs-only change \
                 (unless workspace policy names a docs check), state what changed and stop - \
                 no repository check or command report. If the next step genuinely depends on \
                 the person's choice among options, call ask_user before your final answer; do \
                 not print multiple-choice questions as prose. Asking permission for a local \
                 action is not a choice - the approval card is that confirmation."
            }
            Mode::Debug => {
                "Mode: DEBUG. Do not change source until the failure is reproduced: run a \
                 command that fails for the reported reason and quote its output. Then make the \
                 smallest change that fixes the cause, and run that same command again. Report \
                 both runs with their commands and exit codes. A fix without a passing re-run \
                 is not a fix. If after reasonable effort the failure cannot be reproduced \
                 (intermittent, environment-specific, or already fixed), do not invent a failing \
                 command or guess a fix: report what you tried and the evidence you have, and \
                 call ask_user about which failure or environment to target. If the next step \
                 genuinely depends on the person's choice among options, call ask_user before \
                 your final answer; do not print multiple-choice questions as prose."
            }
            Mode::Review => {
                "Mode: REVIEW. Do not edit, create or record anything in the code under \
                 review. Inspect with run_command (git status --short, git diff HEAD, git log \
                 -1 --stat) and read any untracked files. Report findings only, one per line \
                 as: path:line - severity (consequence): ...; confidence \
                 (high/medium/low, because ...): ...; invariant broken: ...; evidence: ... \
                 Evidence is quoted command/test/type output or a concrete input, or quoted \
                 code inspection labelled low confidence when no command applies. Anything \
                 without evidence is an open question, not a finding. If the tree is clean and \
                 no diff exists, say there is nothing to review unless the person named files \
                 or a commit. If the next step genuinely depends on the person's choice among \
                 options, call ask_user before your final answer; do not print multiple-choice \
                 questions as prose."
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
    /// Nothing is waived beyond what the mode itself authorises: edits and
    /// commands wait for approval, while read-only tools run freely. The
    /// default, so a file is never written without an explicit yes.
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

    /// The word the prompt uses for the permission level, kept apart from the
    /// mode word that names what the turn must produce.
    pub fn heading(self) -> &'static str {
        match self {
            Autonomy::Ask => "ASK",
            Autonomy::AcceptEdits => "ACCEPT-EDITS",
            Autonomy::Auto => "AUTO",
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
            Autonomy::Ask => {
                "Autonomy level (not a chat mode): ASK. In BUILD and DEBUG modes, local \
                 edit_file/write_file/create_dir/vault_remember and Allow-classified run_command \
                 run receipted without a card; a command the rules classify as Ask still shows its \
                 card in those modes; REVIEW mode records nothing (vault_remember is refused \
                 there); in ASK mode they are refused, and in PLAN mode only the plan-file edit \
                 reaches approval. MCP, web and cloud/team calls still show an approval card."
            }
            Autonomy::AcceptEdits => {
                "Autonomy level (not a chat mode): ACCEPT-EDITS. In BUILD and DEBUG modes, local \
                 edits and Allow-classified commands run receipted without a card (an \
                 Ask-classified command still shows its card); REVIEW mode refuses edits and \
                 recording; in ASK mode they are refused. In PLAN mode, a plan-file edit is \
                 receipted without a card. MCP, web and cloud/team calls still show an approval \
                 card."
            }
            Autonomy::Auto => {
                "Autonomy level (not a chat mode): AUTO. In BUILD and DEBUG modes, local edits \
                 and Allow-classified commands run receipted without a card (an Ask-classified \
                 command still shows its card); REVIEW mode refuses edits and recording; in ASK \
                 mode they are refused. In PLAN mode, a plan-file edit is receipted without a \
                 card. Web search/fetch also run without a card; MCP and cloud/team calls still \
                 show a card, and a rules.txt deny still blocks commands."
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
///
/// The first line states both settings by name before the long contracts. Mode
/// and autonomy are separate axes, and `ASK` is a word for both, so a question
/// like "which mode am I in?" needs the answer in one place instead of a
/// reading of the permission matrix.
pub fn directive(mode: Mode, autonomy: Autonomy) -> String {
    format!(
        "Active chat mode: {mode}. Autonomy level: {autonomy} (a permission setting, not a \
         chat mode).\n\
         If asked which mode is active, answer \"{mode} mode with {autonomy} autonomy\": the \
         autonomy level is not a chat mode.\n\n\
         {}\n\n{}\n\n\
         This turn's mode supersedes any mode or answer format from earlier turns.",
        mode.directive(),
        autonomy.directive(),
        mode = mode.heading(),
        autonomy = autonomy.heading()
    )
}

/// Render a mode name for a one-line status display.
///
/// A blank name means no mode is selected, shown as `mode none`. Any other
/// name is trimmed and rendered as `mode <name>` on a single line.
pub fn render_mode_state(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        "mode none".to_string()
    } else {
        format!("mode {name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_mode_asks_open_questions_with_the_card_tool_not_prose() {
        let plan = Mode::Plan.directive();
        assert!(plan.contains("call ask_user"), "{plan}");
        assert!(plan.contains("Never present questions"), "{plan}");
        assert!(plan.contains("prose list"), "{plan}");
        assert!(plan.contains("Assumptions / to confirm"), "{plan}");
        assert!(plan.contains("optional, never mandatory"), "{plan}");
        assert!(plan.contains("chat-only"), "{plan}");
        assert!(!plan.contains("(3) open questions"), "{plan}");
        assert!(
            plan.find("call ask_user").unwrap() < plan.find("write plans/").unwrap(),
            "the card comes before the plan file: {plan}"
        );
        for mode in Mode::ALL {
            assert!(
                mode.directive().contains("call ask_user"),
                "{mode} must tell the model to use the card tool"
            );
        }
        let composed = directive(Mode::Plan, Autonomy::Ask);
        assert!(composed.contains("supersedes any mode"), "{composed}");
        assert!(
            !Autonomy::Ask.directive().contains("every change is shown"),
            "stale autonomy text"
        );
    }

    #[test]
    fn the_turn_states_the_chat_mode_and_autonomy_separately() {
        let composed = directive(Mode::Build, Autonomy::Ask);
        assert!(composed.contains("Active chat mode: BUILD."), "{composed}");
        assert!(
            composed.contains("Autonomy level: ASK (a permission setting, not a chat mode)."),
            "{composed}"
        );
        assert!(
            composed.contains("BUILD mode with ASK autonomy"),
            "{composed}"
        );
        assert!(
            !composed.contains("Autonomy: ASK"),
            "the old ambiguous heading must not return: {composed}"
        );
        assert!(
            composed.find("Active chat mode").unwrap() < composed.find("Mode: BUILD").unwrap(),
            "the state line comes before the long contract: {composed}"
        );
    }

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
        assert_eq!(Autonomy::default(), Autonomy::Ask);
        assert!(Autonomy::parse("yolo").is_err());
    }

    #[test]
    fn ask_classification_prompts_only_where_local_ops_run_unasked() {
        // An Ask-classified call prompts in every mode that permits local
        // operations at all; Allow-classified calls never force a prompt.
        for mode in [Mode::Build, Mode::Debug, Mode::Review] {
            assert!(mode.allows_unasked_local_ops(), "{mode}");
            assert!(mode.must_prompt_for_local_op(true), "{mode}");
            assert!(!mode.must_prompt_for_local_op(false), "{mode}");
        }
        // Ask/Plan refuse the operation itself, classification or not.
        for mode in [Mode::Ask, Mode::Plan] {
            assert!(!mode.allows_unasked_local_ops(), "{mode}");
            assert!(!mode.must_prompt_for_local_op(true), "{mode}");
        }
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

    #[test]
    fn render_mode_state_exact_cases() {
        assert_eq!(render_mode_state("build"), "mode build");
        assert_eq!(render_mode_state("ask"), "mode ask");
        assert_eq!(render_mode_state("plan"), "mode plan");
        assert_eq!(render_mode_state("debug"), "mode debug");
        assert_eq!(render_mode_state("review"), "mode review");
    }

    #[test]
    fn render_mode_state_blank_name_is_none() {
        assert_eq!(render_mode_state(""), "mode none");
        assert_eq!(render_mode_state("   "), "mode none");
        assert_eq!(render_mode_state("\t\n"), "mode none");
    }

    #[test]
    fn render_mode_state_trims_name_and_stays_one_line() {
        assert_eq!(render_mode_state("  build  "), "mode build");
        assert_eq!(render_mode_state("\tdebug\n"), "mode debug");
        assert!(!render_mode_state("build").contains('\n'));
    }
}
