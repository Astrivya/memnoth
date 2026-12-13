//! Text geometry: terminal-cell widths and grapheme-safe cutting.
//!
//! This module is the measuring layer the rest of the TUI should share:
//! how many terminal cells a string occupies, where its grapheme clusters
//! begin and end, how to ellipsize without splitting a cluster, and how to
//! wrap without ever exceeding a cell budget by counting characters.
//!
//! It is deliberately dependency-free. `unicode-width` is present in the
//! lockfile only as a transitive dependency of other crates, not as a
//! direct dependency of this package, and adding one is a manifest change
//! outside this slice. The tables below are therefore a documented subset:
//!
//! * East Asian Wide and Fullwidth ranges, Hangul syllables and jamo,
//!   CJK extension blocks, and the astral pictograph blocks count as two
//!   cells. East Asian *Ambiguous* glyphs (for example `◆`) count as one
//!   cell, matching the non-CJK context most terminals use; a CJK-context
//!   knob is a later configuration decision, not something to smuggle in.
//! * Combining marks, variation selectors, joiners, bidi controls and
//!   other zero-width codepoints in the ranges listed in
//!   [`is_combining_mark`] / [`is_zero_width_char`] count as zero.
//! * Everything else counts as one cell, including tab (terminals render
//!   tab stops, so callers that accept pasted tabs should expand or
//!   reject them before measuring) and symbols a given terminal's font
//!   fallback may render double-width.
//!
//! Grapheme segmentation is a minimal clusterer, not full UAX #29: it
//! keeps combining marks, variation selectors, skin-tone modifiers,
//! ZWJ sequences, regional-indicator pairs, CRLF, and Hangul jamo
//! vowel/trailing sequences together, and breaks everywhere else.
//! Known divergences from the full algorithm: a ZWJ glues the following
//! codepoint unconditionally (the full rule requires an extended
//! pictographic before the ZWJ), Indic conjuncts joined by a virama
//! split after the virama (the consonant that follows starts a new
//! cluster), and there is no extended-pictographic or spacing-mark
//! classification beyond the vowel-sign ranges listed below.
//!
//! Cluster width follows the rendered unit, not the sum of codepoints:
//! a ZWJ sequence takes the width of its widest component (a family
//! emoji is one two-cell glyph), a regional-indicator pair is two
//! cells, and a skin-tone modifier adds nothing to its base.

/// Whether `c` is a regional indicator (U+1F1E6..=U+1F1FF).
fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// Whether `c` is an emoji skin-tone modifier (U+1F3FB..=U+1F3FF).
fn is_skin_tone_modifier(c: char) -> bool {
    ('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
}

/// Whether `c` is a variation selector.
fn is_variation_selector(c: char) -> bool {
    ('\u{FE00}'..='\u{FE0F}').contains(&c) || ('\u{E0100}'..='\u{E01EF}').contains(&c)
}

/// Whether `c` is in the combining-mark subset used for both zero width
/// and cluster extension. Ranges cover the common diacritic, Hebrew,
/// Arabic, Syriac, Indic vowel-sign/virama, Thai/Lao/Khmer/Myanmar mark,
/// Hangul jamo vowel/trailing, and combining-diacritic blocks. This is
/// a subset of general category Mn/Me/Mc; codepoints outside it that a
/// terminal would combine may be measured as width one and may start a
/// new cluster.
fn is_combining_mark(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C7
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670
        | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED
        | 0x0711 | 0x0730..=0x074A | 0x07A6..=0x07B0 | 0x07EB..=0x07F3
        | 0x0816..=0x0819 | 0x081B..=0x0823 | 0x0825..=0x0827 | 0x0829..=0x082D
        | 0x0859..=0x085B | 0x08D3..=0x08E1 | 0x08E3..=0x0902
        | 0x093A..=0x093C | 0x093E..=0x0940 | 0x0941..=0x0948
        | 0x094D | 0x0951..=0x0957 | 0x0962..=0x0963
        | 0x0981 | 0x09BC | 0x09BE..=0x09C4 | 0x09C7..=0x09C8 | 0x09CB..=0x09CD
        | 0x09D7 | 0x09E2..=0x09E3
        | 0x0A01..=0x0A02 | 0x0A3C | 0x0A3E..=0x0A40 | 0x0A41..=0x0A42
        | 0x0A47..=0x0A48 | 0x0A4B..=0x0A4D | 0x0A51 | 0x0A70..=0x0A71
        | 0x0A75 | 0x0A81..=0x0A82 | 0x0ABC | 0x0ABE..=0x0AC0 | 0x0AC1..=0x0AC5
        | 0x0AC7..=0x0AC8 | 0x0ACD | 0x0AE2..=0x0AE3
        | 0x0B01 | 0x0B3C | 0x0B3E..=0x0B40 | 0x0B41..=0x0B44 | 0x0B4D
        | 0x0B56 | 0x0B62..=0x0B63
        | 0x0B82 | 0x0BBE..=0x0BC2 | 0x0BC6..=0x0BC8 | 0x0BCA..=0x0BCD
        | 0x0C41..=0x0C44 | 0x0C4D | 0x0C56 | 0x0C62..=0x0C63
        | 0x0C81 | 0x0CBC | 0x0CBE..=0x0CC0 | 0x0CC1..=0x0CC4 | 0x0CC6 | 0x0CCC..=0x0CCD
        | 0x0D41..=0x0D44 | 0x0D4D | 0x0D62..=0x0D63
        | 0x0DCA | 0x0DD2..=0x0DD4 | 0x0DD6
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E
        | 0x0EB1 | 0x0EB4..=0x0EBC | 0x0EC8..=0x0ECD
        | 0x0F18..=0x0F19 | 0x0F35 | 0x0F37 | 0x0F39 | 0x0F71..=0x0F7E
        | 0x0F80..=0x0F84 | 0x0F86..=0x0F87 | 0x0F8D..=0x0F97 | 0x0F99..=0x0FBC
        | 0x0FC6 | 0x102D..=0x1030 | 0x1032..=0x1037 | 0x1039..=0x103A
        | 0x103D..=0x103E | 0x1058..=0x1059 | 0x105E..=0x1060 | 0x1071..=0x1074
        | 0x1082 | 0x1085..=0x1086 | 0x108D | 0x109D
        | 0x1160..=0x11FF | 0x135D..=0x135F | 0x1712..=0x1714 | 0x1732..=0x1734
        | 0x1752..=0x1753 | 0x1772..=0x1773 | 0x17B4..=0x17B5 | 0x17B7..=0x17BD
        | 0x17C6 | 0x17C9..=0x17D3 | 0x17DD | 0x180B..=0x180D | 0x18A9
        | 0x1920..=0x1922 | 0x1927..=0x1928 | 0x1932 | 0x1939..=0x193B
        | 0x1A17..=0x1A18 | 0x1A1B | 0x1A56 | 0x1A58..=0x1A5E | 0x1A60 | 0x1A62
        | 0x1A65..=0x1A6C | 0x1A73..=0x1A7C | 0x1A7F | 0x1AB0..=0x1ABE
        | 0x1B00..=0x1B03 | 0x1B34 | 0x1B36..=0x1B3A | 0x1B3C | 0x1B42
        | 0x1B6B..=0x1B73 | 0x1B80..=0x1B81 | 0x1BA2..=0x1BA5 | 0x1BA8..=0x1BA9
        | 0x1BAB | 0x1BE6 | 0x1BE8..=0x1BE9 | 0x1BED | 0x1BEF..=0x1BF1
        | 0x1C2C..=0x1C33 | 0x1C36..=0x1C37
        | 0x1CD0..=0x1CD2 | 0x1CD4..=0x1CE0 | 0x1CE2..=0x1CE8 | 0x1CED
        | 0x1CF4 | 0x1CF8..=0x1CF9 | 0x1DC0..=0x1DF5 | 0x1DFC..=0x1DFF
        | 0x200C..=0x200D | 0x20D0..=0x20F0
        | 0x302E..=0x3037 | 0x3099..=0x309A
        | 0xA66F..=0xA672 | 0xA674..=0xA67D | 0xA69E..=0xA69F | 0xA6F0..=0xA6F1
        | 0xA802 | 0xA806 | 0xA80B | 0xA825..=0xA826 | 0xA8C4 | 0xA8E0..=0xA8F1
        | 0xA926..=0xA92D | 0xA947..=0xA951 | 0xA980..=0xA982 | 0xA9B3
        | 0xA9B6..=0xA9B9 | 0xA9BC..=0xA9BD | 0xA9E5 | 0xAA29..=0xAA2E
        | 0xAA31..=0xAA32 | 0xAA35..=0xAA36 | 0xAA43 | 0xAA4C | 0xAA7C
        | 0xAAB0 | 0xAAB2..=0xAAB4 | 0xAAB7..=0xAAB8 | 0xAABE..=0xAABF | 0xAAC1
        | 0xAAEC..=0xAAED | 0xAAF6 | 0xABE5 | 0xABE8 | 0xABED
        | 0xFB1E | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F
        | 0x101FD | 0x102E0 | 0x10376..=0x1037A | 0x10A01..=0x10A03
        | 0x10A05..=0x10A06 | 0x10A0C..=0x10A0F | 0x10A38..=0x10A3A | 0x10A3F
        | 0x10AE5..=0x10AE6 | 0x11001 | 0x11038..=0x11046 | 0x1107F..=0x11081
        | 0x110B3..=0x110B6 | 0x110B9..=0x110BA
        | 0x11100..=0x11102 | 0x11127..=0x1112B | 0x1112D..=0x11134
        | 0x11173 | 0x11180..=0x11181 | 0x111B6..=0x111BE | 0x111CA..=0x111CC
        | 0x1122F..=0x11231 | 0x11234 | 0x11236..=0x11237 | 0x112DF
        | 0x112E3..=0x112EA | 0x11300..=0x11301 | 0x1133C | 0x11340
        | 0x11366..=0x1136C | 0x11370..=0x11374 | 0x11438..=0x1143F
        | 0x11442..=0x11444 | 0x11446 | 0x114B3..=0x114B8 | 0x114BA
        | 0x114BF..=0x114C0 | 0x114C2..=0x114C3 | 0x115B2..=0x115B5
        | 0x115BC..=0x115BD | 0x115BF..=0x115C0 | 0x115DC..=0x115DD
        | 0x11633..=0x1163A | 0x1163D | 0x1163F..=0x11640 | 0x116AB
        | 0x116AD | 0x116B0..=0x116B5 | 0x116B7 | 0x1171D..=0x1171F
        | 0x11722..=0x11725 | 0x11727..=0x1172B | 0x11A01..=0x11A0A
        | 0x11A33..=0x11A38 | 0x11A3B..=0x11A3E | 0x11A47 | 0x11A51..=0x11A56
        | 0x11A59..=0x11A5B | 0x11A8A..=0x11A96 | 0x11A98..=0x11A99
        | 0x11C30..=0x11C36 | 0x11C38..=0x11C3D | 0x11C3F | 0x11C92..=0x11CA7
        | 0x11CAA..=0x11CB0 | 0x11CB2..=0x11CB3 | 0x11CB5..=0x11CB6
        | 0x16AF0..=0x16AF4 | 0x16B30..=0x16B36 | 0x16F4F | 0x16F8F..=0x16F92
        | 0x16FE4 | 0x1BC9D..=0x1BC9E | 0x1D167..=0x1D169 | 0x1D173..=0x1D182
        | 0x1D185..=0x1D18B | 0x1D1AA..=0x1D1AD | 0x1D242..=0x1D244
        | 0x1DA00..=0x1DA36 | 0x1DA3B..=0x1DA6C | 0x1DA75 | 0x1DA84
        | 0x1DA9B..=0x1DA9F | 0x1DAA1..=0x1DAAF | 0x1E000..=0x1E006
        | 0x1E008..=0x1E018 | 0x1E01B..=0x1E021 | 0x1E023..=0x1E024
        | 0x1E026..=0x1E02A | 0x1E130..=0x1E136 | 0x1E2AE | 0x1E2EC..=0x1E2EF
        | 0x1E8D0..=0x1E8D6 | 0x1E944..=0x1E94A | 0xE0100..=0xE01EF
    )
}

/// Whether `c` is zero-width for reasons other than being a combining
/// mark: joiners, the zero-width space, byte-order mark, variation
/// selectors, and format controls (including the bidi controls, which
/// occupy no cell of their own; visually escaping them is a rendering
/// concern, not a measuring one).
fn is_zero_width_char(c: char) -> bool {
    if is_combining_mark(c) {
        return true;
    }
    matches!(c as u32,
        0x061C | 0x180E | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064
        | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB)
}

/// Whether `c` belongs to a listed East Asian Wide/Fullwidth range or
/// an astral pictograph block: two cells. Checked only after the
/// zero-width sets, so wide-range codepoints that are combining marks
/// (for example the CJK tone marks) stay zero.
fn is_wide_char(c: char) -> bool {
    let cp = c as u32;
    matches!(cp,
        0x1100..=0x115F | 0x2329..=0x232A | 0x2E80..=0x303E | 0x3041..=0x33FF
        | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xA000..=0xA4CF | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE52 | 0xFE54..=0xFE66
        | 0xFE68..=0xFE6B | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6
        | 0x16FE0..=0x16FE4 | 0x17000..=0x187F7 | 0x18800..=0x18CD5
        | 0x1AFF0..=0x1AFF3 | 0x1AFF5..=0x1AFFB | 0x1AFFD..=0x1AFFE
        | 0x1B000..=0x1B122 | 0x1B132..=0x1B150 | 0x1B164..=0x1B167
        | 0x1B170..=0x1B2FB | 0x1F000..=0x1FAFF | 0x20000..=0x2FFFD
        | 0x30000..=0x3FFFD
        | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21A9..=0x21AA
        | 0x231A..=0x231B | 0x2328 | 0x23CF | 0x23E9..=0x23EC | 0x23F0 | 0x23F3
        | 0x23F8..=0x23FA | 0x24C2 | 0x25AA..=0x25AB | 0x25B6 | 0x25C0
        | 0x25FD..=0x25FE | 0x2600..=0x2605 | 0x2607..=0x2612 | 0x2614..=0x2615
        | 0x2618 | 0x261C..=0x2620 | 0x2622..=0x2623 | 0x2626 | 0x262A
        | 0x262E..=0x262F | 0x2638..=0x2642 | 0x2648..=0x2653 | 0x265F..=0x2660
        | 0x2663 | 0x2665..=0x2666 | 0x2668 | 0x267B | 0x267E..=0x267F | 0x2692..=0x2697
        | 0x2699 | 0x269B..=0x269C | 0x26A0..=0x26A1 | 0x26AA..=0x26B1
        | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26C8 | 0x26CE..=0x26CF
        | 0x26D1 | 0x26D3..=0x26D4 | 0x26E9..=0x26EA | 0x26F0..=0x26F5
        | 0x26F7..=0x26FA | 0x26FD | 0x2702 | 0x2705 | 0x2708..=0x270D
        | 0x270F | 0x2712 | 0x2714 | 0x2716 | 0x271D | 0x2721 | 0x2728
        | 0x2733..=0x2734 | 0x2744 | 0x2747 | 0x274C | 0x274E | 0x2753..=0x2755
        | 0x2757 | 0x2763..=0x2764 | 0x2795..=0x2797 | 0x27A1 | 0x27B0 | 0x27BF
        | 0x2934..=0x2935 | 0x2B05..=0x2B07 | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55
    )
}

/// Cell width of one codepoint before cluster adjustments: controls
/// (except tab, counted as one) are zero, then the zero-width sets,
/// then a lone regional indicator is one, then wide ranges are two,
/// and everything else is one.
fn char_cell_width(c: char) -> usize {
    if c == '\t' {
        return 1;
    }
    if c.is_control() || is_zero_width_char(c) {
        return 0;
    }
    if is_regional_indicator(c) {
        return 1;
    }
    if is_wide_char(c) { 2 } else { 1 }
}

/// Whether `c` extends the current cluster rather than starting one:
/// combining marks, variation selectors, and skin-tone modifiers.
fn is_extend(c: char) -> bool {
    is_combining_mark(c) || is_variation_selector(c) || is_skin_tone_modifier(c)
}

/// Whether a grapheme break may fall between `prev` and `ch`, given how
/// many regional indicators the current cluster already holds.
fn is_break(prev: char, ch: char, ri_in_cluster: usize) -> bool {
    // CR and LF are hard boundaries, except that CRLF stays together.
    if prev == '\r' {
        return ch != '\n';
    }
    if prev == '\n' || ch == '\r' || ch == '\n' {
        return true;
    }
    if is_extend(ch) || ch == '\u{200D}' || ch == '\u{200C}' {
        return false;
    }
    if prev == '\u{200D}' {
        return false;
    }
    // Regional indicators pair up: an odd count so far takes one more.
    !(is_regional_indicator(ch) && ri_in_cluster % 2 == 1)
}

/// Split `s` into grapheme clusters (the minimal segmentation described
/// in the module documentation). Concatenating the result reproduces
/// `s` exactly, and no cluster is ever split by the helpers here.
pub fn grapheme_clusters(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut clusters = Vec::new();
    let mut start = 0usize;
    let mut prev: Option<char> = None;
    let mut ri_in_cluster = 0usize;
    for (idx, ch) in s.char_indices() {
        if let Some(p) = prev
            && is_break(p, ch, ri_in_cluster)
        {
            clusters.push(&s[start..idx]);
            start = idx;
            ri_in_cluster = 0;
        }
        if is_regional_indicator(ch) {
            ri_in_cluster += 1;
        } else if !is_extend(ch) && ch != '\u{200D}' && ch != '\u{200C}' {
            ri_in_cluster = 0;
        }
        prev = Some(ch);
    }
    clusters.push(&s[start..]);
    clusters
}

/// Width in terminal cells of one grapheme cluster.
fn cluster_width(cluster: &str) -> usize {
    let chars: Vec<char> = cluster.chars().collect();
    if chars.is_empty() {
        return 0;
    }
    if chars.iter().all(|c| is_regional_indicator(*c)) {
        // A flag pair renders as one two-cell glyph; a lone indicator
        // counted by char width above is one cell.
        return if chars.len() >= 2 { 2 } else { 1 };
    }
    if chars.contains(&'\u{200D}') {
        // A ZWJ sequence renders as a single glyph: take the widest
        // component, ignoring skin-tone modifiers on their bases.
        let widest = chars
            .iter()
            .filter(|c| !is_skin_tone_modifier(**c))
            .map(|c| char_cell_width(*c))
            .max()
            .unwrap_or(0);
        if widest > 0 {
            return widest;
        }
    }
    chars
        .iter()
        .map(|c| {
            if is_skin_tone_modifier(*c) && chars.len() > 1 {
                0
            } else {
                char_cell_width(*c)
            }
        })
        .sum()
}

/// Width of `s` in terminal cells: the sum of its cluster widths.
pub fn cell_width(s: &str) -> usize {
    grapheme_clusters(s).iter().map(|c| cluster_width(c)).sum()
}

/// Truncate `s` to at most `max_cells` cells, appending a single-cell
/// ellipsis (`…`) when anything was cut. The cut never falls inside a
/// grapheme cluster: a cluster wider than the remaining budget is
/// dropped whole, so the result may be narrower than `max_cells`. A
/// budget of zero yields an empty string; a budget of one yields just
/// the ellipsis when the text does not fit. Text that already fits is
/// returned unchanged.
pub fn truncate_ellipsis(s: &str, max_cells: usize) -> String {
    if max_cells == 0 {
        return String::new();
    }
    if cell_width(s) <= max_cells {
        return s.to_string();
    }
    if max_cells == 1 {
        return "…".to_string();
    }
    let budget = max_cells - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for cluster in grapheme_clusters(s) {
        let w = cluster_width(cluster);
        if used + w > budget {
            break;
        }
        out.push_str(cluster);
        used += w;
    }
    out.push('…');
    out
}

/// Hard-split `word` into chunks of at most `max_cells` cells each,
/// packing whole clusters. A single cluster wider than `max_cells`
/// forms a chunk on its own — the one case where a chunk exceeds the
/// budget, since splitting it would corrupt the glyph.
fn hard_chunks(word: &str, max_cells: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for cluster in grapheme_clusters(word) {
        let w = cluster_width(cluster);
        if !current.is_empty() && current_width + w > max_cells {
            chunks.push(std::mem::take(&mut current));
            current_width = 0;
        }
        current.push_str(cluster);
        current_width += w;
    }
    if !current.is_empty() || chunks.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Place `word` at the start of a fresh line: whole when it fits,
/// otherwise hard-chunked, with every chunk but the last pushed to
/// `out` and the last becoming the current line.
fn start_line(
    out: &mut Vec<String>,
    line: &mut String,
    line_width: &mut usize,
    word: &str,
    max_cells: usize,
) {
    if cell_width(word) <= max_cells {
        *line = word.to_string();
        *line_width = cell_width(word);
        return;
    }
    let mut chunks = hard_chunks(word, max_cells).into_iter().peekable();
    while let Some(chunk) = chunks.next() {
        if chunks.peek().is_some() {
            out.push(chunk);
        } else {
            *line_width = cell_width(&chunk);
            *line = chunk;
        }
    }
}

/// Wrap `s` into lines of at most `max_cells` cells.
///
/// Paragraphs split on `\n` (a trailing `\r` is dropped); an empty
/// paragraph yields one empty line, and empty input yields one empty
/// line. Within a paragraph, words are separated by single ASCII
/// spaces: a word joins the current line when it fits behind one
/// separating space (runs of spaces are preserved when they fit), and
/// the separating space is consumed at a wrap point. A word longer
/// than the budget is hard-split between whole grapheme clusters, so
/// unspaced scripts break between clusters and combining sequences,
/// ZWJ emoji, and flag pairs are never split. A budget of zero is
/// treated as one. The only lines that can exceed `max_cells` are
/// those holding a single cluster wider than the budget.
///
/// This is word-aware wrapping, not UAX #14: the only soft break
/// opportunities are spaces, and hard splits ignore pair prohibitions
/// (for example, a break may fall before closing punctuation).
pub fn wrap_lines(s: &str, max_cells: usize) -> Vec<String> {
    let max_cells = max_cells.max(1);
    let mut out: Vec<String> = Vec::new();
    for raw_paragraph in s.split('\n') {
        let paragraph = raw_paragraph.strip_suffix('\r').unwrap_or(raw_paragraph);
        if paragraph.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut line = String::new();
        let mut line_width = 0usize;
        let mut started = false;
        for word in paragraph.split(' ') {
            let word_width = cell_width(word);
            if !started {
                start_line(&mut out, &mut line, &mut line_width, word, max_cells);
                started = true;
            } else if line_width + 1 + word_width <= max_cells {
                line.push(' ');
                line.push_str(word);
                line_width += 1 + word_width;
            } else {
                out.push(std::mem::take(&mut line));
                start_line(&mut out, &mut line, &mut line_width, word, max_cells);
            }
        }
        if started {
            out.push(line);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_empty_widths() {
        assert_eq!(cell_width(""), 0);
        assert_eq!(cell_width("hello"), 5);
        assert_eq!(grapheme_clusters(""), Vec::<&str>::new());
        assert_eq!(grapheme_clusters("abc"), vec!["a", "b", "c"]);
    }

    #[test]
    fn cjk_counts_double_width() {
        assert_eq!(cell_width("你好"), 4);
        assert_eq!(cell_width("你好世界"), 8);
        assert_eq!(cell_width("a你b"), 4);
        // Fullwidth punctuation is wide too.
        assert_eq!(cell_width("好，"), 4);
        assert_eq!(cell_width("🚀"), 2);
        assert_eq!(cell_width("a🚀b"), 4);
    }

    #[test]
    fn combining_acute_stays_one_cluster_and_one_cell() {
        let decomposed = "e\u{0301}";
        assert_eq!(grapheme_clusters(decomposed), vec![decomposed]);
        assert_eq!(cell_width(decomposed), 1);
        assert_eq!(grapheme_clusters("e\u{0301}x"), vec!["e\u{0301}", "x"]);
        assert_eq!(cell_width("e\u{0301}x"), 2);
        // Precomposed form is a single codepoint, also one cell.
        assert_eq!(grapheme_clusters("\u{00E9}"), vec!["\u{00E9}"]);
        assert_eq!(cell_width("\u{00E9}"), 1);
    }

    #[test]
    fn zwj_family_emoji_is_one_cluster_of_two_cells() {
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(grapheme_clusters(family), vec![family]);
        assert_eq!(cell_width(family), 2);
        assert_eq!(cell_width(&format!("{family}!")), 3);
    }

    #[test]
    fn flag_pairs_and_skin_tones_are_single_clusters() {
        let flag_us = "\u{1F1FA}\u{1F1F8}";
        let flag_ca = "\u{1F1E8}\u{1F1E6}";
        assert_eq!(grapheme_clusters(flag_us), vec![flag_us]);
        assert_eq!(cell_width(flag_us), 2);
        assert_eq!(
            grapheme_clusters(&format!("{flag_us}{flag_ca}")),
            vec![flag_us, flag_ca]
        );
        assert_eq!(cell_width(&format!("{flag_us}{flag_ca}")), 4);

        let thumbs_up = "👍🏽";
        assert_eq!(grapheme_clusters(thumbs_up), vec![thumbs_up]);
        assert_eq!(cell_width(thumbs_up), 2);
    }

    #[test]
    fn indic_vowel_sign_and_crlf_stay_together() {
        // Devanagari consonant + vowel sign U+093F is one cluster.
        let ki = "\u{0915}\u{093F}";
        assert_eq!(grapheme_clusters(ki), vec![ki]);
        assert_eq!(cell_width(ki), 1);
        assert_eq!(grapheme_clusters("a\r\nb"), vec!["a", "\r\n", "b"]);
    }

    #[test]
    fn control_and_tab_width_policy() {
        assert_eq!(cell_width("\n"), 0);
        assert_eq!(cell_width("\t"), 1);
        assert_eq!(cell_width("a\u{200D}b"), 1);
    }

    #[test]
    fn truncate_ellipsis_boundaries() {
        // Fits exactly or loosely: unchanged.
        assert_eq!(truncate_ellipsis("hello", 5), "hello");
        assert_eq!(truncate_ellipsis("hello", 9), "hello");
        assert_eq!(truncate_ellipsis("你好", 4), "你好");
        assert_eq!(truncate_ellipsis("", 3), "");
        // Degenerate budgets.
        assert_eq!(truncate_ellipsis("hello", 0), "");
        assert_eq!(truncate_ellipsis("hello", 1), "…");
        assert_eq!(truncate_ellipsis("你好", 1), "…");
        // ASCII cuts keep a whole-character prefix plus the ellipsis.
        assert_eq!(truncate_ellipsis("hello", 3), "he…");
        assert_eq!(truncate_ellipsis("hello", 2), "h…");
        // CJK cuts land on cluster boundaries inside the cell budget.
        assert_eq!(truncate_ellipsis("你好世界", 5), "你好…");
        assert_eq!(truncate_ellipsis("你好世界", 3), "你…");
        // Budget one short of a wide cluster: the cluster is dropped
        // whole rather than squeezed or split.
        assert_eq!(truncate_ellipsis("你好世界", 2), "…");
        assert_eq!(truncate_ellipsis("你好世界", 4), "你…");
        for max in 0..10 {
            let cut = truncate_ellipsis("你好世界你好", max);
            assert!(
                cell_width(&cut) <= max,
                "{max}: {cut:?} is {} cells",
                cell_width(&cut)
            );
        }
    }

    #[test]
    fn truncate_never_splits_a_cluster() {
        let family = "👨\u{200D}👩\u{200D}👧";
        let s = format!("{family}abcde");
        assert_eq!(truncate_ellipsis(&s, 3), format!("{family}…"));
        assert_eq!(truncate_ellipsis(&s, 4), format!("{family}a…"));
        // The combining sequence survives whole or not at all.
        let accented = "e\u{0301}xyz";
        assert_eq!(truncate_ellipsis(accented, 2), "e\u{0301}…");
        assert_eq!(truncate_ellipsis(accented, 1), "…");
    }

    #[test]
    fn wrap_exactness_ascii_words() {
        assert_eq!(
            wrap_lines("the quick brown fox", 9),
            vec!["the quick", "brown fox"]
        );
        assert_eq!(wrap_lines("hello world", 5), vec!["hello", "world"]);
        assert_eq!(wrap_lines("hello world", 11), vec!["hello world"]);
        assert_eq!(wrap_lines("hello", 5), vec!["hello"]);
        // Runs of spaces survive when they fit.
        assert_eq!(wrap_lines("a  b", 10), vec!["a  b"]);
        assert_eq!(wrap_lines("  ab", 10), vec!["  ab"]);
    }

    #[test]
    fn wrap_hard_splits_overlong_words_on_clusters() {
        assert_eq!(wrap_lines("abcdefgh", 3), vec!["abc", "def", "gh"]);
        // Unspaced CJK wraps between ideographs, by cells not chars.
        assert_eq!(wrap_lines("你好世界你好", 4), vec!["你好", "世界", "你好"]);
        // A combining sequence is never stranded at a line end.
        let accented = "e\u{0301}e\u{0301}e\u{0301}";
        assert_eq!(
            wrap_lines(accented, 2),
            vec!["e\u{0301}e\u{0301}", "e\u{0301}"]
        );
        // A ZWJ emoji packs whole with its neighbours.
        let family = "👨\u{200D}👩\u{200D}👧";
        assert_eq!(
            wrap_lines(&format!("{family}ab"), 3),
            vec![format!("{family}a"), "b".to_string()]
        );
    }

    #[test]
    fn wrap_wider_than_budget_cluster_stands_alone() {
        // The documented exception: one cluster per line, never split.
        assert_eq!(wrap_lines("你好", 1), vec!["你", "好"]);
        assert_eq!(wrap_lines("你好", 0), vec!["你", "好"]);
    }

    #[test]
    fn wrap_paragraphs_and_empty_input() {
        assert_eq!(wrap_lines("", 5), vec![""]);
        assert_eq!(wrap_lines("ab\ncd", 5), vec!["ab", "cd"]);
        assert_eq!(wrap_lines("a\r\nb", 5), vec!["a", "b"]);
        assert_eq!(wrap_lines("a\n\nb", 5), vec!["a", "", "b"]);
        assert_eq!(wrap_lines("\n", 5), vec!["", ""]);
    }

    #[test]
    fn wrap_never_exceeds_budget_except_single_wide_cluster() {
        let fixtures = [
            "the quick brown fox jumps over the lazy dog",
            "你好世界这是一个没有空格的段落用于测试换行",
            "e\u{0301}e\u{0301}e\u{0301} abc def\u{0301} ghi",
            "👨\u{200D}👩\u{200D}👧 family 🚀 rocket 👍🏽 ok",
            "abcdefghij klmnop qrst uvwxyz",
        ];
        for text in fixtures {
            for max in 1..=12usize {
                for line in wrap_lines(text, max) {
                    let w = cell_width(&line);
                    let single = grapheme_clusters(&line).len() == 1;
                    assert!(
                        w <= max || single,
                        "width {max}: line {line:?} measures {w} cells"
                    );
                    assert!(
                        !line.starts_with(' ') || line.trim().is_empty() || text.starts_with(' '),
                        "width {max}: line {line:?} starts with a wrap space"
                    );
                    assert!(
                        !line.ends_with(' ') || line.trim().is_empty(),
                        "width {max}: line {line:?} ends with a wrap space"
                    );
                }
            }
        }
        // Space-free fixtures reconstruct exactly: wrapping only ever
        // inserted breaks, never dropped or altered a cluster.
        for text in ["你好世界你好", "abcdefgh", "e\u{0301}e\u{0301}e\u{0301}"] {
            for max in 1..=6usize {
                let joined: String = wrap_lines(text, max).concat();
                assert_eq!(joined, text, "width {max}");
            }
        }
    }

    #[test]
    fn clusters_reassemble_the_input() {
        for s in [
            "plain ascii",
            "e\u{0301}👨\u{200D}👩\u{200D}👧🇺🇸कि\r\nnext",
            "你好，世界 🚀👍🏽",
        ] {
            assert_eq!(grapheme_clusters(s).concat(), s);
        }
    }
}
