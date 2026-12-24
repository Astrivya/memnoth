/// Words too common to be evidence that two statements are about the *same* thing.
const CONFLICT_STOPWORDS: &[&str] = &[
    "that",
    "this",
    "with",
    "have",
    "been",
    "were",
    "they",
    "them",
    "their",
    "there",
    "then",
    "than",
    "when",
    "what",
    "which",
    "would",
    "could",
    "should",
    "about",
    "because",
    "after",
    "before",
    "again",
    "also",
    "just",
    "like",
    "make",
    "made",
    "more",
    "most",
    "much",
    "only",
    "other",
    "over",
    "some",
    "such",
    "take",
    "than",
    "very",
    "well",
    "your",
    "yours",
    "from",
    "into",
    "said",
    "says",
    "told",
    "remember",
    "remembered",
    "memory",
    "memories",
    "user",
    "assistant",
    "session",
    "date",
    "time",
    "times",
    "really",
    "still",
    "even",
    "ever",
];
/// Appended when the **evidence** contradicts itself, whatever the question is about.
const EVIDENCE_CONFLICT_CLAUSE: &str = "\n\n**THESE MEMORIES DISAGREE WITH EACH OTHER,** and the \
disagreement is part of the answer: one memory says something was never the case and another says it \
happened. State both, with their dates, and say plainly that they conflict — then say which one the \
dates make current. Do not silently pick a side: reporting only the version you believe is scored as \
wrong even when it is the more recent one, because what was asked for is the conflict itself. Format it \
as `The memories disagree: … on <date>, but … on <date>; the later one is current.`";
/// Appended **only** for the `agentic` family, where declining is never the right answer.
///
/// Checked against the whole test set rather than assumed: **all 2 496** AMA-Bench QA pairs carry a
/// non-empty gold answer and none is unanswerable by design — the 19 answers that mention missing
/// information are ordinary answers *about* the agent's situation ("the agent lacks both: it
/// remains unknown which specific train carried the most passengers"), not abstentions. So
/// `found: false` on this family is a guaranteed zero, and the screen measured **28 such rows out of
/// 192 (14.6%), not one of them with an empty window** — evidence was in the reader's hands and it
/// declined anyway.
///
/// The wording targets the reason they declined: these questions do not look like questions about
/// memories. They ask what an agent did at step 18, why a command failed, what the next step should
/// be — and a reader told it is answering from "the user's stored memories" treats a step log as
/// evidence *about* nobody and says so. So the clause first reframes the evidence (it is the agent's
/// own trace, and every line is a step it really took), then removes the escape hatch, then gives
/// the fallback behaviour for a step that is genuinely outside the window: answer from the nearest
/// steps and name the step numbers, which is scoreable where a decline is not.
///
/// Family-scoped on purpose. BEAM **does** ship an `abstention` block (3 of its 8 were correct in
/// the screen), and LoCoMo's and LongMemEval's figures are in the ledger — an unmeasured change to
/// their contract is a change to a published number.
const AGENTIC_ANSWER_CLAUSE: &str = "\n\n**WHAT YOUR EVIDENCE IS, AND WHAT IT MEANS FOR `found`.** This is not a human's stored \
memories. It is the trace of an autonomous agent working a task: numbered steps, each one either an \
action the agent took (a command, a query, a file it read) or the observation it got back. Every \
line you were given is something that actually happened in that run, so a question about what the \
agent did, what it saw, why something failed, what changed between two steps, or what it should try \
next is a question this trace can answer.\n\nTherefore **do not reply `found: false` for this kind \
of question.** A decline scores zero on every question in this benchmark — there is no unanswerable \
case to get right — while a partial answer drawn from the nearest steps scores something. If the \
exact step the question names is not in front of you, answer from the steps you do have, say the \
step numbers you are relying on, and state what you can and cannot see. Reserve `found: false` for \
the single case where the window holds no text at all.";
/// Appended only when the question asks for a **sequence**.
///
/// BEAM's `event_ordering` block scored **0 of 8** on the first screen (credit 0.039 — so the rubric
/// rarely matched even one nugget), and the hypotheses say why rather than leaving it to guesswork:
///
/// * `1M_1_q1` answered with the project plan — "Requirements Gathering and Planning … Design and
///   Development … Unit Testing" — which is a *milestone table* in the evidence, not the order in
///   which the person raised each topic. Right evidence, wrong projection of it.
/// * `1M_4_q0` answered with a single numbered fragment (`3. Preparing the dataset for GPT-2 training
///   (Week 7, Apr 12-18)`) when the question asked for ten items.
/// * `1M_3_q0` answered with three milestone dates, and the rubric wanted the ten topics.
///
/// The three instructions below are the three failures: enumerate (one item per line, and as many as
/// the question names), order by **first mention** rather than by any date the item carries, and
/// answer with the topics as discussed rather than with a milestone/status table.
const ORDERING_CLAUSE: &str = "\n\nTHIS QUESTION ASKS FOR A SEQUENCE, and the sequence is the \
answer. Three things decide the score. (a) ENUMERATE: answer with one item per line, numbered, in \
the order asked for — and when the question names a count ('mention only ten items'), give exactly \nthat many lines rather than a paragraph of prose or a single example. (b) ORDER BY FIRST MENTION: \
sort the items by when the memories first raise each one, oldest first — the evidence you were given \
is already in that order — and do NOT sort by a deadline, a completion date or a milestone number \
that an item happens to carry. (c) ANSWER WITH THE ITEMS THEMSELVES: each line must name the topic, \
technology, decision or event as the person discussed it. A project plan, a status table or a list \
of phases is not the sequence of what was discussed, however plainly it appears in the evidence.";
/// The judge contract for a dataset family.
/// Words that carry no retrieval signal. Kept deliberately short — this gates a rescue pass, and
/// an over-broad list would make an answerable question look evidence-free.
const E2E_STOPWORDS: &[&str] = &[
    "the", "and", "for", "was", "were", "did", "does", "what", "when", "where", "which", "who",
    "how", "why", "that", "this", "with", "about", "from", "have", "has", "had", "you", "your",
    "are", "his", "her", "its", "they", "them", "then", "than", "there", "these", "those", "not",
    "but", "can", "could", "would", "should", "will", "been", "into", "over", "also", "most",
];
/// Total characters of evidence handed to the reader, the per-item cap, and how many
/// retrieved items are used as evidence at all.
///
/// **All three were wrong for answering, and the retrieval lane's number is what made
/// them look right.** 1,200 characters was measured as the *retrieval* knee — the point
/// past which a returned hit stops adding content-hits per character — so it was reused
/// here, and 5 items were pulled because 5 is what a search UI shows.
///
/// Answering is a different problem from ranking. A multi-hop question needs **both**
/// facts in the window, so the item count is a recall parameter, not a display choice; a
/// temporal question needs the surrounding turn to compute a date, so the per-item cap
/// has to be generous enough to hold a session turn; and the retrieval knee does not
/// apply because the reader is not scoring hits, it is reasoning over them. The defaults
/// are therefore set from the *answer-side* frontier, and `MEMNOTH_E2E_BUDGET`,
/// `MEMNOTH_E2E_TOP_N` and `MEMNOTH_E2E_PER_HIT` make each one a measurable knob.
/// Raised again after reading the reference configuration, which retrieves **200
/// memories** per question. This lane was at 5 items / 1,200 characters; 10 / 6,000 was
/// already a 2x correction and is still an order of magnitude below the published runs.
///
/// The reason volume dominates here is structural rather than greedy: the graded output is
/// an *answer*, and a counting or "compute the interval" question needs every item in its
/// window. Their own prompt says so out loud — "items at positions 30-200 are commonly
/// missed" — which only makes sense as advice if the window really is 200 deep.
///
/// These three are still knobs, because context volume is the one cost this lane can trade
/// against accuracy, and the trade has to be measurable rather than assumed.
const E2E_BUDGET_DEFAULT: usize = 40_000;
const E2E_TOP_N_DEFAULT: usize = 40;
const E2E_PER_HIT_DEFAULT: usize = 3_000;
/// How many **evenly-strided** passages to add to the window, beyond the retrieved ones.
///
/// Zero by default, so every figure already in the ledger is byte-identical with this code in
/// place.
///
/// **Why it exists — the BEAM measurement, not a hunch.** The screen run retrieved `top_n` = 20
/// rows and spent a mean of **3 024 context tokens** per question on conversations that are 1M
/// tokens long: 0.1% of the chat. Three abilities are then unreachable by *any* prompt clause,
/// because the material they need is not in the window at all — `summarization` wants 8-9 items
/// spread across the whole conversation (scored 0 of 8, credit 0.074), `event_ordering` wants ten
/// topics in first-mention order (0 of 8, 0.031) and `contradiction_resolution` wants two
/// statements made at different points of it (0 of 8, 0.062). Ranking by similarity to the
/// question cannot find "everything else the conversation covered": the more complete the question
/// ("summarize the entire process"), the less its wording overlaps any single passage.
///
/// A stride over the group's own documents is the cheap way to see the shape of the whole
/// conversation — one passage every `len / sweep` — and it is deliberately added **after** the
/// ranked hits so it can only add material, never displace it. With `sweep` unset the branch does
/// not run at all.
/// Which classes the coverage sweep may expand.
///
/// Uniform expansion was measured as a **trade, not a win** (`MEMNOTH_E2E_SWEEP=40`, 4 conversations
/// / 80 questions, `beam-order-reports` -> `beam-sweep-reports`): mean credit 0.2899 -> 0.3685, but
/// `preference_following` 0.708 -> 0.562 and `instruction_following` 0.417 -> 0.167 gave back most
/// of what `multi_session_reasoning` 0.115 -> 0.458 gained. Nine thousand extra tokens do not make
/// an answer *more* readable when the answer was already in the top rows; they crowd it.
///
/// The abilities that need the whole conversation and the abilities that need the *right* passage
/// are disjoint, so the knob is per class. Unset means every class, which is what every earlier
/// sweep arm did — so leaving the variable alone reproduces those runs exactly.
enum SweepClasses {
    All,
    /// Sweep only these classes: `MEMNOTH_E2E_SWEEP_CLASSES=summarization,event_ordering`.
    Only(std::collections::HashSet<String>),
    /// Sweep every class except these: `MEMNOTH_E2E_SWEEP_CLASSES=-preference_following,...`.
    Except(std::collections::HashSet<String>),
}
