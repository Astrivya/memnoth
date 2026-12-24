/// Completion calls the atomic-fact pre-pass made, and how many facts came back from them.
///
/// Counted separately from the reader and judge because this is the one stage that spends model calls
/// **before** a single answer exists. A run whose `fact_calls` is 0 with `MEMNOTH_E2E_FACTS` set is a
/// run where the rewrite never fired and every number below it is the old pipeline's — the failure
/// shape this file keeps having to guard against.
static E2E_FACT_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_FACTS_WRITTEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Extraction calls that failed and contributed nothing, and facts dropped as duplicates.
///
/// `fact_errors` non-zero means the store is thinner than the extractor intended, which is a memory
/// defect wearing a retrieval costume: the question would then be scored against a window that is
/// missing facts nothing in the pipeline will report as absent.
static E2E_FACT_ERRORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_FACTS_DEDUPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Extraction calls that only succeeded on a retry.
///
/// Separate from [`E2E_FACT_ERRORS`] because the two describe opposite situations: errors mean the
/// store is thin, retries mean it is whole but the provider was degrading — and only the first of
/// those licenses reading a small effect as "the mechanism does not work".
static E2E_FACT_RETRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Chunks the map stage delivered **verbatim** instead of asking a model to re-extract them.
///
/// Non-zero only when the fact pre-pass has rewritten the corpus *and* `MEMNOTH_E2E_FACT_PASSTHROUGH`
/// is on. The two stages were doing one job twice: the pre-pass turns each exchange into short dated
/// items, and the map stage then asked a model to summarise those items again — measured at **85 %
/// empty replies** on the arms that preceded this one (`map_empty_replies` 5.60 of 6.62 calls per
/// question), i.e. the stage was discarding most of what the pre-pass had just produced. Passing the
/// items through is what makes the pre-pass a *counting* mechanism instead of a second summariser:
/// the question is "how many", and a summariser is not a counter.
static E2E_MAP_PASSTHROUGH: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Set once the fact pre-pass has replaced at least one group's documents with extracted facts.
///
/// The map stage keys its pass-through off this and not off the env var alone: `MEMNOTH_E2E_FACTS`
/// set on a run whose extraction produced nothing leaves the corpus holding *source* documents — the
/// pre-pass never empties a group on purpose — and passing those through verbatim would be a
/// different arm wearing this one's name.
static E2E_FACTS_APPLIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Completion calls served from the disk cache, and calls that had to be made.
///
/// Persisted because a cached run's *latency* is not the provider's, while its *score* is still
/// the model's — a report that cannot say which parts came from cache invites reading a 40-second
/// re-run as a 40-second benchmark, which is the one way the cache could mislead.
static E2E_CACHE_HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_CACHE_MISSES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Judge responses that carried **no readable verdict**, counted after re-asking.
///
/// This is not a "no". An empty completion (the allowance can be spent inside the model's own
/// reasoning), prose with no JSON object, or a transport failure that survived the retry ladder
/// leaves the question *unmeasured* — and the scoring path used to record every one of those as
/// `match: false`. That is a fact about the harness printed as a fact about the answer: the same
/// conflation `READER_ERRORS` exists to prevent, one stage later in the same pipeline.
static JUDGE_UNREADABLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// How many times a judge whose response carried no readable verdict is re-asked before the
/// question is recorded as unmeasured. Three, not one: the two causes are a truncated completion
/// and a throttled call, and both usually answer on the next attempt.
const JUDGE_VERDICT_ATTEMPTS: usize = 3;
/// Appended to the judge's prompt on a **retry**.
///
/// WHY: the old loop re-asked the identical prompt, and a reasoning model that spent its allowance
/// thinking gives the same empty completion again — three identical requests, three unreadable
/// verdicts, and the row scored as a miss. Stating the output contract in the second request is the
/// difference between "asked three times, still unreadable" and a verdict, and it changes nothing
/// about what is being judged: the question, the reference answer and the hypothesis are untouched.
const JUDGE_FORMAT_NUDGE: &str = "\n\nYour previous reply contained no readable verdict. Reply with \
ONLY a JSON object and nothing else — no prose, no reasoning, no markdown:\n\
{\"match\": true} if the answer matches the reference answer, {\"match\": false} if it does not.";
/// Verdicts that a retry's format nudge recovered, and the counterpart of `JUDGE_UNREADABLE`.
///
/// Persisted because it decides whether the nudge is worth keeping: a run where this is 0 and
/// `judge_unreadable` is high has a cause the nudge does not address, and that is a fact about the
/// instrument worth seeing rather than assuming.
static JUDGE_RETRY_RECOVERED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Questions whose **first** search produced no usable evidence text.
///
/// Measured, and stable across runs: the entire abstention class of both 276-question
/// runs was four questions, and all four had a *zero-character* evidence window
/// (`conv-41-q60` "What are Maria's dogs' names?", `conv-43-q42`, `conv-47-q0`,
/// `conv-49-q96` — ordinary questions with content words in them). A zero-character
/// window is not a reader failure and not a memory failure: it is a retrieval call that
/// returned nothing the assembly loop could use, and it guarantees an abstention.
static E2E_EMPTY_WINDOWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Of those, how many the rescue ladder turned back into a real window. Reported next to
/// the count above so the pair reads as "16 windows were empty / 14 were rescued" rather
/// than one number that could mean either.
static E2E_EMPTY_RESCUED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Questions where the votes **disagreed** and a verification call was therefore made.
///
/// Voting answers "what did three samples say"; it cannot answer "is the majority right". The
/// residual failures after `votes=3` are exactly the ones a vote cannot fix — a count
/// (`3` against `once or twice a year`), a polarity (`Yes` against `No, James is a Liverpool
/// fan`), a wrong entity — because all three samples can be wrong together. Verification is the
/// second mechanism, and it is spent only where the votes actually differ, so the cost is a
/// fraction of one call per question rather than a fourth vote on everything.
static E2E_VERIFICATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Of those, how many the verification call **changed** the answer on. The pair is the whole
/// measurement: a verification pass that never changes an answer cannot have improved anything,
/// and one that changes most answers is a second reader rather than a check.
static E2E_VERIFY_CHANGED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Reader calls that failed **transiently** and then succeeded on a later attempt.
///
/// `(READER_RETRIES, READER_ERRORS)` is what separates "the gateway throttled us" from "the
/// reader cannot do this": the first counts votes that were *recovered*, the second those that
/// were *lost*. Before the retry ladder existed the first number could not exist at all, so
/// every transient failure landed in the second one and the report could not tell a queue from
/// a memory defect.
static READER_RETRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Reader **attempts** that failed — per attempt, not per call, so the circuit breaker sees the
/// ladder it is actually gating rather than the single failure the caller finally receives.
static READER_ATTEMPTS_FAILED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Reader attempts that succeeded, ever. The breaker's only positive signal: retrying is worth
/// doing while *something* is succeeding, and pointless when the provider is down.
static READER_ATTEMPT_OK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Total milliseconds spent waiting between attempts. Printed, because a ladder that silently
/// doubles a run's wall clock is a cost the report has to carry.
static READER_BACKOFF_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Set once the provider looks down rather than throttled; see `with_reader_retries`.
static READER_RETRY_DISABLED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Monotonic counter used to de-synchronise retries across the worker pool.
static READER_ATTEMPT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Set on the first reader failure of the run, so exactly one diagnostic is printed.
static READER_FIRST_FAILURE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
/// Map-stage calls that failed after every retry, i.e. session extracts that were never produced.
///
/// Counted separately from `READER_ERRORS` because a lost map extract degrades a *prompt* rather
/// than losing a question, and because before this it was invisible: the failed reply became
/// `None`, was skipped by the caller's `let Some(reply) = reply else { continue }`, and left no
/// trace in any counter — so the map stage could fail entirely and the run would still report a
/// clean reader.
static MAP_FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Live progress, so a long run is not a black box.
///
/// WHY: a 100-question run takes 15–25 minutes and, before this, printed nothing at all
/// until its summary — "is it feeding questions? how fast? how many are failing?" could
/// only be guessed from a CPU counter. `E2E_DONE`/`E2E_OK` are bumped per question and
/// `E2E_START` anchors the rate and ETA.
static E2E_DONE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Questions rescued from a total abstention by the second, refusal-closed reader pass.
/// Counted and printed because an abstention is the most expensive outcome in the lane and a
/// silent rescue would leave the rate unknown — the same reason `READER_ERRORS` exists.
static ABSTAIN_RESCUES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Rows that ended abstained **without ever being offered the rescue pass**, because their question
/// overlapped the window below the floor.
///
/// This is the number that makes the rescue gate auditable. `ABSTAIN_RESCUES` says how often the
/// second pass *ran and worked*; it cannot say how many declines never reached it, and that is the
/// larger half of the question. Both are now persisted — `ABSTAIN_RESCUES` was computed and printed
/// only when non-zero, so from the JSON alone "the pass never fired" and "the pass fired and failed"
/// were the same record.
static E2E_ABSTAIN_GATED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_OK: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
/// Map-stage telemetry: questions that qualified for the map stage, map calls made, and the
/// characters of extract actually placed in a reduce prompt. Global atomics for the same
/// reason `E2E_START` is one: the work happens on worker threads and the report is written
/// once, after they join. Counted rather than estimated, because a stage whose cost is not
/// in the output is a stage nobody can decide to keep.
static E2E_MAP_QUESTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_MAP_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_MAP_CHARS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Characters the map stage actually **read**, as distinct from `E2E_MAP_CHARS`, which is what it
/// wrote into the reduce prompt.
///
/// The pair is the instrument check for `MEMNOTH_E2E_MAP_FULL`: that mode's whole claim is that the
/// map reads *more* of each session, so an arm where this does not rise measured nothing — the same
/// check whose absence made a 8.5x ladder record itself as a 1.43x one.
static E2E_MAP_INPUT_CHARS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Map chunks that could not be resolved to their session's own documents and therefore fell back to
/// the retrieved slice. Persisted because a mode that quietly does nothing is indistinguishable from
/// a mode that does nothing *useful*.
static E2E_MAP_FULL_FALLBACKS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Characters the map calls actually **replied**, before the reduce prompt's cap is applied, and how
/// many replies were refusals.
///
/// Why this pair exists, and why it is separate from `E2E_MAP_CHARS`: across `iter10` the notes that
/// reached the reduce prompt were **259 characters per question** on the control arm and 437 on the
/// enumeration arm, out of a 4 000-character allowance, from 6.4 and 18.7 map calls respectively. A
/// stage that spends six model calls to add one percent of a question's window is either refusing or
/// being cut, and `E2E_MAP_CHARS` alone cannot tell those apart — it is measured **after** the join and
/// **after** the cap. These two are measured before both, so the next map arm can say which.
static E2E_MAP_REPLY_CHARS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_MAP_EMPTY_REPLIES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// Deterministic counting pass (`MEMNOTH_E2E_TALLY`): counting questions it fired on, item lines it
/// counted, the distinct count it arrived at, the characters it added to the reader prompt, and how
/// many counting questions it had nothing to count for.
///
/// Persisted because the pass's whole claim is arithmetic, so the record of a run has to show that the
/// arithmetic happened and over how much text — an arm where `tally_questions` is zero measured the
/// reader, not the pass, exactly as an arm where `map_input_chars` did not rise measured nothing.
static E2E_TALLY_QUESTIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_TALLY_LINES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_TALLY_DISTINCT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_TALLY_CHARS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_TALLY_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Map extracts that exceeded the room left in the reduce prompt's note allowance and contributed
/// only the part that fitted.
///
/// Persisted because it is the difference between two readings of the same low `map_chars`: notes
/// short because the map said nothing, and notes short because the join discarded what it said.
/// `iter11`'s `full` arm replied 1 006 characters per question and delivered 309, so this counter is
/// the one that says which of the two happened.
static E2E_MAP_NOTES_TRUNCATED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// **S6 persona-merge stage** (`MEMNOTH_E2E_PERSONA_MERGE`): questions it ran on, reader calls it
/// made, extract lines in and merged lines out, clusters the size cap split, clusters the
/// per-question call cap skipped, and calls that failed after retry.
///
/// Persisted for the same reason as the map counters: a stage whose cost is not in the output is a
/// stage nobody can decide to keep, and a merge pass that fires but merges nothing is
/// indistinguishable from one that is off. `lines_in -> lines_out` is the compression the stage
/// actually bought, and the two cap counters are the difference between "nothing merged" and
/// "nothing merged *because the caps fired*".
static E2E_PERSONA_MERGE_QUESTIONS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_CALLS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_LINES_IN: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_LINES_OUT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_SPLIT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_SKIPPED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PERSONA_MERGE_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// **The ingest-time persona profile** (`MEMNOTH_E2E_PROFILE`) — O-Mem's real design, moved to
/// where the v2 autopsy says the misses are: groups profiled, map calls made, deduped lines
/// produced, documents actually ingested, and the cluster→merge cost the pass spent building
/// them.
///
/// Persisted one step stronger than the question-time counters, because this pass adds
/// **documents** to the vault: its cost and its yield are properties of the run's haystack, not
/// of one question. A profile pass that fires and ingests nothing is indistinguishable from one
/// that is off unless the document count is printed beside the line count — and `groups` against
/// `docs` is what shows a persona whose history produced no extractable lines at all.
static E2E_PROFILE_GROUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_CALLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_LINES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_DOCS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_MERGE_CALLS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_SPLIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_PROFILE_FAILURES: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// How many rows were scored by each instrument, and how much of an `event_ordering` sequence
/// the answers actually named. The instrument mix is the diagnostic that catches the failure
/// this seam exists to remove — a family scored wholly by the generic judge reads as a
/// benchmark metric in the table while measuring a match verdict — and the coverage counters
/// separate "wrong order" from "half the events never mentioned".
static E2E_INTRINSIC: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_RUBRIC: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_ORDER_MENTIONED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_ORDER_TOTAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Citation coverage, for the FAMA attribution half. Counted only when the clause was actually
/// sent to the reader, so a run without attribution cannot report a citation rate of zero as if
/// the reader had failed at something it was never asked to do.
static E2E_CITED_ROWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_CITED_TOTAL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_UNCITED_ROWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// FAMA's two cells: answers that rested on a belief we had already dropped, and the subset of
/// those that were nevertheless *right* — the "lucky but invalid" case that Memora found the whole
/// field exhibiting, and that no retrieval or answer-match score can express.
static E2E_INVALID_RELIANCE: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static E2E_LUCKY_INVALID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static E2E_RELIANCE_CHECKED: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
/// **Why** the memories our answers rested on were no longer believed, tallied across the run.
///
/// FAMA's question is not only whether an answer rested on a dropped belief but why it was dropped
/// — a system that can only say "we no longer hold this" cannot answer "why did you stop".
/// `belief_at` is the only instrument here that carries a reason rather than a boolean, which is
/// why this tally is the thing a silent-overwrite memory (the field's normal behaviour) cannot
/// produce at all. A `Vec` rather than a pre-counted map so the worker never has to hold a lock
/// while it thinks; counting happens once, at report time.
static E2E_RECONCILE_REASONS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// Prints one progress line when it drops at the end of a question's body.
///
/// A drop guard rather than a call at the bottom of the loop on purpose: the body has
/// several exit paths (abstention, reader error, judge failure), and a question that
/// failed must be *visible*, not silently missing from the count — the whole point is
/// to know whether questions are moving.
struct ProgressTicket {
    total: usize,
    started: Instant,
}
impl ProgressTicket {
    fn new(total: usize) -> Self {
        Self {
            total,
            started: Instant::now(),
        }
    }
}
impl Drop for ProgressTicket {
    fn drop(&mut self) {
        let done = E2E_DONE.fetch_add(1, Ordering::SeqCst) + 1;
        let ok = E2E_OK.load(Ordering::SeqCst);
        let errors = READER_ERRORS.load(Ordering::SeqCst);
        let elapsed = E2E_START.get_or_init(Instant::now).elapsed().as_secs_f64();
        let rate = if elapsed > 0.0 {
            done as f64 / elapsed * 60.0
        } else {
            0.0
        };
        let eta = if rate > 0.0 {
            self.total.saturating_sub(done) as f64 / rate * 60.0
        } else {
            0.0
        };
        eprintln!(
            "memnoth e2e: {done}/{} ok={ok} ({:.0}%) errs={errors} q={:.1}s elapsed={:.0}s rate={:.1}/min eta={:.0}s",
            self.total,
            if done > 0 {
                ok as f64 / done as f64 * 100.0
            } else {
                0.0
            },
            self.started.elapsed().as_secs_f64(),
            elapsed,
            rate,
            eta,
        );
    }
}
/// Second judge, different model family (Google, when `GEMINI_API_KEY` is set).
/// Two families judging the same candidate/gold pairs on the same protocol:
/// if they agree, the verdict is not one model's taste; where they disagree,
/// we say so instead of picking the flattering one.
///
/// **Overridable, and switchable off, because the same key now also serves the reader.**
/// When the reader is Gemini the cross-judge is a *third* call per question against a
/// free-tier daily quota, and it buys nothing: it would be judging Gemini's answer with
/// Gemini, which is the one configuration the two-family design exists to avoid. So the
/// model comes from the environment and `MEMNOTH_E2E_JUDGE2=0` turns the whole arm off —
/// spending reader quota on a same-family cross-check is how a run dies at question 40
/// with a quota error that looks like a memory failure.
const E2E_JUDGE2_MODEL: &str = "gemini-3.6-flash";
/// The answerer contract, **aligned with the published LongMemEval answer prompt**.
///
/// The previous version of this lane said *only* "answer only from context, never guess",
/// and that instruction is what produced most of its miss rate. It was then extended with
/// six clauses about multi-hop and recency. Reading the reference prompt shows how far
/// short of it that fell: the published prompt is a **question-type-aware reasoning
/// scaffold** carrying eight mandatory behaviours, and the four that matter most were
/// absent here entirely.
///
/// | published clause | why it moves the number | in this lane before? |
/// |---|---|---|
/// | "Today's date is {question_date}. All relative time expressions MUST be computed relative to this date" | **133 of 500 questions are temporal-reasoning.** Without the question date, "how long ago" is unanswerable — the memory has dates, the question has a reference point, and the difference is the answer | **no — we never passed a question date at all** |
/// | "If memories contain the numbers needed to compute the answer, DO the computation. NEVER abstain when the raw data exists — even scattered across different conversations" | the failure mode is abstaining on a question whose inputs are all present | partly |
/// | counting discipline: enumerate with dates, count multiple items inside one memory separately, **do a second full scan because items late in the list are commonly missed** | counting questions fail on the *tail* of a long list, which one pass does not reach | no |
/// | "Pay close attention to the EXACT entity ... if the question names a specific variant and memories only mention a DIFFERENT variant, abstain" | abstention questions are scored, and a wrong-entity match is a confident wrong answer | no |
///
/// The `<mem_thinking>` scaffold is also from the published prompt and is load-bearing in
/// a way that is easy to miss: it is where the counting and date arithmetic happen, and
/// the harness strips it before judging. Asking for a JSON object *directly* removes the
/// scratch space those two question classes need.
const E2E_ANSWER_SYSTEM: &str = "You are a personal assistant answering from the user's \
stored conversation memories. The memories are grouped by the date they were recorded, each \
under a `--- date ---` heading.\n\n\
Rules, in priority order:\n\n\
1. ALWAYS TRY TO ANSWER — EXCEPT FOR AN ENTITY MISMATCH. If the topic appears in any memory \
— even indirectly, even scattered across unrelated conversations — answer using what you have. \
Do not refuse because one detail is missing. The single exception is rule 5 below, and it \
OVERRIDES this rule.\n\n\
2. COMPUTE, DO NOT ABSTAIN, WHEN THE RAW DATA EXISTS. If the memories hold the numbers \
needed (ages to subtract, prices to total, dates to difference), do the arithmetic and \
answer. This holds even when the pieces sit in different memories.\n\n\
3. MOST RECENT WINS. When two memories give conflicting values for the same fact, answer \
with the latest one exactly — never sum or average them. Memories about different people, \
contexts or periods are not conflicting.\n\n\
4. CONTEXT MUST MATCH. A value recorded while travelling is not the same as a routine \
value, and a general schedule may conflict with a specific weekday one: prefer the memory \
whose context matches the question's.\n\n\
5. THE EXACT ENTITY MATTERS, AND THIS OVERRIDES RULE 1. If the question names a specific \
person, pet, thing, variant, role or place and the memories describe a DIFFERENT one, the two \
are not the same and answering about the other is a wrong answer — not a partial one. This is \
where a memory question is decided: the set contains questions whose subject deliberately does \
not exist in the haystack, while a similar subject does. 'What is the name of my hamster?' with \
memories about a cat is unanswerable — the cat is not a hamster. 'When did I present a poster \
at the conference?' when the memories mention presenting at a *workshop* is unanswerable. \n\n\
When this fires, refuse, and in the refusal NAME the related thing the memories do describe \
(for example: 'You did not mention a hamster. You mentioned a cat.'). A refusal that names \
what is actually there is accepted as correct; a confident answer about the wrong entity is \
not, and neither is a refusal that stays silent about the mismatch. Do NOT stretch a role, \
title, quantity, or animal into the one the question asked about.\n\n\
6. TIME WINDOWS ARE GENEROUS. 'Last month' includes the current month so far; 'recent' \
reaches back years. If a literal window yields nothing, check the immediately preceding \
period.\n\n\
7. COUNTING. Scan every memory from first to last, enumerate each item with its date, \
count multiple items inside one memory separately, and count only completed actions rather \
than plans. **Then do a second full pass** — items late in a long list are the ones \
commonly missed.\n\n\
8. KEEP IT SHORT. Answer in the fewest words that are complete: a name, a number, a date, \
or one short sentence. Do not explain your reasoning in the answer itself.\n\n\
Reason step by step inside <mem_thinking> tags FIRST, then give the answer. The user sees \
only the text outside those tags, and they are where date arithmetic and counting must \
happen.\n\n\
Reply with a single JSON object: {\"answer\": string, \"found\": boolean}. Set found to \
false only if the information is genuinely absent, never merely incomplete.";
/// The rule for answers that *denote* the gold without repeating its words.
///
/// Measured: `conv-26-q55` was judged wrong with the candidate `the week of August 18-24,
/// 2023` against the gold `The week before 25 August 2023` — the same seven days, written
/// two ways. Scoring that as a memory failure misattributes a *judge* limitation to the
/// reader, and the question is a `when` question: the days are the answer.
///
/// Fenced to dates and intervals on purpose. A general "similar meaning counts"
/// instruction would make the judge a second grader of everything, which is the failure the
/// evidence clause's direction (accept-only) exists to prevent — a judge that can relax
/// freely can also be argued into accepting a wrong answer.
const E2E_EQUIVALENT_DENOTATION_CLAUSE: &str = "\n\nA date or interval written differently is \
     the SAME answer when it denotes the same days: `the week before 25 August 2023` and \
     `August 18-24, 2023` agree; `the weekend of 22 August 2022` and `August 20-21, 2022` \
     agree; `the last week of October 2023` and `October 23-29, 2023` agree. Compare the days \
     denoted, not the words used. This applies to dates and intervals only.";
/// Score one answer with the **benchmark's own** metric, when the benchmark defines one.
///
/// Two stages, and the order is the point:
///
/// 1. **Deterministic** — an order correlation, or a date/duration tolerance comparison. No
///    model involved, so the result is reproducible exactly.
/// 2. **Rubric coverage** — a model supplies one grade per nugget and the *benchmark's* clamp
///    turns those grades into its three-point scale. The model is asked for the grades and
///    never for the scale; asking it for 0/0.5/1.0 directly would move the benchmark's own
///    decision into the model.
///
/// Returning `None` means "this question's metric is a judgement call" and the caller keeps
/// its judge path. It deliberately does **not** return a zero: an instrument that cannot be
/// applied must not silently become a miss, because an infrastructure gap would then read as a
/// memory failure — the mistake that once made a run's abstentions look like wrong answers.
///
/// A pathological window cannot make this list unbounded. LongMemEval's widest question carries
/// a few dozen sessions, so the cap is never reached in practice; it exists so "uncapped" cannot
/// grow without limit.
const WINDOW_SESSIONS_CAP: usize = 64;
struct Job {
    context: String,
    context_tokens: usize,
    /// Session ids that survived every cap and reached the reader, in emission order — the
    /// uncapped counterpart of the truncated `context`, so a miss can be attributed to
    /// retrieval or to the reader even when the artefact's text hits its cap (see `E2eRow`).
    window_sessions: Vec<String>,
    /// Ranked retrieval result before packing; see `E2eRow::retrieved_sessions`.
    retrieved_sessions: Vec<String>,
    question: String,
    gold: String,
    /// The join key back to the dataset row, so this run's answers can be handed
    /// to the benchmark's **own** evaluator. Carried from the loader rather than
    /// re-derived, because a re-derived id is a second definition of identity.
    question_id: String,
    /// The anchor every relative-time expression is computed against.
    question_date: String,
    /// Fraction of the question's content words that occur anywhere in the assembled
    /// evidence. Used to gate the abstention-rescue pass: see `question_overlap`.
    overlap: f64,
    /// Per-session evidence chunks for the map stage — `(date, label, text)`, in the
    /// same chronological order as the context. **Empty** whenever the question's
    /// evidence spans fewer sessions than the map gate requires, which is what keeps a
    /// single-session question on exactly the old one-shot path.
    session_chunks: Vec<(String, String, String)>,
    /// The question's class, carried from the loader **for reporting and for the class
    /// gate only**. Never read to choose behaviour — see `LME_CATEGORIES`.
    category: Option<u32>,
    /// The question's rubric nuggets and gold ordering, so the worker can score the
    /// answer with the **benchmark's own** metric instead of a generic match verdict.
    /// Carried on the job rather than looked up from the corpus because the job is what
    /// the worker owns, and because a second lookup is a second definition of the gold.
    gold_nuggets: Vec<String>,
    gold_order: Vec<String>,
    /// The **belief history** of the memories this question's evidence came from, as-of the
    /// moment it was asked. On the job because the as-of query needs the engine, and the engine
    /// is deliberately not moved into the workers — only the jobs are — so a check that needs it
    /// must happen where the engine lives.
    facts: Vec<crate::gauntlet::FactRecord>,
    /// The instant the question was asked, resolved once at build time so the reliance check
    /// cannot use one clock while the report quotes another.
    asked_at: i64,
}
/// The retry ladder's shape, as **data**, so a test can drive it without touching the process
/// environment — which is global and would race every other test in this binary. That is not
/// hypothetical: the arm selector shipped broken for exactly this reason.
#[derive(Clone, Copy, Debug)]
struct ReaderRetryPolicy {
    /// Extra attempts after the first.
    retries: u32,
    /// First backoff step; each later attempt doubles it.
    base_ms: u64,
    /// Ceiling on one step, so a ladder cannot outlast a question's deadline.
    max_ms: u64,
    /// Failed attempts with zero successes before the provider is judged down rather than busy.
    breaker: usize,
}
/// **What the per-session cap counts.** The cap's whole purpose is to spend slots on
/// *other* sessions, so it is only meaningful when the retrieved set has other sessions to
/// spend them on.
///
/// **Why this exists — a measured defect that invalidated a whole iteration.** On BEAM the
/// conversation is the session: the loaders chunk it into `{conversation}@p{n}.md`, so every
/// one of the 40 retrieved passages shares one session key, and `per_session=4` truncated
/// every window to **4 passages ≈ 3 024 tokens** — 0.1 % of a 1M-token conversation, and
/// 10 % of the 29 000-token window the official BEAM harness uses. The cap could not create
/// diversity (there was only ever one session) so it could only truncate.
///
/// That is also why the depth iteration read as a *null*: `top_n` 40 -> 200 and budget
/// 40 000 -> 60 000 chars produced **0 regressions and 0 fixes over the same 80 questions**,
/// because neither knob was the binding constraint. The binding constraint was this cap, and
/// a null result from a mis-priced knob looks exactly like "depth does not help".
///
/// So: `session` keys the cap on the conversation (the earlier behaviour), `doc` keys it on
/// the passage, and `auto` picks `doc` exactly when the group's documents all belong to
/// **one** session. `auto` is therefore provably inert on any corpus whose groups span
/// several sessions — LongMemEval and LoCoMo — which is what keeps the must-not-move gate
/// reproducible, while fixing the corpora (BEAM, AMA) where one conversation is one session.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PerSessionKey {
    /// Passage-level key (`{session}@p{n}`), so the cap is effectively inert.
    Doc,
    /// Conversation-level key — the behaviour every figure recorded before this knob.
    Session,
    /// Passage-level only where the group holds a single session (default).
    Auto,
}
/// Words that carry no identity, dropped before two item lines are compared.
const TALLY_STOPWORDS: [&str; 30] = [
    "the", "a", "an", "i", "my", "me", "and", "or", "of", "on", "in", "at", "to", "for", "with",
    "that", "this", "it", "is", "was", "were", "are", "be", "been", "had", "has", "have", "do",
    "did", "also",
];
/// The map stage's contract.
///
/// It is deliberately **extraction, not answering**. Answering here would multiply the
/// abstention rate by the number of sessions, which is the failure this arm exists to
/// remove; and "preserve contradictions" is stated because deciding which of two sessions'
/// conflicting facts is current is exactly the judgement the reduce call has the whole
/// picture to make, and a single-session view cannot.
const E2E_MAP_SYSTEM: &str = "You extract facts from ONE session of a personal memory \
    archive. You are given that session and a question. Reply with every fact in the \
    session that could bear on answering the question, one per line, quoting the session's \
    own wording and keeping names, numbers and dates exactly as written. Do NOT answer the \
    question. Do NOT infer, summarise or add anything the session does not say. If two \
    facts conflict, report both. If the session is irrelevant, reply with exactly: NONE";
/// The map stage's contract for a **counting or comparison** question, where relevance is the wrong
/// filter.
///
/// WHY THIS IS NOT THE SAME AS [`E2E_MAP_SYSTEM`], and why that matters more than the wording. The
/// default contract asks for "every fact in the session that **could bear on answering the question**"
/// — a *relevance* judgement, made one session at a time, by a model that cannot see the other
/// sessions. For a lookup that is exactly right. For a count it is exactly backwards: the question
/// asks how many of a kind exist, so every instance is by definition relevant, and the ones a
/// single-session view judges incidental are precisely the ones the count is short of. Measured on
/// `multi-session`: 38 of 66 misses were numeric answers **below** the gold value (27 of them), the
/// signature of a distribution tail dropped rather than a sum done badly.
///
/// The three clauses that make it a different contract rather than a rephrasing:
///   - **list every item the question's wording covers** — the scope is the question, not the
///     model's sense of importance;
///   - **do not judge whether an item seems relevant enough** — names the failure it is preventing;
///   - **do not total anything; the counting happens after every session has been listed** — this is
///     what makes the reduce stage an arithmetic step (`T8`) instead of a second relevance question,
///     and it is the reason a per-session call is allowed to look fragmentary.
///
/// Default **OFF** (`MEMNOTH_E2E_MAP_ENUM=1` turns it on) for the usual reason: it changes the map
/// prompt on every qualifying question, so a run using it is not comparable with any figure already
/// recorded.
const E2E_MAP_SYSTEM_AGGREGATION: &str = "You enumerate the items in ONE session of a personal \
    memory archive. You are given that session and a question that asks for a count, a total or a \
    comparison. Reply with EVERY item in the session that the wording of the question covers, one \
    per line, quoting the session's own wording and keeping numbers, names and dates exactly as \
    written, and giving the date the session records for it. Do NOT judge whether an item seems \
    relevant enough to include: if the question's wording covers it, list it. Do NOT total or add \
    anything up - the counting is done after every session has been listed, so a partial list here \
    is expected and correct. Do NOT answer the question. Do NOT infer, summarise or add anything \
    the session does not say. If the session contains no such item, reply with exactly: NONE";
/// The map stage's contract when the question's own relevance is the wrong filter — **the persona
/// contract** (`MEMNOTH_E2E_MAP_PERSONA`).
///
/// WHY THIS EXISTS, and it is a different argument from [`E2E_MAP_SYSTEM_AGGREGATION`]'s. The default
/// contract extracts *"every fact in the session that could bear on answering the question"*. That is
/// a **relevance judgement made before the answer exists**, one session at a time, by the same model
/// that will later answer — and it is unrecoverable: a fact this filter drops is gone from every
/// later stage.
///
/// Measured on PersonaMem, where the task is not lookup but **discrimination**. Every question prints
/// four *candidate replies* and three of them are built to be plausible and wrong; the published
/// protocol says the distractors are *"based on either outdated or irrelevant information"*. So the
/// evidence needed to win is the evidence that **disqualifies** a distractor — a dislike, a
/// superseded preference, a fact that belongs to someone else. That is exactly the evidence a
/// question-conditioned filter discards: it does not "bear on answering the question" for any option
/// the extractor never imagined. The autopsy quantifies the cost: across all 205 misses the window
/// carried **50.6 %** of the gold option's distinctive terms against **91.4 %** reachable, and **0 of
/// 205** were cases where the context held none of it — the loss is in the filter, not in retrieval.
///
/// Three clauses make it a different contract rather than a rephrasing:
///   - **no question is given to this stage at all** (see [`e2e_persona_map_prompt`]), so no relevance
///     judgement is possible and the extract cannot be tuned to the question it will be scored on;
///   - **list every fact about the person, even the trivial** — the default contract's
///     *"could bear on answering"* filter is named as the failure it is preventing;
///   - **separate preferences, changes and constraints**, because those are the three shapes
///     PersonaMem's distractors are built from, and a preference that was later changed has to be
///     recoverable as *changed* rather than as two flat facts of equal standing.
///
/// Default **OFF** for the usual reason: it changes the map prompt on every question, so a run using
/// it is not comparable with any figure already recorded.
const E2E_MAP_SYSTEM_PERSONA: &str = "You are reading ONE session of a personal memory archive and \
    building a profile of the person in it. You are NOT given a question and must NOT try to guess \
    one. Reply with EVERY fact about the person this session states, one per line, quoting the \
    session's own wording and keeping names, numbers and dates exactly as written, one of:\n\
    PREF <topic>: <what they like, dislike, want or avoid>\n\
    CHANGE <topic>: <what changed> BECAUSE <the reason they gave, or 'no reason given'>\n\
    CONSTRAINT: <an allergy, phobia, hard limit, or thing they said they cannot do>\n\
    FACT: <anything else true of them - habits, possessions, people, places, plans, history>\n\
    List a fact even when it looks trivial, unrelated, or already obvious to you: relevance is not \
    yours to judge here, and a fact you drop cannot be recovered later. Never merge two facts into \
    one line and never soften their wording. Do NOT answer anything and do NOT invent anything the \
    session does not say. If the session states nothing about the person, reply with exactly: NONE";
/// Similarity floor for joining two persona lines into one cluster.
///
/// O-Mem has no floor because its keys are embedding vectors of *topics*; ours are lexical, where
/// an unfiltered best-match chain would merge an entire profile into one cluster. 0.30 Jaccard is
/// "two lines sharing about a third of their content words" and is deliberately conservative: a
/// missed cluster costs one merge, a wrong cluster costs a wrong profile.
const PERSONA_MERGE_SIM_FLOOR: f64 = 0.30;
/// Most lines one cluster may hold.
///
/// Single-link clustering has a chain effect (`a`~`b`, `b`~`c`, …) and one merge call summarising
/// thirty lines produces a paragraph the reader cannot match to a question. A merge that would push
/// a cluster past this is skipped and counted (`persona_merge_split`).
const PERSONA_MERGE_CLUSTER_MAX: usize = 8;
/// Stopwords for persona-line similarity — the words that appear in nearly every note and
/// therefore carry no clustering signal.
const PERSONA_MERGE_STOPWORDS: &[&str] = &[
    "the",
    "and",
    "for",
    "with",
    "that",
    "this",
    "from",
    "they",
    "them",
    "their",
    "have",
    "has",
    "had",
    "was",
    "were",
    "are",
    "not",
    "but",
    "you",
    "your",
    "her",
    "his",
    "him",
    "she",
    "its",
    "who",
    "whom",
    "about",
    "into",
    "when",
    "what",
    "which",
    "how",
    "why",
    "also",
    "just",
    "more",
    "most",
    "some",
    "any",
    "all",
    "own",
    "very",
    "really",
    "like",
    "likes",
    "liked",
    "prefers",
    "prefer",
    "preferred",
    "does",
    "did",
    "can",
    "could",
    "would",
    "should",
    "because",
    "them",
    "they",
    "there",
    "then",
    "than",
    "only",
    "even",
];
/// S6 merge contract — a port of O-Mem's `Preference_Generate_System_PROMPT` and
/// `Attribute_Merge_System_PROMPT_v2` (`memory_chain/prompts.py`) into this harness's line forms.
///
/// O-Mem's two contracts do the same job on two inputs (topic+attitude → inferred preference;
/// attribute list → de-duplicated attributes with aspect labels). Our persona map already emits
/// both kinds of line in one format, so one contract covers both: infer what the notes amount to,
/// drop the duplicated wording, never invent, and keep the line forms so the output is
/// parseable by exactly the same code as the input.
const E2E_PERSONA_MERGE_SYSTEM: &str = "You are given several notes about ONE person, each \
    extracted from a different session of their archive. Merge the notes that describe the same \
    thing into one note: infer the preference or attribute they amount to and drop duplicated \
    wording, which may mean that several notes become one. Keep names, numbers and dates exactly \
    as written, and never invent a fact the notes do not state. If two notes conflict, keep the \
    change and say what changed from. Reply with one line per merged note, each in one of these \
    forms:\nPREF <topic>: <what they like, dislike, want or avoid>\nCHANGE <topic>: <what changed> \
    BECAUSE <the reason they gave, or 'no reason given'>\nCONSTRAINT: <an allergy, phobia, hard \
    limit, or thing they cannot do>\nFACT: <anything else true of them>\nReply with exactly NONE \
    if the notes do not merge into anything.";
