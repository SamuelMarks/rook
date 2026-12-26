// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-engine regular-expression runtime and LRU pattern cache.
//!
//! Provides:
//! - [`RegexEngineMode`]: `FixedLiteral` (`fixed = TRUE`), `PosixExtended`, and `PerlCompatible`.
//! - [`RegexMatchFlags`]: `ignore_case`, `use_bytes`, and `invert`.
//! - [`CompiledPattern`]: Hybrid DFA + clean-room bounded backtracking NFA (`\1`..`\9`, lookarounds).
//! - [`RegexCache`]: Deterministic LRU compiled-pattern cache eliminating recompilation inside loops.

/// Clean-room bounded backtracking NFA parser and execution engine.
///
mod backtracker;
/// Hybrid DFA/backtracker selector and bounded LRU pattern cache.
///
mod compiled_cache;

pub use self::compiled_cache::{CompiledPattern, RegexCache};

use self::backtracker::{BtExec, BtParser};
use rook_error::RookResult;

/// Default capacity of [`RegexCache`] (`64` distinct compiled patterns).
pub const DEFAULT_REGEX_CACHE_CAPACITY: usize = 64;

/// Maximum backtracking step budget per start position to guarantee bounded termination.
const MAX_BACKTRACK_STEPS: usize = 100_000;

/// Regular-expression matching engine selected by R's `fixed` and `perl` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RegexEngineMode {
    /// Literal substring search (`fixed = TRUE`).
    FixedLiteral,
    /// POSIX 1003.2 Extended Regular Expression (`fixed = FALSE, perl = FALSE`).
    PosixExtended,
    /// Perl-compatible Regular Expression (`perl = TRUE, fixed = FALSE`).
    PerlCompatible,
}

impl RegexEngineMode {
    /// Returns the canonical diagnostic label used by [`rook_error::RookError::RegexPatternInvalid`].
    ///
    /// # Returns
    /// `"fixed"`, `"POSIX-ERE"`, or `"PCRE"`.
    #[must_use]
    pub const fn engine_label(self) -> &'static str {
        match self {
            Self::FixedLiteral => "fixed",
            Self::PosixExtended => "POSIX-ERE",
            Self::PerlCompatible => "PCRE",
        }
    }

    /// Resolves `(perl, fixed)` according to R 4.6 precedence (`fixed = TRUE` overrides `perl = TRUE`).
    ///
    /// # Arguments
    /// * `perl` - R `perl` logical flag.
    /// * `fixed` - R `fixed` logical flag.
    ///
    /// # Returns
    /// `(RegexEngineMode, optional_r_warning)`.
    #[must_use]
    pub const fn from_r_flags(perl: bool, fixed: bool) -> (Self, Option<&'static str>) {
        if fixed {
            let warn = if perl {
                Some("argument 'perl = TRUE' will be ignored")
            } else {
                None
            };
            (Self::FixedLiteral, warn)
        } else if perl {
            (Self::PerlCompatible, None)
        } else {
            (Self::PosixExtended, None)
        }
    }
}

/// Orthogonal matching flags controlling case sensitivity, byte indexing, and match inversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct RegexMatchFlags {
    /// Case-insensitive matching (`ignore.case = TRUE`).
    pub ignore_case: bool,
    /// Byte-level matching and 1-based byte offsets (`useBytes = TRUE`).
    pub use_bytes: bool,
    /// Logical match negation (`invert = TRUE` in `grep` / `grepv`).
    pub invert: bool,
}

impl RegexMatchFlags {
    /// Constructs [`RegexMatchFlags`] from explicit booleans.
    ///
    /// # Arguments
    /// * `ignore_case` - Case-insensitive matching flag.
    /// * `use_bytes` - Byte-mode flag.
    /// * `invert` - Match-inversion flag.
    ///
    /// # Returns
    /// Initialized [`RegexMatchFlags`].
    #[must_use]
    pub const fn new(ignore_case: bool, use_bytes: bool, invert: bool) -> Self {
        Self {
            ignore_case,
            use_bytes,
            invert,
        }
    }
}

/// Half-open 0-based byte span `[start, end)` inside a UTF-8 haystack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ByteSpan {
    /// Inclusive 0-based start byte offset.
    pub start: usize,
    /// Exclusive 0-based end byte offset (`>= start`).
    pub end: usize,
}

impl ByteSpan {
    /// Constructs a [`ByteSpan`] `[start, end)`.
    ///
    /// # Arguments
    /// * `start` - Start byte offset.
    /// * `end` - End byte offset.
    ///
    /// # Returns
    /// [`ByteSpan`].
    #[must_use]
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    /// Returns the byte length `end - start`.
    ///
    /// # Returns
    /// Span length in bytes.
    #[must_use]
    pub const fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Returns `true` when `start == end` (zero-length match).
    ///
    /// # Returns
    /// `true` iff empty.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.end <= self.start
    }
}

/// R 1-based position and length pair (`"chars"` or `"bytes"` coordinates) for `*regexpr` / `*regexec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IndexSpan {
    /// 1-based start offset (`-1` for no match, `0` for unmatched optional capture group).
    pub start_1based: i32,
    /// Span length (`-1` for no match, `0` for empty match or unmatched optional capture group).
    pub length: i32,
}

impl IndexSpan {
    /// Sentinel `(-1, -1)` returned by `regexpr` / `gregexpr` / `regexec` / `gregexec` on non-match.
    ///
    /// # Returns
    /// `IndexSpan { start_1based: -1, length: -1 }`.
    #[must_use]
    pub const fn no_match() -> Self {
        Self {
            start_1based: -1,
            length: -1,
        }
    }

    /// Sentinel `(0, 0)` used when an overall match succeeded but an optional capture group missed.
    ///
    /// # Returns
    /// `IndexSpan { start_1based: 0, length: 0 }`.
    #[must_use]
    pub const fn unmatched_capture() -> Self {
        Self {
            start_1based: 0,
            length: 0,
        }
    }
}

/// Complete match result carrying full-match [`ByteSpan`] and 1-indexed capture group [`ByteSpan`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegexMatch {
    /// Full match `[start, end)` byte span (group `0`).
    pub full: ByteSpan,
    /// Capture group byte spans for groups `1..=K` (`None` if an optional group did not participate).
    pub captures: Vec<Option<ByteSpan>>,
}

/// Converts a 0-based [`ByteSpan`] in `haystack` into R's 1-based [`IndexSpan`] (`"chars"`/`"bytes"`).
///
/// # Arguments
/// * `haystack` - Matched string.
/// * `span` - 0-based [`ByteSpan`] inside `haystack`.
/// * `use_bytes` - `true` for 1-based byte coordinates, `false` for 1-based character coordinates.
///
/// # Returns
/// Corresponding [`IndexSpan`].
#[must_use]
pub fn byte_span_to_index_span(haystack: &str, span: ByteSpan, use_bytes: bool) -> IndexSpan {
    if use_bytes {
        return IndexSpan {
            start_1based: i32::try_from(span.start.saturating_add(1)).unwrap_or(i32::MAX),
            length: i32::try_from(span.len()).unwrap_or(i32::MAX),
        };
    }
    let char_start = haystack
        .get(..span.start)
        .map_or(0, |prefix| prefix.chars().count());
    let char_len = haystack
        .get(span.start..span.end)
        .map_or(0, |sub| sub.chars().count());
    IndexSpan {
        start_1based: i32::try_from(char_start.saturating_add(1)).unwrap_or(i32::MAX),
        length: i32::try_from(char_len).unwrap_or(i32::MAX),
    }
}

/// Converts an R 1-based `(start_1based, length)` pair back into a 0-based [`ByteSpan`] in `haystack`.
///
/// # Arguments
/// * `haystack` - Target string.
/// * `start_1based` - 1-based start offset (`> 0`).
/// * `length` - Non-negative span length (`>= 0`).
/// * `use_bytes` - `true` when coordinates count bytes, `false` when counting Unicode codepoints.
///
/// # Returns
/// `Some(ByteSpan)` when in bounds, or `None` when invalid or out of range.
#[must_use]
pub fn index_span_to_byte_span(
    haystack: &str,
    start_1based: i32,
    length: i32,
    use_bytes: bool,
) -> Option<ByteSpan> {
    if start_1based <= 0 || length < 0 {
        return None;
    }
    let start_0 = usize::try_from(start_1based.saturating_sub(1)).unwrap_or(0);
    let len_u = usize::try_from(length).unwrap_or(0);
    if use_bytes {
        let end_b = start_0.saturating_add(len_u);
        return (end_b <= haystack.len()).then_some(ByteSpan::new(start_0, end_b));
    }
    let end_char = start_0.saturating_add(len_u);
    let mut start_byte: Option<usize> = (start_0 == 0).then_some(0);
    let mut end_byte: Option<usize> = (end_char == 0).then_some(0);
    let mut count = 0_usize;
    for (b_idx, ch) in haystack.char_indices() {
        if count == start_0 {
            start_byte = Some(b_idx);
        }
        if count == end_char {
            end_byte = Some(b_idx);
            break;
        }
        count = count.saturating_add(1);
        let after = b_idx.saturating_add(ch.len_utf8());
        if count == start_0 {
            start_byte = Some(after);
        }
        if count == end_char {
            end_byte = Some(after);
        }
    }
    match (start_byte, end_byte) {
        (Some(sb), Some(eb)) => Some(ByteSpan::new(sb, eb)),
        _ => None,
    }
}

/// Extracts the substring at R 1-based `(start_1based, length)` from `haystack`.
///
/// Returns `Some("")` when `start_1based == 0 && length == 0` for unmatched optional capture groups.
///
/// # Arguments
/// * `haystack` - Source string.
/// * `start_1based` - 1-based start offset (`0` for unmatched optional capture).
/// * `length` - Span length.
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// Extracted substring `Some(String)` or `None` if coordinates are invalid/out of range.
#[must_use]
pub fn extract_index_span_str(
    haystack: &str,
    start_1based: i32,
    length: i32,
    use_bytes: bool,
) -> Option<String> {
    if start_1based == 0 && length == 0 {
        return Some(String::new());
    }
    let bs = index_span_to_byte_span(haystack, start_1based, length, use_bytes)?;
    if use_bytes {
        haystack
            .as_bytes()
            .get(bs.start..bs.end)
            .map(|slice| String::from_utf8_lossy(slice).into_owned())
    } else {
        haystack.get(bs.start..bs.end).map(str::to_owned)
    }
}

/// Appends `haystack[start..end]` to `out` (lossily if `useBytes` split a multi-byte codepoint).
///
/// # Arguments
/// * `out` - Destination buffer.
/// * `haystack` - Source string.
/// * `start` - Start byte offset.
/// * `end` - End byte offset.
fn push_byte_range(out: &mut String, haystack: &str, start: usize, end: usize) {
    if let Some(sub) = haystack.get(start..end) {
        out.push_str(sub);
    } else {
        let bytes = haystack.as_bytes().get(start..end).unwrap_or(&[]);
        out.push_str(&String::from_utf8_lossy(bytes));
    }
}

/// Literal substring finder supporting exact, ASCII case-insensitive, and Unicode case-folded search.
///
/// # Arguments
/// * `haystack` - Target string.
/// * `needle` - Literal search pattern.
/// * `from_byte` - Starting byte offset in `haystack`.
/// * `ignore_case` - Case-insensitive matching flag.
/// * `use_bytes` - Byte-mode flag.
///
/// # Returns
/// `Some(ByteSpan)` of the earliest literal match at or after `from_byte`, else `None`.
#[must_use]
fn find_fixed_at(
    haystack: &str,
    needle: &str,
    from_byte: usize,
    ignore_case: bool,
    use_bytes: bool,
) -> Option<ByteSpan> {
    if needle.is_empty() {
        return (from_byte <= haystack.len()).then_some(ByteSpan::new(from_byte, from_byte));
    }
    if !ignore_case {
        if use_bytes {
            let h_bytes = haystack.as_bytes().get(from_byte..).unwrap_or(&[]);
            let n_bytes = needle.as_bytes();
            let pos = h_bytes.windows(n_bytes.len()).position(|w| w == n_bytes)?;
            let start = from_byte.saturating_add(pos);
            return Some(ByteSpan::new(start, start.saturating_add(n_bytes.len())));
        }
        let tail = haystack.get(from_byte..).unwrap_or("");
        let rel = tail.find(needle)?;
        let start = from_byte.saturating_add(rel);
        return Some(ByteSpan::new(start, start.saturating_add(needle.len())));
    }
    if use_bytes {
        let h_bytes = haystack.as_bytes().get(from_byte..).unwrap_or(&[]);
        let n_bytes = needle.as_bytes();
        let pos = h_bytes
            .windows(n_bytes.len())
            .position(|w| w.eq_ignore_ascii_case(n_bytes))?;
        let start = from_byte.saturating_add(pos);
        return Some(ByteSpan::new(start, start.saturating_add(n_bytes.len())));
    }
    let tail = haystack.get(from_byte..).unwrap_or("");
    let needle_lower: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    for (rel_start, _) in tail.char_indices() {
        let cand = tail.get(rel_start..).unwrap_or("");
        let mut folded_pos = 0_usize;
        let mut matched_end: Option<usize> = None;
        for (c_off, ch) in cand.char_indices() {
            for lc in ch.to_lowercase() {
                if needle_lower.get(folded_pos).copied() != Some(lc) {
                    folded_pos = usize::MAX;
                    break;
                }
                folded_pos = folded_pos.saturating_add(1);
            }
            if folded_pos == usize::MAX {
                break;
            }
            if folded_pos == needle_lower.len() {
                matched_end = Some(c_off.saturating_add(ch.len_utf8()));
                break;
            }
        }
        if let Some(rel_len) = matched_end {
            let abs_start = from_byte.saturating_add(rel_start);
            return Some(ByteSpan::new(abs_start, abs_start.saturating_add(rel_len)));
        }
    }
    None
}

/// Active multi-character case-conversion state during PCRE `sub`/`gsub` replacement expansion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaseTransform {
    /// Emit characters as-is (`\E` default).
    Unchanged,
    /// Uppercase subsequent characters (`\U`).
    UpperAll,
    /// Lowercase subsequent characters (`\L`).
    LowerAll,
}

/// Appends `text` into `out`, applying any pending `\u`/`\l` modifier followed by `case_state`.
///
/// # Arguments
/// * `out` - Destination string buffer.
/// * `text` - Literal or captured substring to append.
/// * `case_state` - Active multi-character [`CaseTransform`].
/// * `one_shot_upper` - Pending single-character modifier (`Some(true)` = `\u`, `Some(false)` = `\l`).
fn push_case_transformed(
    out: &mut String,
    text: &str,
    case_state: CaseTransform,
    one_shot_upper: &mut Option<bool>,
) {
    let mut chars = text.chars();
    if let Some(upper_first) = one_shot_upper.take() {
        if let Some(first_ch) = chars.next() {
            if upper_first {
                out.extend(first_ch.to_uppercase());
            } else {
                out.extend(first_ch.to_lowercase());
            }
        } else {
            *one_shot_upper = Some(upper_first);
            return;
        }
    }
    let rem = chars.as_str();
    match case_state {
        CaseTransform::Unchanged => out.push_str(rem),
        CaseTransform::UpperAll => out.push_str(&rem.to_uppercase()),
        CaseTransform::LowerAll => out.push_str(&rem.to_lowercase()),
    }
}

/// Expands an R `sub` / `gsub` `replacement` string against `m` in `haystack`.
///
/// - In `RegexEngineMode::FixedLiteral`: returns `replacement` verbatim.
/// - In `RegexEngineMode::PosixExtended`: expands `\1`..`\9` capture groups and `\\` / `\c` escapes.
/// - In `RegexEngineMode::PerlCompatible`: additionally interprets `\U`, `\L`, `\u`, `\l`, and `\E`.
///
/// # Arguments
/// * `haystack` - Matched input string.
/// * `m` - [`RegexMatch`] holding full and capture byte spans.
/// * `replacement` - Replacement template string.
/// * `mode` - Active [`RegexEngineMode`].
///
/// # Returns
/// Expanded replacement `String`.
#[must_use]
pub fn expand_replacement(
    haystack: &str,
    m: &RegexMatch,
    replacement: &str,
    mode: RegexEngineMode,
) -> String {
    if mode == RegexEngineMode::FixedLiteral {
        return replacement.to_owned();
    }
    let is_perl = mode == RegexEngineMode::PerlCompatible;
    let mut out = String::with_capacity(replacement.len());
    let mut case_state = CaseTransform::Unchanged;
    let mut one_shot_upper: Option<bool> = None;
    let mut chars = replacement.chars();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            push_case_transformed(&mut out, s, case_state, &mut one_shot_upper);
            continue;
        }
        let Some(esc) = chars.next() else {
            push_case_transformed(&mut out, "\\", case_state, &mut one_shot_upper);
            break;
        };
        match esc {
            '1'..='9' => {
                let g_idx =
                    usize::try_from(u32::from(esc).saturating_sub(u32::from('1'))).unwrap_or(0);
                if let Some(Some(span)) = m.captures.get(g_idx) {
                    let mut cap_txt = String::new();
                    push_byte_range(&mut cap_txt, haystack, span.start, span.end);
                    push_case_transformed(&mut out, &cap_txt, case_state, &mut one_shot_upper);
                }
            }
            'U' if is_perl => case_state = CaseTransform::UpperAll,
            'L' if is_perl => case_state = CaseTransform::LowerAll,
            'E' if is_perl => {
                case_state = CaseTransform::Unchanged;
                one_shot_upper = None;
            }
            'u' if is_perl => one_shot_upper = Some(true),
            'l' if is_perl => one_shot_upper = Some(false),
            other => {
                let mut buf = [0_u8; 4];
                let s = other.encode_utf8(&mut buf);
                push_case_transformed(&mut out, s, case_state, &mut one_shot_upper);
            }
        }
    }
    out
}

/// Built-in shorthand or POSIX named character classes inside [`BtNode::CharClass`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BuiltinCharClass {
    /// `\d` / `[:digit:]`
    Digit,
    /// `\D`
    NotDigit,
    /// `\w`
    Word,
    /// `\W`
    NotWord,
    /// `\s` / `[:space:]`
    Space,
    /// `\S`
    NotSpace,
    /// `[:alpha:]`
    Alpha,
    /// `[:alnum:]`
    Alnum,
    /// `[:lower:]`
    Lower,
    /// `[:upper:]`
    Upper,
    /// `[:xdigit:]`
    Xdigit,
    /// `[:punct:]`
    Punct,
}

impl BuiltinCharClass {
    /// Tests whether `ch` belongs to this character class.
    ///
    /// # Arguments
    /// * `ch` - Candidate character.
    ///
    /// # Returns
    /// `true` when `ch` is a member of `self`.
    #[must_use]
    fn matches(self, ch: char) -> bool {
        match self {
            Self::Digit => ch.is_ascii_digit(),
            Self::NotDigit => !ch.is_ascii_digit(),
            Self::Word => ch == '_' || ch.is_alphanumeric(),
            Self::NotWord => ch != '_' && !ch.is_alphanumeric(),
            Self::Space => ch.is_whitespace(),
            Self::NotSpace => !ch.is_whitespace(),
            Self::Alpha => ch.is_alphabetic(),
            Self::Alnum => ch.is_alphanumeric(),
            Self::Lower => ch.is_lowercase(),
            Self::Upper => ch.is_uppercase(),
            Self::Xdigit => ch.is_ascii_hexdigit(),
            Self::Punct => ch.is_ascii_punctuation(),
        }
    }

    /// Resolves a POSIX bracket class name (`"alpha"`, `"digit"`, etc.) into a [`BuiltinCharClass`].
    ///
    /// # Arguments
    /// * `name` - Inner identifier from `[:name:]`.
    ///
    /// # Returns
    /// `Some(BuiltinCharClass)` when recognized, else `None`.
    #[must_use]
    fn from_posix_name(name: &str) -> Option<Self> {
        match name {
            "digit" => Some(Self::Digit),
            "space" => Some(Self::Space),
            "alpha" => Some(Self::Alpha),
            "alnum" => Some(Self::Alnum),
            "lower" => Some(Self::Lower),
            "upper" => Some(Self::Upper),
            "xdigit" => Some(Self::Xdigit),
            "punct" => Some(Self::Punct),
            _ => None,
        }
    }
}

/// Bundled repetition quantifier state passed during backtracking NFA execution.
#[derive(Clone, Copy)]
struct RepeatSpec<'a> {
    /// Quantified child atom.
    inner: &'a BtNode,
    /// Minimum required repetitions.
    min: usize,
    /// Optional inclusive maximum repetitions.
    max: Option<usize>,
    /// `true` for greedy preference, `false` for lazy preference.
    greedy: bool,
    /// Current completed repetition count.
    count: usize,
}

/// Compares two characters respecting optional `ignore_case` folding.
///
/// # Arguments
/// * `lhs` - First character.
/// * `rhs` - Second character.
/// * `ignore_case` - Case-insensitive matching flag.
///
/// # Returns
/// `true` when equal (or case-insensitively equal).
fn chars_eq_case(lhs: char, rhs: char, ignore_case: bool) -> bool {
    if lhs == rhs {
        return true;
    }
    if !ignore_case {
        return false;
    }
    if lhs.is_ascii() && rhs.is_ascii() {
        return lhs.eq_ignore_ascii_case(&rhs);
    }
    lhs.to_lowercase().eq(rhs.to_lowercase())
}

/// AST node for the clean-room backtracking NFA engine supporting `\1`..`\9` and PCRE lookarounds.
#[derive(Debug, Clone)]
enum BtNode {
    /// Alternation `b1|b2|...`.
    Alt(
        /// Ordered alternative branches.
        Vec<Vec<Self>>,
    ),
    /// Single character literal.
    Literal(
        /// Expected character.
        char,
    ),
    /// `.` wildcard (matches any unit except `'\n'`).
    AnyDot,
    /// `^` start-of-string anchor.
    AnchorStart,
    /// `$` end-of-string anchor.
    AnchorEnd,
    /// `\b` (`negated = false`) or `\B` (`negated = true`) word boundary assertion.
    WordBoundary {
        /// `true` for `\B`, `false` for `\b`.
        negated: bool,
    },
    /// Bracket or shorthand character class (`[...]`, `\w`, `\d`, `\s`, etc.).
    CharClass {
        /// `true` when class is complemented (`[^...]`).
        negated: bool,
        /// Inclusive character ranges `(lo, hi)`.
        ranges: Vec<(char, char)>,
        /// Named/shorthand sub-classes.
        classes: Vec<BuiltinCharClass>,
    },
    /// Capturing (`Some(1..=K)`) or non-capturing (`None`) parenthesized subexpression.
    Group {
        /// 1-based capture group index (`None` for `(?:...)`).
        slot_1based: Option<usize>,
        /// Inner concatenation sequence.
        sub: Vec<Self>,
    },
    /// `\1`..`\9` backreference matching the exact text captured by group `1..=9`.
    Backref(
        /// 1-based capture group index (`1..=9`).
        usize,
    ),
    /// Zero-width PCRE lookaround assertion (`(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)`).
    Lookaround {
        /// `true` for positive (`=`), `false` for negative (`!`).
        positive: bool,
        /// `true` for lookahead, `false` for lookbehind.
        ahead: bool,
        /// Inner assertion sequence.
        sub: Vec<Self>,
    },
    /// Quantified atom (`*`, `+`, `?`, `{m,n}`, greedy or lazy).
    Repeat {
        /// Repeated child atom.
        inner: Box<Self>,
        /// Minimum repetitions.
        min: usize,
        /// Optional inclusive maximum repetitions (`None` = unbounded).
        max: Option<usize>,
        /// `true` for greedy, `false` for lazy (`*?`, `+?`, `??`, `{m,n}?`).
        greedy: bool,
        /// Current completed iteration count during execution (`0` in parsed AST).
        done: usize,
    },
    /// Internal continuation marker recording `(group_start, current_idx)` into `slot_1based`.
    CloseGroup {
        /// 1-based capture slot index.
        slot_1based: usize,
        /// Unit index where the group opened.
        group_start: usize,
    },
    /// Internal continuation guard requiring `idx > prev_idx` so nullable `*`/`+` terminates.
    ProgressGuard {
        /// Unit index before the optional iteration started.
        prev_idx: usize,
    },
}

impl BtNode {
    /// Constructs a single shorthand [`BtNode::CharClass`] wrapping `cls`.
    ///
    /// # Arguments
    /// * `cls` - Built-in shorthand [`BuiltinCharClass`].
    ///
    /// # Returns
    /// Non-negated [`BtNode::CharClass`].
    fn shorthand_class(cls: BuiltinCharClass) -> Self {
        Self::CharClass {
            negated: false,
            ranges: Vec::new(),
            classes: vec![cls],
        }
    }
}

/// Compiled backtracking regex program used when backreferences or lookarounds are present.
#[derive(Debug, Clone)]
struct BacktrackingRegex {
    /// Root sequence of AST nodes.
    root: Vec<BtNode>,
    /// Number of capturing groups (`K`).
    num_captures: usize,
    /// Case-insensitive comparison flag.
    ignore_case: bool,
    /// Byte-mode execution flag.
    use_bytes: bool,
}

impl BacktrackingRegex {
    /// Compiles `pattern` into a [`BacktrackingRegex`].
    ///
    /// # Arguments
    /// * `pattern` - Raw regex pattern string.
    /// * `mode` - Engine mode.
    /// * `flags` - Match flags.
    /// * `total_groups` - Pre-scanned capturing group count.
    ///
    /// # Returns
    /// Compiled [`BacktrackingRegex`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::RegexPatternInvalid`] on syntax errors.
    fn compile(
        pattern: &str,
        mode: RegexEngineMode,
        flags: RegexMatchFlags,
        total_groups: usize,
    ) -> RookResult<Self> {
        let mut parser = BtParser::new(pattern, mode);
        let root = parser.parse_alt(false)?;
        Ok(Self {
            root,
            num_captures: total_groups,
            ignore_case: flags.ignore_case,
            use_bytes: flags.use_bytes,
        })
    }

    /// Encodes `haystack` into `(units, byte_offsets)` according to `self.use_bytes`.
    ///
    /// # Arguments
    /// * `haystack` - Input UTF-8 string.
    ///
    /// # Returns
    /// `(units, offsets)` pair where `offsets.len() == units.len() + 1`.
    #[must_use]
    fn encode_haystack(&self, haystack: &str) -> (Vec<char>, Vec<usize>) {
        if self.use_bytes {
            let bytes = haystack.as_bytes();
            let units = bytes.iter().map(|&b| char::from(b)).collect();
            let offsets = (0..=bytes.len()).collect();
            return (units, offsets);
        }
        let mut units = Vec::new();
        let mut offsets = Vec::new();
        for (b_idx, ch) in haystack.char_indices() {
            units.push(ch);
            offsets.push(b_idx);
        }
        offsets.push(haystack.len());
        (units, offsets)
    }

    /// Converts `(us, ue)` unit indices to [`ByteSpan`] using `offsets`.
    ///
    /// # Arguments
    /// * `offsets` - Unit-to-byte offset table.
    /// * `us` - Start unit index.
    /// * `ue` - End unit index.
    ///
    /// # Returns
    /// [`ByteSpan`].
    #[must_use]
    fn unit_pair_to_byte_span(offsets: &[usize], us: usize, ue: usize) -> ByteSpan {
        let bs = offsets.get(us).copied().unwrap_or(0);
        let be = offsets.get(ue).copied().unwrap_or(bs);
        ByteSpan::new(bs, be)
    }

    /// Finds the leftmost match starting at or after `min_unit_pos`.
    ///
    /// # Arguments
    /// * `units` - Encoded haystack units.
    /// * `offsets` - Unit-to-byte offset table.
    /// * `min_unit_pos` - Earliest unit index where a match may begin.
    ///
    /// # Returns
    /// `Some((start_unit, end_unit, RegexMatch))` on match, else `None`.
    #[must_use]
    fn find_from_unit(
        &self,
        units: &[char],
        offsets: &[usize],
        min_unit_pos: usize,
    ) -> Option<(usize, usize, RegexMatch)> {
        let init_caps = vec![None; self.num_captures];
        for start_u in min_unit_pos..=units.len() {
            let mut exec = BtExec::new(units, self.ignore_case);
            if let Some((end_u, out_caps)) = exec.match_seq(&self.root, start_u, &init_caps) {
                let full = Self::unit_pair_to_byte_span(offsets, start_u, end_u);
                let captures = out_caps
                    .into_iter()
                    .map(|opt| opt.map(|(cs, ce)| Self::unit_pair_to_byte_span(offsets, cs, ce)))
                    .collect();
                return Some((start_u, end_u, RegexMatch { full, captures }));
            }
        }
        None
    }
}
