// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hybrid DFA/backtracker selector (`CompiledPattern`) and bounded LRU [`RegexCache`].

use super::{
    BacktrackingRegex, ByteSpan, DEFAULT_REGEX_CACHE_CAPACITY, RegexEngineMode, RegexMatch,
    RegexMatchFlags, expand_replacement, find_fixed_at, push_byte_range,
};
use regex::RegexBuilder;
use regex::bytes::RegexBuilder as BytesRegexBuilder;
use rook_error::{RookError, RookResult};
use std::rc::Rc;

/// Collects all non-overlapping literal matches for `FixedLiteral` mode (`gregexpr` semantics).
///
/// # Arguments
/// * `haystack` - Input string.
/// * `needle` - Literal search pattern.
/// * `ignore_case` - Case-insensitive matching flag.
/// * `use_bytes` - Byte-mode flag.
///
/// # Returns
/// Ordered `Vec<RegexMatch>` of literal occurrences.
fn find_all_fixed(
    haystack: &str,
    needle: &str,
    ignore_case: bool,
    use_bytes: bool,
) -> Vec<RegexMatch> {
    if needle.is_empty() {
        if haystack.is_empty() {
            return Vec::new();
        }
        let positions: Vec<usize> = if use_bytes {
            (0..haystack.len()).collect()
        } else {
            haystack.char_indices().map(|(b, _)| b).collect()
        };
        return positions
            .into_iter()
            .map(|b| RegexMatch {
                full: ByteSpan::new(b, b),
                captures: Vec::new(),
            })
            .collect();
    }
    let mut out = Vec::new();
    let mut cursor = 0_usize;
    while let Some(span) = find_fixed_at(haystack, needle, cursor, ignore_case, use_bytes) {
        let next_cursor = span.end.max(cursor.saturating_add(1));
        out.push(RegexMatch {
            full: span,
            captures: Vec::new(),
        });
        cursor = next_cursor;
    }
    out
}

/// Mutable accumulator used during pattern pre-scanning.
#[derive(Default)]
struct PrescanState {
    /// Whether `\1`..`\9` backreferences or lookarounds require `BacktrackingRegex`.
    needs_bt: bool,
    /// Largest referenced backreference group number (`0` when none).
    max_backref: usize,
    /// Capture group names (`""` for unnamed groups).
    capture_names: Vec<String>,
    /// Whether at least one named capture group was encountered.
    has_named: bool,
}

impl PrescanState {
    /// Processes `'('` during pattern pre-scanning, validating PCRE extensions and recording groups.
    ///
    /// # Arguments
    /// * `chars` - Full pattern character slice.
    /// * `idx` - Mutable cursor positioned immediately after `'('`.
    /// * `pattern` - Raw pattern string for diagnostics.
    /// * `mode` - Active [`RegexEngineMode`].
    ///
    /// # Returns
    /// `Ok(())` when the group header is valid for `mode`.
    ///
    /// # Errors
    /// Returns [`RookError::RegexPatternInvalid`] if `PosixExtended` uses `(?...)` or group name is bad.
    fn prescan_open_paren(
        &mut self,
        chars: &[char],
        idx: &mut usize,
        pattern: &str,
        mode: RegexEngineMode,
    ) -> RookResult<()> {
        if chars.get(*idx) == Some(&'?') {
            if mode == RegexEngineMode::PosixExtended {
                return Err(RookError::RegexPatternInvalid {
                    engine: mode.engine_label(),
                    pattern: pattern.to_owned(),
                    reason: "'(?...' group syntax requires perl = TRUE".to_owned(),
                });
            }
            *idx = idx.saturating_add(1);
            match chars.get(*idx).copied() {
                Some('=' | '!') => {
                    *idx = idx.saturating_add(1);
                    self.needs_bt = true;
                }
                Some('<') => {
                    *idx = idx.saturating_add(1);
                    if matches!(chars.get(*idx), Some('=' | '!')) {
                        *idx = idx.saturating_add(1);
                        self.needs_bt = true;
                    } else {
                        let name = read_group_name_slice(chars, idx, pattern, mode)?;
                        self.has_named = true;
                        self.capture_names.push(name);
                    }
                }
                Some('P') if chars.get(idx.saturating_add(1)) == Some(&'<') => {
                    *idx = idx.saturating_add(2);
                    let name = read_group_name_slice(chars, idx, pattern, mode)?;
                    self.has_named = true;
                    self.capture_names.push(name);
                }
                _ => {}
            }
        } else {
            self.capture_names.push(String::new());
        }
        Ok(())
    }
}

/// Advances `idx` across a single item inside `[...]` during pattern pre-scanning.
///
/// # Arguments
/// * `chars` - Full pattern character slice.
/// * `idx` - Mutable cursor positioned immediately after `ch`.
/// * `ch` - Consumed character inside `[...]`.
/// * `in_brackets` - Cleared when an unescaped non-initial `']'` closes the bracket class.
/// * `bracket_first` - Tracks whether `ch` was the first token inside `[...]` / `[^...]`.
fn skip_bracket_item_in_prescan(
    chars: &[char],
    idx: &mut usize,
    ch: char,
    in_brackets: &mut bool,
    bracket_first: &mut bool,
) {
    if ch == '\\' {
        *idx = idx.saturating_add(1);
    } else if ch == '[' && chars.get(*idx) == Some(&':') {
        *idx = idx.saturating_add(1);
        while let Some(&bc) = chars.get(*idx) {
            *idx = idx.saturating_add(1);
            if bc == ':' && chars.get(*idx) == Some(&']') {
                *idx = idx.saturating_add(1);
                break;
            }
        }
    } else if ch == ']' && !*bracket_first {
        *in_brackets = false;
    }
    *bracket_first = false;
}

/// Pre-scans `pattern` to extract capture group names and detect backtracking features.
///
/// # Arguments
/// * `pattern` - Raw pattern string.
/// * `mode` - Engine mode (`PosixExtended` or `PerlCompatible`).
///
/// # Returns
/// `(needs_backtracking, capture_names, has_named_captures)`.
///
/// # Errors
/// Returns [`RookError::RegexPatternInvalid`] on illegal `(?...)` in POSIX mode or OOB backrefs.
fn prescan_regex_pattern(
    pattern: &str,
    mode: RegexEngineMode,
) -> RookResult<(bool, Vec<String>, bool)> {
    let chars: Vec<char> = pattern.chars().collect();
    let (mut idx, mut in_brackets, mut bracket_first) = (0_usize, false, false);
    let mut state = PrescanState::default();
    while let Some(&ch) = chars.get(idx) {
        idx = idx.saturating_add(1);
        if in_brackets {
            skip_bracket_item_in_prescan(
                &chars,
                &mut idx,
                ch,
                &mut in_brackets,
                &mut bracket_first,
            );
            continue;
        }
        match ch {
            '\\' => {
                if let Some(&esc) = chars.get(idx) {
                    idx = idx.saturating_add(1);
                    if matches!(esc, '1'..='9') {
                        state.needs_bt = true;
                        let bnum = usize::try_from(u32::from(esc).saturating_sub(u32::from('0')))
                            .unwrap_or(1);
                        state.max_backref = state.max_backref.max(bnum);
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
            '(' => state.prescan_open_paren(&chars, &mut idx, pattern, mode)?,
            _ => {}
        }
    }

    if state.max_backref > state.capture_names.len() {
        return Err(RookError::RegexPatternInvalid {
            engine: mode.engine_label(),
            pattern: pattern.to_owned(),
            reason: format!("invalid backreference \\{}", state.max_backref),
        });
    }
    Ok((state.needs_bt, state.capture_names, state.has_named))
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
/// Returns [`RookError::RegexPatternInvalid`] if the name is empty, invalid, or lacks `'>'`.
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
    /// Literal substring search (`fixed = TRUE`) using `self.pattern` and `self.flags`.
    Fixed,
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

/// Converts a UTF-8 `regex::Captures` hit into a [`RegexMatch`].
///
/// # Arguments
/// * `caps` - Matched UTF-8 capture group record.
/// * `num_groups` - Number of 1-indexed capture groups `K`.
///
/// # Returns
/// Materialized [`RegexMatch`].
fn utf8_caps_to_match(caps: &regex::Captures<'_>, num_groups: usize) -> RegexMatch {
    let full = caps
        .get(0)
        .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
    let captures = (1..=num_groups)
        .map(|g| caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())))
        .collect();
    RegexMatch { full, captures }
}

/// Converts a byte-mode `regex::bytes::Captures` hit into a [`RegexMatch`].
///
/// # Arguments
/// * `caps` - Matched byte-mode capture group record.
/// * `num_groups` - Number of 1-indexed capture groups `K`.
///
/// # Returns
/// Materialized [`RegexMatch`].
fn bytes_caps_to_match(caps: &regex::bytes::Captures<'_>, num_groups: usize) -> RegexMatch {
    let full = caps
        .get(0)
        .map_or(ByteSpan::new(0, 0), |m| ByteSpan::new(m.start(), m.end()));
    let captures = (1..=num_groups)
        .map(|g| caps.get(g).map(|m| ByteSpan::new(m.start(), m.end())))
        .collect();
    RegexMatch { full, captures }
}

/// Immutable compiled pattern ready for zero-recompilation vector loops (`grep*`, `*sub`, `strsplit`).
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
                backend: CompiledBackend::Fixed,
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

    /// Returns the capture group names slice (`""` for unnamed groups).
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
            CompiledBackend::Fixed => find_fixed_at(
                haystack,
                &self.pattern,
                0,
                self.flags.ignore_case,
                self.flags.use_bytes,
            )
            .is_some(),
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
        let ng = self.capture_names.len();
        match &self.backend {
            CompiledBackend::Fixed => find_fixed_at(
                haystack,
                &self.pattern,
                0,
                self.flags.ignore_case,
                self.flags.use_bytes,
            )
            .map(|full| RegexMatch {
                full,
                captures: Vec::new(),
            }),
            CompiledBackend::DfaUtf8(re) => {
                re.captures(haystack).map(|c| utf8_caps_to_match(&c, ng))
            }
            CompiledBackend::DfaBytes(re) => re
                .captures(haystack.as_bytes())
                .map(|c| bytes_caps_to_match(&c, ng)),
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
        let ng = self.capture_names.len();
        match &self.backend {
            CompiledBackend::Fixed => find_all_fixed(
                haystack,
                &self.pattern,
                self.flags.ignore_case,
                self.flags.use_bytes,
            ),
            CompiledBackend::DfaUtf8(re) => re
                .captures_iter(haystack)
                .map(|c| utf8_caps_to_match(&c, ng))
                .collect(),
            CompiledBackend::DfaBytes(re) => re
                .captures_iter(haystack.as_bytes())
                .map(|c| bytes_caps_to_match(&c, ng))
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
    /// * `replacement` - Replacement template (`\1`..`\9`, plus `\U`/`\L`/`\E`/`\u`/`\l` in PCRE).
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
    /// - Empty `pattern` (`""`) splits into individual UTF-8 characters (`!use_bytes`) or single bytes.
    /// - Zero-length matches at `0` or `haystack.len()` and trailing delimiters do not emit empty tokens.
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

/// Lookup key for [`RegexCache`] preserving exact `(pattern, mode, flags)` identity.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RegexCacheKey {
    /// Raw pattern string.
    pattern: String,
    /// Engine mode.
    mode: RegexEngineMode,
    /// Compilation flags (`ignore_case`, `use_bytes`, `invert`).
    flags: RegexMatchFlags,
}

/// Bounded Least-Recently-Used (`LRU`) cache of [`CompiledPattern`] automata.
///
/// Designed for embedding alongside [`rook_rt_core::RtHeap`] inside `rook-eval` VM sessions.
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

    /// Looks up `(pattern, mode, flags)` in the LRU cache, compiling and inserting on miss.
    ///
    /// Promotes hit entries to Most-Recently-Used and evicts the Least-Recently-Used entry when at
    /// capacity.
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
    /// Propagates [`RookError::RegexPatternInvalid`] without inserting into the cache on error.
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
