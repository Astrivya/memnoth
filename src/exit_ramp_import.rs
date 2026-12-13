//! Heuristic importer for a code-index export.
//!
//! No export-specific schema is assumed. The reader walks any JSON-shaped
//! container looking for arrays of records, falls back to one record per line,
//! and keeps each record's original identifier and timestamps verbatim. Every
//! record is offered with a disposition so the receipt reconciles: offered
//! equals imported plus quarantined plus skipped.
//!
//! A secret-shaped field quarantines the whole record. Only field *names* are
//! retained; values are never copied into the report, an error, or a log line.

use std::fmt;
use std::path::{Path, PathBuf};

/// Result type for this module. The error carries no export content.
pub type Result<T> = std::result::Result<T, ImportError>;

/// Failures while reading a code-index export. A message never contains file
/// content, so a secret in the export cannot leak through this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    /// The path could not be read, or its bytes were not valid UTF-8.
    Unreadable(String),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::Unreadable(detail) => {
                write!(f, "could not read the code-index export: {detail}")
            }
        }
    }
}

impl std::error::Error for ImportError {}

/// What happened to one offered record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disposition {
    /// Kept as a reviewable record.
    Imported,
    /// Held back because the record contained secret-shaped content.
    Quarantined,
    /// Not carried forward (malformed, or marked removed on the source).
    Skipped,
}

impl Disposition {
    /// Stable label for receipts.
    pub fn as_str(self) -> &'static str {
        match self {
            Disposition::Imported => "imported",
            Disposition::Quarantined => "quarantined",
            Disposition::Skipped => "skipped",
        }
    }
}

impl fmt::Display for Disposition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a record was not imported. Codes only; never a raw value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// A field name or value was secret-shaped.
    SecretField,
    /// The line could not be read as a record at all.
    Malformed,
    /// The source marked the record as removed or forgotten.
    Forgotten,
}

impl Reason {
    /// Stable label for receipts.
    pub fn as_str(&self) -> &'static str {
        match self {
            Reason::SecretField => "secret-field",
            Reason::Malformed => "malformed",
            Reason::Forgotten => "forgotten",
        }
    }
}

/// One offered record. Ids and timestamps are the source values, unchanged.
///
/// `secret_fields` holds field *names* only. A secret's value is deliberately
/// absent, so neither `Debug` nor serialization can put it in a receipt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRecord {
    /// The source identifier, when one was present.
    pub id: Option<String>,
    /// The source timestamp, when one was present.
    pub timestamp: Option<String>,
    /// A source kind or type, when one was present.
    pub kind: Option<String>,
    /// The outcome for this record.
    pub disposition: Disposition,
    /// The reason it was not imported, when it was not imported.
    pub reason: Option<Reason>,
    /// Names of the secret-shaped fields. Values are never retained.
    pub secret_fields: Vec<String>,
}

/// Disposition totals for a receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    /// Records kept as reviewable.
    pub imported: usize,
    /// Records held back for secret-shaped content.
    pub quarantined: usize,
    /// Records skipped as malformed or removed.
    pub skipped: usize,
}

impl Counts {
    /// Sum of every disposition bucket.
    pub fn total(self) -> usize {
        self.imported + self.quarantined + self.skipped
    }
}

/// The receipt for one export file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportReport {
    /// The file that was read.
    pub source: PathBuf,
    /// Every record discovered in the file.
    pub offered: usize,
    /// One row per offered record, in discovery order.
    pub items: Vec<ItemRecord>,
    /// Counts by disposition.
    pub counts: Counts,
    /// True when `offered` equals the sum of the disposition counts.
    pub reconciles: bool,
}

impl ImportReport {
    /// Records kept as reviewable.
    pub fn imported(&self) -> impl Iterator<Item = &ItemRecord> {
        self.items
            .iter()
            .filter(|item| item.disposition == Disposition::Imported)
    }

    /// Records held back for secret-shaped content.
    pub fn quarantined(&self) -> impl Iterator<Item = &ItemRecord> {
        self.items
            .iter()
            .filter(|item| item.disposition == Disposition::Quarantined)
    }

    /// Records skipped as malformed or removed.
    pub fn skipped(&self) -> impl Iterator<Item = &ItemRecord> {
        self.items
            .iter()
            .filter(|item| item.disposition == Disposition::Skipped)
    }

    /// Source identifiers in discovery order, skipping records without one.
    pub fn ids(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|item| item.id.as_deref())
            .collect()
    }

    /// Source timestamps in discovery order, skipping records without one.
    pub fn timestamps(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|item| item.timestamp.as_deref())
            .collect()
    }
}

/// Read and receipt a code-index export. No content is logged on any path.
pub fn import_file(path: &Path) -> Result<ImportReport> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| ImportError::Unreadable(error.to_string()))?;
    Ok(build_report(path, &raw))
}

fn build_report(source: &Path, raw: &str) -> ImportReport {
    let items: Vec<ItemRecord> = discover_records(raw).into_iter().map(classify).collect();
    let counts = Counts {
        imported: items
            .iter()
            .filter(|item| item.disposition == Disposition::Imported)
            .count(),
        quarantined: items
            .iter()
            .filter(|item| item.disposition == Disposition::Quarantined)
            .count(),
        skipped: items
            .iter()
            .filter(|item| item.disposition == Disposition::Skipped)
            .count(),
    };
    let offered = items.len();
    ImportReport {
        source: source.to_path_buf(),
        offered,
        items,
        counts,
        reconciles: offered == counts.total(),
    }
}

/// A tolerant JSON value. Numbers stay as source text so ids and timestamps
/// survive without a type guess.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(
            self.peek(),
            Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r')
        ) {
            self.pos += 1;
        }
    }

    fn parse_value(&mut self) -> Option<Value> {
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(Value::Str),
            b't' => self.literal("true", Value::Bool(true)),
            b'f' => self.literal("false", Value::Bool(false)),
            b'n' => self.literal("null", Value::Null),
            _ => self.parse_number(),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Option<Value> {
        if self.src[self.pos..].starts_with(word) {
            self.pos += word.len();
            Some(value)
        } else {
            None
        }
    }

    fn parse_number(&mut self) -> Option<Value> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if self.pos == start {
            return None;
        }
        Some(Value::Number(self.src[start..self.pos].to_string()))
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            match byte {
                b'"' => {
                    self.pos += 1;
                    return Some(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let escape = self.peek()?;
                    self.pos += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let high = self.take_hex4()?;
                            let code = if (0xD800..=0xDBFF).contains(&high)
                                && self.peek() == Some(b'\\')
                                && self.src.as_bytes().get(self.pos + 1) == Some(&b'u')
                            {
                                self.pos += 2;
                                let low = self.take_hex4()?;
                                0x10000 + ((high - 0xD800) << 10) + low.saturating_sub(0xDC00)
                            } else {
                                high
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                        }
                        _ => return None,
                    }
                }
                _ => {
                    let ch = self.src[self.pos..].chars().next()?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        None
    }

    fn take_hex4(&mut self) -> Option<u32> {
        let end = self.pos.checked_add(4)?;
        let bytes = self.src.as_bytes().get(self.pos..end)?;
        let digits = std::str::from_utf8(bytes).ok()?;
        let value = u32::from_str_radix(digits, 16).ok()?;
        self.pos = end;
        Some(value)
    }

    fn parse_object(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut fields = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(Value::Object(fields));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            self.skip_ws();
            let value = self.parse_value()?;
            fields.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Some(Value::Object(fields));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(Value::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Some(Value::Array(items));
                }
                _ => return None,
            }
        }
    }
}

fn parse_document(text: &str) -> Option<Value> {
    let mut parser = Parser::new(text);
    let value = parser.parse_value()?;
    parser.skip_ws();
    (parser.pos == text.len()).then_some(value)
}

/// One discovered record, or a line that could not be read as one.
enum Discovered {
    Record(Value),
    Malformed,
}

fn discover_records(raw: &str) -> Vec<Discovered> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(value) = parse_document(trimmed) {
        let mut records = Vec::new();
        collect_records(&value, &mut records);
        if !records.is_empty() {
            return records.into_iter().map(Discovered::Record).collect();
        }
    }
    let mut out = Vec::new();
    for line in raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut records = Vec::new();
        match parse_document(line.trim()) {
            Some(value) => {
                let empty_container = matches!(&value, Value::Array(items) if items.is_empty());
                collect_records(&value, &mut records);
                if empty_container {
                    continue;
                }
            }
            None => collect_records(&naive_line(line), &mut records),
        }
        if records.is_empty() {
            out.push(Discovered::Malformed);
        } else {
            out.extend(records.into_iter().map(Discovered::Record));
        }
    }
    out
}

/// Fallback for a plain `key: value` or `key=value` line.
fn naive_line(line: &str) -> Value {
    let mut fields = Vec::new();
    for part in line.split(',') {
        let part = part.trim();
        let Some(at) = part.find(|ch| ch == ':' || ch == '=') else {
            continue;
        };
        let key = part[..at]
            .trim()
            .trim_matches(|ch| ch == '"' || ch == '\'')
            .to_string();
        let mut value = part[at + 1..].trim().to_string();
        let quoted = value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')));
        if quoted {
            value = value[1..value.len() - 1].to_string();
        }
        if !key.is_empty() {
            fields.push((key, Value::Str(value)));
        }
    }
    if fields.is_empty() {
        Value::Null
    } else {
        Value::Object(fields)
    }
}

/// Walk containers; treat leaf objects with an identifier as records. An
/// object with an identifier keeps its nested metadata inside the record.
fn collect_records(value: &Value, out: &mut Vec<Value>) {
    match value {
        Value::Array(items) => {
            for item in items {
                collect_records(item, out);
            }
        }
        Value::Object(fields) => {
            let has_child_records = fields.iter().any(|(_, value)| {
                matches!(value, Value::Array(items) if items.iter().any(|item| matches!(item, Value::Object(_) | Value::Array(_))))
            });
            let self_is_record = fields.iter().any(|(key, _)| is_id_key(&normalize_key(key)));
            if has_child_records && !self_is_record {
                for (_, value) in fields {
                    if matches!(value, Value::Array(_)) {
                        collect_records(value, out);
                    }
                }
            } else {
                out.push(value.clone());
            }
        }
        _ => {}
    }
}

/// Scan-derived facts about one record. Values beyond id/timestamp/kind and
/// secret field *names* are never stored here.
#[derive(Debug, Default)]
struct Scan {
    id: Option<String>,
    timestamp: Option<String>,
    kind: Option<String>,
    secret_fields: Vec<String>,
    forgotten: bool,
}

fn classify(discovered: Discovered) -> ItemRecord {
    let discovered = match discovered {
        Discovered::Malformed => {
            return ItemRecord {
                id: None,
                timestamp: None,
                kind: None,
                disposition: Disposition::Skipped,
                reason: Some(Reason::Malformed),
                secret_fields: Vec::new(),
            };
        }
        Discovered::Record(value) => value,
    };
    let mut found = Scan::default();
    scan_value(&discovered, None, &mut found);
    let (disposition, reason) = if !found.secret_fields.is_empty() {
        (Disposition::Quarantined, Some(Reason::SecretField))
    } else if found.forgotten {
        (Disposition::Skipped, Some(Reason::Forgotten))
    } else {
        (Disposition::Imported, None)
    };
    ItemRecord {
        id: found.id,
        timestamp: found.timestamp,
        kind: found.kind,
        disposition,
        reason,
        secret_fields: found.secret_fields,
    }
}

fn scan_value(value: &Value, key: Option<&str>, found: &mut Scan) {
    match value {
        Value::Object(fields) => {
            for (field, nested) in fields {
                let normalized = normalize_key(field);
                if is_secret_key(&normalized) {
                    push_unique(&mut found.secret_fields, field.clone());
                }
                if is_forgotten_key(&normalized) && matches!(nested, Value::Bool(true)) {
                    found.forgotten = true;
                }
                if found.id.is_none() && is_id_key(&normalized) {
                    found.id = scalar_text(nested);
                }
                if found.timestamp.is_none() && is_timestamp_key(&normalized) {
                    found.timestamp = scalar_text(nested);
                }
                if found.kind.is_none() && is_kind_key(&normalized) {
                    found.kind = scalar_text(nested);
                }
                scan_value(nested, Some(field), found);
            }
        }
        Value::Array(items) => {
            for item in items {
                scan_value(item, key, found);
            }
        }
        Value::Str(text) => {
            if let Some(field) = key {
                let normalized = normalize_key(field);
                let identity_or_time = is_id_key(&normalized) || is_timestamp_key(&normalized);
                if !identity_or_time && looks_like_secret_value(text) {
                    push_unique(&mut found.secret_fields, field.to_string());
                }
            }
        }
        _ => {}
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::Str(text) | Value::Number(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.iter().any(|item| item == &value) {
        list.push(value);
    }
}

fn normalize_key(key: &str) -> String {
    key.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

const ID_KEYS: &[&str] = &[
    "id",
    "uid",
    "guid",
    "key",
    "nodeid",
    "symbolid",
    "itemid",
    "recordid",
    "docid",
    "fileid",
    "externalid",
    "entityid",
];

const TIMESTAMP_KEYS: &[&str] = &[
    "timestamp",
    "createdat",
    "updatedat",
    "modifiedat",
    "time",
    "ts",
    "date",
    "occurredat",
    "ingestedat",
    "indexedat",
];

const KIND_KEYS: &[&str] = &["kind", "type", "symbolkind", "nodekind", "category"];

const FORGOTTEN_KEYS: &[&str] = &["forgotten", "deleted", "removed", "archived"];

const SECRET_KEY_TOKENS: &[&str] = &[
    "secret",
    "password",
    "passwd",
    "pwd",
    "passphrase",
    "token",
    "credential",
    "apikey",
    "authorization",
    "bearer",
    "privatekey",
    "accesstoken",
    "refreshtoken",
    "sessionkey",
    "cookie",
    "authkey",
];

const SECRET_VALUE_PREFIXES: &[&str] = &[
    "bearer ",
    "-----begin ",
    "sk-",
    "sk_live",
    "akia",
    "ghp_",
    "xox",
    "aiza",
];

fn is_id_key(key: &str) -> bool {
    ID_KEYS.contains(&key)
}

fn is_timestamp_key(key: &str) -> bool {
    TIMESTAMP_KEYS.contains(&key)
}

fn is_kind_key(key: &str) -> bool {
    KIND_KEYS.contains(&key)
}

fn is_forgotten_key(key: &str) -> bool {
    FORGOTTEN_KEYS.contains(&key)
}

fn is_secret_key(key: &str) -> bool {
    SECRET_KEY_TOKENS.iter().any(|token| key.contains(token))
}

fn looks_like_secret_value(text: &str) -> bool {
    let lowered = text.trim().to_ascii_lowercase();
    SECRET_VALUE_PREFIXES
        .iter()
        .any(|prefix| lowered.starts_with(prefix))
}
