//! Wave-6 HA-59 -- i18n text geometry: display width and single-line ellipsizing.
//!
//! Terminal and TUI layout needs to know how many cells a string occupies
//! before it can decide whether the string fits a pane, and it must shorten
//! a string that does not fit without ever producing a half-cell. This
//! module is the one place that answers both questions: [`width`] measures,
//! [`fits`] compares, and [`ellipsize`] shortens by width with a single
//! trailing ellipsis.
//!
//! # Width model (std-only approximation)
//!
//! [`width`] sums a per-character width, with no external tables:
//!
//! * wide (2 cells): East Asian wide and fullwidth ranges -- CJK ideographs,
//!   kana, Hangul syllables and Jamo, fullwidth forms, and the common emoji
//!   pictograph blocks;
//! * zero (0 cells): control characters and combining marks in the major
//!   combining blocks, variation selectors, and zero-width format
//!   characters (joiners, bidi controls);
//! * one (1 cell): everything else.
//!
//! This is deliberately a std-only approximation of a full Unicode width
//! table, documented as such. It is not grapheme-cluster segmentation: a
//! ZWJ emoji sequence is measured per code point, East Asian "ambiguous"
//! characters count as 1, and combining marks outside the listed blocks
//! count as 1. What the approximation does guarantee is the property layout
//! depends on: a wide character is never measured as 1, a combining mark
//! never adds a cell to its base, and [`ellipsize`] therefore never splits
//! a wide character -- when the next character would exceed the budget it
//! stops before it, and the marks belonging to a character left out are
//! left out with it.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `pub mod text_geometry;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag carried by every document this module emits.
pub const SCHEMA: &str = "mn-text-geometry/1";

/// The ellipsis appended when a string is shortened. Width 1 by [`width`].
const ELLIPSIS: char = '\u{2026}';

/// Per-character cell width under the approximation described in the module
/// docs: wide = 2, combining/control/format = 0, everything else = 1.
fn char_width(ch: char) -> usize {
    let cp = ch as u32;
    if ch.is_control() || is_zero_width(cp) {
        return 0;
    }
    if is_wide(cp) {
        return 2;
    }
    1
}

/// Code points that occupy no cell: the major combining-mark blocks,
/// variation selectors, Hangul Jamo medial vowels/trailing consonants, and
/// zero-width format characters.
fn is_zero_width(cp: u32) -> bool {
    matches!(
        cp,
        0x0300..=0x036f        // combining diacritical marks
        | 0x0483..=0x0489     // combining Cyrillic
        | 0x0591..=0x05bd     // Hebrew accents/points (incl. 0x05b0 block)
        | 0x05bf
        | 0x05c1..=0x05c2
        | 0x05c4..=0x05c7
        | 0x0610..=0x061a     // Arabic marks
        | 0x064b..=0x065f
        | 0x0670
        | 0x06d6..=0x06dc
        | 0x06df..=0x06e4
        | 0x06e7..=0x06e8
        | 0x06ea..=0x06ed
        | 0x0711
        | 0x0730..=0x074a     // Syriac vowel signs
        | 0x07a6..=0x07b0
        | 0x07eb..=0x07f3     // Tifinagh combining marks
        | 0x0816..=0x0819
        | 0x081b..=0x0823
        | 0x0825..=0x0827
        | 0x0829..=0x082d
        | 0x0859..=0x085b
        | 0x08d3..=0x08e1     // Arabic combining marks
        | 0x08e3..=0x0902
        | 0x093a
        | 0x093c
        | 0x0941..=0x0948     // Devanagari vowel signs (dependent)
        | 0x094d
        | 0x0951..=0x0957
        | 0x0962..=0x0963
        | 0x0981
        | 0x09bc
        | 0x09c1..=0x09c4
        | 0x09cd
        | 0x09e2..=0x09e3
        | 0x0a01..=0x0a02
        | 0x0a3c
        | 0x0a41..=0x0a42
        | 0x0a47..=0x0a48
        | 0x0a4b..=0x0a4d
        | 0x0a51
        | 0x0a70..=0x0a71
        | 0x0a75
        | 0x0a81..=0x0a82
        | 0x0abc
        | 0x0ac1..=0x0ac5
        | 0x0ac7..=0x0ac8
        | 0x0acd
        | 0x0ae2..=0x0ae3
        | 0x0b01
        | 0x0b3c
        | 0x0b3f
        | 0x0b41..=0x0b44
        | 0x0b4d
        | 0x0b56
        | 0x0b62..=0x0b63
        | 0x0b82
        | 0x0bc0
        | 0x0bcd
        | 0x0c3e..=0x0c40
        | 0x0c46..=0x0c48
        | 0x0c4a..=0x0c4d
        | 0x0c55..=0x0c56
        | 0x0c62..=0x0c63
        | 0x0c81
        | 0x0cbc
        | 0x0cbf
        | 0x0cc6
        | 0x0ccc..=0x0ccd
        | 0x0ce2..=0x0ce3
        | 0x0d41..=0x0d44
        | 0x0d4d
        | 0x0d62..=0x0d63
        | 0x0dca
        | 0x0dd2..=0x0dd4
        | 0x0dd6
        | 0x0e31
        | 0x0e34..=0x0e3a     // Thai vowel signs/tone marks
        | 0x0e47..=0x0e4e
        | 0x0eb1
        | 0x0eb4..=0x0eb9
        | 0x0ebb..=0x0ebc
        | 0x0ec8..=0x0ecd
        | 0x0f71..=0x0f7e
        | 0x0f80..=0x0f84
        | 0x0f86..=0x0f87
        | 0x0f8d..=0x0f97
        | 0x0f99..=0x0fbc
        | 0x102d..=0x1030
        | 0x1032..=0x1037
        | 0x1039..=0x103a
        | 0x103d..=0x103e
        | 0x1058..=0x1059
        | 0x105e..=0x1060
        | 0x1071..=0x1074
        | 0x1082
        | 0x1085..=0x1086
        | 0x108d
        | 0x109d
        | 0x1160..=0x11ff     // Hangul Jungseong/Jongseong (no cell alone)
        | 0x135d..=0x135f
        | 0x1712..=0x1714
        | 0x1732..=0x1734
        | 0x1752..=0x1753
        | 0x1772..=0x1773
        | 0x17b4..=0x17b5
        | 0x17b7..=0x17bd
        | 0x17c6
        | 0x17c9..=0x17d3
        | 0x17dd
        | 0x180b..=0x180e
        | 0x18a9
        | 0x1920..=0x1922
        | 0x1927..=0x1928
        | 0x1932
        | 0x1939..=0x193b
        | 0x1a17..=0x1a18
        | 0x1a1b
        | 0x1a56
        | 0x1a58..=0x1a5e
        | 0x1a60
        | 0x1a62
        | 0x1a65..=0x1a6c
        | 0x1a73..=0x1a7c
        | 0x1a7f
        | 0x1ab0..=0x1abe     // combining diacritical marks extended
        | 0x1b00..=0x1b03
        | 0x1b34
        | 0x1b36..=0x1b3a
        | 0x1b3c
        | 0x1b42
        | 0x1b6b..=0x1b73
        | 0x1b80..=0x1b81
        | 0x1ba2..=0x1ba5
        | 0x1ba8..=0x1ba9
        | 0x1bab
        | 0x1be6
        | 0x1be8..=0x1be9
        | 0x1bed
        | 0x1bef..=0x1bf1
        | 0x1c2c..=0x1c33
        | 0x1c36..=0x1c37
        | 0x1cd0..=0x1cd2
        | 0x1cd4..=0x1ce0
        | 0x1ce2..=0x1ce8
        | 0x1ced
        | 0x1cf4
        | 0x1cf8..=0x1cf9
        | 0x1dc0..=0x1dff     // combining diacritical marks supplement
        | 0x200b..=0x200f     // zero-width space/joiner, directional marks
        | 0x202a..=0x202e     // bidi embedding/override controls
        | 0x2060..=0x2064     // word joiner and invisible operators
        | 0x206a..=0x206f
        | 0x20d0..=0x20f0     // combining marks for symbols
        | 0x2cef..=0x2cf1
        | 0x2d7f
        | 0x2de0..=0x2dff
        | 0x302a..=0x302f
        | 0x3099..=0x309a
        | 0xa66f..=0xa672
        | 0xa674..=0xa67d
        | 0xa69e..=0xa69f
        | 0xa6f0..=0xa6f1
        | 0xa802
        | 0xa806
        | 0xa80b
        | 0xa825..=0xa826
        | 0xa8c4
        | 0xa8e0..=0xa8f1
        | 0xa926..=0xa92d
        | 0xa947..=0xa951
        | 0xa980..=0xa982
        | 0xa9b3
        | 0xa9b6..=0xa9b9
        | 0xa9bc
        | 0xa9e5
        | 0xaa29..=0xaa2e
        | 0xaa31..=0xaa32
        | 0xaa35..=0xaa36
        | 0xaa43
        | 0xaa4c
        | 0xaa7c
        | 0xaab0
        | 0xaab2..=0xaab4
        | 0xaab7..=0xaab8
        | 0xaabe..=0xaabf
        | 0xaac1
        | 0xaaec..=0xaaed
        | 0xaaf6
        | 0xabe5
        | 0xabe8
        | 0xabed
        | 0xfb1e
        | 0xfe00..=0xfe0f     // variation selectors
        | 0xfe20..=0xfe2f      // combining half marks
        | 0x101fd
        | 0x102e0
        | 0x10376..=0x1037a
        | 0x10a01..=0x10a03
        | 0x10a05..=0x10a06
        | 0x10a0c..=0x10a0f
        | 0x10a38..=0x10a3a
        | 0x10a3f
        | 0x10ae5..=0x10ae6
        | 0x11001
        | 0x11038..=0x11046
        | 0x11070
        | 0x11073
        | 0x1107f..=0x11081
        | 0x110b3..=0x110b6
        | 0x110b9..=0x110ba
        | 0x11100..=0x11102
        | 0x11127..=0x1112b
        | 0x1112d..=0x11134
        | 0x11173
        | 0x11180..=0x11181
        | 0x111b6..=0x111be
        | 0x111ca..=0x111cc
        | 0x1122f..=0x11231
        | 0x11234
        | 0x112df
        | 0x112e3..=0x112ea
        | 0x11300..=0x11301
        | 0x1133c
        | 0x11340
        | 0x11366..=0x1136c
        | 0x11370..=0x11374
        | 0x11438..=0x1143f
        | 0x11442..=0x11444
        | 0x11446
        | 0x114b3..=0x114b8
        | 0x114ba
        | 0x114bf..=0x114c0
        | 0x114c2..=0x114c3
        | 0x115b2..=0x115b5
        | 0x115bc..=0x115bd
        | 0x115bf..=0x115c0
        | 0x115dc..=0x115dd
        | 0x11633..=0x1163a
        | 0x1163d
        | 0x1163f..=0x11640
        | 0x116ab
        | 0x116ad
        | 0x116b0..=0x116b5
        | 0x116b7
        | 0x1171d..=0x1171f
        | 0x11722..=0x11725
        | 0x11727..=0x1172b
        | 0x11c30..=0x11c36
        | 0x11c38..=0x11c3d
        | 0x11c3f
        | 0x11c92..=0x11ca7
        | 0x11caa..=0x11cb0
        | 0x11cb2..=0x11cb3
        | 0x11cb5..=0x11cb6
        | 0x16af0..=0x16af4
        | 0x16b30..=0x16b36
        | 0x16f8f..=0x16f92
        | 0x1bc9d..=0x1bc9e
        | 0x1d167..=0x1d169
        | 0x1d173..=0x1d182
        | 0x1d185..=0x1d18b
        | 0x1d1aa..=0x1d1ad
        | 0x1d242..=0x1d244
        | 0x1da00..=0x1da36
        | 0x1da3b..=0x1da6c
        | 0x1da75
        | 0x1da84
        | 0x1da9b..=0x1da9f
        | 0x1daa1..=0x1daaf
        | 0x1e8d0..=0x1e8d6
        | 0xe0100..=0xe01ef    // variation selectors supplement
    )
}

/// Code points that occupy two cells: East Asian wide/fullwidth ranges and
/// the common emoji pictograph blocks.
fn is_wide(cp: u32) -> bool {
    matches!(
        cp,
        0x1100..=0x115f        // Hangul Jamo initial consonants
        | 0x2329..=0x232a      // angle brackets
        | 0x2e80..=0x303e      // CJK radicals, Kangxi, ideographic desc.
        | 0x3041..=0x33ff      // Hiragana..CJK compatibility
        | 0x3400..=0x4dbf      // CJK extension A
        | 0x4e00..=0x9fff      // CJK unified ideographs
        | 0xa000..=0xa4cf      // Yi
        | 0xa960..=0xa97f      // Hangul Jamo extended A
        | 0xac00..=0xd7a3      // Hangul syllables
        | 0xf900..=0xfaff      // CJK compatibility ideographs
        | 0xfe10..=0xfe19      // vertical forms
        | 0xfe30..=0xfe52      // CJK compatibility forms
        | 0xfe54..=0xfe66
        | 0xfe68..=0xfe6b
        | 0xff00..=0xff60      // fullwidth forms
        | 0xffe0..=0xffe6      // fullwidth signs
        | 0x16fe0..=0x16fe4
        | 0x17000..=0x187f7    // Tangut
        | 0x18800..=0x18cd5
        | 0x18d00..=0x18d08
        | 0x1aff0..=0x1afff
        | 0x1b000..=0x1b122
        | 0x1b150..=0x1b152
        | 0x1b164..=0x1b167
        | 0x1b170..=0x1b2fb
        | 0x1f004
        | 0x1f0cf
        | 0x1f18e
        | 0x1f191..=0x1f19a
        | 0x1f200..=0x1f202
        | 0x1f21a
        | 0x1f22f
        | 0x1f232..=0x1f23a
        | 0x1f250..=0x1f251
        | 0x1f300..=0x1f64f     // emoji: pictographs, emoticons, transport
        | 0x1f680..=0x1f6ff
        | 0x1f900..=0x1f9ff     // supplemental pictographs
        | 0x1fa70..=0x1faff
        | 0x20000..=0x2fffd     // CJK extensions B and beyond
        | 0x30000..=0x3fffd     // CJK extensions G and beyond
    )
}

/// Display width of `s` in terminal cells, summed per character.
///
/// Wide CJK/fullwidth characters count 2, combining marks and control
/// characters count 0, and every other character counts 1. See the module
/// docs for the limits of this std-only approximation.
pub fn width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Whether `s` fits within `max_width` cells.
pub fn fits(s: &str, max_width: usize) -> bool {
    width(s) <= max_width
}

/// Shorten `s` to fit within `max_width` cells, by width, with one ellipsis.
///
/// If `s` already fits it is returned unchanged. Otherwise the result is the
/// longest character prefix whose width leaves one cell for the trailing
/// ellipsis, followed by that ellipsis. A wide character that would exceed
/// the budget stops the prefix before it -- never half a wide character, and
/// never the combining marks that belong to a character that was left out.
/// The result width never exceeds `max_width`; with `max_width == 0` it is
/// empty, and with `max_width == 1` it is the ellipsis alone.
pub fn ellipsize(s: &str, max_width: usize) -> String {
    if fits(s, max_width) {
        return s.to_owned();
    }
    if max_width == 0 {
        return String::new();
    }
    let budget = max_width - 1;
    let mut used = 0usize;
    let mut out = String::new();
    for ch in s.chars() {
        let w = char_width(ch);
        if used + w > budget {
            break;
        }
        used += w;
        out.push(ch);
    }
    out.push(ELLIPSIS);
    out
}

/// Error returned when a [`run`] document cannot be measured safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// Run one measurement. `input` is an object with a string `text` and an
/// unsigned `max_width`; malformed documents fail closed instead of
/// guessing at a measurement.
fn measure(input: &Value) -> Result<(String, usize, usize, bool, String, usize)> {
    let text = input
        .get("text")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::new("input must carry a string \"text\""))?;
    let max_width_raw = input
        .get("max_width")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new("input must carry an unsigned \"max_width\""))?;
    let max_width = usize::try_from(max_width_raw)
        .map_err(|_| Error::new("\"max_width\" does not fit this platform"))?;
    let measured = width(text);
    let does_fit = measured <= max_width;
    let shortened = ellipsize(text, max_width);
    let shortened_width = width(&shortened);
    Ok((
        SCHEMA.to_owned(),
        measured,
        max_width,
        does_fit,
        shortened,
        shortened_width,
    ))
}

/// Measure and ellipsize the text described by `input`.
///
/// `input` is an object with a string `text` and an unsigned `max_width`.
/// The result carries the `text` (ellipsized when it did not fit), its
/// measured `width` and `ellipsized_width`, whether it `fits`, and an
/// `invariant` block recording that the ellipsized form never exceeds
/// the limit.
pub fn run(input: &Value) -> Result<Value> {
    let (_schema, measured, max_width, does_fit, shortened, shortened_width) = measure(input)?;
    let within_limit = shortened_width <= max_width;
    let invariant_holds = within_limit && (does_fit || shortened.ends_with(ELLIPSIS));

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("text".to_owned(), Value::Str(shortened)),
        ("width".to_owned(), Value::Num(measured as u64)),
        ("max_width".to_owned(), Value::Num(max_width as u64)),
        ("fits".to_owned(), Value::Bool(does_fit)),
        ("truncated".to_owned(), Value::Bool(!does_fit)),
        (
            "ellipsized_width".to_owned(),
            Value::Num(shortened_width as u64),
        ),
        (
            "invariant".to_owned(),
            Value::Obj(vec![
                (
                    "ellipsized_within_limit".to_owned(),
                    Value::Bool(within_limit),
                ),
                (
                    "ellipsize_never_exceeds".to_owned(),
                    Value::Bool(invariant_holds),
                ),
            ]),
        ),
    ]))
}

/// A small JSON-shaped value so a report can be rendered without a dependency
/// on a JSON crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the unsigned integer of a number value.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Borrow the items of an array value.
    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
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
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
