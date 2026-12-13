//! Deprecation radar: pure matching core over a dated feed and a local
//! inventory.
//!
//! This module does no I/O. It performs no network fetch, reads no config
//! file and writes nothing: a caller supplies an already-parsed feed, the
//! inventory of packages/tools/models/host features the machine actually
//! runs, and today's date, and receives the findings. Fetching, inventory
//! collection, rendering and any migration apply step live in the caller.
//!
//! # Feed shape `radar-feed/1`
//!
//! A feed is a JSON object with a `format` tag, feed-level provenance and
//! an `entries` array. Each entry names one subject that is scheduled to
//! die, when that happens, where the announcement can be verified, and —
//! only when the publisher stated one — what to migrate to:
//!
//! ```json
//! {
//!   "format": "radar-feed/1",
//!   "feed_id": "example-feed-2027-01",
//!   "generated_at": "2027-01-01T00:00:00Z",
//!   "entries": [
//!     {
//!       "source": "publisher",
//!       "package": "example-tool",
//!       "kind": "tool-deprecated",
//!       "sunset_date": "2027-04-01",
//!       "migrate_to": "example-tool-v2",
//!       "source_url": "https://example.invalid/changelog/example-tool-v2",
//!       "versions": ["1.0"],
//!       "note": "successor is billed at its own rates"
//!     }
//!   ]
//! }
//! ```
//!
//! Field rules:
//!
//! * `source` identifies who published the entry (a seed list, a package
//!   publisher, a registry, ...). It is free-form text, kept verbatim so a
//!   finding can always name its origin.
//! * `package` is the exact package, tool, model or host-feature id a user
//!   pins. Matching is exact after trimming and ASCII case-folding; a
//!   substring or near-name never matches.
//! * `kind` is one of `tool-deprecated`, `server-sunset`, `model-retired`
//!   or `host-change` (see [`EntryKind`]).
//! * `sunset_date` is `YYYY-MM-DD`; a leading date in a timestamp value is
//!   also accepted and its time part ignored.
//! * `migrate_to` is optional and is `null` unless the source named a
//!   successor. It is shown to a person, never adopted automatically.
//! * `source_url` is required: every entry must link to the announcement
//!   that supports it.
//! * `versions` is optional. Empty (or absent) means every version of the
//!   package is affected. When it lists versions, only an inventory entry
//!   pinned to one of those exact versions matches; an entry with no
//!   known version cannot confirm a version-scoped match.
//!
//! # Matching and tiers
//!
//! [`scan_inventory`] joins inventory entries to feed entries on the exact
//! package id, applies the version test above, and tiers what remains by
//! days until the sunset date (proposed escalation policy):
//!
//! * `days_left < 0` — [`Tier::Expired`]: the date has passed and the
//!   subject is still in use.
//! * `0..=7` — [`Tier::Urgent`] (T-7).
//! * `8..=30` — [`Tier::ActionRequired`] (T-30).
//! * `31..=90` — [`Tier::Notice`] (T-90).
//! * `days_left > 90` — not yet a finding; escalation starts at T-90.
//!
//! Day arithmetic is calendar-date arithmetic: callers pass their local
//! date as `today`, so there is no timezone conversion inside the scan.
//! Findings are sorted most severe first (expired, then soonest sunset).

use std::collections::BTreeMap;

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

/// Format tag a [`RadarFeed`] declares in its `format` field.
pub const FEED_FORMAT: &str = "radar-feed/1";

/// Days before a sunset at which a finding first becomes a [`Tier::Notice`].
pub const NOTICE_WINDOW_DAYS: i64 = 90;
/// Days before a sunset at which a finding becomes [`Tier::ActionRequired`].
pub const ACTION_WINDOW_DAYS: i64 = 30;
/// Days before a sunset at which a finding becomes [`Tier::Urgent`].
pub const URGENT_WINDOW_DAYS: i64 = 7;

/// One inventory row: a package/tool/model/host-feature id and its pinned
/// version, when the caller knows one. `None` means the version is unknown,
/// not "latest".
pub type InventoryEntry<'a> = (&'a str, Option<&'a str>);

/// One registered subject as an inventory source supplies it: a name and
/// the version pinned to it, when known. This is the owned mirror of
/// [`InventoryEntry`], so a caller holding its own registration rows can
/// project them into this shape without this module depending on the
/// caller's types. [`inventory_from_registrations`] turns a slice of
/// these into trimmed, deduplicated, sorted inventory rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationLike {
    /// Package, tool, model or host-feature id, as registered.
    pub name: String,
    /// Pinned version, when the registration knows one. `None` means the
    /// version is unknown, not "latest".
    pub version: Option<String>,
}

/// What kind of break a feed entry announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryKind {
    /// A single tool is being deprecated or removed.
    #[serde(alias = "tool")]
    ToolDeprecated,
    /// A server (package or remote endpoint) is being sunset.
    #[serde(alias = "server")]
    ServerSunset,
    /// A model id is being retired.
    #[serde(alias = "model")]
    ModelRetired,
    /// A host feature or listing format is changing or being removed.
    #[serde(alias = "host-feature")]
    HostChange,
}

impl EntryKind {
    /// The `radar-feed/1` spelling of this kind.
    pub fn as_str(&self) -> &'static str {
        match self {
            EntryKind::ToolDeprecated => "tool-deprecated",
            EntryKind::ServerSunset => "server-sunset",
            EntryKind::ModelRetired => "model-retired",
            EntryKind::HostChange => "host-change",
        }
    }
}

/// How soon an in-use subject's sunset is, per the module-level tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Tier {
    /// The sunset date has passed and the subject is still in use.
    Expired,
    /// Sunset is today or within [`URGENT_WINDOW_DAYS`] days (T-7).
    Urgent,
    /// Sunset is within [`ACTION_WINDOW_DAYS`] days (T-30).
    ActionRequired,
    /// Sunset is within [`NOTICE_WINDOW_DAYS`] days (T-90).
    Notice,
}

impl Tier {
    /// Short policy label for display: `T-0`, `T-7`, `T-30` or `T-90`.
    /// The authoritative value on a finding is its `days_left`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Tier::Expired => "T-0",
            Tier::Urgent => "T-7",
            Tier::ActionRequired => "T-30",
            Tier::Notice => "T-90",
        }
    }

    /// Relative severity, higher first: expired outranks urgent, which
    /// outranks action-required, which outranks notice.
    pub fn severity(&self) -> u8 {
        match self {
            Tier::Expired => 4,
            Tier::Urgent => 3,
            Tier::ActionRequired => 2,
            Tier::Notice => 1,
        }
    }
}

/// The tier for a number of days until a sunset date, or `None` when the
/// sunset is more than [`NOTICE_WINDOW_DAYS`] days away and escalation has
/// not started yet.
pub fn tier_for_days_left(days_left: i64) -> Option<Tier> {
    if days_left < 0 {
        Some(Tier::Expired)
    } else if days_left <= URGENT_WINDOW_DAYS {
        Some(Tier::Urgent)
    } else if days_left <= ACTION_WINDOW_DAYS {
        Some(Tier::ActionRequired)
    } else if days_left <= NOTICE_WINDOW_DAYS {
        Some(Tier::Notice)
    } else {
        None
    }
}

/// Parse a `YYYY-MM-DD` date. A timestamp whose first ten characters are
/// such a date is accepted and its time part ignored, so feeds that stamp
/// an effective instant still parse. Anything else is `None`.
pub fn parse_date(value: &str) -> Option<NaiveDate> {
    let trimmed = value.trim();
    let date_part = match trimmed.get(..10) {
        Some(prefix) if trimmed.len() == 10 || trimmed[10..].starts_with(['T', ' ']) => prefix,
        _ => trimmed,
    };
    NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()
}

/// One announced deprecation in a `radar-feed/1` document. See the
/// module docs for the full shape and field rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadarEntry {
    /// Who published this entry, kept verbatim (for example a seed list,
    /// a package publisher, or a registry).
    #[serde(alias = "source_kind")]
    pub source: String,
    /// Exact package, tool, model or host-feature id. Also accepted under
    /// the spellings `name`, `tool` and `id`.
    #[serde(alias = "name", alias = "tool", alias = "id")]
    pub package: String,
    /// What kind of break this entry announces.
    pub kind: EntryKind,
    /// Date the subject stops working, `YYYY-MM-DD`.
    pub sunset_date: String,
    /// Successor the source named, if any. `None` when the source stated
    /// no replacement; never invented by the scan.
    #[serde(default)]
    pub migrate_to: Option<String>,
    /// Link to the announcement supporting this entry. Required: an entry
    /// without one is skipped by [`RadarFeed::parse_lenient`].
    pub source_url: String,
    /// Exact affected versions. Empty or absent means every version.
    #[serde(default)]
    pub versions: Vec<String>,
    /// Free-form context from the source (for example a rate-change note
    /// on a successor), shown with the finding, never acted on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl RadarEntry {
    /// Whether this entry carries enough valid data to match against: a
    /// named package and source, a parseable sunset date, a source link,
    /// and no blank version strings. Entries failing this are counted as
    /// skipped by [`RadarFeed::parse_lenient`].
    pub fn is_usable(&self) -> bool {
        !self.package.trim().is_empty()
            && !self.source.trim().is_empty()
            && !self.source_url.trim().is_empty()
            && parse_date(&self.sunset_date).is_some()
            && self
                .versions
                .iter()
                .all(|version| !version.trim().is_empty())
    }

    /// Whether an inventory version is affected by this entry. A version
    /// list in the entry requires an exact, known match; no list means
    /// every version (known or not) is affected.
    fn affects_version(&self, version: Option<&str>) -> bool {
        if self.versions.is_empty() {
            return true;
        }
        match version {
            Some(version) => self
                .versions
                .iter()
                .any(|listed| normalize(listed) == normalize(version)),
            None => false,
        }
    }
}

/// A parsed `radar-feed/1` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RadarFeed {
    /// Format tag; [`FEED_FORMAT`] for documents this build understands.
    #[serde(default)]
    pub format: String,
    /// Feed identifier from the publisher, when stated.
    #[serde(default)]
    pub feed_id: String,
    /// When the publisher generated this document, when stated.
    #[serde(default)]
    pub generated_at: String,
    /// Announced deprecations, in document order.
    pub entries: Vec<RadarEntry>,
}

/// The result of [`RadarFeed::parse_lenient`]: the usable feed plus how
/// many entries were dropped as malformed, so a caller can surface a
/// degraded feed instead of rendering it silently clean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFeed {
    /// Entries that parsed and passed [`RadarEntry::is_usable`].
    pub feed: RadarFeed,
    /// Entries dropped as malformed or unusable.
    pub skipped: usize,
}

/// Envelope used by [`RadarFeed::parse_lenient`] so each entry can fail
/// (and be counted) independently instead of failing the whole feed.
#[derive(Debug, Deserialize)]
struct RawFeed {
    #[serde(default)]
    format: String,
    #[serde(default)]
    feed_id: String,
    #[serde(default)]
    generated_at: String,
    entries: Vec<serde_json::Value>,
}

impl RadarFeed {
    /// Parse a `radar-feed/1` document leniently: entries that fail to
    /// deserialize or fail [`RadarEntry::is_usable`] are dropped and
    /// counted in [`ParsedFeed::skipped`]; the rest survive in document
    /// order. A document that is not JSON, has no `entries` array, or
    /// declares a different `format` is an error, so callers can report
    /// the feed as unverified rather than clean.
    pub fn parse_lenient(json: &str) -> Result<ParsedFeed, serde_json::Error> {
        let raw: RawFeed = serde_json::from_str(json)?;
        if !raw.format.is_empty() && raw.format != FEED_FORMAT {
            return Err(<serde_json::Error as serde::de::Error>::custom(format!(
                "unsupported radar feed format `{}` (expected `{FEED_FORMAT}`)",
                raw.format
            )));
        }
        let mut entries = Vec::with_capacity(raw.entries.len());
        let mut skipped = 0usize;
        for value in raw.entries {
            match serde_json::from_value::<RadarEntry>(value) {
                Ok(entry) if entry.is_usable() => entries.push(entry),
                _ => skipped += 1,
            }
        }
        Ok(ParsedFeed {
            feed: RadarFeed {
                format: if raw.format.is_empty() {
                    FEED_FORMAT.to_string()
                } else {
                    raw.format
                },
                feed_id: raw.feed_id,
                generated_at: raw.generated_at,
                entries,
            },
            skipped,
        })
    }
}

/// One inventory subject matched against one feed entry: an announced
/// break that affects something the user actually runs, with the date,
/// tier and evidence link a surface needs to render it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// Inventory package/tool/model/host-feature id, as written in the
    /// inventory (matching is case-folded, display is not).
    pub package: String,
    /// Inventory version, when the caller knew one.
    pub version: Option<String>,
    /// What kind of break the matched feed entry announces.
    pub kind: EntryKind,
    /// Who published the matched feed entry.
    pub source: String,
    /// Sunset date from the feed entry, `YYYY-MM-DD`.
    pub sunset_date: String,
    /// Days from `today` until `sunset_date`; negative once expired.
    pub days_left: i64,
    /// Escalation tier for `days_left`.
    pub tier: Tier,
    /// Successor named by the feed entry, if any.
    pub migrate_to: Option<String>,
    /// Announcement link from the feed entry.
    pub source_url: String,
    /// Source context note from the feed entry, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Match an inventory against a feed and return the findings, most
/// severe first. Pure: no I/O, no clock reads — `today` is the caller's
/// local date.
///
/// A finding is produced only for an exact package match (trimmed,
/// ASCII case-folded; substrings and near-names never match) whose
/// version test passes (see [`RadarEntry`]) and whose sunset is already
/// announced and within the T-90 window (see [`tier_for_days_left`]).
/// Subjects absent from the inventory, versions the entry does not
/// affect, entries with an unparseable sunset date, and sunsets more
/// than 90 days out produce no finding. Duplicate inventory rows or
/// duplicate feed entries collapse into one finding.
pub fn scan_inventory(
    inventory: &[InventoryEntry<'_>],
    feed: &RadarFeed,
    today: NaiveDate,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for &(name, version) in inventory {
        if name.trim().is_empty() {
            continue;
        }
        let wanted = normalize(name);
        for entry in &feed.entries {
            if normalize(&entry.package) != wanted || !entry.affects_version(version) {
                continue;
            }
            let Some(sunset) = parse_date(&entry.sunset_date) else {
                continue;
            };
            let days_left = (sunset - today).num_days();
            let Some(tier) = tier_for_days_left(days_left) else {
                continue;
            };
            findings.push(Finding {
                package: name.trim().to_string(),
                version: version.map(str::trim).map(str::to_string),
                kind: entry.kind,
                source: entry.source.clone(),
                sunset_date: entry.sunset_date.trim().to_string(),
                days_left,
                tier,
                migrate_to: entry.migrate_to.clone(),
                source_url: entry.source_url.clone(),
                note: entry.note.clone(),
            });
        }
    }
    findings.sort_by(|a, b| {
        b.tier
            .severity()
            .cmp(&a.tier.severity())
            .then_with(|| a.days_left.cmp(&b.days_left))
            .then_with(|| a.package.cmp(&b.package))
            .then_with(|| a.version.cmp(&b.version))
            .then_with(|| a.sunset_date.cmp(&b.sunset_date))
            .then_with(|| a.source_url.cmp(&b.source_url))
    });
    findings.dedup();
    findings
}

/// Trim and ASCII case-fold an identifier for exact matching.
fn normalize(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

/// Build inventory rows from registrations: names and versions are
/// trimmed, blank names are dropped, a version that is blank after
/// trimming reads as unknown (`None`), and duplicates collapse by
/// trimmed, ASCII case-folded name — the same key [`scan_inventory`]
/// matches on — keeping the first registration's spelling and version.
/// The rows come out sorted by that folded name, ready to be borrowed
/// as [`InventoryEntry`] rows for a scan.
pub fn inventory_from_registrations(regs: &[RegistrationLike]) -> Vec<(String, Option<String>)> {
    let mut by_name: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    for reg in regs {
        let name = reg.name.trim();
        if name.is_empty() {
            continue;
        }
        let version = reg
            .version
            .as_deref()
            .map(str::trim)
            .filter(|version| !version.is_empty())
            .map(str::to_string);
        by_name
            .entry(normalize(name))
            .or_insert_with(|| (name.to_string(), version));
    }
    by_name.into_values().collect()
}

/// Why a feed document could not be scanned by [`scan_feed_file`] or
/// [`scan_feed_file_lenient`].
#[derive(Debug)]
pub enum RadarFeedError {
    /// The document is not a usable `radar-feed/1` feed at all: invalid
    /// JSON, no `entries` array, or a different `format` tag.
    Parse(serde_json::Error),
    /// The strict scan refused a degraded feed: this many entries were
    /// dropped as malformed or unusable by [`RadarFeed::parse_lenient`].
    /// Use [`scan_feed_file_lenient`] to keep the surviving findings and
    /// read the count from [`FeedScan::skipped`] instead.
    SkippedEntries(usize),
}

impl std::fmt::Display for RadarFeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RadarFeedError::Parse(error) => write!(f, "cannot parse radar feed: {error}"),
            RadarFeedError::SkippedEntries(skipped) => {
                write!(f, "radar feed skipped {skipped} malformed entries")
            }
        }
    }
}

impl std::error::Error for RadarFeedError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            RadarFeedError::Parse(error) => Some(error),
            RadarFeedError::SkippedEntries(_) => None,
        }
    }
}

impl From<serde_json::Error> for RadarFeedError {
    fn from(error: serde_json::Error) -> Self {
        RadarFeedError::Parse(error)
    }
}

/// The result of [`scan_feed_file_lenient`]: the findings plus how many
/// feed entries were dropped as malformed, so a degraded feed can be
/// surfaced instead of rendered silently clean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedScan {
    /// Findings from the surviving feed entries, most severe first.
    pub findings: Vec<Finding>,
    /// Entries dropped as malformed or unusable during parsing.
    pub skipped: usize,
}

/// Parse a feed document leniently and scan an inventory against the
/// surviving entries in one step: [`RadarFeed::parse_lenient`] composed
/// with [`scan_inventory`]. The skipped-entry count is returned in
/// [`FeedScan::skipped`] rather than hidden, so a caller can flag a
/// degraded feed while still showing the findings that did survive.
pub fn scan_feed_file_lenient(
    feed_json: &str,
    inventory: &[InventoryEntry<'_>],
    today: NaiveDate,
) -> Result<FeedScan, RadarFeedError> {
    let parsed = RadarFeed::parse_lenient(feed_json)?;
    let findings = scan_inventory(inventory, &parsed.feed, today);
    Ok(FeedScan {
        findings,
        skipped: parsed.skipped,
    })
}

/// Parse a feed document and scan an inventory against it, refusing a
/// degraded feed: when [`RadarFeed::parse_lenient`] dropped any entry
/// this returns [`RadarFeedError::SkippedEntries`] carrying the count
/// instead of findings computed from a partial feed. Use
/// [`scan_feed_file_lenient`] when the surviving findings should be
/// shown alongside that count.
pub fn scan_feed_file(
    feed_json: &str,
    inventory: &[InventoryEntry<'_>],
    today: NaiveDate,
) -> Result<Vec<Finding>, RadarFeedError> {
    let scan = scan_feed_file_lenient(feed_json, inventory, today)?;
    if scan.skipped > 0 {
        return Err(RadarFeedError::SkippedEntries(scan.skipped));
    }
    Ok(scan.findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()
    }

    fn registration(name: &str, version: Option<&str>) -> RegistrationLike {
        RegistrationLike {
            name: name.to_string(),
            version: version.map(str::to_string),
        }
    }

    fn entry(package: &str, sunset_date: &str) -> RadarEntry {
        RadarEntry {
            source: "publisher".to_string(),
            package: package.to_string(),
            kind: EntryKind::ToolDeprecated,
            sunset_date: sunset_date.to_string(),
            migrate_to: None,
            source_url: "https://example.invalid/announcement".to_string(),
            versions: Vec::new(),
            note: None,
        }
    }

    fn feed_with(entries: Vec<RadarEntry>) -> RadarFeed {
        RadarFeed {
            format: FEED_FORMAT.to_string(),
            feed_id: "test-feed".to_string(),
            generated_at: "2027-01-01T00:00:00Z".to_string(),
            entries,
        }
    }

    #[test]
    fn tier_boundaries_match_the_proposed_thresholds() {
        assert_eq!(tier_for_days_left(-1), Some(Tier::Expired));
        assert_eq!(tier_for_days_left(0), Some(Tier::Urgent));
        assert_eq!(tier_for_days_left(7), Some(Tier::Urgent));
        assert_eq!(tier_for_days_left(8), Some(Tier::ActionRequired));
        assert_eq!(tier_for_days_left(30), Some(Tier::ActionRequired));
        assert_eq!(tier_for_days_left(31), Some(Tier::Notice));
        assert_eq!(tier_for_days_left(90), Some(Tier::Notice));
        assert_eq!(tier_for_days_left(91), None);
    }

    #[test]
    fn scan_tiers_each_window_and_expired_subjects() {
        // One distinct neutral package per boundary date, relative to
        // 2027-01-01: -1, 0, 7, 8, 30, 31 and 90 days out.
        let cases: [(&str, &str, Tier, i64); 7] = [
            ("example-expired", "2026-12-31", Tier::Expired, -1),
            ("example-today", "2027-01-01", Tier::Urgent, 0),
            ("example-week", "2027-01-08", Tier::Urgent, 7),
            ("example-month-edge", "2027-01-09", Tier::ActionRequired, 8),
            ("example-month", "2027-01-31", Tier::ActionRequired, 30),
            ("example-quarter-edge", "2027-02-01", Tier::Notice, 31),
            ("example-quarter", "2027-04-01", Tier::Notice, 90),
        ];
        let feed = feed_with(
            cases
                .iter()
                .map(|(package, sunset, ..)| entry(package, sunset))
                .collect(),
        );
        let inventory: Vec<InventoryEntry<'_>> =
            cases.iter().map(|(package, ..)| (*package, None)).collect();

        let findings = scan_inventory(&inventory, &feed, today());

        assert_eq!(findings.len(), cases.len(), "{findings:?}");
        for (package, _, tier, days_left) in &cases {
            let finding = findings
                .iter()
                .find(|finding| &finding.package == package)
                .unwrap_or_else(|| panic!("no finding for {package}: {findings:?}"));
            assert_eq!(&finding.tier, tier, "{finding:?}");
            assert_eq!(finding.days_left, *days_left, "{finding:?}");
        }
        // Most severe first: the expired subject leads the scan.
        assert_eq!(findings[0].package, "example-expired", "{findings:?}");
    }

    #[test]
    fn scan_ignores_non_matches_far_future_and_wrong_versions() {
        let mut versioned = entry("example-tool", "2027-01-15");
        versioned.versions = vec!["1.0".to_string(), "1.1".to_string()];
        let feed = feed_with(vec![
            versioned,
            entry("example-far-future", "2027-04-02"), // 91 days out: T-90 not reached
        ]);
        let dropped_date = {
            let mut bad = entry("example-tool", "not-a-date");
            bad.kind = EntryKind::ServerSunset;
            bad
        };
        let feed = RadarFeed {
            entries: [feed.entries, vec![dropped_date]].concat(),
            ..feed
        };

        // Exact version match hits; unknown version, an unlisted version,
        // a substring name and a different package do not.
        let matching: Vec<InventoryEntry<'_>> = vec![("example-tool", Some("1.1"))];
        assert_eq!(scan_inventory(&matching, &feed, today()).len(), 1);

        let non_matching: Vec<InventoryEntry<'_>> = vec![
            ("example-tool", Some("2.0")),
            ("example-tool", None),
            ("example-tool-extra", Some("1.0")),
            ("example", Some("1.0")),
            ("example-other", None),
            ("example-far-future", None),
        ];
        assert!(
            scan_inventory(&non_matching, &feed, today()).is_empty(),
            "non-matching subjects must not escalate"
        );

        // Matching is case-folded and trimmed, but display keeps the
        // inventory spelling.
        let folded: Vec<InventoryEntry<'_>> = vec![("  Example-Tool  ", Some(" 1.0 "))];
        let findings = scan_inventory(&folded, &feed, today());
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].package, "Example-Tool");
        assert_eq!(findings[0].version.as_deref(), Some("1.0"));
        assert_eq!(
            findings[0].source_url,
            "https://example.invalid/announcement"
        );
    }

    #[test]
    fn lenient_parse_skips_malformed_entries_and_counts_them() {
        let json = r#"{
          "format": "radar-feed/1",
          "feed_id": "example-feed-2027-01",
          "generated_at": "2027-01-01T00:00:00Z",
          "entries": [
            {
              "source": "publisher",
              "package": "example-tool",
              "kind": "server-sunset",
              "sunset_date": "2027-01-20",
              "migrate_to": "example-tool-v2",
              "source_url": "https://example.invalid/server-sunset"
            },
            {
              "source": "seed",
              "package": "example-model",
              "kind": "model-retired",
              "sunset_date": "2027-02-15",
              "source_url": "https://example.invalid/model-retired"
            },
            {"source": "seed", "package": "example-broken-kind",
             "kind": "something-else", "sunset_date": "2027-01-20",
             "source_url": "https://example.invalid/x"},
            {"source": "seed", "package": "example-broken-date",
             "kind": "tool-deprecated", "sunset_date": "20/01/2027",
             "source_url": "https://example.invalid/x"},
            {"source": "seed", "package": "example-no-link",
             "kind": "host-change", "sunset_date": "2027-01-20"}
          ]
        }"#;

        let parsed = RadarFeed::parse_lenient(json).unwrap();

        assert_eq!(parsed.skipped, 3, "{parsed:?}");
        assert_eq!(parsed.feed.entries.len(), 2, "{parsed:?}");
        assert_eq!(parsed.feed.format, FEED_FORMAT);
        assert_eq!(parsed.feed.feed_id, "example-feed-2027-01");
        assert_eq!(
            parsed.feed.entries[0].migrate_to.as_deref(),
            Some("example-tool-v2")
        );
        assert_eq!(
            parsed.feed.entries[1].migrate_to, None,
            "an unstated successor stays absent, never invented"
        );

        // The surviving entries still scan normally.
        let inventory: Vec<InventoryEntry<'_>> = vec![
            ("example-tool", Some("3.2")),
            ("example-model", None),
            ("example-broken-kind", None),
        ];
        let findings = scan_inventory(&inventory, &parsed.feed, today());
        assert_eq!(findings.len(), 2, "{findings:?}");
        assert_eq!(findings[0].kind, EntryKind::ServerSunset);
        assert_eq!(findings[1].kind, EntryKind::ModelRetired);
    }

    #[test]
    fn lenient_parse_rejects_wrong_format_and_non_feed_documents() {
        let wrong_format = r#"{"format": "radar-feed/99", "entries": []}"#;
        assert!(
            RadarFeed::parse_lenient(wrong_format).is_err(),
            "an unknown format must not render as a usable feed"
        );
        assert!(RadarFeed::parse_lenient("{}").is_err());
        assert!(RadarFeed::parse_lenient("not json").is_err());
    }

    #[test]
    fn strict_deserialize_reads_the_documented_shape() {
        let json = r#"{
          "format": "radar-feed/1",
          "feed_id": "example-feed",
          "generated_at": "2027-01-01T00:00:00Z",
          "entries": [{
            "source": "publisher",
            "package": "example-tool",
            "kind": "tool-deprecated",
            "sunset_date": "2027-03-01",
            "migrate_to": null,
            "source_url": "https://example.invalid/tool-deprecated",
            "versions": ["1.0"]
          }]
        }"#;

        let feed: RadarFeed = serde_json::from_str(json).unwrap();

        assert_eq!(feed.entries.len(), 1);
        let entry = &feed.entries[0];
        assert_eq!(entry.kind, EntryKind::ToolDeprecated);
        assert_eq!(entry.kind.as_str(), "tool-deprecated");
        assert_eq!(entry.migrate_to, None);
        assert_eq!(entry.versions, vec!["1.0".to_string()]);
        assert!(entry.is_usable());
    }

    #[test]
    fn inventory_from_registrations_trims_dedupes_first_version_and_sorts() {
        let regs = vec![
            registration("  zeta-tool  ", Some(" 2.0 ")),
            registration("example-tool", Some("1.0")),
            // Case-folded duplicate of the row above: the first
            // registration's spelling and version win.
            registration("EXAMPLE-TOOL", Some("9.9")),
            registration("   ", Some("1.0")), // blank name: dropped
            registration("beta-tool", None),
            // Duplicate whose later version must not overwrite `None`.
            registration("beta-tool", Some("1.0")),
            registration("alpha-tool", Some("   ")), // blank version: unknown
            registration("example-tool", Some("3.0")),
        ];

        assert_eq!(
            inventory_from_registrations(&regs),
            vec![
                ("alpha-tool".to_string(), None),
                ("beta-tool".to_string(), None),
                ("example-tool".to_string(), Some("1.0".to_string())),
                ("zeta-tool".to_string(), Some("2.0".to_string())),
            ]
        );
        assert!(inventory_from_registrations(&[]).is_empty());
    }

    #[test]
    fn scan_feed_file_tiers_findings_from_a_json_fixture() {
        let json = r#"{
          "format": "radar-feed/1",
          "feed_id": "example-feed-2027-01",
          "generated_at": "2027-01-01T00:00:00Z",
          "entries": [
            {"source": "seed", "package": "example-expired",
             "kind": "tool-deprecated", "sunset_date": "2026-12-31",
             "source_url": "https://example.invalid/expired"},
            {"source": "seed", "package": "example-week",
             "kind": "tool-deprecated", "sunset_date": "2027-01-05",
             "source_url": "https://example.invalid/week"},
            {"source": "seed", "package": "example-month",
             "kind": "server-sunset", "sunset_date": "2027-01-20",
             "migrate_to": "example-successor",
             "source_url": "https://example.invalid/month"},
            {"source": "seed", "package": "example-quarter",
             "kind": "model-retired", "sunset_date": "2027-03-01",
             "source_url": "https://example.invalid/quarter"},
            {"source": "seed", "package": "example-far",
             "kind": "host-change", "sunset_date": "2027-06-01",
             "source_url": "https://example.invalid/far"}
          ]
        }"#;
        let inventory: Vec<InventoryEntry<'_>> = vec![
            ("example-expired", None),
            ("example-week", Some("1.0")),
            ("example-month", None),
            ("example-quarter", None),
            ("example-far", None), // beyond T-90: no finding
            ("example-absent", None),
        ];

        let findings = scan_feed_file(json, &inventory, today()).unwrap();

        let got: Vec<(&str, Tier, i64)> = findings
            .iter()
            .map(|finding| (finding.package.as_str(), finding.tier, finding.days_left))
            .collect();
        assert_eq!(
            got,
            vec![
                ("example-expired", Tier::Expired, -1),
                ("example-week", Tier::Urgent, 4),
                ("example-month", Tier::ActionRequired, 19),
                ("example-quarter", Tier::Notice, 59),
            ],
            "{findings:?}"
        );
        assert_eq!(
            findings[2].migrate_to.as_deref(),
            Some("example-successor"),
            "{findings:?}"
        );
    }

    #[test]
    fn scan_feed_file_rejects_malformed_feed_documents() {
        let inventory: Vec<InventoryEntry<'_>> = vec![("example-tool", None)];
        for json in [
            "not json",
            "{}",
            r#"{"format": "radar-feed/99", "entries": []}"#,
        ] {
            let error = scan_feed_file(json, &inventory, today()).unwrap_err();
            assert!(
                matches!(error, RadarFeedError::Parse(_)),
                "{error:?} for {json}"
            );
            assert!(!error.to_string().is_empty(), "{error:?} for {json}");
            assert!(
                matches!(
                    scan_feed_file_lenient(json, &inventory, today()),
                    Err(RadarFeedError::Parse(_))
                ),
                "lenient scan must reject {json} the same way"
            );
        }
    }

    #[test]
    fn scan_feed_file_surfaces_skipped_entries_instead_of_hiding_them() {
        let json = r#"{
          "format": "radar-feed/1",
          "feed_id": "example-feed-2027-01",
          "entries": [
            {"source": "seed", "package": "example-tool",
             "kind": "tool-deprecated", "sunset_date": "2027-01-20",
             "source_url": "https://example.invalid/tool"},
            {"source": "seed", "package": "example-broken",
             "kind": "something-else", "sunset_date": "2027-01-20",
             "source_url": "https://example.invalid/x"}
          ]
        }"#;
        let inventory: Vec<InventoryEntry<'_>> = vec![("example-tool", None)];

        // The lenient scan keeps the surviving finding and surfaces
        // the count of entries that were dropped.
        let scan = scan_feed_file_lenient(json, &inventory, today()).unwrap();
        assert_eq!(scan.skipped, 1, "{scan:?}");
        assert_eq!(scan.findings.len(), 1, "{scan:?}");
        assert_eq!(scan.findings[0].tier, Tier::ActionRequired, "{scan:?}");

        // The strict scan refuses the degraded feed outright, with
        // the same count on the error instead of partial findings.
        let error = scan_feed_file(json, &inventory, today()).unwrap_err();
        assert!(
            matches!(error, RadarFeedError::SkippedEntries(1)),
            "{error:?}"
        );
        assert!(error.to_string().contains('1'), "{error}");
    }
}
