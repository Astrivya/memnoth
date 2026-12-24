//! Receipt tests for the code-index export importer.
//!
//! The fixtures are invented: a small JSON container, a line-oriented export,
//! and a planted canary in a secret-shaped field. Each test reads a real file
//! through `import_file` and checks a different receipt property.

#[path = "../../src/code/exit_ramp_import.rs"]
mod exit_ramp_import;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use exit_ramp_import::{Disposition, Reason, import_file};

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after the epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "code-index-import-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create scratch directory");
        Self(dir)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let file = self.0.join(name);
        std::fs::write(&file, text).expect("write export fixture");
        file
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Three different spellings of the identity and timestamp fields.
const IDS_AND_TIMES: &str = r#"{
  "symbols": [
    {"id": "sym-1", "timestamp": "2026-01-02T03:04:05Z", "name": "one"},
    {"nodeId": "sym-2", "createdAt": "2026-02-03T04:05:06Z", "name": "two"},
    {"uid": "sym-3", "updated_at": "2026-03-04T05:06:07Z", "name": "three"}
  ]
}"#;

#[test]
fn ids_and_timestamps_survive_the_import() {
    let scratch = Scratch::new("lossless");
    let file = scratch.write("lossless.json", IDS_AND_TIMES);

    let report = import_file(&file).expect("read the code-index export");

    assert_eq!(report.offered, 3, "one record per array element");
    assert!(report.reconciles, "a clean export must reconcile");
    assert_eq!(report.imported().count(), 3);
    assert_eq!(
        report.ids(),
        ["sym-1", "sym-2", "sym-3"],
        "identifiers must be preserved verbatim and in order"
    );
    assert_eq!(
        report.timestamps(),
        [
            "2026-01-02T03:04:05Z",
            "2026-02-03T04:05:06Z",
            "2026-03-04T05:06:07Z"
        ],
        "source timestamps must be preserved verbatim and in order"
    );
    for item in &report.items {
        assert_eq!(item.disposition, Disposition::Imported);
        assert_eq!(item.reason, None);
    }
}

/// Line-oriented export: a live record, a removed one, a secret, a broken
/// line, and another live record.
const MIXED_LINES: &str = concat!(
    "{\"id\":\"a-1\",\"timestamp\":\"2026-04-01T00:00:00Z\",\"name\":\"one\"}\n",
    "{\"id\":\"a-2\",\"deleted\":true,\"name\":\"gone\"}\n",
    "{\"id\":\"a-3\",\"password\":\"disposable-canary-1234\"}\n",
    "this line is not a record at all\n",
    "{\"id\":\"a-4\",\"name\":\"four\"}\n",
);

#[test]
fn disposition_counts_reconcile() {
    let scratch = Scratch::new("counts");
    let file = scratch.write("mixed.ndjson", MIXED_LINES);

    let report = import_file(&file).expect("read the line-oriented export");

    assert_eq!(report.offered, 5, "every non-empty line is offered");
    assert_eq!(report.counts.imported, 2, "two live records");
    assert_eq!(report.counts.quarantined, 1, "one secret-shaped record");
    assert_eq!(report.counts.skipped, 2, "one removed and one malformed");
    assert_eq!(report.counts.total(), report.offered);
    assert!(report.reconciles, "offered == sum of dispositions");

    assert_eq!(report.imported().count(), report.counts.imported);
    assert_eq!(report.quarantined().count(), report.counts.quarantined);
    assert_eq!(report.skipped().count(), report.counts.skipped);

    let reasons: Vec<(&str, Option<&str>)> = report
        .items
        .iter()
        .map(|item| {
            (
                item.disposition.as_str(),
                item.reason.as_ref().map(Reason::as_str),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [
            ("imported", None),
            ("skipped", Some("forgotten")),
            ("quarantined", Some("secret-field")),
            ("skipped", Some("malformed")),
            ("imported", None),
        ]
    );
    assert_eq!(report.items[1].reason, Some(Reason::Forgotten));
    assert_eq!(report.items[2].reason, Some(Reason::SecretField));
    assert_eq!(report.items[3].reason, Some(Reason::Malformed));
}

const SECRET_CANARY: &str = "disposable-canary-value-9f3a2b7c";
const BEARER_CANARY: &str = "Bearer disposable-canary-bearer-88e1";
const SECRETS_EXPORT: &str = r#"{
  "records": [
    {"id": "s-1", "api_key": "disposable-canary-value-9f3a2b7c", "timestamp": "2026-05-01T00:00:00Z"},
    {"id": "s-2", "note": "Bearer disposable-canary-bearer-88e1", "timestamp": "2026-05-02T00:00:00Z"}
  ]
}"#;

#[test]
fn secret_is_quarantined_without_its_value() {
    let scratch = Scratch::new("secret");
    let file = scratch.write("secret.json", SECRETS_EXPORT);

    let report = import_file(&file).expect("read the export with a planted secret");

    assert_eq!(report.offered, 2);
    assert_eq!(report.quarantined().count(), 2);
    assert_eq!(report.imported().count(), 0);
    assert!(report.reconciles);

    let first = &report.items[0];
    assert_eq!(first.id.as_deref(), Some("s-1"));
    assert_eq!(first.timestamp.as_deref(), Some("2026-05-01T00:00:00Z"));
    assert_eq!(first.disposition, Disposition::Quarantined);
    assert_eq!(first.reason, Some(Reason::SecretField));
    assert!(first.secret_fields.iter().any(|name| name == "api_key"));
    assert!(
        !first
            .secret_fields
            .iter()
            .any(|name| name.contains(SECRET_CANARY)),
        "only field names are retained"
    );

    let second = &report.items[1];
    assert_eq!(second.disposition, Disposition::Quarantined);
    assert!(second.secret_fields.iter().any(|name| name == "note"));

    let rendered = format!("{report:?}");
    assert!(
        !rendered.contains(SECRET_CANARY),
        "a secret value reached the receipt"
    );
    assert!(
        !rendered.contains(BEARER_CANARY),
        "a bearer value reached the receipt"
    );
    for item in &report.items {
        let rendered = format!("{item:?}");
        assert!(!rendered.contains(SECRET_CANARY));
        assert!(!rendered.contains(BEARER_CANARY));
    }
}
