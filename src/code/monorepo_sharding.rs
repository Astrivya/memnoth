//! Wave-6 F108 — monorepo sharding and language coverage matrix.
//!
//! A monorepo is supplied as shards: one [`Shard`] per repo/language slice,
//! carrying how many files that slice holds. [`matrix`] rolls those slices up
//! into a per-language coverage receipt. The receipt is a pure roll-up of the
//! shards it was given — it reads no filesystem, clock, or network.
//!
//! Honesty rules:
//!
//! * **Denominators travel with every figure.** Each language row carries its
//!   own `files` count next to `total_files`, the denominator it is a share
//!   of. No bare percentage is ever emitted, so a reader can always recompute
//!   the share and check that the rows reconcile with the totals.
//! * **Unknown languages are named, not folded in.** A language outside
//!   [`SUPPORTED_LANGS`] is reported with coverage `"unknown"`, listed in
//!   `unknown_langs`, and counted under `unknown_files` / `unknown_shards`.
//!   It is never counted as supported coverage, and supported totals never
//!   silently absorb its files.
//! * **Empty input is empty.** With no shards the receipt reports zero
//!   shards, zero files, no language rows, and `empty: true`. It does not
//!   claim full coverage, and it does not invent rows for languages that
//!   were not supplied; the supported universe is listed separately in
//!   `supported_langs` so an absent language reads as absent, not covered.
//!
//! Language names are normalised by trimming and lower-casing before
//! grouping, so `"Rust"` and `"rust"` land in the same row. Repo names are
//! trimmed for distinct-count purposes. Counts saturate rather than wrap or
//! panic on overflow.
//!
//! The module is `std`-only — it defines its own [`Value`] and [`Result`] —
//! so it can be compiled and tested with plain `rustc` and needs no manifest
//! change to be pulled into another crate or a test by `#[path]`.

use std::collections::{BTreeMap, BTreeSet};

/// Schema tag carried in every receipt emitted by [`matrix`] and [`run`].
pub const SCHEMA: &str = "mn-monorepo-sharding/1";

/// Languages with grammar-backed coverage in the code graph.
///
/// This list mirrors the tree-sitter languages the code graph can parse.
/// Anything outside it is coverage `"unknown"` in [`matrix`], however many
/// files a shard claims for it.
pub const SUPPORTED_LANGS: &[&str] = &[
    "cpp",
    "go",
    "java",
    "javascript",
    "python",
    "ruby",
    "rust",
    "typescript",
];

/// Coverage literal for a language in [`SUPPORTED_LANGS`].
pub const COVERAGE_SUPPORTED: &str = "supported";

/// Coverage literal for a language outside [`SUPPORTED_LANGS`].
pub const COVERAGE_UNKNOWN: &str = "unknown";

/// Error type for the CLI-shaped entry point: a message naming the bad input.
pub type Result<T> = std::result::Result<T, String>;

/// One repo/language slice of a monorepo and how many files it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shard {
    /// Repo (or monorepo member) this slice belongs to.
    pub repo: String,
    /// Language of this slice, as supplied; normalised when rolled up.
    pub lang: String,
    /// Number of files in this slice.
    pub files: u64,
}

/// A small, self-contained JSON value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(BTreeMap<String, Value>),
}

impl Value {
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.get(key),
            _ => None,
        }
    }

    /// Borrow the string payload when this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the array payload when this is an array.
    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(values) => Some(values),
            _ => None,
        }
    }

    /// Borrow the number payload when this is a number.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(number) => Some(*number),
            _ => None,
        }
    }

    /// Compact JSON rendering with object keys in sorted order.
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => out.push_str(&number.to_string()),
        Value::Str(text) => write_string(text, out),
        Value::Arr(values) => {
            out.push('[');
            for (index, item) in values.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, item)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_string(key, out);
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn write_string(text: &str, out: &mut String) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parse JSON text into a [`Value`], refusing anything malformed.
///
/// Numbers are non-negative integers (receipt counts); negative, fractional
/// and exponent forms are refused rather than silently truncated. Trailing
/// bytes are refused too, so a lossy parse cannot be mistaken for a receipt.
pub fn from_json(text: &str) -> Option<Value> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    let value = parser.value()?;
    parser.ws();
    (parser.pos == parser.bytes.len()).then_some(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self
            .bytes
            .get(self.pos)
            .is_some_and(|b| b.is_ascii_whitespace())
        {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.ws();
        match *self.bytes.get(self.pos)? {
            b'{' => self.object(),
            b'[' => self.array(),
            b'"' => self.string().map(Value::Str),
            b't' => self.literal(b"true", Value::Bool(true)),
            b'f' => self.literal(b"false", Value::Bool(false)),
            b'n' => self.literal(b"null", Value::Null),
            b'0'..=b'9' => self.number(),
            _ => None,
        }
    }

    fn literal(&mut self, text: &[u8], value: Value) -> Option<Value> {
        if self.bytes.get(self.pos..self.pos + text.len()) == Some(text) {
            self.pos += text.len();
            Some(value)
        } else {
            None
        }
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.pos;
        while self.bytes.get(self.pos).is_some_and(|b| b.is_ascii_digit()) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        if text.len() > 1 && text.starts_with('0') {
            return None;
        }
        text.parse::<u64>().ok().map(Value::Num)
    }

    fn object(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut fields = BTreeMap::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b'}') {
            self.pos += 1;
            return Some(Value::Obj(fields));
        }
        loop {
            self.ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return None;
            }
            let key = self.string()?;
            self.ws();
            if self.bytes.get(self.pos) != Some(&b':') {
                return None;
            }
            self.pos += 1;
            let value = self.value()?;
            fields.insert(key, value);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Some(Value::Obj(fields));
                }
                _ => return None,
            }
        }
    }

    fn array(&mut self) -> Option<Value> {
        self.pos += 1;
        let mut values = Vec::new();
        self.ws();
        if self.bytes.get(self.pos) == Some(&b']') {
            self.pos += 1;
            return Some(Value::Arr(values));
        }
        loop {
            values.push(self.value()?);
            self.ws();
            match self.bytes.get(self.pos) {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Some(Value::Arr(values));
                }
                _ => return None,
            }
        }
    }

    fn string(&mut self) -> Option<String> {
        self.pos += 1;
        let mut out = String::new();
        loop {
            let byte = *self.bytes.get(self.pos)?;
            self.pos += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escaped = *self.bytes.get(self.pos)?;
                    self.pos += 1;
                    match escaped {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.hex4()?;
                            out.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                b if b < 0x20 => return None,
                b if b < 0x80 => out.push(b as char),
                _ => {
                    let start = self.pos - 1;
                    let tail = std::str::from_utf8(&self.bytes[start..]).ok()?;
                    let character = tail.chars().next()?;
                    out.push(character);
                    self.pos = start + character.len_utf8();
                }
            }
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let slice = self.bytes.get(self.pos..self.pos + 4)?;
        let text = std::str::from_utf8(slice).ok()?;
        self.pos += 4;
        u32::from_str_radix(text, 16).ok()
    }
}

/// Whether `lang` (already normalised) has grammar-backed coverage.
fn is_supported(lang: &str) -> bool {
    SUPPORTED_LANGS.contains(&lang)
}

/// Normalised grouping key for a shard's language: trimmed, lower-cased.
fn lang_key(lang: &str) -> String {
    lang.trim().to_ascii_lowercase()
}

#[derive(Debug, Default)]
struct Agg {
    files: u64,
    shards: u64,
    repos: BTreeSet<String>,
}

/// Build the per-language coverage matrix for `shards`.
///
/// Rows are sorted by normalised language name. Every row carries its own
/// counts beside the shared `total_files` denominator, and the top level
/// carries the same totals the rows sum to, so:
///
/// * the row `files` values sum to `total_files`;
/// * the row `shards` values sum to the top-level `shards`;
/// * `supported_files + unknown_files` equals `total_files`, and likewise
///   for shards;
/// * `unknown_langs` names every language whose coverage is `"unknown"`.
///
/// An empty slice yields zeroed totals, no rows, `empty: true`, and the
/// supported universe in `supported_langs` — an honest empty matrix, not a
/// claim of coverage.
pub fn matrix(shards: &[Shard]) -> Value {
    let mut by_lang: BTreeMap<String, Agg> = BTreeMap::new();
    let mut repos: BTreeSet<String> = BTreeSet::new();
    let mut total_files: u64 = 0;
    let mut supported_files: u64 = 0;
    let mut unknown_files: u64 = 0;
    let mut supported_shards: u64 = 0;
    let mut unknown_shards: u64 = 0;

    for shard in shards {
        let lang = lang_key(&shard.lang);
        let repo = shard.repo.trim().to_owned();
        total_files = total_files.saturating_add(shard.files);
        if is_supported(&lang) {
            supported_files = supported_files.saturating_add(shard.files);
            supported_shards = supported_shards.saturating_add(1);
        } else {
            unknown_files = unknown_files.saturating_add(shard.files);
            unknown_shards = unknown_shards.saturating_add(1);
        }
        repos.insert(repo.clone());
        let agg = by_lang.entry(lang).or_default();
        agg.files = agg.files.saturating_add(shard.files);
        agg.shards = agg.shards.saturating_add(1);
        agg.repos.insert(repo);
    }

    let mut languages = Vec::with_capacity(by_lang.len());
    let mut unknown_langs = Vec::new();
    for (lang, agg) in &by_lang {
        let supported = is_supported(lang);
        if !supported {
            unknown_langs.push(Value::Str(lang.clone()));
        }
        let repo_names: Vec<Value> = agg
            .repos
            .iter()
            .cloned()
            .map(Value::Str)
            .collect::<Vec<_>>();
        languages.push(Value::Obj(BTreeMap::from([
            ("lang".to_owned(), Value::Str(lang.clone())),
            (
                "coverage".to_owned(),
                Value::Str(
                    if supported {
                        COVERAGE_SUPPORTED
                    } else {
                        COVERAGE_UNKNOWN
                    }
                    .to_owned(),
                ),
            ),
            ("supported".to_owned(), Value::Bool(supported)),
            ("files".to_owned(), Value::Num(agg.files)),
            ("total_files".to_owned(), Value::Num(total_files)),
            ("shards".to_owned(), Value::Num(agg.shards)),
            ("repos".to_owned(), Value::Num(agg.repos.len() as u64)),
            ("repo_names".to_owned(), Value::Arr(repo_names)),
        ])));
    }

    let supported_langs: Vec<Value> = SUPPORTED_LANGS
        .iter()
        .map(|lang| Value::Str((*lang).to_owned()))
        .collect();

    Value::Obj(BTreeMap::from([
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("shards".to_owned(), Value::Num(shards.len() as u64)),
        ("repos".to_owned(), Value::Num(repos.len() as u64)),
        ("total_files".to_owned(), Value::Num(total_files)),
        ("supported_files".to_owned(), Value::Num(supported_files)),
        ("unknown_files".to_owned(), Value::Num(unknown_files)),
        ("supported_shards".to_owned(), Value::Num(supported_shards)),
        ("unknown_shards".to_owned(), Value::Num(unknown_shards)),
        ("languages".to_owned(), Value::Arr(languages)),
        ("unknown_langs".to_owned(), Value::Arr(unknown_langs)),
        ("supported_langs".to_owned(), Value::Arr(supported_langs)),
        ("empty".to_owned(), Value::Bool(shards.is_empty())),
    ]))
}

/// Build a coverage-matrix receipt from JSON args.
///
/// Args must be an object with a `shards` array of
/// `{"repo": string, "lang": string, "files": number}` objects. Any other
/// shape is refused rather than yielding a partial receipt. An unsupported
/// or empty `lang` is not an error: it lands in the matrix as coverage
/// `"unknown"`, named in `unknown_langs`.
pub fn run(args: &Value) -> Result<Value> {
    let raw = args
        .get("shards")
        .ok_or_else(|| "args must carry a shards array".to_owned())?
        .as_array()
        .ok_or_else(|| "shards must be an array".to_owned())?;

    let mut shards = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        let repo = item
            .get("repo")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("shard {index} must carry a repo string"))?;
        let lang = item
            .get("lang")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("shard {index} must carry a lang string"))?;
        let files = item
            .get("files")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("shard {index} must carry a files number"))?;
        shards.push(Shard {
            repo: repo.to_owned(),
            lang: lang.to_owned(),
            files,
        });
    }

    Ok(matrix(&shards))
}
