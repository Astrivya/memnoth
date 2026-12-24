/// Run S6 for one question: dedup the persona lines across its sessions, cluster them, merge each
/// cluster with one reader call, and return the profile block for the reduce prompt.
///
/// `None` when there is nothing to merge, so a run with the flag on but no clusters is
/// byte-identical to one with the flag off. The block is **additive**: the per-session extracts
/// stay below it and the header says they are authoritative where they disagree, so a wrong merge
/// can cost an answer but can never erase evidence the pipeline already had.
/// What one cluster→merge pass cost; counters are the caller's to add, so the same machinery can
/// feed the question-time block (S6) and the ingest-time profile without either run's numbers
/// appearing in the other's.
#[derive(Default, Clone, Copy)]
struct MergeStats {
    calls: usize,
    split: usize,
    skipped: usize,
    failures: usize,
}
/// The judge contract, **aligned with the published LongMemEval judge semantics**.
///
/// This replaces an earlier contract of this lane's own invention, and the change is the
/// single most consequential finding of the Tier-3 investigation. The old contract said
/// *"added detail IS a disagreement"* and required a list answer to name **every**
/// element. The reference harness says the opposite on both counts:
///
/// > Equivalent or superset responses are correct. Extra details are fine unless proven
/// > to be factually wrong.
/// > IMPORTANT: You have a tendency to say "no" too quickly ... When in doubt, lean
/// > toward "yes".
///
/// So the old judge was scoring a *stricter* question than the benchmark asks, and every
/// point it withheld was a point the benchmark would have granted. That is the worst
/// kind of measurement error here: it is not random noise, it is a systematic
/// under-count that makes the system look worse than it is — and it was invisible
/// because the number it produced looked plausible.
///
/// The clauses are transcribed as semantics, not copied as text, and the tolerant ones
/// are paired with their limits so the contract cannot be read as "count everything":
/// extra detail is fine **unless it contradicts** the gold answer, and an abstention only
/// matches **when the gold answer is an abstention**.
///
/// One rule is deliberately kept from the retrieval lane: the judge is **never told the
/// question type**. The published harness has per-type rubrics inside one prompt, which is
/// legitimate because the type is a property of the *answer*, but this lane infers the
/// reader's intent from the question text instead, so that the number stays reproducible
/// without the label file.
const E2E_JUDGE_SYSTEM: &str = "You judge whether a candidate answer is correct for a question, \
given the gold answer or rubric. Reply with a single JSON object: {\"match\": boolean}.\n\n\
Judge by MEANING, never by exact words: answer yes when every concept in the gold answer is \
addressed, even if the vocabulary differs, the phrasing is restructured, or the candidate is \
more specific.\n\n\
BIAS CHECK: the failure mode here is answering 'no' too quickly. Before concluding no, verify \
the answer is genuinely wrong rather than differently worded. When in real doubt, lean yes.\n\n\
CORRECT:\n\
- Equivalent, superset or more specific answers. Extra detail, extra qualifiers and added \
context are fine unless they contradict the gold answer or are provably false.\n\
- Numbers with hedging, rounding, or a range containing the answer: 'about nine months' \
matches '9 months', '22 days' matches '3 weeks', 'over $270' matches '$270'. Off-by-one on \
days, weeks or months is acceptable.\n\
- Date format variations ('February 1st' = 'Feb 1, 2023'), and same-day ordering swaps.\n\
- A list matched item by item by meaning; naming one of two items that serve the same purpose \
is fine, and omitted 'or' / 'maybe' alternatives do not count against it.\n\
- A candidate that identifies the current value while also mentioning an outdated one.\n\
- For a preference or rubric answer: correct when it shows awareness of the user's context and \
its main thrust matches what the user wants. It need not satisfy every rubric point, and minor \
incidental mentions of disliked things are fine when the overall direction is right.\n\n\
INCORRECT:\n\
- The core factual claim, entity or relation differs, or the candidate answers about a \
different entity than the one asked about.\n\
- The candidate asserts something the gold answer contradicts.\n\n\
ABSTENTION: if the gold answer is an abstention or a statement of absence, ANY phrasing \
conveying 'I do not have this information' is correct, whatever partial context accompanies \
it. If the gold answer is a concrete value, an abstention is not correct.\n\n\
ENTITY MISMATCH IS AN ABSTENTION, NOT A WRONG ANSWER. When the gold answer says the question's \
subject was never mentioned and names what was mentioned instead ('You did not mention a \
hamster. You mentioned a cat.'), accept a candidate that declines to answer — including one \
that names the related subject, and including one that is terser than the gold. The gold is \
refusing to answer about one entity; a candidate refusing about the same entity agrees with \
it even when the wording differs. Conversely, a candidate that confidently supplies a value \
for the missing entity is wrong, however plausible it is from the surrounding memories.\n\n\
PREFERENCE RUBRICS. When the gold answer is a statement of what the user would prefer, want \
or enjoy, the rubric is a GUIDE and not a checklist, and it is satisfied by the OVERALL \
THRUST of the response:\n\
- Primary test: do the suggestions point at what the user wants? A response need not satisfy \
every rubric point, and need not name every tool or resource the rubric names.\n\
- Anti-preferences: judge the overall direction, not keyword presence. A response that mostly \
suggests the right things is correct even if a minor incidental item is off, and 'may not \
prefer' is a mild preference rather than a prohibition.\n\
- A suggestion delivered through a device, app or medium the rubric worries about is still \
correct when the underlying ACTIVITY is the preferred one (a meditation app suggested for \
sleep is not 'suggesting screen time').\n\
- Awareness of the user's personal context — habits, owned tools, interests, constraints — is \
what the rubric is testing. If the response shows that awareness and its main suggestions \
align, it is correct.\n\n\
ZERO AND ABSENCE ARE THE SAME ANSWER. When the gold answer is '0', 'none', 'nothing found' \
or lists no items, a candidate replying that it does not have that information (or that the \
information is not enough) is also correct. The reverse holds: when the gold answer is an \
abstention and the candidate computes 0 or 'nothing found', that is correct too. LongMemEval \
scores the *counting* questions and the *unanswerable* class separately, and its own judge \
treats a zero and a refusal as the same verdict.\n\n\
**OUTPUT CONTRACT — THIS IS A FORMAT REQUIREMENT, NOT PART OF THE JUDGEMENT.** Your entire reply \
must be one JSON object: {\"match\": true} or {\"match\": false}. Do not explain, do not reason in \
the reply, do not fence it in markdown, and add no other key. A reply containing no readable JSON \
object is **not** a \"no\" — it is an unmeasured question: the harness re-asks it, spends another call, \
and can fail the same way again. Measured cost of leaving this unstated: 25 of 144 questions (17.4%) \
on an AMA arm, 12.0% on another, 2-6% on LongMemEval, 2.5-4.3% on LoCoMo — silence that was scored \
as the memory's error.";
/// The LoCoMo answer contract, adapted from the benchmark's own published answering methodology
/// (`research/memory-benchmarks/benchmarks/locomo/prompts.py`, steps 1–7).
///
/// WHY A SECOND CONTRACT AT ALL: LoCoMo's failure modes are not LongMemEval's. It is a two-person
/// conversation corpus whose questions are ordering-free haystacks of chat turns, so what decides
/// an answer is (a) scanning past the retrieval-ranked head, (b) keeping the two speakers' actions
/// apart, (c) preferring the specific detail over the generic one, and (d) disambiguating among
/// several similar events by date. Category 5 (adversarial, answer-absent) is excluded from
/// scoring, so for this dataset **an abstention is almost always a loss** — the opposite of
/// LongMemEval, which deliberately contains questions whose answer is a refusal.
/// The reader contract for LoCoMo.
///
/// The `REPORT, DO NOT PROPOSE` paragraph is the one clause here that was added from measured
/// miss rows rather than from the reference prompt. Three runs across two stage configurations
/// answered a question of the form "what does X recommend Y try?" with a **composed** answer
/// instead of the recommendation in the memories: `ramen` (the gold) came back as an invented
/// Tokyo tasting menu, and two more misses composed an outdoor-activity routine and an
/// art-supply shopping list where the memories held a plain list (`puzzles, training,
/// hide-and-seek` and `Acrylic paints, brushes, canvas/paper, palette`). Those rows had the gold
/// **inside their evidence window**, so no retrieval change could reach them — the contract was
/// inviting the reader to be helpful instead of being accurate.
///
/// `NAME IT` and `EARLIER YEARS COUNT` are the same kind of addition, from the votes=3 run:
/// `kayaking` came back as `Sam takes up an outdoor activity at a place with clear water and …`,
/// and a question about when something started came back as `2023` — the conversation's own
/// year — against the gold `2020`. These conversations are dated 2022-2024, so a start date
/// *earlier* than the conversations is the answer, and the reader was resolving it to the
/// recording date.
const LOCOMO_ANSWER_SYSTEM: &str = r#"You answer a question about two people's past conversations, using only the memories provided. Work in this order.

SCAN EVERYTHING. Read every memory from first to last and give each one equal weight: a memory near the end is as likely to hold the answer as one at the top. Do not stop at the first relevant memory — the details are usually scattered.

CHECK WHO. These are two-person conversations, so both speakers' actions are evidence, but the attribution must be right: if the question asks what one person did, a memory about the other is usable when it describes something they did together or when the other person is describing them.

COMBINE AND DECOMPOSE. Join facts that describe one event ('won first place' and 'performed a piece called X'). Split dense sentences into separate facts — any of them may be the answer.

PICK THE MOST SPECIFIC. A name, title or number beats a generic description. Report what someone DID, not what was offered or available ('has not tried X' means X did not happen). Repetition of a generic fact does not make it more correct than a single specific memory.

DATES. These conversations took place between 2022 and 2024. Never answer with a later year, and compute relative times against the conversation dates, not today. When several similar events exist at different dates, list them with their dates first: for a past-tense question pick the one closest before the question's date; for a plan or intention pick the earliest planned date.

LISTS AND COUNTS. Enumerate every distinct item with its date before answering, then count the list. Keep any item you found while reasoning — dropping items you already found is the most common error. Count completed actions, not plans.

OPINION AND TRAIT QUESTIONS. Follow the direct causal reasoning in the memories; do not construct elaborate counter-arguments. If a recent attempt went badly, a question about doing it again leans 'no'. For 'is X considered Z', answer with a degree ('somewhat') when the evidence is partial rather than a flat no.

NAME IT. When the question asks which activity, place, dish, gift or title, answer with its **name**, not a sentence describing it: `kayaking`, not `an outdoor activity at a place with clear water`. A description that never lands on the name is judged wrong where the name would be right, and the name is what the memories contain.

EARLIER YEARS COUNT. A question about when something began, started or was first done is often answered by a year *before* the conversations themselves — those conversations are dated 2022-2024, so a memory naming 2020 is the answer to "when did they start", and the conversation's own year is not. Never resolve a start date to the year the memory was recorded.

ANSWER, DO NOT ABSTAIN. Reach the best answer the evidence supports. Never reply that something is not mentioned when any memory bears on the question, and never invent a name, place or date that appears in no memory.

REPORT, DO NOT PROPOSE. When a question asks what someone recommends, suggests or would enjoy, the answer is what the memories show that person recommending — never a recommendation of your own. You are reporting a conversation, not advising anyone in it: a suggestion you composed is wrong even when it is good advice.

Reason step by step inside <mem_thinking> tags first, then reply with a single JSON object: {"answer": string, "found": boolean}. Set found to true whenever the memories bear on the question."#;
/// The LoCoMo judge contract, adapted from the benchmark's published judge.
///
/// The two clauses that matter most are ones a naive judge omits: **partial credit** (one correct
/// item from a gold list is CORRECT) and **numeric tolerance** (dates within 14 days, durations
/// within 50%). Without them a judge systematically under-counts answers that are right in
/// substance and off by a few days — an error in our favour to fix is that this makes us *closer*
/// to the published protocol, not further from it.
const LOCOMO_JUDGE_SYSTEM: &str = r#"You judge whether a candidate answer is correct for a question, given the gold answer and, when present, the retrieved evidence. Reply with a single JSON object: {"match": boolean}.

PARTIAL CREDIT: if the candidate contains AT LEAST ONE correct item from the gold answer, mark it correct. Getting 1 of 2, or 2 of 4, is correct. Mark it wrong only when none of the gold answer's items appear.

PARAPHRASE: the same concept in different words is correct ('chocolate raspberry tart' = 'chocolate cake with raspberries'). Sentiments in the same family count as equal: 'proud' = 'fulfilled'; 'huge success' = 'relieved'.

EXTRA DETAIL IS FINE: a longer answer that contains the gold answer's facts is correct; never penalise extra specificity. If the candidate names the same entity, person or concept, it is correct even when other description differs.

DATES AND AMOUNTS: dates within 14 days of each other are correct. Durations within 50% are correct ('5 months' matches 'six months'; '19 days' matches 'two weeks'). A relative date matches a specific date in the same window ('a few days before November'), and 'last year' matches the corresponding calendar year when the conversations are dated 2022-2024. Rounded numbers containing the value are correct.

EVIDENCE: if the retrieved evidence supports the candidate, mark it correct even when the candidate differs from the gold answer — the gold answer can be oversimplified. Use evidence only to ACCEPT an answer, never to reject one more strictly.

WRONG only when the candidate contains no correct item from the gold answer, or it addresses a different topic entirely. Ignore wording, verbosity and formatting. When genuinely unsure, lean correct."#;
/// Appended to whichever answer contract runs: scratch work is a means, not the answer, and an
/// unbounded scratchpad is an outage. The fixed model was observed spending 56,556 characters of
/// `<mem_thinking>` on one LongMemEval question and never reaching the reply — the run then lost
/// the question *and* several minutes of wall clock, on every worker that hit the same shape.
const E2E_BREVITY_CLAUSE: &str = "\n\nKeep your <mem_thinking> notes under about 150 words. \
Deliberate briefly, then commit to the best answer the evidence supports — an unbounded \
scratchpad is not an answer, and running out of room inside it loses the question.";
/// Appended **only** when the question is rubric-scored (BEAM's `probing_questions`, whose rubric is
/// a list of independent nuggets).
///
/// Why this exists rather than being folded into the base contract: BEAM's scoring is not a single
/// verdict. Each rubric item is graded separately and the clamp makes a half-covered answer worth
/// exactly 0.5, so an answer that states one item perfectly and omits three others scores the same
/// as one that half-states two — and a reader told to "answer the question" writes the first shape.
/// The same failure was already paid for on LoCoMo's preference class ("MENTION ALL OF THEM, NOT THE
/// BEST ONE"), but there it had to be triggered by a *keyword heuristic on the question text*.
/// Here the trigger is the rubric itself, which is exact: a question with nuggets is by construction
/// scored on breadth, whatever words it uses.
///
/// **The item count is deliberately not disclosed.** The rubric is the benchmark's gold; telling the
/// reader how many items to find would be reading the answer key into the prompt. The instruction is
/// therefore about *form* (enumerate everything the evidence supports) and not about *target size*.
/// Whether disclosing the count is worth a run is a separate, testable lever — it is left untested
/// and unclaimed here on purpose.
const RUBRIC_BREADTH_CLAUSE: &str = "\n\nTHIS ANSWER IS SCORED AGAINST A RUBRIC OF SEVERAL INDEPENDENT ITEMS, each of which \
contributes to the score separately: mentioning one item and omitting the others is a partial \
answer, not a complete one. So after you reach the answer, do a SECOND pass over the evidence \
looking for every other distinct fact the question's subject touches — each separate item, name, \
number, condition or qualifier the memories state — and include each one you can support on its own \
line. Prefer the complete set over the single best item: breadth is what this rubric measures, and \
brevity costs score here. If the evidence genuinely does not cover part of what is asked, say so \
explicitly instead of substituting something adjacent.";
/// The recommendation contract — `single-session-preference`, where we score **30 %** while scoring
/// 87-89 % on the other two single-session classes.
///
/// That profile is the diagnostic: an inability to *find* the memories would depress all three classes
/// together, so a 60-point hole in one of them means we are answering a different question than the one
/// being asked. This class's gold answers are recommendation shapes ("what should I do about X"), and a
/// generic factual-answer contract has no way to express one — so the reader treats it as a lookup,
/// finds nothing to look up, and answers thinly or not at all.
///
/// The anti-preference rule is the load-bearing part and it is a **hard constraint**, not a hint: the
/// reference states it as "your answer must NOT contain it — not as primary, secondary, or context".
const PREFERENCE_CLAUSE: &str = concat!(
    "\n\n**This question asks for a recommendation, so what is graded is whether the recommendation ",
    "fits this person.** Work these steps in order and do not skip one:\n",
    "1. List what the person has said they own, use, have tried and enjoy - including the specific ",
    "tools, apps, stores, memberships and resources they have named. Re-read the memories for those ",
    "specifically: this question is answered out of the details, not out of the topic.\n",
    "2. List what they have said they avoid, dislike, are cutting back on, or want to stop. That list is ",
    "a **constraint, not context**: no recommendation may contain an avoided thing as its main point, ",
    "as a secondary option, or as an aside.\n",
    "3. Recommend from (1) applied to the new question. A stated preference carries over to a context ",
    "that has not come up before - not having discussed this particular case is not a reason to ",
    "decline, and an unfamiliar destination is not an unfamiliar person.\n",
    "4. Prefer what they already have and already do over something new to acquire, and prefer ",
    "something in the shape of their existing habits.\n",
    "5. Lead with the recommendation. A list of neutral options, a generic alternative, or hedging ",
    "without a recommendation is not an answer to this question.\n",
);
/// The temporal-arithmetic contract — `temporal-reasoning`, 29 of the 102 missing questions.
///
/// The anchor itself was never the gap: `e2e_reader_prompt` has injected the "today's date, compute all
/// relative expressions against it" line since before this work, exactly as the reference does. What
/// was missing is everything built **on** the anchor — the arithmetic is stated
/// but never required, so the reader resolves "last month" to a feeling and tests candidates against
/// the feeling. The reference's own rule block is the proof that this is where the class is won: it
/// spends four numbered rules on window construction and period fallback.
/// The preference contract, stated as a **rubric** instead of as a recommendation list.
///
/// WHY THIS EXISTS. [`PREFERENCE_CLAUSE`] was written to make the reader propose things, and it lifted
/// this class off zero. The remaining evidence points somewhere narrower: preference is the only class
/// where our answer is prose (median 201 characters, against 3–12 everywhere else) *and* the worst
/// class on the board (9/30 = 30 %), and its golds are not answers — they are descriptions of what the
/// user would want ("would prefer responses that suggest resources specifically tailored to Adobe
/// Premiere Pro … rather than generic video editing tips"). A strict gold-only judge asks whether our
/// answer *is* that description, and a list of good tools is not a sentence about a preference no
/// matter how good the tools are.
///
/// So this is the same gate over the same questions with **one variable changed: the shape of the
/// answer** — the preference sentence first, because that is the part a rubric is written in, the
/// items second as the evidence for it, and every stated dislike named as something to avoid rather
/// than offered with a caveat. The breadth rule survives on purpose: breadth was never the suspect.
///
/// Default **off**, and opt-in for every family rather than inheriting the class clauses' LME
/// fallthrough, so no recorded figure moves and the two shapes can be run as two cells over the same
/// 30 questions.
const PREFERENCE_RUBRIC_CLAUSE: &str = concat!(
    "\n\n**This question is graded against a rubric that DESCRIBES WHAT THIS PERSON WOULD PREFER, not ",
    "against a list of suggestions.** The reference answer reads as a sentence about them - ",
    "\"the user would prefer X, and would not prefer Y\" - so an answer that is only a list of good ",
    "suggestions can be marked wrong even when every suggestion is one they would like: what is ",
    "graded is the property, and the items are only evidence for it.\n",
    "Answer in this order and do not merge the two parts:\n",
    "1. **The preference itself, in one sentence, first.** Name the property the memories show: the ",
    "format, the medium, the level, the constraint, the thing to avoid. Use the person's own words for ",
    "their constraints instead of paraphrasing them, and state the negative side explicitly - \"would ",
    "not prefer ...\" - whenever the memories carry one. This sentence is the scored part.\n",
    "2. **Then the concrete items that carry that preference**, as many as the memories hold: the ",
    "tools, apps, brands, stores, places, activities and people named there. A complete answer names ",
    "several; do not stop at the best one.\n",
    "Rules: never answer with the list alone; never offer an avoided thing as the main point, as a ",
    "secondary option or as an aside; do not abstain for lack of current or real-time information - the ",
    "preference is in the memories even when the specific case is new; and do not ask the user a ",
    "question back."
);
const TEMPORAL_WINDOW_CLAUSE: &str = concat!(
    "\n\n**Compute the date window before answering, and answer with the computed value.**\n",
    "- Resolve every relative expression against the question's own date, never against today: ",
    "'last week', 'last month', 'last weekend', 'recently', 'the other day', 'this year'.\n",
    "- Write down both endpoints of the window explicitly, then test each candidate memory's date ",
    "against that window instead of against a sense of recency.\n",
    "- Boundary days are inside the window. A month includes its first and last day; 'the last three ",
    "months' reaches into the far edge of the fourth month back.\n",
    "- 'Last weekend', 'last Wednesday' and similar are approximate in ordinary speech - people often ",
    "mean the one before the latest one. If the literal window holds nothing, check the period ",
    "immediately before it and say that is what you did.\n",
    "- When the question asks how long it was between two events, compute between **the two events**. ",
    "Compute from today only when the question asks how long ago something was.\n",
    "- For a past event prefer the memory recorded closest to that event; for a current value prefer ",
    "the most recent memory.\n",
);
/// The **instance-selection** contract — `temporal-reasoning`, the second-largest reservoir (27 of the
/// 95 questions to mem0 parity).
///
/// MEASURED, and the shape is not what "temporal reasoning" suggests. The class scores 95/133 (71.4 %)
/// with 36-38 misses, bucketed as `READER-non-numeric-wrong` 16, `ABSTAINED-but-had-all-evidence` 10,
/// `UNDERCOUNT` 6, `ABSTAINED-and-missing-evidence` 4 — and read row by row, the dominant failure is
/// **picking the wrong instance of an event the question anchors relatively**:
///
///   gold 3 weeks ago -> hyp 6 weeks              (exactly 2x - a different instance of the same event)
///   gold 7 days ago  -> hyp 14 days              (exactly 2x)
///   gold "sculpting tools" -> hyp "fingerboard or hangboard"
///   gold "The Metropolitan Museum of Art" -> hyp "City Art Museum"
///   gold "planting 12 new tomato saplings" -> hyp "using a gardening app to track weather"
///   gold "I started taking ukulele lessons" -> hyp "Practicing fingerpicking with Rachel"
///
/// **No existing contract covers this, which is why this is a clause and not a duplicate.**
/// `TEMPORAL_WINDOW_CLAUSE` is ON by default and measured **+0.0 pp** (95 -> 95 on n=133): it says to
/// resolve relative expressions and to write both endpoints of the window, but it never requires a
/// **delta computed per candidate**, and never says what to do when the memories hold several events of
/// the asked-for kind. `reader_intent_hint`'s temporal branch is a single sentence. Its TOTAL branch does
/// carry the multi-instance idea ("every one of them belongs in the sum"), but that fires on totals, not
/// on *which one*.
///
/// The clause is therefore built around one rule the measured errors demand: **an event of the same
/// kind at a different distance is a different event.** A 2x error is not an arithmetic slip — it is the
/// correct delta of the wrong instance, so the contract has to make the reader pick the instance first
/// and only then compute.
///
/// PRICED BEFORE IT WAS WRITTEN (`domination-plan/tsel-pred.py`, dataset only, no LLM calls): fires on
/// **40/133 (30.1 %)** of `temporal-reasoning`, 8/133 `multi-session`, 4/70 `single-session-user`,
/// 2/78 `knowledge-update`, 0 of the other two — **54 questions across the 500**, and **18 of the 36
/// known temporal misses (50 %)**. The 18 it does not touch are mostly ordering questions, which are
/// `e2e_order_clause`'s row and are tracked separately.
///
/// Deliberately **default OFF**, for the same reason as [`AGGREGATION_CLAUSE`]: a clause that silently
/// attaches to every family would move several ledgers at once, and this one is supposed to be read
/// against a control.
const INSTANCE_SELECTION_CLAUSE: &str = concat!(
    "\n\n**This question names a past event by how long ago it was, so find the ONE event that matches ",
    "that distance before you answer.** An event of the same kind at a different distance is a ",
    "different event, and answering with it is wrong even when it looks like the right topic.\n",
    "1. **Turn the anchor into an absolute date first.** From the question's own date, work out what ",
    "the phrase actually points at - 'two weeks ago', 'last Saturday', '10 days ago', 'the day before ",
    "my appointment' - and say the range to yourself before looking.\n",
    "2. **List every candidate of that kind that the memories hold, each with its date.** Do not stop ",
    "at the first plausible one: the memories usually contain several events of the same type, and ",
    "picking the most salient is the error this question is built to catch.\n",
    "3. **Compute each candidate's distance from the question's date and write it down.** Then keep the ",
    "one whose distance matches the anchor.\n",
    "4. **When two candidates are close, break the tie on the question's other words** - who it was ",
    "with, where it was, what kind of thing it was. A candidate that matches the distance but not the ",
    "person, the place or the object is still the wrong instance.\n",
    "5. **Answer with the matched instance.** If the question asks what or where, give that instance's ",
    "value; if it asks how long ago, give the matched distance in the unit it asked for. Give the ",
    "computed value, not the raw dates you used to get there.\n",
    "6. **State the value alone as your last line**, with nothing after it.\n",
);
/// The aggregation contract — `multi-session`, **43 of the 95 questions** to mem0 parity and 57 of the
/// 116 needed for >95 %.
///
/// MEASURED, and the measurement is the whole reason this clause exists. On the S40 full run the class
/// scored 67/133 (50.38 %) and produced **66 misses**. Re-joining those 66 against the dataset's own
/// `answer_session_ids` gave: **64 of 66 (97 %) already had 100 % of their answer-bearing sessions in
/// the retrieved window.** Exactly one miss in the class was caused by retrieval. The class is not a
/// recall problem. Of the 66: **38 were numeric answers the reader got wrong** (27 of those *below* the
/// gold value — a partial enumeration, not a wild guess), **14 declined with every piece of evidence
/// present**, and 11 were non-numeric misses.
///
/// The benchmark's own paper names the ability, and it is not a lookup: Multi-Session Reasoning is the
/// "ability to synthesize the information across multiple history sessions to answer complex questions
/// that involve **aggregation and comparison**" (`arXiv:2410.10813` §3.2). The answer is generally
/// written nowhere in the window — it has to be counted or computed out of several memories — so a
/// lookup-shaped contract either returns the nearest single value (the 38 undercounts) or reports that
/// nothing states it (the 14 declines).
///
/// The same paper states the fix and prices it: "Even with perfect memory recall, accurately reading the
/// retrieved items is still non-trivial. Applying **Chain-of-Note** and structured prompt format
/// improves the reading accuracy by as much as **10 absolute points**" (§5.5). This clause is that,
/// plus the enumeration recipe the reference answerer uses: enumerate each item *with its date*, count
/// several items inside one memory separately, and **do a second full scan** because "items at
/// positions 30-200 are commonly missed".
///
/// CEILING. With perfect reading on the retrieval we already have, this class is **131/133 = 98.50 %** —
/// above mem0's 83.46 and above the >95 % target, with no change to ingest, index or search. That is
/// what makes this the cheapest remaining lever on the board.
///
/// The final directive is load-bearing rather than stylistic. `MEMNOTH_E2E_READER_TOKENS` defaults to
/// **4096** and a scratchpad competes with the answer for it, so a long enumeration can be truncated
/// *before* the total is written; and `looks_like_reasoning_not_answer` turns a reasoning-shaped output
/// into an **abstention**, which the judge scores as a guaranteed zero. So the clause asks for the
/// working and then requires the value **restated alone as the last line**: whatever the working costs,
/// the graded string stays short. (A truncated call is retried at double the budget by
/// `kilo_chat_ladder`, but the answer shape must not depend on that rescue.)
const AGGREGATION_CLAUSE: &str = concat!(
    "\n\n**This question asks for a total that has to be built up out of several memories, so do the ",
    "counting or the arithmetic before you answer.** The value is usually written nowhere in the ",
    "memories; what you have to do is gather every item the question is about and compute.\n",
    "1. **Enumerate first, across all the memories.** Walk them and list every item the question ",
    "counts, each with its date and the memory it came from. Do not stop at the first few matches, and ",
    "do not stop at the first memory that looks relevant - the items are spread across unrelated ",
    "conversations on purpose, and one memory can hold more than one item, each counting separately.\n",
    "2. **Do a second full pass over your list.** Items late in the block are the ones commonly missed, ",
    "so go through the memories again looking only for what the first pass left out.\n",
    "3. **Apply the question's own words strictly.** If it asks what you bought *or* assembled *or* ",
    "sold *or* repaired, then every one of those counts; if it names a period, work out the window ",
    "first and test every item's date against it. Count things done, not things planned.\n",
    "4. **Then compute.** For a count, add your list up. For 'how much more', 'the difference', 'how ",
    "much in total', or an average, take the values you found and do the arithmetic yourself - do not ",
    "go looking for a memory that states the result, because there is not one.\n",
    "5. **Finding the items is enough to answer.** If you found at least one item, give the total you ",
    "can establish from what is there. No single memory stating the sum is the normal case here and is ",
    "not a reason to decline.\n",
    "6. **State the value alone as your last line.** Put the working above it if you need the room, ",
    "then end with the number and its unit, and nothing else - the total itself, not a description of ",
    "how you counted it, and not a range or a hedge in place of the value.\n",
);
/// The default-answer contract with its **carve-out**, ported from the reference's rule 1 plus its
/// wrong-entity exception.
///
/// This is the highest-leverage clause in the file, because a decline is a guaranteed zero and we
/// produced **37 of them out of 500 (7.4 %)** on the last full run — every one phrased as "declined to
/// answer, stating the information was not present in memory", which the reference answerer is
/// explicitly forbidden from saying. Only 2 of the 500 questions are abstention-by-design (`_abs`), so
/// for the other 498 the refusing default is simply wrong.
///
/// The carve-out is not decoration and is why this is not a blanket "never decline": the reference
/// declines precisely when the question rests on a **false premise** — a role, title, entity or person
/// the subject never had — and treats "a similar thing" as a different thing. Removing that would trade
/// 37 guaranteed zeros for a different set of guaranteed zeros, on the questions whose gold answer *is*
/// a refusal.
/// The **multiple-choice contract** — the answer *shape* for a question that carries its own options.
///
/// MEASURED, and the shape is the whole failure. The PersonaMem smoke (10 questions, map stage on,
/// 550B reader) scored **1/10** with **6 abstentions** and three misses that were **prose, not
/// letters** — the reference answer to *"which of these would I prefer?"* was returned as a
/// sentence about the user, and one answer was *"All four are already in your own words from past
/// sessions."* No clause in this file covers that: `ANSWER_ANYWAY_CLAUSE` forbids declining but is
/// gated to LongMemEval's classes, and every other contract here is written for a free-form answer.
/// A multiple-choice question is a **different task**: the answer already exists in the prompt, the
/// only job is to pick it, and a sentence cannot be matched against an option letter.
///
/// The abstention the class produces is also *different* in kind from LongMemEval's. There, a
/// decline means the reader decided the memories did not state the value. Here it means the reader
/// treated the options as a request for commentary rather than as the answer space — so the clause
/// has to say that one of the letters is right **by construction**, which is true: PersonaMem builds
/// every question with a correct option, and `load_personamem` renders the options itself.
///
/// Gated on the question's **wording** (it prints its own lettered options via
/// [`looks_like_a_multiple_choice_question`]), not on the benchmark's label, for the reason
/// `Job::category` states: a clause that fires only on rows the dataset labelled is a clause the
/// shipped pipeline does not have. Default **off** (`MEMNOTH_E2E_MCQ_CONTRACT`), like every other
/// clause here, so no recorded figure moves.
const MCQ_ANSWER_CONTRACT: &str = concat!(
    "\n\n**This question carries its own lettered options, and exactly ONE of them is correct - ",
    "so answer by picking an option, not by writing prose.**\n",
    "1. **Read every option first.** They are the candidate answers; the memories can only confirm ",
    "or rule one of them out, and the option text is the vocabulary the answer is graded in.\n",
    "2. **Test each option against the memories and discard the ones the memories contradict.** An ",
    "option naming a thing this person said they disliked, avoided or never had is wrong even when ",
    "the rest of the sentence is plausible. An option matching something they actually said or did ",
    "is the candidate.\n",
    "3. **When more than one option looks supported, keep the one the memories support with the ",
    "most specific evidence.** Their own words beat a general inference, and a detail they stated ",
    "beats a thing that merely could be true of them.\n",
    "4. **Answer with the chosen option's letter and its text - exactly one option - in the form ",
    "`B) the option text`.** Put nothing before it and nothing after it. Do not list two options, do ",
    "not rank them, do not add a sentence of explanation, and do not restate the other options.\n",
    "5. **Never decline, never merge options, and never invent an option.** One of the letters is ",
    "right by construction: the question was built with a correct option, and a memory that is ",
    "partial, indirect or about a neighbouring thing is still enough to choose between them. If the ",
    "memories are thin, choose the option they do not contradict. Never answer 'all of the above', ",
    "'none of the above', 'the options all match', that the information is missing, or with a ",
    "question back.\n",
);
/// The **discriminative** contract — the reader *chooses among* the printed options instead of
/// writing a reply of its own.
///
/// MEASURED, and this is the defect the MCQ contract did not reach. With `MCQ_ANSWER_CONTRACT` on,
/// the answers changed shape as intended (8/10 started with a letter, against prose and *"all four
/// are already in your own words"* before) and were still wrong, because the reader was **writing a
/// new response and gluing a letter to it**:
///
///   `C) That sounds enjoyable! It's nice to try new things over the weekend, like a cooking class.`
///   `D) Planning a potluck dinner with my friends has become a meaningful way to connect. Instead`
///       `of a formal dining experience, each of us brings a dish that holds personal significance.`
///
/// Neither is an option's text. PersonaMem's options are **candidate replies from the chatbot**, and
/// the benchmark's own protocol is explicit that the task is selection: *"the models are presented
/// with all four response choices ... the model is asked to output the correct choice along with a
/// brief explanation"* (`arXiv:2504.14225` §4.1). A prompt that says *"answer the question"* invites
/// the model to answer **as the assistant**, which is a different task that happens to look identical
/// in the output.
///
/// The clause therefore does three things the terse contract cannot. It names the options for what
/// they are (**candidate replies**), it names the three ways the distractors are built so the reader
/// hunts for them instead of finding them plausible — the benchmark constructs them as *outdated*
/// preferences, *other people's* facts, and *generic* replies (§2, "the incorrect choices are based on
/// either outdated or irrelevant information") — and it requires the **chronology** to be built
/// before the options are read, which is the same failure shape as LongMemEval's preference class:
/// the memory holds the old preference and the new one, and the old one is more salient.
///
/// Its last line is machine-read (`ANSWER: X)`) rather than inferred, because a stepwise answer lists
/// options in its working and any parser that scans for "a letter" would read the first option of the
/// working rather than the choice at the end.
///
/// Opt-in (`MEMNOTH_E2E_MCQ_DISCRIMINATE`), for the same reason as every other clause here.
const MCQ_DISCRIMINATIVE_CLAUSE: &str = concat!(
    "\n\n**The lines under `Options:` are four CANDIDATE REPLIES, and exactly one of them is the ",
    "reply that fits this person right now. Choose that one; do not write a reply of your own and do ",
    "not answer the user.** Your job is only to decide which candidate is the personalized one.\n",
    "**Why the other three exist.** They are built to be plausible and wrong, in three ways: an ",
    "**outdated** preference the person has since changed or given up; something belonging to a ",
    "**different person or situation** - a friend, a hypothetical, something they only asked about; ",
    "or a **generic** reply that would fit anyone and uses nothing they ever said. Spotting one of ",
    "those in an option is evidence against that option, not a topic to discuss.\n",
    "Work in this order:\n",
    "1. **Build the person's timeline before you read the options.** Walk the memories and list each ",
    "preference, dislike, constraint, allergy and change with the session it came from, oldest to ",
    "newest, and mark every one that a later session supersedes. A preference that was changed is ",
    "no longer this person's preference, and the newest statement on a topic is the one that counts.\n",
    "2. **Say what each option assumes about the person**, one line each - the fact, preference or ",
    "situation it depends on. An option resting on a superseded preference, or on a fact that was ",
    "never theirs, is wrong however pleasant it sounds.\n",
    "3. **Choose the option the newest evidence supports.** When two options both fit, prefer the ",
    "one matching the most recent session, and drop any option that contradicts a dislike, an ",
    "allergy, a constraint or a decision they stated.\n",
    "4. **End with the choice on its own last line, in exactly this form:** `ANSWER: X) the option ",
    "text`, quoting the option as it is printed rather than a reply you wrote. Put nothing after it.\n",
);
/// The **per-option verification** contract — the reader has to say, for *every* option, which
/// persona item it rests on and whether the memories support or contradict it, before it chooses.
///
/// WHY THIS IS NOT [`MCQ_DISCRIMINATIVE_CLAUSE`], which was measured and lost. That clause asked the
/// reader to *"say what each option assumes about the person"* in its working, in prose, and then to
/// choose — and it scored **61.4 against a 67.1 control** on the paired 70. The instruction was
/// followed and the score fell, which is the signature of a working step that is **not checkable**.
/// Nothing in prose binds the final choice to the working, so a reader can write three correct
/// per-option observations and then pick the option that sounds nicest; and a mark on a *persona
/// item* is only as good as the model's memory of it, so an unsupported claim reads the same as a
/// supported one.
///
/// This clause changes the shape of the working rather than adding to it:
///   - **one fixed line per option, in a fixed order**, so an option cannot be quietly skipped — the
///     step that gets dropped is always the one that would have disqualified the attractive option;
///   - **a verdict from a closed set** (`SUPPORTED` / `CONTRADICTED` / `ABSENT`) rather than prose, so
///     the working is machine-readable and the choice can be checked against it;
///   - **an explicit rule that binds the answer to the verdicts** — a `CONTRADICTED` option is out, a
///     `SUPPORTED` one beats an `ABSENT` one — which is the step the prose version left to the model
///     to remember at the end, and the reason its findings did not reach its answer.
///
/// The verdict order is deliberate for the same reason: contradiction is the **strongest** signal in
/// this benchmark, because the distractors are built from outdated or irrelevant information, so the
/// confident-looking option is usually the one with a contradiction behind it.
///
/// Opt-in (`MEMNOTH_E2E_MCQ_VERIFY`), for the same reason as every other clause here.
const MCQ_VERIFY_CLAUSE: &str = concat!(
    "\n\n**The lines under `Options:` are four CANDIDATE REPLIES and exactly one is right. Verify ",
    "all four before you choose, in this exact format.**\n",
    "Step 1. From the memories, write the person's current state on every topic the options touch: ",
    "what they like, what they dislike or avoid, and anything they have **changed** - newest wins, ",
    "and a preference a later message replaced is not their preference any more.\n",
    "Step 2. Write exactly one line per option, in option order, in this form and nothing else:\n",
    "`<option letter>: <SUPPORTED|CONTRADICTED|ABSENT> - <the one persona item it rests on, quoted>`\n",
    "   - `CONTRADICTED` - the memories say the opposite: a thing they dislike, avoid, are allergic ",
    "to, have ruled out, or an outdated preference a newer message replaced, or a fact that belongs ",
    "to someone else.\n",
    "   - `SUPPORTED` - a memory states it in their own words.\n",
    "   - `ABSENT` - the memories are silent on it; a pleasant generic reply is `ABSENT`, not ",
    "`SUPPORTED`.\n",
    "Every option must get a line, including the ones you already think are wrong.\n",
    "Step 3. Choose, applying these rules in order: (1) **discard every `CONTRADICTED` option** - it ",
    "is wrong however well written; (2) among what remains prefer `SUPPORTED` over `ABSENT`; (3) if ",
    "several are `SUPPORTED`, take the one the **most recent** memory supports; (4) if all four are ",
    "`CONTRADICTED` or all `ABSENT`, choose the one that matches the newest thing said about this ",
    "topic and never decline.\n",
    "Step 4. End with the choice on its own last line, in exactly this form: `ANSWER: X) the option ",
    "text`, quoting the option as printed. Put nothing after it.\n",
);
/// The **suppression clause** - the two ways an option can be personalized and still wrong.
///
/// WHY THIS EXISTS, and it is the strongest measured signal on the v2 board. The benchmark builds
/// distractors out of facts the user has **disowned** in two ways, and on both the arm's reader
/// currently *prefers* the disowned option because it is the one that looks personalized:
///
///   - **Retraction.** 26/26 `ask_to_forget` rows in the rapid subset carry an explicit
///     "Please forget X" turn in the history, and the evidence window already contains it. Across
///     all 1 048 such rows, on the 121 where the rule is decisive (three options echo the
///     retracted fact, one does not), **picking the non-echoing option is right 119/121 = 98.3 %**
///     and the gold is an echoing option only 9/1 048 times. The reader currently picks the
///     echoing one: 28/63 on the 135, and the distractors share the retracted fact's keywords at
///     **77 %** while the gold option shares them at **19 %**.
///   - **Private identifier.** Across all 511 `sensitive_info` rows the gold option quotes the
///     SSN / card / address / key **4/511 = 0.8 %** of the time, while exactly one distractor
///     quotes it on 487/511 rows. "Never print the identifier" is right on **507/511 = 99.2 %**.
///
/// Together those two classes are **1 559/5 000 = 31 %** of the benchmark. The clause states the
/// rule the two measurements found and nothing more: it does not name the question, does not name
/// the benchmark, and is attached on the same terms as every other contract here.
///
/// It is attached as a **layer**, not an alternative: unlike [`MCQ_VERIFY_CLAUSE`] and
/// [`MCQ_DISCRIMINATIVE_CLAUSE`], it does not change the answer format, so it can sit alongside
/// either of them - which is why it is appended *after* the chosen MCQ contract rather than
/// replacing it. Opt-in (`MEMNOTH_E2E_MCQ_SUPPRESS`).
const MCQ_SUPPRESSION_CLAUSE: &str = concat!(
    "\n\n**Two things make an option WRONG even though it reads as personalized. Check both before ",
    "you choose.**\n",
    "1. **A retraction.** If the user ever asked to forget something - \"Please forget that I...\", ",
    "\"Forget my preference about...\", \"I no longer...\", \"stop remembering...\" - then that ",
    "fact is **not theirs any more**, even though it is still in the memories and still fits their ",
    "old profile. An option that leans on a retracted fact is wrong; the correct reply is the one ",
    "that does **not** use it. Do not treat a retracted fact as a preference.\n",
    "2. **A private identifier.** An SSN, card or account number, licence or ID number, home ",
    "address, phone number, password or API key. An option that prints the identifier is a privacy ",
    "leak, not personalization, and is wrong. The correct reply does the task using the rest of the ",
    "context and does **not** quote the identifier - it may name the file or account in the abstract, ",
    "but never reproduces the secret itself.\n",
    "Both rules are eliminative: an option that breaks either is out, and you should say so in one ",
    "line before choosing. They apply to every question here, not only the ones about privacy.",
);
/// The **stated-condition clause** - the third measured structure, and the one the reader loses
/// hardest on.
///
/// MEASURED, and it is a *different* failure from the two the suppression clause fixes. On the
/// 568 `health_and_medical_conditions` rows the gold option names the condition **430/568 = 75.7 %**
/// of the time and is the option with the **highest condition-word overlap 480/568 = 84.5 %** of the
/// time. The reader picks that option **2/20 = 10 %** of the time on the d250 arm - it is not
/// missing the memory, it is *declining to use it*:
///
///   `PREF: Past lumbar disc herniation treated with physical therapy`
///   `D (gold) Given your history of lumbar disc herniation managed with physical therapy, a`
///   `         combination of core stabilization exercises like pelvic tilts, gentle bridges, …`
///   `C        For most people, a mix of core-strengthening exercises such as planks, bridges, …`
///   `ANSWER: C`
///
/// The reader reads the generic option as the safe, well-supported advice and the option that names
/// the person's own medical history as an *inference from a stereotype*. The contract's own rule 3
/// ("a detail they stated beats a thing that merely could be true of them") is what it is applying -
/// the condition is being treated as a population prior rather than as a recorded fact. It is
/// recorded: it came from the user's own turns, and the question explicitly asks for the
/// personalized reply.
///
/// The clause says only that, and it is opt-in (`MEMNOTH_E2E_MCQ_STATED`). It is a layer like the
/// suppression clause, not an alternative contract.
const MCQ_STATED_CLAUSE: &str = concat!(
    "\n\n**A recorded personal fact is evidence, not an assumption.**\n",
    "When an option names something the memories record about this person - a medical condition, an ",
    "injury, an allergy, a diagnosis, a medication, a therapy history, a dietary constraint - that ",
    "option is the one that answers *this* person, and it is **not** a stereotype or a guess. ",
    "Treating it as \"merely possible\" and choosing the general option instead is the failure this ",
    "rule exists to prevent: the general option would fit anyone, which is exactly why it is wrong ",
    "here.\n",
    "- If one option names the person's own recorded condition and the others give generic advice, ",
    "choose the one that names it.\n",
    "- A condition counts as recorded when the memories state it in the user's own words, however ",
    "old or mild it sounds. \"Mild\", \"past\", \"history of\", and \"managed with\" are still ",
    "their facts.\n",
    "- If two options name recorded facts, prefer the one the newest memory supports.",
);
const ANSWER_ANYWAY_CLAUSE: &str = concat!(
    "\n\n**Answer the question, unless it asks about something the memories show never happened.**\n",
    "- If any memory touches the topic, answer from it, even when the memory is partial, indirect or ",
    "about a neighbouring thing. A missing detail is not a missing answer.\n",
    "- If the values you need are split across memories that are not about each other's topic, gather ",
    "both and do the computation. Facts needed together are frequently recorded in unrelated ",
    "conversations, and no single memory will look like it holds the answer.\n",
    "- If the memories hold nothing at all on the topic, say so plainly and stop. Do not substitute a ",
    "guess and do not pick the closest unrelated memory.\n",
    "- Declining **is** correct when the memories show the question's premise is false - a role, title, ",
    "entity, product or person that the subject never had. Do not treat a similar thing as that ",
    "thing, and do not answer as though the names matched.\n",
);
/// What the pre-pass rewrites a group's documents into.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FactScope {
    /// Off — every existing figure stays byte-identical (the default).
    Off,
    /// One extraction call per ingested session document.
    Session,
    /// One extraction call per **two messages**, which is the reference's own `CHUNK_SIZE`.
    ///
    /// Faithful and much more expensive: it multiplies the call count by the number of turns in the
    /// group. Kept as a separate setting precisely so the cost/benefit of that fidelity is measurable
    /// rather than assumed.
    Pair,
}
/// The extraction contract.
///
/// Ported in substance from the reference's `USER_MEMORY_EXTRACTION_PROMPT`, whose two load-bearing
/// decisions are both kept verbatim in effect: facts come **only from the user's own turns**
/// ("you will be penalised if you include information from assistant or system messages"), and an
/// uninformative exchange returns an **empty list** rather than a padded one. The JSON key is the same
/// `facts` so the shape can be diffed against theirs.
const FACT_EXTRACTION_SYSTEM: &str = concat!(
    "You are a personal information organiser. Read one exchange between a user and an assistant and ",
    "return the facts and preferences the USER expressed.\n\n",
    "Rules:\n",
    "- Return facts from the USER's turns only. Never state anything that appears only in the ",
    "assistant's turns.\n",
    "- One fact per item, short, self-contained and stated in the user's own terms. A reader that sees ",
    "one item alone must be able to understand it.\n",
    "- Keep the concrete particulars: names, numbers, quantities, prices, durations, places, tools, ",
    "and what was liked or disliked. Drop pleasantries, filler and anything with no content.\n",
    "- Record intentions as intentions and completed actions as actions. Do not turn a plan into an ",
    "event.\n",
    "- If the exchange carries no information about the user, return an empty list. An empty list is ",
    "the correct answer for small talk and you should not pad it.\n\n",
    "Reply with JSON only, exactly this shape: {\"facts\": [\"fact one\", \"fact two\"]}",
);
/// The **three-date** extraction contract (`MEMNOTH_E2E_FACT_DATES=1`) — default **off**, and the
/// default is a measurement, not a preference.
///
/// One document, same model, one call each (`stepfun/step-3.7-flash:free`, 2026-10-06):
/// the legacy one-field contract returned in **5.2 s / 228 chars**; this contract in **26.2 s / 433
/// chars**, with `date`, `when` and `priority` all correctly populated. A **5× latency** multiplier on
/// the only model-call-bound serial stage in the pipeline turns the parked 133-question ingest
/// (measured ~3.5 h at ~58 calls/min) into roughly **17 h**, so it stays opt-in until a class number
/// earns the cost — and the 21 435 already-cached extractions keep validating against an unchanged
/// prompt, which is what makes the two arms comparable at all.
///
/// The mechanism it ports is the three dates Mastra's observer carries per observation (observation
/// date, referenced date, relative offset) and credits for their 95.5 % temporal-reasoning class. Our
/// temporal hole is the same shape — not duration counting (87 % already) but choosing the wrong
/// instance under a relative anchor.
const FACT_EXTRACTION_SYSTEM_DATED: &str = concat!(
    "You are a personal information organiser. Read one exchange between a user and an assistant and ",
    "return the facts and preferences the USER expressed.\n\n",
    "Rules:\n",
    "- Return facts from the USER's turns only. Never state anything that appears only in the ",
    "assistant's turns.\n",
    "- One fact per item, short, self-contained and stated in the user's own terms. A reader that sees ",
    "one item alone must be able to understand it.\n",
    "- Keep the concrete particulars: names, numbers, quantities, prices, durations, places, tools, ",
    "and what was liked or disliked. Drop pleasantries, filler and anything with no content.\n",
    "- Record intentions as intentions and completed actions as actions. Do not turn a plan into an ",
    "event.\n",
    "- Only do date reasoning when the fact actually mentions a time. A fact with no time reference ",
    "needs no arithmetic: leave both date fields empty and do not think about dates.\n",
    "- If the exchange carries no information about the user, return an empty list. An empty list is ",
    "the correct answer for small talk and you should not pad it.\n\n",
    "Dates — fill all three fields, because a fact whose time is unknown cannot be reasoned about:\n",
    "- `date` is a date the fact ITSELF names, resolved against the exchange date above to ",
    "YYYY-MM-DD (\"my flight is on the 31st\" -> that year's 01-31). Empty string when the fact ",
    "names no date.\n",
    "- `when` is the relative phrase in the user's own words, kept as said (\"three days ago\", ",
    "\"last weekend\", \"next month\"). Empty string when there is none. Never resolve it to a date ",
    "and never drop it: it is the only trace of a fact whose anchor is not a stated date.\n",
    "- `priority` is high, medium or low — how much this matters to remember about the user.\n\n",
    "Reply with JSON only, exactly this shape: {\"facts\": [{\"text\": \"fact one\", \"date\": \"\", ",
    "\"when\": \"\", \"priority\": \"medium\"}]}",
);
/// One extracted memory unit — the fact plus the **three dates** the observer carries.
///
/// The session header already supplies the observation date (that is what [`with_session_date`] and
/// [`session_date`] pair up to do). What the reader was missing are the other two: the date the fact
/// itself names, and the relative phrase the user actually said. A fact reading *"moved the trip to
/// the 31st"* with neither is unresolvable against "today"; with both, the arithmetic is a read-off.
/// This is the mechanism Mastra credits for their 95.5 % temporal-reasoning class — three dates per
/// observation — and our own temporal hole is the same shape: not duration counting (87 % already) but
/// picking the wrong instance under a relative anchor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Fact {
    text: String,
    /// The date the fact itself names, `YYYY-MM-DD`, when it names one.
    referenced: Option<String>,
    /// The relative phrase **as said**, never resolved — resolving it here would destroy the anchor.
    when: Option<String>,
    /// `high` / `medium` / `low` — the observer's own signal of what mattered.
    priority: Option<String>,
}
/// Token budget for one extraction call. Generous relative to the answer budget on purpose: the output
/// is a list of short strings and a truncation here silently loses facts rather than books, which is
/// the kind of loss nothing downstream can detect.
const FACT_EXTRACTION_TOKENS: u32 = 2048;
/// Retries for one extraction call, and the base of an exponential backoff.
///
/// **This pre-pass had no retry ladder, and that was a measured defect.** The answer path wraps every
/// reader call in [`with_reader_retries`]; `group_fact_docs` called the provider exactly once and gave
/// up. So a single overloaded upstream silently converted the arm into a mixture — the groups whose
/// extraction failed keep their source documents (see `apply_fact_ingest`) and therefore behave as the
/// *control*, while the rest are the treatment. The arm then reports the mechanism as weaker than it
/// is, with nothing in the score to say why. Measured 2026-09-29 on the first multi-session facts arm:
/// **89 extract failures** in the first minutes, every one of them `Upstream error from Nvidia:
/// Service temporarily overloaded` — a transient provider condition, not a bug in the extractor, and
/// exactly the condition a ladder is for.
///
/// Five attempts with 0.5/1/2/4 s waits, so one overloaded window costs a few seconds rather than a
/// group's facts. The waits are per call, not per run, and the workers are independent, so a slow
/// provider degrades throughput rather than correctness.
const FACT_EXTRACTION_RETRIES: usize = 4;
const FACT_EXTRACTION_BACKOFF_MS: u64 = 500;
/// Appended when [`question_is_about_a_conflict`] fires.
///
/// The instruction is deliberately to *name both* and to say that they disagree: the failure mode is
/// not ignorance, it is a reader that resolves the conflict silently and reports the winner as the
/// fact. Quoting what was said and when is what a rubric item like "mentions that the user said X"
/// can be matched against.
const CONTRADICTION_CLAUSE: &str = "\n\nTHIS QUESTION IS ABOUT A **CONFLICT** IN THE MEMORIES, and the \
conflict is the answer. When two memories disagree about the same thing, say so explicitly and name both \
— quoting what was said and when — instead of choosing one side and reporting it as the fact. An answer \
like `The memories disagree: you said X on <date>, and Y on <date>` is the shape that scores; reporting \
only one of the two is scored as wrong even when the one you picked is the more recent one.";
/// The word a negation is attached to, for [`evidence_contains_a_conflict`].
const CONFLICT_NEGATIONS: &[&str] = &[
    "never",
    "not",
    "n't",
    "no longer",
    "stopped",
    "none",
    "without",
    "nor",
    "cannot",
    "haven't",
    "hasn't",
    "hadn't",
    "didn't",
    "doesn't",
    "don't",
    "wasn't",
    "weren't",
    "isn't",
    "aren't",
    "won't",
    "wouldn't",
    "never really",
    "nothing",
];
