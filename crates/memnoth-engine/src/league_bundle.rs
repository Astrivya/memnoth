//! League bundle types: seasons, entrants, raw-run references, Pareto
//! ranking, and the bundle manifest that binds them together.
//!
//! This module is pure data. It reads no files, opens no store, and runs
//! no scoring pass: a season names a frozen universe by reference, an
//! entrant is the tuple that was run, a raw-run reference points at the
//! artefacts a run produced, and a manifest seals one entrant's set of
//! runs for one season under a content hash. Fetching, validating, and
//! recomputing artefacts belong to later slices that wire these types to
//! storage and to a runner.
//!
//! Ranking here is deliberately not a scalar ordering. Entries carry
//! only the two axes this slice compares — total cost and whether the
//! run resolved — and [`assign_pareto_bands`] groups them into Pareto
//! bands: band 0 is the non-dominated frontier, band 1 is the frontier
//! of what remains after band 0 is peeled away, and so on. Entries in
//! the same band share that band; nothing in a band is ranked ahead of
//! anything else in it. Aggregating many runs per entrant into rates,
//! and paired statistics over identical tasks, are later slices.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Wire format identifier carried by every league bundle manifest.
pub const LEAGUE_BUNDLE_FORMAT: &str = "mn-league-bundle/1";

/// Reference to a frozen universe: the universe's own identifier plus
/// the hash of the manifest that was committed before intake opened.
/// The manifest bytes themselves live outside these types; a season
/// carries the reference so every bundle scored against it names the
/// exact frozen universe it belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FrozenUniverseRef {
    /// Identifier of the frozen universe.
    pub universe_id: String,
    /// Hash of the frozen universe manifest.
    pub manifest_hash: String,
}

impl FrozenUniverseRef {
    /// Build a reference from a universe identifier and a manifest hash.
    pub fn new(
        universe_id: impl Into<String>,
        manifest_hash: impl Into<String>,
    ) -> FrozenUniverseRef {
        FrozenUniverseRef {
            universe_id: universe_id.into(),
            manifest_hash: manifest_hash.into(),
        }
    }
}

/// One division of a season: a named task family with its own rank
/// table. Division names are season parameters frozen with the season;
/// the slice does not enumerate them, so a season decides its own set.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Division {
    /// Season-defined name of the division.
    pub name: String,
}

impl Division {
    /// Build a division from its name.
    pub fn new(name: impl Into<String>) -> Division {
        Division { name: name.into() }
    }
}

/// One budget class of a season: a declared ceiling on cost per solved
/// task, in integer micros (1 dollar = 1,000,000 micros). A ceiling of
/// `None` is an open class with no ceiling.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BudgetClass {
    /// Season-defined name of the class.
    pub name: String,
    /// Ceiling in micros per solved task; `None` means open.
    pub max_cost_micros_per_solved: Option<u64>,
}

impl BudgetClass {
    /// Build a capped budget class from a name and a ceiling.
    pub fn new(name: impl Into<String>, max_cost_micros_per_solved: u64) -> BudgetClass {
        BudgetClass {
            name: name.into(),
            max_cost_micros_per_solved: Some(max_cost_micros_per_solved),
        }
    }

    /// Build an open budget class (no ceiling) from a name.
    pub fn open(name: impl Into<String>) -> BudgetClass {
        BudgetClass {
            name: name.into(),
            max_cost_micros_per_solved: None,
        }
    }

    /// Whether a cost per solved task, in micros, fits this class: at
    /// or under the ceiling, or any amount when the class is open.
    pub fn admits(&self, cost_micros_per_solved: u64) -> bool {
        self.max_cost_micros_per_solved
            .is_none_or(|ceiling| cost_micros_per_solved <= ceiling)
    }
}

/// One league season: an identifier, the frozen universe it scores
/// against, its divisions, and its budget classes. A season is frozen
/// before intake opens and never edited in place; these types carry
/// the frozen shape, not the lifecycle.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LeagueSeason {
    /// Season identifier, for example a year-and-quarter label.
    pub id: String,
    /// The frozen universe this season scores against.
    pub frozen_universe_ref: FrozenUniverseRef,
    /// The season's divisions, each with its own rank table.
    pub divisions: Vec<Division>,
    /// The season's budget classes.
    pub budget_classes: Vec<BudgetClass>,
}

impl LeagueSeason {
    /// The division with this name, if the season declares one.
    pub fn division(&self, name: &str) -> Option<&Division> {
        self.divisions.iter().find(|division| division.name == name)
    }

    /// The budget class with this name, if the season declares one.
    pub fn budget_class(&self, name: &str) -> Option<&BudgetClass> {
        self.budget_classes.iter().find(|class| class.name == name)
    }
}

/// One entrant: the exact tuple that was run. The same model under two
/// different harnesses is two entrants; the tuple fields are the
/// strings the entrant's config manifest declares.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entrant {
    /// Harness name and version, as declared by the entrant.
    pub harness: String,
    /// Model identifier, as declared by the entrant.
    pub model: String,
    /// Effort or settings label, as declared by the entrant.
    pub effort: String,
    /// Memory layer name and version, or `none` when the entrant ran
    /// with no memory layer.
    pub memory_layer: String,
}

impl Entrant {
    /// Build an entrant from its four tuple fields.
    pub fn new(
        harness: impl Into<String>,
        model: impl Into<String>,
        effort: impl Into<String>,
        memory_layer: impl Into<String>,
    ) -> Entrant {
        Entrant {
            harness: harness.into(),
            model: model.into(),
            effort: effort.into(),
            memory_layer: memory_layer.into(),
        }
    }
}

/// The cost ledger of one raw run: token counts and stage costs, all
/// integers. Costs are micros (1 dollar = 1,000,000 micros), split by
/// stage — ingest, retrieve, answer, and judge — so no stage's spend
/// can hide inside a total. A judge cost of zero records that no judge
/// stage ran; whether a ledger is complete enough to publish is a
/// validator's decision in a later slice, not a type-level one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CostLedger {
    /// Total input tokens recorded for the run.
    pub input_tokens: u64,
    /// Total output tokens recorded for the run.
    pub output_tokens: u64,
    /// Ingest stage cost, in micros.
    pub ingest_cost_micros: u64,
    /// Retrieve stage cost, in micros.
    pub retrieve_cost_micros: u64,
    /// Answer stage cost, in micros.
    pub answer_cost_micros: u64,
    /// Judge stage cost, in micros; zero when no judge stage ran.
    pub judge_cost_micros: u64,
}

impl CostLedger {
    /// Input plus output tokens, or `None` on overflow.
    pub fn total_tokens(&self) -> Option<u64> {
        self.input_tokens.checked_add(self.output_tokens)
    }

    /// Sum of the four stage costs, in micros, or `None` on overflow.
    pub fn total_cost_micros(&self) -> Option<u64> {
        self.ingest_cost_micros
            .checked_add(self.retrieve_cost_micros)?
            .checked_add(self.answer_cost_micros)?
            .checked_add(self.judge_cost_micros)
    }
}

/// A reference to one raw run's artefacts. The run bytes themselves
/// live outside these types; the reference carries the bundle hash
/// that identifies them, the run's cost ledger, whether the run
/// resolved, and the test-log and HTML-report references as plain
/// strings for a later slice to resolve.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RawRunRef {
    /// Hash identifying this run's raw bundle artefacts.
    pub bundle_hash: String,
    /// The run's cost ledger.
    pub cost_ledger: CostLedger,
    /// Whether the run resolved its task.
    pub resolved: bool,
    /// Reference to the run's test log.
    pub test_log_ref: String,
    /// Reference to the run's HTML report.
    pub html_report_ref: String,
}

impl RawRunRef {
    /// Total cost of the run in micros, from its ledger, or `None` on
    /// overflow.
    pub fn cost_micros(&self) -> Option<u64> {
        self.cost_ledger.total_cost_micros()
    }
}

/// One entry in a ranking: an entrant paired with the two axes the
/// Pareto comparison uses — total cost in micros and whether the run
/// resolved. Lower cost is better; resolved beats unresolved.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RankingEntry {
    /// The entrant this entry ranks.
    pub entrant: Entrant,
    /// Total cost in micros.
    pub cost_micros: u64,
    /// Whether the run resolved.
    pub resolved: bool,
}

impl RankingEntry {
    /// Build an entry from a raw-run reference: the entry's cost is the
    /// ledger total, or `None` when that total overflows.
    pub fn from_raw_run(entrant: Entrant, run: &RawRunRef) -> Option<RankingEntry> {
        Some(RankingEntry {
            entrant,
            cost_micros: run.cost_micros()?,
            resolved: run.resolved,
        })
    }
}

/// Whether entry `a` Pareto-dominates entry `b`: `a` is no worse on
/// either axis (cost no higher, resolved no less) and strictly better
/// on at least one. Identical entries dominate neither each other nor
/// themselves, so exact ties stay tied.
pub fn dominates(a: &RankingEntry, b: &RankingEntry) -> bool {
    let cost_no_worse = a.cost_micros <= b.cost_micros;
    let resolved_no_worse = a.resolved || !b.resolved;
    let strictly_better = a.cost_micros < b.cost_micros || (a.resolved && !b.resolved);
    cost_no_worse && resolved_no_worse && strictly_better
}

/// Assign each entry its Pareto band index, aligned with the input
/// slice: index `i` of the result is the band of `entries[i]`. Band 0
/// holds the non-dominated entries; each next band is the
/// non-dominated set of what remains after the earlier bands are
/// peeled away. Bands are shared, never ordinal ranks within a band,
/// and the input order is preserved in the result — nothing is sorted
/// into a single ordering. An empty input yields an empty result.
pub fn assign_pareto_bands(entries: &[RankingEntry]) -> Vec<usize> {
    let mut bands = vec![usize::MAX; entries.len()];
    let mut remaining: Vec<usize> = (0..entries.len()).collect();
    let mut band = 0_usize;
    while !remaining.is_empty() {
        let frontier: Vec<usize> = remaining
            .iter()
            .copied()
            .filter(|&i| {
                !remaining
                    .iter()
                    .any(|&j| j != i && dominates(&entries[j], &entries[i]))
            })
            .collect();
        if frontier.is_empty() {
            // Unreachable for a strict partial order over a finite set,
            // but never loop forever on a malformed comparison.
            for &i in &remaining {
                bands[i] = band;
            }
            break;
        }
        for &i in &frontier {
            bands[i] = band;
        }
        remaining.retain(|&i| bands[i] == usize::MAX);
        band += 1;
    }
    bands
}

/// A ranking as Pareto bands, not a scalar champion: the entries in
/// caller order, with `bands[i]` the band of `entries[i]`. Band 0 is
/// the frontier; members of one band are tied for these axes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ranking {
    /// The ranked entries, in the order they were supplied.
    pub entries: Vec<RankingEntry>,
    /// Band index per entry, aligned with `entries`.
    pub bands: Vec<usize>,
}

impl Ranking {
    /// Build a ranking, assigning Pareto bands to the entries.
    pub fn new(entries: Vec<RankingEntry>) -> Ranking {
        let bands = assign_pareto_bands(&entries);
        Ranking { entries, bands }
    }

    /// Indices of the frontier entries (band 0), in supplied order.
    pub fn frontier_indices(&self) -> Vec<usize> {
        self.bands
            .iter()
            .enumerate()
            .filter_map(|(index, &band)| (band == 0).then_some(index))
            .collect()
    }
}

/// Why a league bundle operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeagueBundleError {
    /// The `format` field is not [`LEAGUE_BUNDLE_FORMAT`].
    UnsupportedFormat(String),
    /// The stored content hash differs from the recomputed hash.
    HashMismatch {
        /// Hash stored in the manifest.
        stored: String,
        /// Hash recomputed from the manifest's other fields.
        recomputed: String,
    },
    /// The input was not a parseable bundle manifest JSON document.
    InvalidJson(String),
}

impl fmt::Display for LeagueBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LeagueBundleError::UnsupportedFormat(found) => {
                write!(f, "unsupported league bundle format {found:?}")
            }
            LeagueBundleError::HashMismatch { stored, recomputed } => write!(
                f,
                "league bundle content hash mismatch: stored {stored}, recomputed {recomputed}"
            ),
            LeagueBundleError::InvalidJson(message) => {
                write!(f, "invalid league bundle JSON: {message}")
            }
        }
    }
}

impl std::error::Error for LeagueBundleError {}

/// One league bundle manifest: the season it belongs to, the entrant
/// that ran, the raw-run references that make up the bundle, and a
/// content hash over all of it. The manifest is the unit a later
/// validator recomputes a scoreboard row from; hand-typed rows are
/// never a substitute for one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleManifest {
    /// Always [`LEAGUE_BUNDLE_FORMAT`] in a minted manifest.
    pub format: String,
    /// The season this bundle was run under.
    pub season: LeagueSeason,
    /// The entrant that produced these runs.
    pub entrant: Entrant,
    /// The raw runs in the bundle.
    pub runs: Vec<RawRunRef>,
    /// SHA-256 (hex) of the canonical form of every other field.
    pub content_hash: String,
}

impl BundleManifest {
    /// Mint a manifest from its season, entrant, and runs, sealing it
    /// with its content hash.
    pub fn mint(season: LeagueSeason, entrant: Entrant, runs: Vec<RawRunRef>) -> BundleManifest {
        let mut manifest = BundleManifest {
            format: LEAGUE_BUNDLE_FORMAT.to_string(),
            season,
            entrant,
            runs,
            content_hash: String::new(),
        };
        manifest.content_hash = compute_bundle_hash(&manifest);
        manifest
    }

    /// Verify the format field and the content hash.
    pub fn verify(&self) -> Result<(), LeagueBundleError> {
        if self.format != LEAGUE_BUNDLE_FORMAT {
            return Err(LeagueBundleError::UnsupportedFormat(self.format.clone()));
        }
        let recomputed = self.recomputed_content_hash();
        if recomputed != self.content_hash {
            return Err(LeagueBundleError::HashMismatch {
                stored: self.content_hash.clone(),
                recomputed,
            });
        }
        Ok(())
    }

    /// Whether the stored content hash matches the recomputed hash.
    pub fn hash_matches(&self) -> bool {
        self.recomputed_content_hash() == self.content_hash
    }

    /// The content hash this manifest's fields produce right now.
    pub fn recomputed_content_hash(&self) -> String {
        compute_bundle_hash(self)
    }

    /// The canonical JSON form of the whole manifest, hash included.
    pub fn to_canonical_json(&self) -> String {
        canonical_json(&serde_json::to_value(self).unwrap_or_default())
    }

    /// Parse a manifest from JSON and verify it. A tampered document is
    /// rejected here, naming the failing check; use plain
    /// deserialisation plus [`BundleManifest::verify`] to inspect an
    /// unverified manifest.
    pub fn parse(input: &str) -> Result<BundleManifest, LeagueBundleError> {
        let manifest: BundleManifest = serde_json::from_str(input)
            .map_err(|err| LeagueBundleError::InvalidJson(err.to_string()))?;
        manifest.verify()?;
        Ok(manifest)
    }
}

impl FromStr for BundleManifest {
    type Err = LeagueBundleError;

    fn from_str(input: &str) -> Result<BundleManifest, LeagueBundleError> {
        BundleManifest::parse(input)
    }
}

/// SHA-256 (hex) of the canonical JSON of `manifest` with
/// `content_hash` removed — the hash a minted manifest seals itself
/// with. This is tamper evidence only: anyone can recompute it, so it
/// proves the bytes are internally unchanged, never that a trusted
/// party endorsed them.
pub fn compute_bundle_hash(manifest: &BundleManifest) -> String {
    let mut preimage = serde_json::to_value(manifest).unwrap_or_default();
    if let Value::Object(fields) = &mut preimage {
        fields.remove("content_hash");
    }
    let mut hasher = Sha256::new();
    hasher.update(canonical_json(&preimage).as_bytes());
    hex::encode(hasher.finalize())
}

/// Canonical JSON: object keys sorted, no insignificant whitespace,
/// arrays in order, scalars exactly as `serde_json` renders them. Two
/// values that are logically equal canonicalise to the same string
/// regardless of the key order they were written with, which is what
/// makes the content hash reproducible by any reader.
fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&serde_json::to_string(text).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(&fields[*key], out);
            }
            out.push('}');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entrant(harness: &str) -> Entrant {
        Entrant::new(harness, "model-x", "high", "none")
    }

    fn entry(harness: &str, cost_micros: u64, resolved: bool) -> RankingEntry {
        RankingEntry {
            entrant: entrant(harness),
            cost_micros,
            resolved,
        }
    }

    fn sample_season() -> LeagueSeason {
        LeagueSeason {
            id: "2099-Q1".to_string(),
            frozen_universe_ref: FrozenUniverseRef::new("universe-a", "abc123"),
            divisions: vec![Division::new("terminal"), Division::new("repo-fix")],
            budget_classes: vec![BudgetClass::new("B1", 2_000_000), BudgetClass::open("open")],
        }
    }

    fn sample_ledger() -> CostLedger {
        CostLedger {
            input_tokens: 100,
            output_tokens: 40,
            ingest_cost_micros: 10,
            retrieve_cost_micros: 20,
            answer_cost_micros: 30,
            judge_cost_micros: 5,
        }
    }

    fn sample_run() -> RawRunRef {
        RawRunRef {
            bundle_hash: "def456".to_string(),
            cost_ledger: sample_ledger(),
            resolved: true,
            test_log_ref: "runs/run-1/test.log".to_string(),
            html_report_ref: "runs/run-1/report.html".to_string(),
        }
    }

    fn sample_manifest() -> BundleManifest {
        BundleManifest::mint(sample_season(), entrant("harness-a"), vec![sample_run()])
    }

    #[test]
    fn season_serde_round_trip_and_lookups() {
        let season = sample_season();
        let parsed: LeagueSeason =
            serde_json::from_str(&serde_json::to_string(&season).unwrap()).unwrap();
        assert_eq!(parsed, season);
        assert_eq!(parsed.frozen_universe_ref.universe_id, "universe-a");
        assert!(parsed.division("terminal").is_some());
        assert!(parsed.division("missing").is_none());

        let b1 = parsed.budget_class("B1").unwrap();
        assert!(b1.admits(2_000_000));
        assert!(!b1.admits(2_000_001));
        let open = parsed.budget_class("open").unwrap();
        assert!(open.admits(u64::MAX));
        assert!(parsed.budget_class("missing").is_none());
    }

    #[test]
    fn cost_ledger_totals_and_overflow() {
        let ledger = sample_ledger();
        assert_eq!(ledger.total_tokens(), Some(140));
        assert_eq!(ledger.total_cost_micros(), Some(65));

        let overflowing = CostLedger {
            input_tokens: u64::MAX,
            output_tokens: 1,
            ..ledger
        };
        assert_eq!(overflowing.total_tokens(), None);
        let overflowing_cost = CostLedger {
            ingest_cost_micros: u64::MAX,
            answer_cost_micros: 1,
            ..ledger
        };
        assert_eq!(overflowing_cost.total_cost_micros(), None);
        assert_eq!(CostLedger::default().total_cost_micros(), Some(0));
    }

    #[test]
    fn raw_run_ref_serde_round_trip() {
        let run = sample_run();
        assert_eq!(run.cost_micros(), Some(65));
        let parsed: RawRunRef =
            serde_json::from_str(&serde_json::to_string(&run).unwrap()).unwrap();
        assert_eq!(parsed, run);
        assert!(parsed.resolved);
        assert_eq!(parsed.test_log_ref, "runs/run-1/test.log");
        assert_eq!(parsed.html_report_ref, "runs/run-1/report.html");
    }

    #[test]
    fn pareto_tradeoff_neither_dominates() {
        let cheap_unresolved = entry("harness-a", 10, false);
        let costly_resolved = entry("harness-b", 20, true);
        assert!(!dominates(&cheap_unresolved, &costly_resolved));
        assert!(!dominates(&costly_resolved, &cheap_unresolved));
        assert_eq!(
            assign_pareto_bands(&[cheap_unresolved, costly_resolved]),
            vec![0, 0]
        );
    }

    #[test]
    fn pareto_domination_layers_entries() {
        let best = entry("harness-a", 10, true);
        let middle = entry("harness-b", 20, true);
        let worst = entry("harness-c", 30, false);
        assert!(dominates(&best, &middle));
        assert!(dominates(&best, &worst));
        assert!(dominates(&middle, &worst));
        assert!(!dominates(&middle, &best));
        assert!(!dominates(&best, &best));
        assert_eq!(assign_pareto_bands(&[worst, best, middle]), vec![2, 0, 1]);
    }

    #[test]
    fn pareto_ties_share_a_band_not_an_ordinal() {
        let first = entry("harness-a", 10, true);
        let second = entry("harness-b", 10, true);
        let ranking = Ranking::new(vec![first, second]);
        assert_eq!(ranking.bands, vec![0, 0]);
        assert_eq!(ranking.frontier_indices(), vec![0, 1]);
        assert_eq!(ranking.entries[0].entrant.harness, "harness-a");
        assert_eq!(ranking.entries[1].entrant.harness, "harness-b");

        let empty = Ranking::new(Vec::new());
        assert!(empty.entries.is_empty());
        assert!(empty.bands.is_empty());
        assert!(empty.frontier_indices().is_empty());
    }

    #[test]
    fn ranking_entry_from_raw_run_uses_ledger_total() {
        let from_run = RankingEntry::from_raw_run(entrant("harness-a"), &sample_run()).unwrap();
        assert_eq!(from_run.cost_micros, 65);
        assert!(from_run.resolved);

        let overflowing = RawRunRef {
            cost_ledger: CostLedger {
                ingest_cost_micros: u64::MAX,
                answer_cost_micros: 1,
                ..sample_ledger()
            },
            ..sample_run()
        };
        assert!(RankingEntry::from_raw_run(entrant("harness-a"), &overflowing).is_none());
    }

    #[test]
    fn manifest_mint_parse_round_trip_and_hash() {
        let manifest = sample_manifest();
        assert_eq!(manifest.format, LEAGUE_BUNDLE_FORMAT);
        assert_eq!(manifest.content_hash.len(), 64);
        assert!(
            manifest
                .content_hash
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert!(manifest.hash_matches());
        manifest.verify().unwrap();

        let parsed = BundleManifest::parse(&manifest.to_canonical_json()).unwrap();
        assert_eq!(parsed, manifest);
    }

    #[test]
    fn manifest_tamper_is_rejected() {
        let mut tampered = sample_manifest();
        tampered.entrant.model = "model-y".to_string();
        assert!(!tampered.hash_matches());
        assert!(matches!(
            tampered.verify(),
            Err(LeagueBundleError::HashMismatch { .. })
        ));
        assert!(matches!(
            BundleManifest::parse(&tampered.to_canonical_json()),
            Err(LeagueBundleError::HashMismatch { .. })
        ));
    }

    #[test]
    fn manifest_wrong_format_is_rejected() {
        let mut manifest = sample_manifest();
        manifest.format = "other/9".to_string();
        assert!(matches!(
            manifest.verify(),
            Err(LeagueBundleError::UnsupportedFormat(_))
        ));
    }

    #[test]
    fn canonical_json_sorts_keys() {
        assert_eq!(
            canonical_json(&json!({"b": 1, "a": [true, null]})),
            "{\"a\":[true,null],\"b\":1}"
        );
    }
}
