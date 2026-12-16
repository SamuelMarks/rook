// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-engine regular-expression runtime and LRU pattern cache.
//!
//! Provides:
//! - `RegexEngineMode`: `FixedLiteral` (`fixed = TRUE`), `PosixExtended` (default),
//!   and `PerlCompatible` (`perl = TRUE`).
//! - `RegexMatchFlags`: `ignore_case`, `use_bytes`, and `invert`.
//! - `CompiledPattern`: Hybrid execution combining linear-time DFA automata (`regex`) with a
//!   clean-room bounded backtracking NFA for `\1`..`\9` backreferences and PCRE lookarounds
//!   (`(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)`).
//! - `RegexCache`: Deterministic LRU compiled-pattern cache eliminating recompilation inside loops.

use regex::RegexBuilder;
use regex::bytes::RegexBuilder as BytesRegexBuilder;
use rook_error::{RookError, RookResult};
use std::rc::Rc;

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
    /// Returns the canonical diagnostic label used by [`RookError::RegexPatternInvalid`].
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

    /// Resolves `(perl, fixed)` according to R 4.6 precedence (`fixed = TRUE` overrides `perl = TRUE`
    /// with a warning).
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

/// Orthogonal matching flags controlling case sensitivity, byte-vs-character indexing, and match inversion.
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

/// R 1-based position and length pair (`"chars"` or `"bytes"` coordinates) attached by `regexpr` / `gregexpr` / `regexec` / `gregexec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IndexSpan {
    /// 1-based start offset (`-1` for no overall match, `0` for an unmatched optional capture group).
    pub start_1based: i32,
    /// Span length (`-1` for no overall match, `0` for empty match or unmatched optional capture group).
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

    /// Sentinel `(0, 0)` used when an overall match succeeded but an optional capture group did not participate.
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

/// Converts a 0-based [`ByteSpan`] in `haystack` into R's 1-based [`IndexSpan`] (`"chars"` or `"bytes"`).
///
/// # Arguments
/// * `haystack` - Matched string.
/// * `span` - 0-based [`ByteSpan`] inside `haystack`.
/// * `use_bytes` - `true` for 1-based byte coordinates, `false` for 1-based Unicode character coordinates.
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
/// * `use_bytes` - `true` when `start_1based`/`length` count bytes, `false` when counting Unicode codepoints.
///
/// # Returns
/// `Some(ByteSpan)` when in bounds, or `None` when `start_1based <= 0`, `length < 0`, or out of range.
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

/// Extracts the substring at R 1-based `(start_1based, length)` from `haystack` (returning `Some("")`
/// when `start_1based == 0 && length == 0` for unmatched optional capture groups in `regexec`).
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

// ============================================================================
// Clean-Room Backtracking NFA for Backreferences (`\1`..`\9`) & Lookarounds
// ============================================================================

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
    /// `\1`..`\9` backreference matching the exact text currently captured by group `1..=9`.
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
    /// Internal continuation marker recording `(group_start, current_idx)` into capture `slot_1based`.
    CloseGroup {
        /// 1-based capture slot index.
        slot_1based: usize,
        /// Unit index where the group opened.
        group_start: usize,
    },
    /// Internal continuation guard requiring `idx > prev_idx` so unbounded `*`/`+` on nullable atoms terminates.
    ProgressGuard {
        /// Unit index before the optional iteration started.
        prev_idx: usize,
    },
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

/// Recursive-descent parser state for compiling [`BacktrackingRegex`].
struct BtParser<'a> {
    /// Pattern characters.
    chars: Vec<char>,
    /// Current cursor in `chars`.
    pos: usize,
    /// Source pattern slice for diagnostics.
    raw: &'a str,
    /// Active engine mode (`PosixExtended` or `PerlCompatible`).
    mode: RegexEngineMode,
    /// Next 1-based capture group index to assign.
    next_group: usize,
}

impl<'a> BtParser<'a> {
    /// Constructs a [`BtParser`] over `raw`.
    ///
    /// # Arguments
    /// * `raw` - Raw pattern string.
    /// * `mode` - Engine mode.
    ///
    /// # Returns
    /// Initialized [`BtParser`].
    fn new(raw: &'a str, mode: RegexEngineMode) -> Self {
        Self {
            chars: raw.chars().collect(),
            pos: 0,
            raw,
            mode,
            next_group: 1,
        }
    }

    /// Creates a [`RookError::RegexPatternInvalid`] diagnostic for the active pattern.
    ///
    /// # Arguments
    /// * `reason` - Human-readable syntax error explanation.
    ///
    /// # Returns
    /// [`RookError::RegexPatternInvalid`].
    fn err(&self, reason: impl Into<String>) -> RookError {
        RookError::RegexPatternInvalid {
            engine: self.mode.engine_label(),
            pattern: self.raw.to_owned(),
            reason: reason.into(),
        }
    }

    /// Peeks the current character without advancing.
    ///
    /// # Returns
    /// `Some(char)` or `None` at end of pattern.
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    /// Consumes and returns the current character.
    ///
    /// # Returns
    /// `Some(char)` or `None` at end of pattern.
    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos = self.pos.saturating_add(1);
        Some(ch)
    }

    /// Parses an alternation `seq ('|' seq)*` up to EOF or `')'` (depending on `in_group`).
    ///
    /// # Arguments
    /// * `in_group` - `true` when parsing inside `(...)`.
    ///
    /// # Returns
    /// Parsed `Vec<BtNode>`.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unmatched parentheses or malformed atoms.
    fn parse_alt(&mut self, in_group: bool) -> RookResult<Vec<BtNode>> {
        let mut branches: Vec<Vec<BtNode>> = vec![self.parse_seq(in_group)?];
        while self.peek() == Some('|') {
            let _ = self.bump();
            branches.push(self.parse_seq(in_group)?);
        }
        if branches.len() == 1 {
            Ok(branches.into_iter().next().unwrap_or_default())
        } else {
            Ok(vec![BtNode::Alt(branches)])
        }
    }

    /// Parses a concatenation sequence up to `'|'`, `')'`, or EOF.
    ///
    /// # Arguments
    /// * `in_group` - `true` when `')'` terminates this sequence; `false` when `')'` is unmatched.
    ///
    /// # Returns
    /// Sequence of [`BtNode`]s.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on dangling quantifiers or unmatched `')'`.
    fn parse_seq(&mut self, in_group: bool) -> RookResult<Vec<BtNode>> {
        let mut seq = Vec::new();
        while let Some(ch) = self.peek() {
            if ch == '|' {
                break;
            }
            if ch == ')' {
                if in_group {
                    break;
                }
                return Err(self.err("unmatched closing parenthesis ')'"));
            }
            let _ = self.bump();
            let atom = self.parse_atom(ch)?;
            let quantified = self.parse_quantifier(atom)?;
            seq.push(quantified);
        }
        Ok(seq)
    }

    /// Parses a single primary atom starting with `ch`.
    ///
    /// # Arguments
    /// * `ch` - Already-consumed leading character of the atom.
    ///
    /// # Returns
    /// Parsed [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on invalid syntax.
    fn parse_atom(&mut self, ch: char) -> RookResult<BtNode> {
        match ch {
            '^' => Ok(BtNode::AnchorStart),
            '$' => Ok(BtNode::AnchorEnd),
            '.' => Ok(BtNode::AnyDot),
            '*' | '+' | '?' => Err(self.err("quantifier follows nothing")),
            '[' => self.parse_bracket_class(),
            '(' => self.parse_group(),
            '\\' => self.parse_escape(),
            other => Ok(BtNode::Literal(other)),
        }
    }

    /// Parses a `(...)`, `(?:...)`, `(?<name>...)`, `(?P<name>...)`, or lookaround group after `'('`
    /// (pre-validated by `prescan_regex_pattern` so `(?` only reaches here in `PerlCompatible` mode).
    ///
    /// # Returns
    /// Group or lookaround [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed groups or unsupported group headers.
    fn parse_group(&mut self) -> RookResult<BtNode> {
        if self.peek() == Some('?') {
            let _ = self.bump();
            match self.bump() {
                Some(':') => {
                    let sub = self.parse_alt(true)?;
                    if self.bump() != Some(')') {
                        return Err(self.err("unclosed non-capturing group"));
                    }
                    return Ok(BtNode::Group {
                        slot_1based: None,
                        sub,
                    });
                }
                Some('=' | '!') => {
                    let prev_idx = self.pos.saturating_sub(1);
                    let positive = self.chars.get(prev_idx).copied() == Some('=');
                    let sub = self.parse_alt(true)?;
                    if self.bump() != Some(')') {
                        return Err(self.err("unclosed lookahead assertion"));
                    }
                    return Ok(BtNode::Lookaround {
                        positive,
                        ahead: true,
                        sub,
                    });
                }
                Some('<') => {
                    if matches!(self.peek(), Some('=' | '!')) {
                        let positive = self.bump() == Some('=');
                        let sub = self.parse_alt(true)?;
                        if self.bump() != Some(')') {
                            return Err(self.err("unclosed lookbehind assertion"));
                        }
                        return Ok(BtNode::Lookaround {
                            positive,
                            ahead: false,
                            sub,
                        });
                    }
                    self.skip_validated_group_name();
                    let slot = self.next_group;
                    self.next_group = self.next_group.saturating_add(1);
                    let sub = self.parse_alt(true)?;
                    if self.bump() != Some(')') {
                        return Err(self.err("unclosed named capture group"));
                    }
                    return Ok(BtNode::Group {
                        slot_1based: Some(slot),
                        sub,
                    });
                }
                Some('P') if self.peek() == Some('<') => {
                    let _ = self.bump();
                    self.skip_validated_group_name();
                    let slot = self.next_group;
                    self.next_group = self.next_group.saturating_add(1);
                    let sub = self.parse_alt(true)?;
                    if self.bump() != Some(')') {
                        return Err(self.err("unclosed (?P<name>...) capture group"));
                    }
                    return Ok(BtNode::Group {
                        slot_1based: Some(slot),
                        sub,
                    });
                }
                _ => return Err(self.err("unrecognized '(?...' extension")),
            }
        }

        let slot = self.next_group;
        self.next_group = self.next_group.saturating_add(1);
        let sub = self.parse_alt(true)?;
        if self.bump() != Some(')') {
            return Err(self.err("unclosed '(' capture group"));
        }
        Ok(BtNode::Group {
            slot_1based: Some(slot),
            sub,
        })
    }

    /// Advances past `<name>>` already validated by `prescan_regex_pattern`.
    fn skip_validated_group_name(&mut self) {
        while self.bump().is_some_and(|c| c != '>') {}
    }

    /// Parses an escape sequence after `'\\'` (backreference bounds already verified by `prescan_regex_pattern`).
    ///
    /// # Returns
    /// Corresponding [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on trailing backslash.
    fn parse_escape(&mut self) -> RookResult<BtNode> {
        let esc = self
            .bump()
            .ok_or_else(|| self.err("trailing backslash in pattern"))?;
        match esc {
            '1'..='9' => {
                let idx =
                    usize::try_from(u32::from(esc).saturating_sub(u32::from('0'))).unwrap_or(1);
                Ok(BtNode::Backref(idx))
            }
            'b' => Ok(BtNode::WordBoundary { negated: false }),
            'B' => Ok(BtNode::WordBoundary { negated: true }),
            'd' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::Digit],
            }),
            'D' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::NotDigit],
            }),
            'w' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::Word],
            }),
            'W' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::NotWord],
            }),
            's' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::Space],
            }),
            'S' => Ok(BtNode::CharClass {
                negated: false,
                ranges: Vec::new(),
                classes: vec![BuiltinCharClass::NotSpace],
            }),
            'n' => Ok(BtNode::Literal('\n')),
            'r' => Ok(BtNode::Literal('\r')),
            't' => Ok(BtNode::Literal('\t')),
            other => Ok(BtNode::Literal(other)),
        }
    }

    /// Parses a `[...]` bracket character class after `'['`.
    ///
    /// # Returns
    /// [`BtNode::CharClass`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on unclosed `[` or reversed range `[z-a]`.
    fn parse_bracket_class(&mut self) -> RookResult<BtNode> {
        let negated = if self.peek() == Some('^') {
            let _ = self.bump();
            true
        } else {
            false
        };
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut classes: Vec<BuiltinCharClass> = Vec::new();
        let mut first = true;

        while let Some(ch) = self.bump() {
            if ch == ']' && !first {
                return Ok(BtNode::CharClass {
                    negated,
                    ranges,
                    classes,
                });
            }
            first = false;

            if ch == '[' && self.peek() == Some(':') {
                let _ = self.bump();
                let mut name = String::new();
                let mut closed = false;
                while let Some(nc) = self.bump() {
                    if nc == ':' && self.peek() == Some(']') {
                        let _ = self.bump();
                        closed = true;
                        break;
                    }
                    name.push(nc);
                }
                if !closed {
                    return Err(self.err("unclosed POSIX character class '[[:...:]'"));
                }
                let cls = match name.as_str() {
                    "digit" => BuiltinCharClass::Digit,
                    "space" => BuiltinCharClass::Space,
                    "alpha" => BuiltinCharClass::Alpha,
                    "alnum" => BuiltinCharClass::Alnum,
                    "lower" => BuiltinCharClass::Lower,
                    "upper" => BuiltinCharClass::Upper,
                    "xdigit" => BuiltinCharClass::Xdigit,
                    "punct" => BuiltinCharClass::Punct,
                    _ => {
                        return Err(self.err(format!("unknown POSIX character class '[:{name}:]'")));
                    }
                };
                classes.push(cls);
                continue;
            }

            let start_c = if ch == '\\' {
                let e = self
                    .bump()
                    .ok_or_else(|| self.err("unclosed '[' character class"))?;
                match e {
                    'd' => {
                        classes.push(BuiltinCharClass::Digit);
                        continue;
                    }
                    'w' => {
                        classes.push(BuiltinCharClass::Word);
                        continue;
                    }
                    's' => {
                        classes.push(BuiltinCharClass::Space);
                        continue;
                    }
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    lit => lit,
                }
            } else {
                ch
            };

            if self.peek() == Some('-') && self.chars.get(self.pos.saturating_add(1)) != Some(&']')
            {
                let _ = self.bump();
                let raw_end = self
                    .bump()
                    .ok_or_else(|| self.err("unclosed '[' character class"))?;
                let end_c = if raw_end == '\\' {
                    self.bump()
                        .ok_or_else(|| self.err("unclosed '[' character class"))?
                } else {
                    raw_end
                };
                if end_c < start_c {
                    return Err(self.err("invalid character class range"));
                }
                ranges.push((start_c, end_c));
            } else {
                ranges.push((start_c, start_c));
            }
        }
        Err(self.err("unclosed '[' character class"))
    }

    /// Parses an optional postfix quantifier (`*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`, plus lazy `?`)
    /// following `atom`.
    ///
    /// # Arguments
    /// * `atom` - Preceding primary [`BtNode`].
    ///
    /// # Returns
    /// Quantified or unchanged [`BtNode`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] on malformed `{m,n}` bounds (`m > n`).
    fn parse_quantifier(&mut self, atom: BtNode) -> RookResult<BtNode> {
        let (min, max) = match self.peek() {
            Some('*') => {
                let _ = self.bump();
                (0_usize, None)
            }
            Some('+') => {
                let _ = self.bump();
                (1_usize, None)
            }
            Some('?') => {
                let _ = self.bump();
                (0_usize, Some(1_usize))
            }
            Some('{') => {
                if let Some(bounds) = self.try_parse_brace_bounds()? {
                    bounds
                } else {
                    return Ok(atom);
                }
            }
            _ => return Ok(atom),
        };

        let greedy = if self.mode == RegexEngineMode::PerlCompatible && self.peek() == Some('?') {
            let _ = self.bump();
            false
        } else {
            true
        };

        Ok(BtNode::Repeat {
            inner: Box::new(atom),
            min,
            max,
            greedy,
            done: 0,
        })
    }

    /// Parses `{m}`, `{m,}`, or `{m,n}` when `{` begins a valid repetition specification.
    ///
    /// # Returns
    /// `Ok(Some((min, max)))` if `{...}` was a repetition bound, `Ok(None)` if `{` was literal.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] if `{m,n}` has `m > n`.
    fn try_parse_brace_bounds(&mut self) -> RookResult<Option<(usize, Option<usize>)>> {
        let saved = self.pos;
        let _ = self.bump(); // '{'
        let mut min_str = String::new();
        while let Some(c) = self.peek().filter(char::is_ascii_digit) {
            min_str.push(c);
            let _ = self.bump();
        }
        if min_str.is_empty() {
            self.pos = saved;
            return Ok(None);
        }
        let min_v = min_str
            .parse::<usize>()
            .map_err(|_| self.err("repetition count overflow"))?;
        match self.peek() {
            Some('}') => {
                let _ = self.bump();
                Ok(Some((min_v, Some(min_v))))
            }
            Some(',') => {
                let _ = self.bump();
                if self.peek() == Some('}') {
                    let _ = self.bump();
                    return Ok(Some((min_v, None)));
                }
                let mut max_str = String::new();
                while let Some(c) = self.peek().filter(char::is_ascii_digit) {
                    max_str.push(c);
                    let _ = self.bump();
                }
                if max_str.is_empty() || self.peek() != Some('}') {
                    self.pos = saved;
                    return Ok(None);
                }
                let _ = self.bump();
                let max_v = max_str
                    .parse::<usize>()
                    .map_err(|_| self.err("repetition count overflow"))?;
                if max_v < min_v {
                    return Err(self.err("invalid {m,n} repetition bounds: min > max"));
                }
                Ok(Some((min_v, Some(max_v))))
            }
            _ => {
                self.pos = saved;
                Ok(None)
            }
        }
    }
}

/// Capture table mapping 0-based group slot -> optional `(unit_start, unit_end)` pair.
type UnitCaps = Vec<Option<(usize, usize)>>;

/// Mutable execution context during a [`BacktrackingRegex`] search.
struct BtExec<'a> {
    /// Haystack units (`char`s in UTF-8 mode, raw bytes widened to `char` in `use_bytes` mode).
    units: &'a [char],
    /// Case-insensitive comparison flag.
    ignore_case: bool,
    /// Remaining backtracking steps before terminating search at current position.
    steps_left: usize,
}

impl BtExec<'_> {
    /// Compares two characters respecting `self.ignore_case`.
    ///
    /// # Arguments
    /// * `lhs` - First character.
    /// * `rhs` - Second character.
    ///
    /// # Returns
    /// `true` when equal (or case-insensitively equal).
    fn chars_eq(&self, lhs: char, rhs: char) -> bool {
        if lhs == rhs {
            return true;
        }
        if !self.ignore_case {
            return false;
        }
        if lhs.is_ascii() && rhs.is_ascii() {
            return lhs.eq_ignore_ascii_case(&rhs);
        }
        lhs.to_lowercase().eq(rhs.to_lowercase())
    }

    /// Returns `true` when unit at `idx` is a word character (`_` or alphanumeric).
    ///
    /// # Arguments
    /// * `idx` - Unit index.
    ///
    /// # Returns
    /// `true` iff `idx < units.len()` and `units[idx]` is a word character.
    fn is_word_at(&self, idx: usize) -> bool {
        self.units
            .get(idx)
            .copied()
            .is_some_and(|c| c == '_' || c.is_alphanumeric())
    }

    /// Evaluates `nodes` starting at unit position `idx` with current `caps` `(unit_start, unit_end)` table.
    ///
    /// # Arguments
    /// * `nodes` - Sequence of [`BtNode`]s to match.
    /// * `idx` - Current unit position in `self.units`.
    /// * `caps` - Current 0-indexed capture spans (`len == num_captures`).
    ///
    /// # Returns
    /// `Some((end_unit_idx, updated_caps))` on match, else `None`.
    #[allow(clippy::too_many_lines)]
    fn match_seq(
        &mut self,
        nodes: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        if self.steps_left == 0 {
            return None;
        }
        self.steps_left = self.steps_left.saturating_sub(1);

        let Some((first, rest)) = nodes.split_first() else {
            return Some((idx, caps.to_vec()));
        };

        match first {
            BtNode::Alt(branches) => {
                for br in branches {
                    let mut combined = Vec::with_capacity(br.len().saturating_add(rest.len()));
                    combined.extend_from_slice(br);
                    combined.extend_from_slice(rest);
                    if let Some(hit) = self.match_seq(&combined, idx, caps) {
                        return Some(hit);
                    }
                }
                None
            }
            BtNode::Literal(want) => {
                let got = *self.units.get(idx)?;
                if self.chars_eq(got, *want) {
                    self.match_seq(rest, idx.saturating_add(1), caps)
                } else {
                    None
                }
            }
            BtNode::AnyDot => {
                let got = *self.units.get(idx)?;
                if got == '\n' {
                    None
                } else {
                    self.match_seq(rest, idx.saturating_add(1), caps)
                }
            }
            BtNode::AnchorStart => {
                if idx == 0 {
                    self.match_seq(rest, idx, caps)
                } else {
                    None
                }
            }
            BtNode::AnchorEnd => {
                if idx == self.units.len() {
                    self.match_seq(rest, idx, caps)
                } else {
                    None
                }
            }
            BtNode::WordBoundary { negated } => {
                let left_w = idx > 0 && self.is_word_at(idx.saturating_sub(1));
                let right_w = self.is_word_at(idx);
                let is_boundary = left_w != right_w;
                if is_boundary == *negated {
                    None
                } else {
                    self.match_seq(rest, idx, caps)
                }
            }
            BtNode::CharClass {
                negated,
                ranges,
                classes,
            } => {
                let got = *self.units.get(idx)?;
                let in_ranges = ranges.iter().any(|&(lo, hi)| {
                    (got >= lo && got <= hi)
                        || (self.ignore_case && {
                            let gl = got.to_ascii_lowercase();
                            gl >= lo.to_ascii_lowercase() && gl <= hi.to_ascii_lowercase()
                        })
                });
                let in_classes = classes.iter().any(|cls| cls.matches(got));
                let matched = (in_ranges || in_classes) != *negated;
                if matched {
                    self.match_seq(rest, idx.saturating_add(1), caps)
                } else {
                    None
                }
            }
            BtNode::Group { slot_1based, sub } => {
                let extra = usize::from(slot_1based.is_some());
                let mut combined =
                    Vec::with_capacity(sub.len().saturating_add(rest.len()).saturating_add(extra));
                combined.extend_from_slice(sub);
                if let Some(s1) = *slot_1based {
                    combined.push(BtNode::CloseGroup {
                        slot_1based: s1,
                        group_start: idx,
                    });
                }
                combined.extend_from_slice(rest);
                self.match_seq(&combined, idx, caps)
            }
            BtNode::CloseGroup {
                slot_1based,
                group_start,
            } => {
                let mut updated = caps.to_vec();
                let _ = updated
                    .get_mut(slot_1based.saturating_sub(1))
                    .map(|slot_ref| *slot_ref = Some((*group_start, idx)));
                self.match_seq(rest, idx, &updated)
            }
            BtNode::ProgressGuard { prev_idx } => {
                if idx > *prev_idx {
                    self.match_seq(rest, idx, caps)
                } else {
                    None
                }
            }
            BtNode::Backref(slot1) => {
                let (cs, ce) = caps.get(slot1.saturating_sub(1)).copied().flatten()?;
                let cap_slice = self.units.get(cs..ce).unwrap_or(&[]);
                let cand_end = idx.saturating_add(cap_slice.len());
                let cand_slice = self.units.get(idx..cand_end)?;
                let all_eq = cap_slice
                    .iter()
                    .zip(cand_slice.iter())
                    .all(|(&a, &b)| self.chars_eq(a, b));
                if all_eq {
                    self.match_seq(rest, cand_end, caps)
                } else {
                    None
                }
            }
            BtNode::Lookaround {
                positive,
                ahead,
                sub,
            } => {
                let ok = if *ahead {
                    self.match_seq(sub, idx, caps).is_some()
                } else {
                    (0..=idx).rev().any(|start_cand| {
                        self.match_seq(sub, start_cand, caps)
                            .is_some_and(|(end_u, _)| end_u == idx)
                    })
                };
                if ok == *positive {
                    self.match_seq(rest, idx, caps)
                } else {
                    None
                }
            }
            BtNode::Repeat {
                inner,
                min,
                max,
                greedy,
                done,
            } => self.match_repeat(inner, *min, *max, *greedy, *done, rest, idx, caps),
        }
    }

    /// Evaluates `BtNode::Repeat` via continuation-passing so nested groups and lazy quantifiers
    /// backtrack seamlessly across repetition boundaries.
    ///
    /// # Arguments
    /// * `inner` - Quantified child node.
    /// * `min` - Minimum repetition count.
    /// * `max` - Optional inclusive maximum repetition count.
    /// * `greedy` - `true` for greedy preference, `false` for lazy preference.
    /// * `count` - Current repetition count achieved so far.
    /// * `rest` - Continuation nodes following the repetition.
    /// * `idx` - Current unit cursor.
    /// * `caps` - Current capture table.
    ///
    /// # Returns
    /// `Some((final_end, final_caps))` on match, else `None`.
    #[allow(clippy::too_many_arguments)]
    fn match_repeat(
        &mut self,
        inner: &BtNode,
        min: usize,
        max: Option<usize>,
        greedy: bool,
        count: usize,
        rest: &[BtNode],
        idx: usize,
        caps: &[Option<(usize, usize)>],
    ) -> Option<(usize, UnitCaps)> {
        let can_stop = count >= min;
        let can_more = max.is_none_or(|m| count < m);

        if !greedy
            && can_stop
            && let Some(hit) = self.match_seq(rest, idx, caps)
        {
            return Some(hit);
        }

        if can_more {
            let mut step_seq = Vec::with_capacity(rest.len().saturating_add(3));
            step_seq.push(inner.clone());
            if count >= min {
                step_seq.push(BtNode::ProgressGuard { prev_idx: idx });
            }
            step_seq.push(BtNode::Repeat {
                inner: Box::new(inner.clone()),
                min,
                max,
                greedy,
                done: count.saturating_add(1),
            });
            step_seq.extend_from_slice(rest);
            if let Some(hit) = self.match_seq(&step_seq, idx, caps) {
                return Some(hit);
            }
        }

        if greedy && can_stop {
            return self.match_seq(rest, idx, caps);
        }
        None
    }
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
    /// Returns [`RookError::RegexPatternInvalid`] on syntax errors.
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
            let mut exec = BtExec {
                units,
                ignore_case: self.ignore_case,
                steps_left: MAX_BACKTRACK_STEPS,
            };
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

// ============================================================================
// Pattern Pre-Scanner & `CompiledPattern` Hybrid Dispatcher
// ============================================================================

/// Pre-scans `pattern` to extract capture group names (`""` for unnamed) and detect whether
/// `\1`..`\9` backreferences or PCRE lookarounds require [`BacktrackingRegex`].
///
/// # Arguments
/// * `pattern` - Raw pattern string.
/// * `mode` - Engine mode (`PosixExtended` or `PerlCompatible`).
///
/// # Returns
/// `(needs_backtracking, capture_names, has_named_captures)`.
///
/// # Errors
/// Returns [`RookError::RegexPatternInvalid`] if `PosixExtended` uses PCRE `(?...)` syntax or
/// a backreference exceeds the total number of capture groups.
#[allow(clippy::too_many_lines)]
fn prescan_regex_pattern(
    pattern: &str,
    mode: RegexEngineMode,
) -> RookResult<(bool, Vec<String>, bool)> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut idx = 0_usize;
    let mut in_brackets = false;
    let mut bracket_first = false;
    let mut needs_bt = false;
    let mut max_backref = 0_usize;
    let mut capture_names: Vec<String> = Vec::new();
    let mut has_named = false;

    while let Some(&ch) = chars.get(idx) {
        idx = idx.saturating_add(1);
        if in_brackets {
            if ch == '\\' {
                idx = idx.saturating_add(1);
                bracket_first = false;
                continue;
            }
            if ch == '[' && chars.get(idx) == Some(&':') {
                idx = idx.saturating_add(1);
                while let Some(&bc) = chars.get(idx) {
                    idx = idx.saturating_add(1);
                    if bc == ':' && chars.get(idx) == Some(&']') {
                        idx = idx.saturating_add(1);
                        break;
                    }
                }
                bracket_first = false;
                continue;
            }
            if ch == ']' && !bracket_first {
                in_brackets = false;
                continue;
            }
            bracket_first = false;
            continue;
        }

        match ch {
            '\\' => {
                if let Some(&esc) = chars.get(idx) {
                    idx = idx.saturating_add(1);
                    if matches!(esc, '1'..='9') {
                        needs_bt = true;
                        let bnum = usize::try_from(u32::from(esc).saturating_sub(u32::from('0')))
                            .unwrap_or(1);
                        max_backref = max_backref.max(bnum);
                    }
                }
            }
            '[' => {
                in_brackets = true;
                bracket_first = true;
                if chars.get(idx) == Some(&'^') {
                    idx = idx.saturating_add(1);
                }
            }
            '(' => {
                if chars.get(idx) == Some(&'?') {
                    if mode == RegexEngineMode::PosixExtended {
                        return Err(RookError::RegexPatternInvalid {
                            engine: mode.engine_label(),
                            pattern: pattern.to_owned(),
                            reason: "'(?...' group syntax requires perl = TRUE".to_owned(),
                        });
                    }
                    idx = idx.saturating_add(1);
                    match chars.get(idx).copied() {
                        Some('=' | '!') => {
                            idx = idx.saturating_add(1);
                            needs_bt = true;
                        }
                        Some('<') => {
                            idx = idx.saturating_add(1);
                            if matches!(chars.get(idx), Some('=' | '!')) {
                                idx = idx.saturating_add(1);
                                needs_bt = true;
                            } else {
                                let name = read_group_name_slice(&chars, &mut idx, pattern, mode)?;
                                has_named = true;
                                capture_names.push(name);
                            }
                        }
                        Some('P') if chars.get(idx.saturating_add(1)) == Some(&'<') => {
                            idx = idx.saturating_add(2);
                            let name = read_group_name_slice(&chars, &mut idx, pattern, mode)?;
                            has_named = true;
                            capture_names.push(name);
                        }
                        _ => {}
                    }
                } else {
                    capture_names.push(String::new());
                }
            }
            _ => {}
        }
    }

    if max_backref > capture_names.len() {
        return Err(RookError::RegexPatternInvalid {
            engine: mode.engine_label(),
            pattern: pattern.to_owned(),
            reason: format!("invalid backreference \\{max_backref}"),
        });
    }

    Ok((needs_bt, capture_names, has_named))
}

/// Extracts `name` up to `'>'` during pattern pre-scanning.
///
/// # Arguments
/// * `chars` - Full pattern character slice.
/// * `idx` - Mutable cursor positioned immediately after `'<'`.
/// * `pattern` - Raw pattern string for diagnostics.
/// * `mode` - Active [`RegexEngineMode`].
///
/// # Returns
/// Non-empty capture group name `String`.
///
/// # Errors
/// Returns [`RookError::RegexPatternInvalid`] if the name is empty, contains invalid characters, or lacks `'>'`.
fn read_group_name_slice(
    chars: &[char],
    idx: &mut usize,
    pattern: &str,
    mode: RegexEngineMode,
) -> RookResult<String> {
    let mut name = String::new();
    while let Some(&c) = chars.get(*idx) {
        *idx = idx.saturating_add(1);
        if c == '>' {
            if name.is_empty() {
                return Err(RookError::RegexPatternInvalid {
                    engine: mode.engine_label(),
                    pattern: pattern.to_owned(),
                    reason: "empty capture group name".to_owned(),
                });
            }
            return Ok(name);
        }
        if !(c == '_' || c.is_alphanumeric()) {
            return Err(RookError::RegexPatternInvalid {
                engine: mode.engine_label(),
                pattern: pattern.to_owned(),
                reason: "invalid character in capture group name".to_owned(),
            });
        }
        name.push(c);
    }
    Err(RookError::RegexPatternInvalid {
        engine: mode.engine_label(),
        pattern: pattern.to_owned(),
        reason: "unterminated capture group name".to_owned(),
    })
}

/// Internal compiled automaton variant backing [`CompiledPattern`].
#[derive(Debug, Clone)]
enum CompiledBackend {
    /// Literal substring search (`fixed = TRUE`).
    Fixed {
        /// Original needle string.
        needle: String,
        /// Case-insensitive flag.
        ignore_case: bool,
        /// Byte-mode flag.
        use_bytes: bool,
    },
    /// Fast linear-time UTF-8 DFA (`regex::Regex`).
    DfaUtf8(
        /// Compiled UTF-8 `Regex`.
        regex::Regex,
    ),
    /// Fast linear-time byte DFA (`regex::bytes::Regex`).
    DfaBytes(
        /// Compiled byte-oriented `Regex`.
        regex::bytes::Regex,
    ),
    /// Bounded backtracking NFA for backreferences and lookarounds.
    Backtrack(
        /// Compiled backtracking program.
        BacktrackingRegex,
    ),
}

/// Immutable compiled pattern ready for zero-recompilation vector loops (`grep*`, `*sub`, `*regexpr`, `*regexec`, `strsplit`).
#[derive(Debug, Clone)]
pub struct CompiledPattern {
    /// Raw pattern text.
    pattern: String,
    /// Selected engine mode.
    mode: RegexEngineMode,
    /// Compilation flags (`ignore_case`, `use_bytes`, `invert`).
    flags: RegexMatchFlags,
    /// Ordered capture group names (`""` for unnamed groups; empty in `FixedLiteral` mode).
    capture_names: Vec<String>,
    /// `true` iff at least one capture group carries a non-empty name (`(?<name>...)` / `(?P<name>...)`).
    has_named_captures: bool,
    /// Underlying execution backend.
    backend: CompiledBackend,
}

impl CompiledPattern {
    /// Compiles `pattern` under `mode` and `flags`.
    ///
    /// # Arguments
    /// * `pattern` - Pattern string.
    /// * `mode` - [`RegexEngineMode`].
    /// * `flags` - [`RegexMatchFlags`].
    ///
    /// # Returns
    /// Compiled [`CompiledPattern`].
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] if `pattern` is syntactically invalid for `mode`.
    pub fn compile(
        pattern: &str,
        mode: RegexEngineMode,
        flags: RegexMatchFlags,
    ) -> RookResult<Self> {
        if mode == RegexEngineMode::FixedLiteral {
            return Ok(Self {
                pattern: pattern.to_owned(),
                mode,
                flags,
                capture_names: Vec::new(),
                has_named_captures: false,
                backend: CompiledBackend::Fixed {
                    needle: pattern.to_owned(),
                    ignore_case: flags.ignore_case,
                    use_bytes: flags.use_bytes,
                },
            });
        }

        let (needs_bt, capture_names, has_named_captures) = prescan_regex_pattern(pattern, mode)?;
        let backend = if needs_bt {
            CompiledBackend::Backtrack(BacktrackingRegex::compile(
                pattern,
                mode,
                flags,
                capture_names.len(),
            )?)
        } else if flags.use_bytes {
            let re = BytesRegexBuilder::new(pattern)
                .case_insensitive(flags.ignore_case)
                .unicode(false)
                .build()
                .map_err(|e| RookError::RegexPatternInvalid {
                    engine: mode.engine_label(),
                    pattern: pattern.to_owned(),
                    reason: e.to_string(),
                })?;
            CompiledBackend::DfaBytes(re)
        } else {
            let re = RegexBuilder::new(pattern)
                .case_insensitive(flags.ignore_case)
                .unicode(true)
                .build()
                .map_err(|e| RookError::RegexPatternInvalid {
                    engine: mode.engine_label(),
                    pattern: pattern.to_owned(),
                    reason: e.to_string(),
                })?;
            CompiledBackend::DfaUtf8(re)
        };

        Ok(Self {
            pattern: pattern.to_owned(),
            mode,
            flags,
            capture_names,
            has_named_captures,
            backend,
        })
    }

    /// Returns the raw pattern string.
    ///
    /// # Returns
    /// Pattern slice.
    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    /// Returns the [`RegexEngineMode`] used to compile this pattern.
    ///
    /// # Returns
    /// [`RegexEngineMode`].
    #[must_use]
    pub const fn mode(&self) -> RegexEngineMode {
        self.mode
    }

    /// Returns the [`RegexMatchFlags`] used to compile this pattern.
    ///
    /// # Returns
    /// [`RegexMatchFlags`].
    #[must_use]
    pub const fn flags(&self) -> RegexMatchFlags {
        self.flags
    }

    /// Returns the number of parenthesized capture groups (`0` in `FixedLiteral` mode).
    ///
    /// # Returns
    /// Capture group count `K`.
    #[must_use]
    pub const fn capture_count(&self) -> usize {
        self.capture_names.len()
    }

    /// Returns the capture group names slice of length [`Self::capture_count`] (`""` for unnamed groups).
    ///
    /// # Returns
    /// Slice of capture group names.
    #[must_use]
    pub fn capture_names(&self) -> &[String] {
        &self.capture_names
    }

    /// Returns `true` when at least one capture group is named.
    ///
    /// # Returns
    /// `true` iff any group has a non-empty name.
    #[must_use]
    pub const fn has_named_captures(&self) -> bool {
        self.has_named_captures
    }

    /// Tests whether `haystack` matches the pattern (before applying `flags.invert`).
    ///
    /// # Arguments
    /// * `haystack` - Candidate string.
    ///
    /// # Returns
    /// `true` if `haystack` matches.
    #[must_use]
    pub fn is_match(&self, haystack: &str) -> bool {
        match &self.backend {
            CompiledBackend::Fixed {
                needle,
                ignore_case,
                use_bytes,
            } => find_fixed_at(haystack, needle, 0, *ignore_case, *use_bytes).is_some(),
            CompiledBackend::DfaUtf8(re) => re.is_match(haystack),
            CompiledBackend::DfaBytes(re) => re.is_match(haystack.as_bytes()),
            CompiledBackend::Backtrack(bt) => {
                let (units, offsets) = bt.encode_haystack(haystack);
                bt.find_from_unit(&units, &offsets, 0).is_some()
            }
        }
    }

    /// Tests whether `haystack` satisfies the pattern after applying `self.flags.invert`.
    ///
    /// # Arguments
    /// * `haystack` - Candidate string.
    ///
    /// # Returns
    /// `self.is_match(haystack) ^ self.flags.invert`.
    #[must_use]
    pub fn is_match_effective(&self, haystack: &str) -> bool {
        self.is_match(haystack) != self.flags.invert
    }

    /// Finds the leftmost match (and all capture spans) in `haystack`.
    ///
    /// # Arguments
    /// * `haystack` - Input string.
    ///
    /// # Returns
    /// `Some(RegexMatch)` on match, `None` otherwise.
    #[must_use]
    pub fn find_first(&self, haystack: &str) -> Option<RegexMatch> {
        match &self.backend {
            CompiledBackend::Fixed {
                needle,
                ignore_case,
                use_bytes,
            } => find_fixed_at(haystack, needle, 0, *ignore_case, *use_bytes).map(|full| {
                RegexMatch {
                    full,
                    captures: Vec::new(),
                }
            }),
            CompiledBackend::DfaUtf8(re) => {
                let caps = re.captures(haystack)?;
                let full = caps
                    .get(0)
                    .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
                let mut captures = Vec::with_capacity(self.capture_names.len());
                for g in 1..=self.capture_names.len() {
                    captures.push(caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())));
                }
                Some(RegexMatch { full, captures })
            }
            CompiledBackend::DfaBytes(re) => {
                let caps = re.captures(haystack.as_bytes())?;
                let full = caps
                    .get(0)
                    .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
                let mut captures = Vec::with_capacity(self.capture_names.len());
                for g in 1..=self.capture_names.len() {
                    captures.push(caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())));
                }
                Some(RegexMatch { full, captures })
            }
            CompiledBackend::Backtrack(bt) => {
                let (units, offsets) = bt.encode_haystack(haystack);
                bt.find_from_unit(&units, &offsets, 0).map(|(_, _, m)| m)
            }
        }
    }

    /// Finds all non-overlapping matches (and capture spans) in `haystack` from left to right.
    ///
    /// # Arguments
    /// * `haystack` - Input string.
    ///
    /// # Returns
    /// Ordered `Vec<RegexMatch>` (empty if no match occurs).
    #[must_use]
    pub fn find_all(&self, haystack: &str) -> Vec<RegexMatch> {
        match &self.backend {
            CompiledBackend::Fixed {
                needle,
                ignore_case,
                use_bytes,
            } => {
                let mut out = Vec::new();
                if needle.is_empty() {
                    // In R `gregexpr("", "ab")` returns 1-based positions `1, 2` (or `integer(0)` -> `-1` on `""`)!
                    if haystack.is_empty() {
                        return out;
                    }
                    if *use_bytes {
                        for b in 0..haystack.len() {
                            out.push(RegexMatch {
                                full: ByteSpan::new(b, b),
                                captures: Vec::new(),
                            });
                        }
                    } else {
                        for (b_idx, _) in haystack.char_indices() {
                            out.push(RegexMatch {
                                full: ByteSpan::new(b_idx, b_idx),
                                captures: Vec::new(),
                            });
                        }
                    }
                    return out;
                }
                let mut cursor = 0_usize;
                while let Some(span) =
                    find_fixed_at(haystack, needle, cursor, *ignore_case, *use_bytes)
                {
                    let next_cursor = span.end.max(cursor.saturating_add(1));
                    out.push(RegexMatch {
                        full: span,
                        captures: Vec::new(),
                    });
                    cursor = next_cursor;
                }
                out
            }
            CompiledBackend::DfaUtf8(re) => re
                .captures_iter(haystack)
                .map(|caps| {
                    let full = caps
                        .get(0)
                        .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
                    let mut captures = Vec::with_capacity(self.capture_names.len());
                    for g in 1..=self.capture_names.len() {
                        captures.push(caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())));
                    }
                    RegexMatch { full, captures }
                })
                .collect(),
            CompiledBackend::DfaBytes(re) => re
                .captures_iter(haystack.as_bytes())
                .map(|caps| {
                    let full = caps
                        .get(0)
                        .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
                    let mut captures = Vec::with_capacity(self.capture_names.len());
                    for g in 1..=self.capture_names.len() {
                        captures.push(caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())));
                    }
                    RegexMatch { full, captures }
                })
                .collect(),
            CompiledBackend::Backtrack(bt) => {
                let (units, offsets) = bt.encode_haystack(haystack);
                let mut out = Vec::new();
                let mut u_cursor = 0_usize;
                while let Some((su, eu, m)) = bt.find_from_unit(&units, &offsets, u_cursor) {
                    out.push(m);
                    if eu == su {
                        if eu >= units.len() {
                            break;
                        }
                        u_cursor = eu.saturating_add(1);
                    } else {
                        u_cursor = eu;
                    }
                }
                out
            }
        }
    }

    /// Replaces the first match in `haystack` with `replacement` (`sub` semantics).
    ///
    /// # Arguments
    /// * `haystack` - Input string.
    /// * `replacement` - Replacement template (`\1`..`\9`, plus `\U`/`\L`/`\E`/`\u`/`\l` under `PerlCompatible`).
    ///
    /// # Returns
    /// Substituted `String`.
    #[must_use]
    pub fn replace_first(&self, haystack: &str, replacement: &str) -> String {
        let Some(m) = self.find_first(haystack) else {
            return haystack.to_owned();
        };
        let mut out = String::with_capacity(haystack.len().saturating_add(replacement.len()));
        push_byte_range(&mut out, haystack, 0, m.full.start);
        out.push_str(&expand_replacement(haystack, &m, replacement, self.mode));
        push_byte_range(&mut out, haystack, m.full.end, haystack.len());
        out
    }

    /// Replaces all non-overlapping matches in `haystack` with `replacement` (`gsub` semantics).
    ///
    /// # Arguments
    /// * `haystack` - Input string.
    /// * `replacement` - Replacement template.
    ///
    /// # Returns
    /// Globally substituted `String`.
    #[must_use]
    pub fn replace_all(&self, haystack: &str, replacement: &str) -> String {
        let matches = self.find_all(haystack);
        if matches.is_empty() {
            return haystack.to_owned();
        }
        let mut out = String::with_capacity(haystack.len().saturating_add(replacement.len()));
        let mut last_end = 0_usize;
        for m in &matches {
            push_byte_range(&mut out, haystack, last_end, m.full.start);
            out.push_str(&expand_replacement(haystack, m, replacement, self.mode));
            last_end = m.full.end;
        }
        push_byte_range(&mut out, haystack, last_end, haystack.len());
        out
    }

    /// Splits `haystack` according to R 4.6 `strsplit` rules.
    ///
    /// - Empty `haystack` (`""`) always produces an empty `Vec<String>` (`character(0)`).
    /// - Empty `pattern` (`""`) splits into individual UTF-8 characters (`!use_bytes`) or single bytes (`use_bytes`).
    /// - Zero-length matches at byte `0` or at `haystack.len()` do not emit empty leading/trailing tokens,
    ///   and trailing delimiters at `haystack.len()` do not append a trailing `""` (matching R 4.6 `strsplit("a,b,", ",") == c("a", "b")`).
    ///
    /// # Arguments
    /// * `haystack` - Non-`NA` string to split.
    ///
    /// # Returns
    /// Split pieces `Vec<String>`.
    #[must_use]
    pub fn split(&self, haystack: &str) -> Vec<String> {
        if haystack.is_empty() {
            return Vec::new();
        }
        if self.pattern.is_empty() {
            if self.flags.use_bytes {
                return haystack
                    .as_bytes()
                    .iter()
                    .map(|&b| String::from_utf8_lossy(&[b]).into_owned())
                    .collect();
            }
            return haystack.chars().map(|c| c.to_string()).collect();
        }

        let matches = self.find_all(haystack);
        if matches.is_empty() {
            return vec![haystack.to_owned()];
        }

        let mut parts = Vec::new();
        let mut last_end = 0_usize;
        for m in matches {
            // R `strsplit` skips zero-length delimiter hits at the start/end or right at `last_end`
            if m.full.is_empty() && (m.full.start == last_end || m.full.start == haystack.len()) {
                continue;
            }
            let mut seg = String::new();
            push_byte_range(&mut seg, haystack, last_end, m.full.start);
            parts.push(seg);
            last_end = m.full.end;
            if last_end == haystack.len() {
                break;
            }
        }
        if last_end < haystack.len() {
            let mut tail = String::new();
            push_byte_range(&mut tail, haystack, last_end, haystack.len());
            parts.push(tail);
        }
        parts
    }
}

/// Appends `haystack[start..end]` to `out` (losslessly on UTF-8 boundaries, lossily if `useBytes` split a codepoint).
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

/// Literal substring finder supporting exact, ASCII case-insensitive (`use_bytes`), and Unicode
/// case-folded (`!use_bytes`) search starting at byte offset `from_byte`.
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

// ============================================================================
// `sub` / `gsub` Replacement Expansion (`\1`..`\9`, `\U`, `\L`, `\E`, `\u`, `\l`)
// ============================================================================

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

/// Appends `text` into `out`, applying any pending single-char `\u`/`\l` modifier followed by `case_state`.
///
/// # Arguments
/// * `out` - Destination string buffer.
/// * `text` - Literal or captured substring to append.
/// * `case_state` - Active multi-character [`CaseTransform`].
/// * `one_shot_upper` - Pending single-character modifier (`Some(true)` for `\u`, `Some(false)` for `\l`).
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
            // Empty capture group did not consume the single-char `\u`/`\l` modifier!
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
/// - In `RegexEngineMode::PerlCompatible`: additionally interprets `\U` (uppercase until `\E`),
///   `\L` (lowercase until `\E`), `\u` (uppercase next char), `\l` (lowercase next char), and `\E`.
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
            'U' if is_perl => {
                case_state = CaseTransform::UpperAll;
            }
            'L' if is_perl => {
                case_state = CaseTransform::LowerAll;
            }
            'E' if is_perl => {
                case_state = CaseTransform::Unchanged;
                one_shot_upper = None;
            }
            'u' if is_perl => {
                one_shot_upper = Some(true);
            }
            'l' if is_perl => {
                one_shot_upper = Some(false);
            }
            other => {
                let mut buf = [0_u8; 4];
                let s = other.encode_utf8(&mut buf);
                push_case_transformed(&mut out, s, case_state, &mut one_shot_upper);
            }
        }
    }

    out
}

// ============================================================================
// Deterministic LRU Compiled-Pattern Cache (`RegexCache`)
// ============================================================================

/// Lookup key for [`RegexCache`] (`invert` is intentionally excluded because the underlying
/// compiled automaton is identical and per-call `flags.invert` is checked by callers or refreshed).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RegexCacheKey {
    /// Raw pattern string.
    pattern: String,
    /// Engine mode.
    mode: RegexEngineMode,
    ///Compilation flags (`invert` normalized to `flags.invert` so `CompiledPattern::flags()` stays exact).
    flags: RegexMatchFlags,
}

/// Bounded Least-Recently-Used (`LRU`) cache of [`CompiledPattern`] automata attached to [`crate::RtHeap`]
/// and `rook_eval::vm::Vm`.
#[derive(Debug, Clone)]
pub struct RegexCache {
    /// Maximum number of retained compiled patterns (`0` disables retention).
    capacity: usize,
    /// Entries ordered from Least-Recently-Used (`0`) to Most-Recently-Used (`len - 1`).
    entries: Vec<(RegexCacheKey, Rc<CompiledPattern>)>,
    /// Cumulative cache hit counter.
    hits: u64,
    /// Cumulative cache miss (compilation) counter.
    misses: u64,
}

impl Default for RegexCache {
    /// Creates a [`RegexCache`] with [`DEFAULT_REGEX_CACHE_CAPACITY`] (`64`).
    ///
    /// # Returns
    /// Empty [`RegexCache`].
    fn default() -> Self {
        Self::with_capacity(DEFAULT_REGEX_CACHE_CAPACITY)
    }
}

impl RegexCache {
    /// Creates a [`RegexCache`] with an explicit maximum `capacity`.
    ///
    /// # Arguments
    /// * `capacity` - Maximum number of cached [`CompiledPattern`] entries (`0` disables caching).
    ///
    /// # Returns
    /// Empty [`RegexCache`].
    #[must_use]
    pub const fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity,
            entries: Vec::new(),
            hits: 0,
            misses: 0,
        }
    }

    /// Returns the configured maximum capacity of this cache.
    ///
    /// # Returns
    /// Maximum entry count.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the number of currently cached compiled patterns.
    ///
    /// # Returns
    /// Active cache entry count.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no patterns are currently cached.
    ///
    /// # Returns
    /// `true` iff `self.len() == 0`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the cumulative number of cache hits.
    ///
    /// # Returns
    /// Hit count.
    #[must_use]
    pub const fn hits(&self) -> u64 {
        self.hits
    }

    /// Returns the cumulative number of cache misses (pattern compilations attempted).
    ///
    /// # Returns
    /// Miss count.
    #[must_use]
    pub const fn misses(&self) -> u64 {
        self.misses
    }

    /// Clears all cached patterns while preserving hit/miss counters and capacity.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Looks up `(pattern, mode, flags)` in the LRU cache, promoting on hit or compiling and
    /// inserting (evicting the least-recently-used entry when at capacity) on miss.
    ///
    /// # Arguments
    /// * `pattern` - Pattern string.
    /// * `mode` - [`RegexEngineMode`].
    /// * `flags` - [`RegexMatchFlags`].
    ///
    /// # Returns
    /// Reference-counted [`CompiledPattern`].
    ///
    /// # Errors
    /// Propagates [`RookError::RegexPatternInvalid`] without inserting into the cache on compilation failure.
    pub fn get_or_compile(
        &mut self,
        pattern: &str,
        mode: RegexEngineMode,
        flags: RegexMatchFlags,
    ) -> RookResult<Rc<CompiledPattern>> {
        if let Some(pos) = self
            .entries
            .iter()
            .rposition(|(k, _)| k.mode == mode && k.flags == flags && k.pattern == pattern)
        {
            self.hits = self.hits.saturating_add(1);
            let item = self.entries.remove(pos);
            let rc = Rc::clone(&item.1);
            self.entries.push(item);
            return Ok(rc);
        }

        self.misses = self.misses.saturating_add(1);
        let compiled = Rc::new(CompiledPattern::compile(pattern, mode, flags)?);
        if self.capacity > 0 {
            if self.entries.len() >= self.capacity {
                let _ = self.entries.remove(0);
            }
            let key = RegexCacheKey {
                pattern: pattern.to_owned(),
                mode,
                flags,
            };
            self.entries.push((key, Rc::clone(&compiled)));
        }
        Ok(compiled)
    }
}
