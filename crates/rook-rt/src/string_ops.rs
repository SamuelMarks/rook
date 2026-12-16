// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 string manipulation, edit-distance, and number/printf formatting kernels.
//!
//! Provides Unicode East Asian display-width tables, Myers (1999) bit-parallel Levenshtein &
//! approximate substring distance, `strtoi`, `chartr`, `strwrap`, `abbreviate`, `prettyNum`,
//! `formatC`, and IEEE-754 `%a`/`%A` + positional `%n$` `sprintf` formatting primitives.

use core::fmt::Write as _;
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};

/// Dimension selector for R's `nchar(x, type = c("chars", "bytes", "width"))`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NcharCountKind {
    /// Count Unicode scalar values (or single-byte Latin-1 characters) (`"chars"`).
    #[default]
    Chars,
    /// Count raw underlying bytes (`"bytes"`).
    Bytes,
    /// Count terminal display columns using Unicode East Asian Width tables (`"width"`).
    Width,
}

impl NcharCountKind {
    /// Parses R's `type` argument in `nchar` supporting unambiguous prefix matching (`"c"`, `"b"`, `"w"`).
    ///
    /// # Arguments
    /// * `label` - Candidate `type` string.
    ///
    /// # Returns
    /// Validated [`NcharCountKind`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid `type` strings.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        if !label.is_empty() {
            if "chars".starts_with(label) {
                return Ok(Self::Chars);
            }
            if "bytes".starts_with(label) {
                return Ok(Self::Bytes);
            }
            if "width".starts_with(label) {
                return Ok(Self::Width);
            }
        }
        Err(RookError::Runtime {
            message: format!(
                "invalid 'type' argument \"{label}\" in nchar (expected \"chars\", \"bytes\", or \"width\")"
            ),
            span: None,
        })
    }
}

/// Computes the terminal display column width (`0`, `1`, or `2`) of a Unicode scalar value
/// using clean-room Unicode East Asian Width (`W` / `F`) and combining-mark (`Mn` / `Me` / `Cf`) ranges.
///
/// # Arguments
/// * `ch` - Input Unicode scalar value.
///
/// # Returns
/// Display column width (`0`, `1`, or `2`).
#[must_use]
pub fn char_display_width(ch: char) -> usize {
    let cp = u32::from(ch);
    if cp < 0x20 || (0x7F..0xA0).contains(&cp) {
        return 0;
    }
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
    ) {
        return 0;
    }
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F680..=0x1F6FF
            | 0x1F900..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

/// Computes the total terminal display width of a `UTF-8` string slice.
///
/// # Arguments
/// * `text` - Input `UTF-8` string.
///
/// # Returns
/// Sum of [`char_display_width`] across all characters in `text`.
#[must_use]
pub fn str_display_width(text: &str) -> usize {
    text.chars()
        .fold(0_usize, |acc, c| acc.saturating_add(char_display_width(c)))
}

/// Truncates `text` at character boundaries so its total display width does not exceed `max_width` (`strtrim`).
///
/// # Arguments
/// * `text` - Input `UTF-8` string.
/// * `max_width` - Maximum allowed display width (`0` produces `""`).
///
/// # Returns
/// Truncated `UTF-8` [`String`].
#[must_use]
pub fn strtrim_to_width(text: &str, max_width: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0_usize;
    for ch in text.chars() {
        let w = char_display_width(ch);
        if used.saturating_add(w) > max_width {
            break;
        }
        out.push(ch);
        used = used.saturating_add(w);
    }
    out
}

/// Expands R `chartr` character range specifications (`"a-z"`, preserving leading/trailing `'-'`).
///
/// # Arguments
/// * `spec` - Pattern string from `old` or `new` in `chartr(old, new, x)`.
///
/// # Returns
/// Expanded sequence of Unicode scalar values.
///
/// # Errors
/// Returns [`RookError::Runtime`] if a decreasing range `c1-c2` with `c1 > c2` is specified.
pub fn expand_chartr_spec(spec: &str) -> RookResult<Vec<char>> {
    let raw: Vec<char> = spec.chars().collect();
    let mut out = Vec::with_capacity(raw.len());
    let mut idx = 0_usize;
    while let Some(&ch) = raw.get(idx) {
        if let (Some(&'-'), Some(&hi)) = (
            raw.get(idx.saturating_add(1)),
            raw.get(idx.saturating_add(2)),
        ) {
            if ch > hi {
                return Err(RookError::Runtime {
                    message: format!("decreasing range specification ('{ch}-{hi}') in chartr"),
                    span: None,
                });
            }
            out.extend((u32::from(ch)..=u32::from(hi)).filter_map(char::from_u32));
            idx = idx.saturating_add(3);
        } else {
            out.push(ch);
            idx = idx.saturating_add(1);
        }
    }
    Ok(out)
}

/// Builds a character translation lookup table for `chartr(old, new, x)`.
///
/// # Arguments
/// * `old_spec` - `old` character specification (supporting `a-z` ranges).
/// * `new_spec` - `new` character specification (supporting `a-z` ranges).
///
/// # Returns
/// `BTreeMap<char, char>` mapping each `old` character to its `new` replacement.
///
/// # Errors
/// Returns [`RookError::Runtime`] if a range is decreasing or expanded `old` is longer than expanded `new`.
pub fn build_chartr_map(old_spec: &str, new_spec: &str) -> RookResult<BTreeMap<char, char>> {
    let old_chars = expand_chartr_spec(old_spec)?;
    let new_chars = expand_chartr_spec(new_spec)?;
    if old_chars.len() > new_chars.len() {
        return Err(RookError::Runtime {
            message: "'old' is longer than 'new' in chartr".to_owned(),
            span: None,
        });
    }
    let mut map = BTreeMap::new();
    for (o, n) in old_chars.into_iter().zip(new_chars) {
        map.insert(o, n);
    }
    Ok(map)
}

/// Applies a pre-built `chartr` character map to `text`.
///
/// # Arguments
/// * `text` - Input `UTF-8` string.
/// * `map` - Translation map produced by [`build_chartr_map`].
///
/// # Returns
/// Translated [`String`].
#[must_use]
pub fn apply_chartr(text: &str, map: &BTreeMap<char, char>) -> String {
    text.chars()
        .map(|c| map.get(&c).copied().unwrap_or(c))
        .collect()
}

/// Wraps a single string `text` into display-width-bounded lines (`strwrap`).
///
/// Paragraphs separated by blank lines (`\n\s*\n`) are preserved with an empty line between them.
///
/// # Arguments
/// * `text` - Input paragraph string.
/// * `target_width` - Target maximum column width (`>= 1`).
/// * `indent` - Leading spaces added to the first line of each paragraph.
/// * `exdent` - Leading spaces added to continuation lines of each paragraph.
/// * `prefix` - Prefix prepended to continuation lines.
/// * `initial` - Prefix prepended to the first line of the string.
///
/// # Returns
/// Ordered vector of wrapped lines.
#[must_use]
pub fn strwrap_element(
    text: &str,
    target_width: usize,
    indent: usize,
    exdent: usize,
    prefix: &str,
    initial: &str,
) -> Vec<String> {
    let eff_width = target_width.max(1);
    let mut paragraphs: Vec<Vec<&str>> = Vec::new();
    let mut current_para: Vec<&str> = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !current_para.is_empty() {
                paragraphs.push(core::mem::take(&mut current_para));
            }
        } else {
            current_para.extend(trimmed.split_whitespace());
        }
    }
    if !current_para.is_empty() {
        paragraphs.push(current_para);
    }
    if paragraphs.is_empty() {
        let mut empty_line = String::from(initial);
        empty_line.push_str(&" ".repeat(indent));
        return vec![empty_line.trim_end().to_owned()];
    }

    let mut lines: Vec<String> = Vec::new();
    for (p_idx, words) in paragraphs.into_iter().enumerate() {
        if p_idx > 0 {
            lines.push(String::new());
        }
        let first_lead = if p_idx == 0 {
            format!("{initial}{}", " ".repeat(indent))
        } else {
            format!("{prefix}{}", " ".repeat(indent))
        };
        let cont_lead = format!("{prefix}{}", " ".repeat(exdent));

        let mut cur_line = first_lead;
        let mut cur_width = str_display_width(&cur_line);
        let mut has_word_on_line = false;

        for word in words {
            let w_width = str_display_width(word);
            if !has_word_on_line {
                cur_line.push_str(word);
                cur_width = cur_width.saturating_add(w_width);
                has_word_on_line = true;
            } else if cur_width.saturating_add(1).saturating_add(w_width) <= eff_width {
                cur_line.push(' ');
                cur_line.push_str(word);
                cur_width = cur_width.saturating_add(1).saturating_add(w_width);
            } else {
                let finished = core::mem::replace(&mut cur_line, cont_lead.clone());
                lines.push(finished);
                cur_line.push_str(word);
                cur_width = str_display_width(&cont_lead).saturating_add(w_width);
            }
        }
        lines.push(cur_line);
    }
    lines
}

/// Abbreviates a slice of optional strings (`abbreviate`) to at least `minlength` characters while
/// preserving distinctness among non-identical inputs when `!strict`.
///
/// # Arguments
/// * `inputs` - Slice of optional strings (`None` = `NA_character_`).
/// * `minlength` - Target minimum abbreviation length.
/// * `dot` - Append `'.'` when an element was shortened.
/// * `strict` - Enforce strict `<= minlength` truncation even if duplicates arise.
/// * `both_sides` - Alternate removals from both ends (`method = "both.sides"`) instead of right-to-left (`"left.kept"`).
///
/// # Returns
/// Abbreviated optional strings matching `inputs.len()`.
#[must_use]
pub fn abbreviate_strings(
    inputs: &[Option<String>],
    minlength: usize,
    dot: bool,
    strict: bool,
    both_sides: bool,
) -> Vec<Option<String>> {
    if minlength == 0 {
        return inputs
            .iter()
            .map(|opt| opt.as_ref().map(|_| String::new()))
            .collect();
    }

    // Group distinct non-NA trimmed strings so identical inputs receive identical abbreviations
    // while distinct inputs avoid colliding when `!strict`.
    let mut distinct_order: Vec<String> = Vec::new();
    let mut seen_set: BTreeSet<String> = BTreeSet::new();
    for s in inputs.iter().flatten() {
        let collapsed = collapse_internal_spaces(s);
        if seen_set.insert(collapsed.clone()) {
            distinct_order.push(collapsed);
        }
    }

    let mut assigned: BTreeMap<String, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();

    for orig in distinct_order {
        let orig_chars: Vec<char> = orig.chars().collect();
        if orig_chars.len() <= minlength {
            let _ = taken.insert(orig.clone());
            assigned.insert(orig.clone(), orig);
            continue;
        }
        let chosen;
        let mut target = minlength;
        loop {
            let cand = shorten_single_word(&orig_chars, target, both_sides);
            if strict || !taken.contains(&cand) || target >= orig_chars.len() {
                chosen = cand;
                break;
            }
            target = target.saturating_add(1);
        }
        let _ = taken.insert(chosen.clone());
        assigned.insert(orig, chosen);
    }

    inputs
        .iter()
        .map(|opt| {
            opt.as_ref().map(|raw| {
                let key = collapse_internal_spaces(raw);
                let mut abbr = assigned.get(&key).cloned().unwrap_or(key);
                if dot && abbr.chars().count() < raw.trim().chars().count() {
                    abbr.push('.');
                }
                abbr
            })
        })
        .collect()
}

/// Trims outer whitespace and collapses consecutive internal spaces into single `' '` characters.
///
/// # Arguments
/// * `raw` - Raw string slice.
///
/// # Returns
/// Normalized whitespace-collapsed string.
fn collapse_internal_spaces(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Shortens `chars` down toward `target_len` by removing spaces, non-initial lowercase vowels,
/// non-initial consonants, and finally trailing characters.
///
/// # Arguments
/// * `chars` - Original character vector.
/// * `target_len` - Desired character count (`>= 1`).
/// * `both_sides` - Remove from alternating interior positions when `true`, or right-to-left when `false`.
///
/// # Returns
/// Shortened [`String`].
fn shorten_single_word(chars: &[char], target_len: usize, both_sides: bool) -> String {
    let mut keep: Vec<bool> = vec![true; chars.len()];
    let mut current_len = chars.len();
    let is_word_start = |pos: usize| -> bool {
        chars
            .get(pos.saturating_sub(1))
            .is_some_and(|c| c.is_whitespace())
    };

    // Tier 0: drop whitespace characters
    // Tier 1: drop non-word-initial lowercase ASCII vowels
    // Tier 2: drop non-word-initial uppercase ASCII vowels
    // Tier 3: drop non-word-initial lowercase consonants / digits
    // Tier 4: drop any non-first character
    for tier in 0_u8..=4_u8 {
        if current_len <= target_len {
            break;
        }
        let mut candidates: Vec<usize> = (1..chars.len())
            .filter(|&i| {
                let active = keep.get(i).copied().unwrap_or(false);
                if !active {
                    return false;
                }
                let ch = chars.get(i).copied().unwrap_or(' ');
                match tier {
                    0 => ch.is_whitespace(),
                    1 => !is_word_start(i) && matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u'),
                    2 => !is_word_start(i) && matches!(ch, 'A' | 'E' | 'I' | 'O' | 'U'),
                    3 => !is_word_start(i),
                    _ => true,
                }
            })
            .collect();

        if both_sides {
            let mut interleaved = Vec::with_capacity(candidates.len());
            let mut lo = 0_usize;
            let mut hi = candidates.len();
            let mut take_hi = true;
            while lo < hi {
                if take_hi {
                    hi = hi.saturating_sub(1);
                    let _ = candidates.get(hi).map(|&v| interleaved.push(v));
                } else {
                    let _ = candidates.get(lo).map(|&v| interleaved.push(v));
                    lo = lo.saturating_add(1);
                }
                take_hi = !take_hi;
            }
            candidates = interleaved;
        } else {
            candidates.reverse();
        }

        for pos in candidates {
            if current_len <= target_len {
                break;
            }
            let _ = keep.get_mut(pos).map(|slot| *slot = false);
            current_len = current_len.saturating_sub(1);
        }
    }

    chars
        .iter()
        .zip(keep)
        .filter_map(|(&c, k)| k.then_some(c))
        .collect()
}

/// Operation cost weights for generalized Levenshtein / approximate string distance (`adist`, `agrep`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditCosts {
    /// Cost of inserting one character into the pattern/source (`>= 0`).
    pub insertion: usize,
    /// Cost of deleting one character from the pattern/source (`>= 0`).
    pub deletion: usize,
    /// Cost of substituting one mismatched character (`>= 0`).
    pub substitution: usize,
}

impl Default for EditCosts {
    /// Standard unit Levenshtein costs (`insertion = 1, deletion = 1, substitution = 1`).
    ///
    /// # Returns
    /// Unit [`EditCosts`].
    fn default() -> Self {
        Self {
            insertion: 1,
            deletion: 1,
            substitution: 1,
        }
    }
}

impl EditCosts {
    /// Returns `true` when all three edit operations have unit cost (`1, 1, 1`), enabling the
    /// Myers (1999) bit-parallel $O(\lceil m / 64 \rceil \cdot n)$ fast path.
    ///
    /// # Returns
    /// `true` iff `insertion == 1 && deletion == 1 && substitution == 1`.
    #[must_use]
    pub const fn is_unit(self) -> bool {
        self.insertion == 1 && self.deletion == 1 && self.substitution == 1
    }
}

/// Detailed edit-operation breakdown returned when `adist(..., counts = TRUE)` is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetailedEditResult {
    /// Minimum weighted edit distance.
    pub distance: usize,
    /// Number of insertions along the optimal alignment.
    pub insertions: usize,
    /// Number of deletions along the optimal alignment.
    pub deletions: usize,
    /// Number of substitutions along the optimal alignment.
    pub substitutions: usize,
    /// 1-based inclusive start offset in `target` (`1` for full-string `partial = FALSE`).
    pub first_1based: i32,
    /// 1-based inclusive end offset in `target` (`len(target)` for full-string `partial = FALSE`).
    pub last_1based: i32,
}

/// Normalizes a string into `u32` comparison units (Unicode scalar values or raw bytes, optionally case-folded).
///
/// # Arguments
/// * `bytes` - Raw string byte slice.
/// * `use_bytes` - Compare individual raw bytes (`true`) vs decoded `UTF-8` characters (`false`).
/// * `ignore_case` - Fold uppercase characters to lowercase before comparison.
///
/// # Returns
/// Vector of `u32` symbol codes.
#[must_use]
pub fn extract_comparison_units(bytes: &[u8], use_bytes: bool, ignore_case: bool) -> Vec<u32> {
    if use_bytes {
        bytes
            .iter()
            .map(|&b| {
                let folded = if ignore_case {
                    b.to_ascii_lowercase()
                } else {
                    b
                };
                u32::from(folded)
            })
            .collect()
    } else {
        let s = String::from_utf8_lossy(bytes);
        if ignore_case {
            s.chars()
                .flat_map(char::to_lowercase)
                .map(u32::from)
                .collect()
        } else {
            s.chars().map(u32::from).collect()
        }
    }
}

/// Computes unit-cost Levenshtein (`partial == false`) or Seller's substring (`partial == true`)
/// edit distance using **Myers (1999) bit-parallel word-vector simulation** ($O(\lceil m / 64 \rceil \cdot n)$).
///
/// # Arguments
/// * `pattern` - Pattern symbol sequence of length $m$.
/// * `text` - Target symbol sequence of length $n$.
/// * `partial` - `false` for global Levenshtein distance; `true` for minimum substring edit distance (`agrep` / `adist(partial = TRUE)`).
///
/// # Returns
/// Exact minimum unit edit distance.
#[must_use]
pub fn myers_bit_parallel_distance(pattern: &[u32], text: &[u32], partial: bool) -> usize {
    let m = pattern.len();
    if m == 0 {
        return if partial { 0 } else { text.len() };
    }
    if text.is_empty() {
        return m;
    }
    if m <= 64 {
        return myers_single_word(pattern, text, partial);
    }
    myers_multi_word(pattern, text, partial)
}

/// Single-word (`1 <= m <= 64`) Myers (1999) bit-parallel edit distance kernel.
///
/// # Arguments
/// * `pattern` - Pattern slice (`1 <= pattern.len() <= 64`).
/// * `text` - Non-empty target slice.
/// * `partial` - `true` for free-start/free-end substring matching, `false` for full alignment.
///
/// # Returns
/// Exact edit distance.
fn myers_single_word(pattern: &[u32], text: &[u32], partial: bool) -> usize {
    let m = pattern.len();
    let mut peq: BTreeMap<u32, u64> = BTreeMap::new();
    for (i, &sym) in pattern.iter().enumerate() {
        let shift = u32::try_from(i).unwrap_or(0);
        let entry = peq.entry(sym).or_insert(0_u64);
        *entry |= 1_u64 << shift;
    }

    let top_bit = 1_u64 << u32::try_from(m.saturating_sub(1)).unwrap_or(0);
    let mut pos_vert: u64 = !0_u64;
    let mut neg_vert: u64 = 0_u64;
    let mut score = m;
    let mut min_score = m;

    for &t_sym in text {
        let eq = peq.get(&t_sym).copied().unwrap_or(0_u64);
        let xv = eq | neg_vert;
        let xh = (((eq & pos_vert).wrapping_add(pos_vert)) ^ pos_vert) | eq;

        let mut pos_horiz = neg_vert | !(xh | pos_vert);
        let mut neg_horiz = pos_vert & xh;

        if (pos_horiz & top_bit) != 0 {
            score = score.saturating_add(1);
        } else if (neg_horiz & top_bit) != 0 {
            score = score.saturating_sub(1);
        }

        pos_horiz = (pos_horiz << 1_u32) | u64::from(!partial);
        neg_horiz <<= 1_u32;

        pos_vert = neg_horiz | !(xv | pos_horiz);
        neg_vert = pos_horiz & xv;

        if partial && score < min_score {
            min_score = score;
        }
    }

    if partial { min_score } else { score }
}

/// Multi-word (`m > 64`) block-carries Myers (1999) bit-parallel edit distance kernel.
///
/// # Arguments
/// * `pattern` - Pattern slice (`pattern.len() > 64`).
/// * `text` - Non-empty target slice.
/// * `partial` - `true` for substring matching, `false` for global Levenshtein distance.
///
/// # Returns
/// Exact edit distance.
fn myers_multi_word(pattern: &[u32], text: &[u32], partial: bool) -> usize {
    let m = pattern.len();
    let num_blocks = m.saturating_add(63) >> 6_usize;
    let mut peq: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for (i, &sym) in pattern.iter().enumerate() {
        let blk = i >> 6_usize;
        let bit = u32::try_from(i & 63_usize).unwrap_or(0);
        let vec_entry = peq.entry(sym).or_insert_with(|| vec![0_u64; num_blocks]);
        let _ = vec_entry.get_mut(blk).map(|w| *w |= 1_u64 << bit);
    }

    let mut pos_vert = vec![!0_u64; num_blocks];
    let mut neg_vert = vec![0_u64; num_blocks];
    let last_blk = num_blocks.saturating_sub(1);
    let rem_bits = m.saturating_sub(last_blk << 6_usize);
    let top_bit = 1_u64 << u32::try_from(rem_bits.saturating_sub(1)).unwrap_or(0);

    let mut score = m;
    let mut min_score = m;

    for &t_sym in text {
        let eq_blocks = peq.get(&t_sym);
        let mut pos_carry = u64::from(!partial);
        let mut neg_carry = 0_u64;

        for blk in 0..num_blocks {
            let eq = eq_blocks.and_then(|v| v.get(blk).copied()).unwrap_or(0_u64);
            let p_word = pos_vert.get(blk).copied().unwrap_or(!0_u64);
            let m_word = neg_vert.get(blk).copied().unwrap_or(0_u64);

            let xv = eq | m_word;
            let eq_and_pv = eq & p_word;
            let (sum1, c1) = eq_and_pv.overflowing_add(p_word);
            let (sum2, c2) = sum1.overflowing_add(neg_carry);
            let _ = (c1, c2);
            let xh = (sum2 ^ p_word) | eq;

            let pos_raw = m_word | !(xh | p_word);
            let neg_raw = p_word & xh;

            let carry_pos_next = if blk == last_blk {
                u64::from((pos_raw & top_bit) != 0)
            } else {
                pos_raw >> 63_u32
            };
            let carry_neg_next = if blk == last_blk {
                u64::from((neg_raw & top_bit) != 0)
            } else {
                neg_raw >> 63_u32
            };

            let pos_horiz = (pos_raw << 1_u32) | pos_carry;
            let neg_horiz = (neg_raw << 1_u32) | neg_carry;

            pos_carry = carry_pos_next;
            neg_carry = carry_neg_next;

            let _ = pos_vert
                .get_mut(blk)
                .map(|w| *w = neg_horiz | !(xv | pos_horiz));
            let _ = neg_vert.get_mut(blk).map(|w| *w = pos_horiz & xv);
        }

        if pos_carry != 0 {
            score = score.saturating_add(1);
        } else if neg_carry != 0 {
            score = score.saturating_sub(1);
        }

        if partial && score < min_score {
            min_score = score;
        }
    }

    if partial { min_score } else { score }
}

/// Computes weighted edit distance AND exact `(insertions, deletions, substitutions, first, last)`
/// alignment counts (`adist(..., costs = ..., counts = TRUE)`).
///
/// Note: in R's `adist(x, y)`, `x` is transformed into `y`:
/// - inserting a symbol from `y` costs `costs.insertion`
/// - deleting a symbol from `x` costs `costs.deletion`
/// - substituting a symbol of `x` with one of `y` costs `costs.substitution`
///
/// # Arguments
/// * `source` - Source (`x` / `pattern`) symbol slice.
/// * `target` - Target (`y` / `text`) symbol slice.
/// * `costs` - [`EditCosts`] weights.
/// * `partial` - `true` for free-boundary substring alignment, `false` for global alignment.
///
/// # Returns
/// [`DetailedEditResult`] containing optimal distance, operation counts, and 1-based target span.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn weighted_edit_distance_with_counts(
    source: &[u32],
    target: &[u32],
    costs: EditCosts,
    partial: bool,
) -> DetailedEditResult {
    let m = source.len();
    let n = target.len();
    let cols = n.saturating_add(1);

    // Cell tuple: `(cost, ins, del, sub, start_col_0based)`
    let mut dp: Vec<(usize, usize, usize, usize, usize)> =
        vec![(0, 0, 0, 0, 0); m.saturating_add(1).saturating_mul(cols)];

    for j in 0..=n {
        let cell = if partial {
            (0, 0, 0, 0, j)
        } else {
            (j.saturating_mul(costs.insertion), j, 0, 0, 0)
        };
        let _ = dp.get_mut(j).map(|slot| *slot = cell);
    }

    for i in 1..=m {
        let row_off = i.saturating_mul(cols);
        let prev_off = i.saturating_sub(1).saturating_mul(cols);
        let _ = dp
            .get_mut(row_off)
            .map(|slot| *slot = (i.saturating_mul(costs.deletion), 0, i, 0, 0));
        let s_sym = source.get(i.saturating_sub(1)).copied().unwrap_or(0);

        for j in 1..=n {
            let t_sym = target.get(j.saturating_sub(1)).copied().unwrap_or(0);
            let diag = dp
                .get(prev_off.saturating_add(j.saturating_sub(1)))
                .copied()
                .unwrap_or((0, 0, 0, 0, 0));
            let up = dp
                .get(prev_off.saturating_add(j))
                .copied()
                .unwrap_or((0, 0, 0, 0, 0));
            let left = dp
                .get(row_off.saturating_add(j.saturating_sub(1)))
                .copied()
                .unwrap_or((0, 0, 0, 0, 0));

            let cand_diag = if s_sym == t_sym {
                diag
            } else {
                (
                    diag.0.saturating_add(costs.substitution),
                    diag.1,
                    diag.2,
                    diag.3.saturating_add(1),
                    diag.4,
                )
            };
            let cand_del = (
                up.0.saturating_add(costs.deletion),
                up.1,
                up.2.saturating_add(1),
                up.3,
                up.4,
            );
            let cand_ins = (
                left.0.saturating_add(costs.insertion),
                left.1.saturating_add(1),
                left.2,
                left.3,
                left.4,
            );

            let mut best = cand_diag;
            if cand_del.0 < best.0 {
                best = cand_del;
            }
            if cand_ins.0 < best.0 {
                best = cand_ins;
            }
            let _ = dp
                .get_mut(row_off.saturating_add(j))
                .map(|slot| *slot = best);
        }
    }

    let last_row = m.saturating_mul(cols);
    if !partial {
        let cell = dp
            .get(last_row.saturating_add(n))
            .copied()
            .unwrap_or((0, 0, 0, 0, 0));
        return DetailedEditResult {
            distance: cell.0,
            insertions: cell.1,
            deletions: cell.2,
            substitutions: cell.3,
            first_1based: 1,
            last_1based: i32::try_from(n).unwrap_or(0),
        };
    }

    let mut best_j = 0_usize;
    let mut best_cell = dp.get(last_row).copied().unwrap_or((m, 0, m, 0, 0));
    for j in 1..=n {
        let cand = dp
            .get(last_row.saturating_add(j))
            .copied()
            .unwrap_or((m, 0, m, 0, 0));
        if cand.0 < best_cell.0 {
            best_cell = cand;
            best_j = j;
        }
    }
    let first_1 = i32::try_from(best_cell.4.saturating_add(1)).unwrap_or(1);
    let last_1 = i32::try_from(best_j).unwrap_or(0);
    DetailedEditResult {
        distance: best_cell.0,
        insertions: best_cell.1,
        deletions: best_cell.2,
        substitutions: best_cell.3,
        first_1based: first_1,
        last_1based: last_1,
    }
}

/// Parses a single string `raw` into a 32-bit signed integer according to R's `strtoi(x, base)` rules.
///
/// # Arguments
/// * `raw` - Input string slice.
/// * `base` - Validated radix (`0` for C-style `0x`/`0`/decimal auto-detection, or `2..=36`).
///
/// # Returns
/// `Some(i32)` in `-2_147_483_647..=2_147_483_647`, or `None` (`NA_integer_`) on empty/invalid/overflow input.
#[must_use]
pub fn parse_strtoi_scalar(raw: &str, base: u32) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (neg, body) = match trimmed.as_bytes().first().copied() {
        Some(b'-') => (true, trimmed.get(1..).unwrap_or("")),
        Some(b'+') => (false, trimmed.get(1..).unwrap_or("")),
        _ => (false, trimmed),
    };
    if body.is_empty() {
        return None;
    }

    let (eff_base, digits_str) = if base == 0 {
        body.strip_prefix("0x")
            .or_else(|| body.strip_prefix("0X"))
            .map_or_else(
                || {
                    if body.starts_with('0') {
                        (8_u32, body)
                    } else {
                        (10_u32, body)
                    }
                },
                |hex| (16_u32, hex),
            )
    } else if base == 16 {
        let hex = body
            .strip_prefix("0x")
            .or_else(|| body.strip_prefix("0X"))
            .unwrap_or(body);
        (16_u32, hex)
    } else {
        (base, body)
    };

    if digits_str.is_empty() {
        return None;
    }

    let mut acc = 0_i64;
    let radix64 = i64::from(eff_base);
    for ch in digits_str.chars() {
        let d = i64::from(ch.to_digit(eff_base)?);
        acc = acc.saturating_mul(radix64).saturating_add(d);
        if acc > 2_147_483_648_i64 {
            return None;
        }
    }
    let signed = if neg { acc.saturating_neg() } else { acc };
    // Remember in R `i32::MIN` (`-2147483648`) is reserved for `NA_integer_`!
    if !(-2_147_483_647_i64..=2_147_483_647_i64).contains(&signed) {
        return None;
    }
    i32::try_from(signed).ok()
}

/// Formats a numeric string with digit-grouping and decimal separators (`prettyNum` / `formatC`).
///
/// Inserts `big_mark` every `big_interval` integer digits, `small_mark` every `small_interval`
/// fractional digits, replaces `input_decimal_mark` with `decimal_mark`, and optionally drops
/// trailing fractional zeros.
///
/// # Arguments
/// * `num_text` - Pre-formatted ASCII number string (e.g. `"-1234567.890100"` or `"1.23e+04"`).
/// * `big_mark` - Grouping separator inserted in the integer part (right-to-left).
/// * `big_interval` - Digit interval for `big_mark` (`>= 1`).
/// * `small_mark` - Grouping separator inserted in the fractional part (left-to-right).
/// * `small_interval` - Digit interval for `small_mark` (`>= 1`).
/// * `decimal_mark` - Output decimal-point string.
/// * `input_decimal_mark` - Input decimal-point string (`"."` for `formatC`).
/// * `drop0trailing` - Remove trailing `'0'` digits (and decimal mark if all fractional digits are `'0'`).
///
/// # Returns
/// Decorated numeric [`String`].
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn decorate_numeric_marks(
    num_text: &str,
    big_mark: &str,
    big_interval: usize,
    small_mark: &str,
    small_interval: usize,
    decimal_mark: &str,
    input_decimal_mark: &str,
    drop0trailing: bool,
) -> String {
    let trimmed = num_text.trim();
    if matches!(trimmed, "NA" | "NaN" | "Inf" | "-Inf" | "+Inf" | "") {
        return num_text.to_owned();
    }

    let lead_ws_len = num_text.len().saturating_sub(num_text.trim_start().len());
    let trail_ws_len = num_text.len().saturating_sub(num_text.trim_end().len());
    let lead_ws = num_text.get(..lead_ws_len).unwrap_or("");
    let trail_ws = num_text
        .get(num_text.len().saturating_sub(trail_ws_len)..)
        .unwrap_or("");

    let (sign, unsigned) = match trimmed.as_bytes().first().copied() {
        Some(b'-') => ("-", trimmed.get(1..).unwrap_or("")),
        Some(b'+') => ("+", trimmed.get(1..).unwrap_or("")),
        _ => ("", trimmed),
    };

    let (mantissa, exp_suffix) = unsigned.find(['e', 'E']).map_or((unsigned, ""), |epos| {
        (
            unsigned.get(..epos).unwrap_or(unsigned),
            unsigned.get(epos..).unwrap_or(""),
        )
    });

    let (int_part, frac_opt) = if !input_decimal_mark.is_empty()
        && let Some((ip, fp)) = mantissa.split_once(input_decimal_mark)
    {
        (ip, Some(fp))
    } else {
        (mantissa, None)
    };

    if !int_part.chars().all(|c| c.is_ascii_digit()) {
        return num_text.to_owned();
    }

    let big_step = big_interval.max(1);
    let small_step = small_interval.max(1);
    let formatted_int = if !big_mark.is_empty() && int_part.len() > big_step {
        let digits: Vec<char> = int_part.chars().collect();
        let mut rev_out = String::with_capacity(int_part.len().saturating_mul(2));
        for (k, &ch) in digits.iter().rev().enumerate() {
            if k > 0 && k.checked_rem(big_step) == Some(0) {
                for mch in big_mark.chars().rev() {
                    rev_out.push(mch);
                }
            }
            rev_out.push(ch);
        }
        rev_out.chars().rev().collect()
    } else {
        int_part.to_owned()
    };

    let mut clean_frac = frac_opt.unwrap_or("").to_owned();
    let mut has_dot = frac_opt.is_some();
    if drop0trailing && has_dot {
        while clean_frac.ends_with('0') {
            let _ = clean_frac.pop();
        }
        if clean_frac.is_empty() {
            has_dot = false;
        }
    }

    let formatted_frac = if has_dot && !small_mark.is_empty() && clean_frac.len() > small_step {
        let mut f_out = String::with_capacity(clean_frac.len().saturating_mul(2));
        for (k, ch) in clean_frac.chars().enumerate() {
            if k > 0 && k.checked_rem(small_step) == Some(0) {
                f_out.push_str(small_mark);
            }
            f_out.push(ch);
        }
        f_out
    } else {
        clean_frac
    };

    let mut out = String::with_capacity(num_text.len().saturating_add(8));
    out.push_str(lead_ws);
    out.push_str(sign);
    out.push_str(&formatted_int);
    if has_dot {
        out.push_str(decimal_mark);
        out.push_str(&formatted_frac);
    }
    out.push_str(exp_suffix);
    out.push_str(trail_ws);
    out
}

/// Formats an IEEE-754 finite `f64` in C99 hexadecimal floating-point notation (`%a` / `%A`:
/// `[-]0x1.hhhhp+d`, `[-]0x0p+0`, or subnormal `[-]0x0.hhhhp-1022`), identically across all OS/WASM targets!
///
/// # Arguments
/// * `val` - Finite `f64` value.
/// * `precision` - Optional nybble count after `.` (`None` omits trailing zero nybbles).
/// * `uppercase` - `true` for `%A` (`0X`, `A-F`, `P`), `false` for `%a` (`0x`, `a-f`, `p`).
/// * `alt_hash` - Force `.` decimal point even when zero fractional nybbles remain (`#` flag).
///
/// # Returns
/// Formatted unsigned hex-float body (without leading `+`/`-`/` ` sign; caller prepends sign/padding).
#[must_use]
pub fn format_ieee_hex_float_unsigned(
    val: f64,
    precision: Option<usize>,
    uppercase: bool,
    alt_hash: bool,
) -> String {
    let bits = val.abs().to_bits();
    let raw_exp = (bits >> 52_u32) & 0x7FF_u64;
    let raw_mant = bits & 0x000F_FFFF_FFFF_FFFF_u64;
    let ox = if uppercase { "0X" } else { "0x" };
    let p_ch = if uppercase { 'P' } else { 'p' };

    if raw_exp == 0 && raw_mant == 0 {
        let mut out = String::from(ox);
        out.push('0');
        if let Some(prec) = precision {
            if prec > 0 || alt_hash {
                out.push('.');
                out.push_str(&"0".repeat(prec));
            }
        } else if alt_hash {
            out.push('.');
        }
        let _ = write!(out, "{p_ch}+0");
        return out;
    }

    let (mut lead_digit, mut frac_52, mut exp_unbiased): (u8, u64, i32) = if raw_exp == 0 {
        (0_u8, raw_mant, -1022_i32)
    } else {
        let e = i32::try_from(raw_exp).unwrap_or(1023).saturating_sub(1023);
        (1_u8, raw_mant, e)
    };

    // Extract 13 4-bit hex nybbles from the 52-bit significand (`frac_52`)
    let mut nybbles = [0_u8; 13];
    for k in 0..13_usize {
        let shift = u32::try_from(12_usize.saturating_sub(k).saturating_mul(4)).unwrap_or(0);
        let nib = u8::try_from((frac_52 >> shift) & 0xF_u64).unwrap_or(0);
        let _ = nybbles.get_mut(k).map(|slot| *slot = nib);
    }

    let formatted_nybbles: Vec<u8> = precision.map_or_else(
        || {
            let mut trimmed_vec = nybbles.to_vec();
            while trimmed_vec.last().copied() == Some(0_u8) {
                let _ = trimmed_vec.pop();
            }
            trimmed_vec
        },
        |prec| {
            if prec < 13 {
                let guard = nybbles.get(prec).copied().unwrap_or(0);
                let sticky = nybbles
                    .get(prec.saturating_add(1)..)
                    .unwrap_or(&[])
                    .iter()
                    .any(|&n| n != 0);
                let prev_odd = if prec == 0 {
                    (lead_digit & 1_u8) != 0
                } else {
                    (nybbles.get(prec.saturating_sub(1)).copied().unwrap_or(0) & 1_u8) != 0
                };
                let round_up = guard > 8 || (guard == 8 && (sticky || prev_odd));
                let mut kept: Vec<u8> = nybbles.get(..prec).unwrap_or(&[]).to_vec();
                if round_up {
                    let mut carry = 1_u8;
                    for slot in kept.iter_mut().rev() {
                        let s = slot.saturating_add(carry);
                        *slot = s & 0xF_u8;
                        carry = s >> 4_u8;
                    }
                    lead_digit = lead_digit.saturating_add(carry);
                    if lead_digit >= 2 {
                        lead_digit = 1;
                        exp_unbiased = exp_unbiased.saturating_add(1);
                    }
                }
                let _ = &mut frac_52;
                kept
            } else {
                let mut ext = nybbles.to_vec();
                ext.resize(prec, 0_u8);
                ext
            }
        },
    );

    let mut out = String::with_capacity(24);
    out.push_str(ox);
    out.push(hex_nibble_char(lead_digit, uppercase));
    if !formatted_nybbles.is_empty() || alt_hash {
        out.push('.');
        for nib in formatted_nybbles {
            out.push(hex_nibble_char(nib, uppercase));
        }
    }
    let exp_sign = if exp_unbiased >= 0 { '+' } else { '-' };
    let exp_abs = exp_unbiased.unsigned_abs();
    let _ = write!(out, "{p_ch}{exp_sign}{exp_abs}");
    out
}

/// Converts a 4-bit nibble (`0..=15`) into an ASCII hex digit (`'0'..='9'`, `'a'..='f'` or `'A'..='F'`).
///
/// # Arguments
/// * `nibble` - 4-bit value (`0..=15`).
/// * `uppercase` - Emit uppercase `'A'..='F'` when `true`.
///
/// # Returns
/// Hexadecimal `char`.
fn hex_nibble_char(nibble: u8, uppercase: bool) -> char {
    let base_alpha = if uppercase { b'A' } else { b'a' };
    let ascii = if nibble < 10 {
        b'0'.saturating_add(nibble)
    } else {
        base_alpha.saturating_add(nibble.saturating_sub(10))
    };
    char::from(ascii)
}

/// Width or precision operand inside a parsed [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfParamSource {
    /// Omitted width or precision.
    Omitted,
    /// Inline non-negative integer constant (e.g., `%10.4f`).
    Fixed(
        /// Constant non-negative value.
        usize,
    ),
    /// Dynamic `*` or `*m$` operand consumed from `...` arguments (`None` = next sequential argument, `Some(idx_1)` = 1-based `%m$`).
    DynamicArg(
        /// Optional 1-based explicit parameter position (`*m$`).
        Option<usize>,
    ),
}

/// Field alignment and padding mode inside a [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfAlign {
    /// Right-aligned with leading spaces (default).
    RightSpace,
    /// Right-aligned with leading `'0'` digits (`'0'` flag when `'-'` is absent).
    RightZero,
    /// Left-aligned with trailing spaces (`'-'` flag; overrides `'0'`).
    Left,
}

/// Positive sign prefix mode inside a [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfSignStyle {
    /// Emit sign only for negative numbers (default).
    NegativeOnly,
    /// Always emit `'+'` on non-negative signed numbers (`'+'` flag; overrides `' '`).
    AlwaysPlus,
    /// Emit leading `' '` on non-negative signed numbers (`' '` flag).
    SpacePositive,
}

/// Parsed C99 / R 4.6 `sprintf` conversion specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SprintfConversion {
    /// Optional 1-based positional value index (`%n$`), or `None` for sequential consumption.
    pub value_arg_1based: Option<usize>,
    /// Field alignment and zero-padding mode (`'-'` / `'0'`).
    pub align: SprintfAlign,
    /// Non-negative sign prefix mode (`'+'` / `' '`).
    pub sign_style: SprintfSignStyle,
    /// Alternate form (`'#'`: `0` on `%o`, `0x`/`0X` on `%x`/`%X`, mandatory `.` on floats).
    pub alt_hash: bool,
    /// Field width specification.
    pub width: SprintfParamSource,
    /// Precision specification.
    pub precision: SprintfParamSource,
    /// Conversion specifier character (`'d'`, `'i'`, `'o'`, `'x'`, `'X'`, `'f'`, `'F'`, `'e'`, `'E'`, `'g'`, `'G'`, `'a'`, `'A'`, `'s'`).
    pub spec: char,
}

/// Token inside a parsed `sprintf` format template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SprintfToken {
    /// Verbatim literal run (including unescaped `%%` -> `"%"`).
    Literal(
        /// Literal text segment.
        String,
    ),
    /// Formatted conversion directive.
    Conversion(
        /// Parsed [`SprintfConversion`].
        SprintfConversion,
    ),
}

/// Parses a single `sprintf` format string `fmt` into [`SprintfToken`]s.
///
/// Supports `%%`, `%n$` 1-based positional arguments, flags `-+# 0`, fixed or `*` / `*m$`
/// dynamic width & precision, optional length modifiers (`l`, `ll`, `h` ignored per R),
/// and conversions `d, i, o, x, X, f, F, e, E, g, G, a, A, s`.
///
/// # Arguments
/// * `fmt` - Format template string.
///
/// # Returns
/// Ordered vector of [`SprintfToken`]s.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unterminated `%`, zero `%0$` index, or unsupported conversion characters.
#[allow(clippy::too_many_lines)]
pub fn parse_sprintf_template(fmt: &str) -> RookResult<Vec<SprintfToken>> {
    let chars: Vec<char> = fmt.chars().collect();
    let mut tokens: Vec<SprintfToken> = Vec::new();
    let mut lit = String::new();
    let mut idx = 0_usize;

    while let Some(&ch) = chars.get(idx) {
        if ch != '%' {
            lit.push(ch);
            idx = idx.saturating_add(1);
            continue;
        }
        idx = idx.saturating_add(1);
        if chars.get(idx) == Some(&'%') {
            lit.push('%');
            idx = idx.saturating_add(1);
            continue;
        }
        if !lit.is_empty() {
            tokens.push(SprintfToken::Literal(core::mem::take(&mut lit)));
        }

        // 1. Optional `%n$` positional value index
        let (value_arg_1based, after_pos) = try_parse_positional_dollar(&chars, idx)?;
        idx = after_pos;

        // 2. Flags: `-`, `+`, ` `, `#`, `0`
        let mut left_align = false;
        let mut always_sign = false;
        let mut space_sign = false;
        let mut alt_hash = false;
        let mut zero_pad = false;
        while let Some(&fch) = chars.get(idx) {
            match fch {
                '-' => left_align = true,
                '+' => always_sign = true,
                ' ' => space_sign = true,
                '#' => alt_hash = true,
                '0' => zero_pad = true,
                _ => break,
            }
            idx = idx.saturating_add(1);
        }

        // 3. Field width: `*` / `*m$` or decimal digits
        let (width, after_w) = parse_width_or_prec_operand(&chars, idx, false)?;
        idx = after_w;

        // 4. Precision: `.` followed by `*` / `*m$` or decimal digits (bare `.` -> Fixed(0))
        let precision = if chars.get(idx) == Some(&'.') {
            idx = idx.saturating_add(1);
            let (p, after_p) = parse_width_or_prec_operand(&chars, idx, true)?;
            idx = after_p;
            p
        } else {
            SprintfParamSource::Omitted
        };

        // 5. Optional length modifiers (`l`, `h`, `z`) skipped cleanly
        while matches!(chars.get(idx), Some(&('l' | 'h' | 'z'))) {
            idx = idx.saturating_add(1);
        }

        // 6. Conversion character
        let Some(&spec) = chars.get(idx) else {
            return Err(RookError::Runtime {
                message: "unrecognised format specification '%' at end of string in sprintf"
                    .to_owned(),
                span: None,
            });
        };
        if !matches!(
            spec,
            'd' | 'i' | 'o' | 'x' | 'X' | 'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' | 's'
        ) {
            return Err(RookError::Runtime {
                message: format!("unrecognised format specification '%{spec}' in sprintf"),
                span: None,
            });
        }
        idx = idx.saturating_add(1);

        let align = if left_align {
            SprintfAlign::Left
        } else if zero_pad {
            SprintfAlign::RightZero
        } else {
            SprintfAlign::RightSpace
        };
        let sign_style = if always_sign {
            SprintfSignStyle::AlwaysPlus
        } else if space_sign {
            SprintfSignStyle::SpacePositive
        } else {
            SprintfSignStyle::NegativeOnly
        };

        tokens.push(SprintfToken::Conversion(SprintfConversion {
            value_arg_1based,
            align,
            sign_style,
            alt_hash,
            width,
            precision,
            spec,
        }));
    }

    if !lit.is_empty() {
        tokens.push(SprintfToken::Literal(lit));
    }
    Ok(tokens)
}

/// Parses an optional `<digits>$` 1-based positional specifier starting at `start_idx`.
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Starting index after `%` or `*`.
///
/// # Returns
/// `(Some(idx_1based), index_after_dollar)` if `<digits>$` is present, else `(None, start_idx)`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `<digits>$` specifies `0$` (1-based indices must be `>= 1`).
fn try_parse_positional_dollar(
    chars: &[char],
    start_idx: usize,
) -> RookResult<(Option<usize>, usize)> {
    let mut scan = start_idx;
    let mut num = 0_usize;
    let mut has_digit = false;
    while let Some(&c) = chars.get(scan) {
        if let Some(d) = c.to_digit(10) {
            has_digit = true;
            num = num
                .saturating_mul(10)
                .saturating_add(usize::try_from(d).unwrap_or(0));
            scan = scan.saturating_add(1);
        } else {
            break;
        }
    }
    if has_digit && chars.get(scan) == Some(&'$') {
        if num == 0 {
            return Err(RookError::Runtime {
                message: "invalid '%0$' zero-based argument index in sprintf".to_owned(),
                span: None,
            });
        }
        Ok((Some(num), scan.saturating_add(1)))
    } else {
        Ok((None, start_idx))
    }
}

/// Parses a field width or `.precision` operand (`*`, `*m$`, digits, or omitted).
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Current cursor position.
/// * `after_dot` - `true` when parsing precision immediately after `'.'` (empty digits -> `Fixed(0)`).
///
/// # Returns
/// `(SprintfParamSource, next_idx)`.
///
/// # Errors
/// Propagates zero-index `%0$` errors from `*0$`.
fn parse_width_or_prec_operand(
    chars: &[char],
    start_idx: usize,
    after_dot: bool,
) -> RookResult<(SprintfParamSource, usize)> {
    if chars.get(start_idx) == Some(&'*') {
        let after_star = start_idx.saturating_add(1);
        let (pos_opt, next_idx) = try_parse_positional_dollar(chars, after_star)?;
        return Ok((SprintfParamSource::DynamicArg(pos_opt), next_idx));
    }
    let mut scan = start_idx;
    let mut num = 0_usize;
    let mut has_digit = false;
    while let Some(&c) = chars.get(scan) {
        if let Some(d) = c.to_digit(10) {
            has_digit = true;
            num = num
                .saturating_mul(10)
                .saturating_add(usize::try_from(d).unwrap_or(0));
            scan = scan.saturating_add(1);
        } else {
            break;
        }
    }
    if has_digit {
        Ok((SprintfParamSource::Fixed(num), scan))
    } else if after_dot {
        Ok((SprintfParamSource::Fixed(0), start_idx))
    } else {
        Ok((SprintfParamSource::Omitted, start_idx))
    }
}

/// Formats a finite `f64` in C99 / R scientific notation (`%e` / `%E`: `d.dddde+dd`, minimum 2-digit exponent).
///
/// # Arguments
/// * `abs_val` - Non-negative finite `f64`.
/// * `prec` - Number of digits after decimal point.
/// * `uppercase` - `'E'` when `true`, `'e'` when `false`.
/// * `alt_hash` - Force `.` even when `prec == 0`.
/// * `trim_trailing_zeros` - Trim fractional trailing `'0'`s (for `%g` / `%G` without `#`).
///
/// # Returns
/// Formatted unsigned mantissa + exponent string.
#[must_use]
pub fn format_c99_scientific_unsigned(
    abs_val: f64,
    prec: usize,
    uppercase: bool,
    alt_hash: bool,
    trim_trailing_zeros: bool,
) -> String {
    let raw = format!("{abs_val:.prec$e}");
    let (mant, exp_raw) = raw.split_once('e').unwrap_or((&raw, "0"));
    let exp_num: i32 = exp_raw.parse::<i32>().unwrap_or(0);
    let mut mant_s = mant.to_owned();
    if trim_trailing_zeros && mant_s.contains('.') {
        while mant_s.ends_with('0') {
            let _ = mant_s.pop();
        }
        if !alt_hash && mant_s.ends_with('.') {
            let _ = mant_s.pop();
        }
    } else if prec == 0 && alt_hash {
        mant_s.push('.');
    }
    let e_ch = if uppercase { 'E' } else { 'e' };
    let e_sign = if exp_num >= 0 { '+' } else { '-' };
    let e_abs = exp_num.unsigned_abs();
    format!("{mant_s}{e_ch}{e_sign}{e_abs:02}")
}

/// Formats a finite `f64` in C99 / R `%g` / `%G` general significant-digit notation.
///
/// # Arguments
/// * `abs_val` - Non-negative finite `f64`.
/// * `sig_digits` - Significant digit count (`prec.max(1)`, default `6`).
/// * `uppercase` - `'E'` when `true`, `'e'` when `false`.
/// * `alt_hash` - Preserve trailing zeros and `.` when `true` (`#` flag).
///
/// # Returns
/// Formatted unsigned `%g`/`%G` string.
#[must_use]
pub fn format_c99_general_unsigned(
    abs_val: f64,
    sig_digits: usize,
    uppercase: bool,
    alt_hash: bool,
) -> String {
    let p = sig_digits.max(1);
    let sci_prec = p.saturating_sub(1);
    let probe = format!("{abs_val:.sci_prec$e}");
    let exp_num: i32 = probe
        .split_once('e')
        .and_then(|(_, e)| e.parse::<i32>().ok())
        .unwrap_or(0);
    let p_i32 = i32::try_from(p).unwrap_or(6);

    if exp_num < -4 || exp_num >= p_i32 {
        return format_c99_scientific_unsigned(abs_val, sci_prec, uppercase, alt_hash, !alt_hash);
    }

    let frac_digits = usize::try_from(p_i32.saturating_sub(1).saturating_sub(exp_num)).unwrap_or(0);
    let mut fixed = format!("{abs_val:.frac_digits$}");
    if !alt_hash && fixed.contains('.') {
        while fixed.ends_with('0') {
            let _ = fixed.pop();
        }
        if fixed.ends_with('.') {
            let _ = fixed.pop();
        }
    } else if alt_hash && !fixed.contains('.') {
        fixed.push('.');
    }
    fixed
}

/// Applies C99 / R width, alignment, sign, prefix (`0x`/`0`), and zero-padding to an unsigned formatted body.
///
/// Note: `is_special` (`true` for `"NA"`, `"NaN"`, `"Inf"`) suppresses `'0'`-padding so missing
/// values pad with spaces (`"  NA"`, never `"00NA"`!).
///
/// # Arguments
/// * `sign_prefix` - `""`, `"-"`, `"+"`, or `" "`.
/// * `radix_prefix` - `""`, `"0"`, `"0x"`, or `"0X"`.
/// * `body` - Formatted unsigned digits/text.
/// * `width` - Minimum total field width (`0` = no padding).
/// * `left_align` - Pad on the right with spaces (`'-'`).
/// * `zero_pad` - Pad between prefix and `body` with `'0'` (`'0'` flag when `!left_align && !is_special`).
/// * `is_special` - `true` for `"NA"`, `"NaN"`, `"Inf"`, or `%s` strings.
///
/// # Returns
/// Padded output [`String`].
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
#[must_use]
pub fn apply_sprintf_padding(
    sign_prefix: &str,
    radix_prefix: &str,
    body: &str,
    width: usize,
    left_align: bool,
    zero_pad: bool,
    is_special: bool,
) -> String {
    let total_chars = sign_prefix
        .chars()
        .count()
        .saturating_add(radix_prefix.chars().count())
        .saturating_add(body.chars().count());
    if total_chars >= width {
        return format!("{sign_prefix}{radix_prefix}{body}");
    }
    let pad_len = width.saturating_sub(total_chars);
    if left_align {
        format!("{sign_prefix}{radix_prefix}{body}{}", " ".repeat(pad_len))
    } else if zero_pad && !is_special {
        format!("{sign_prefix}{radix_prefix}{}{body}", "0".repeat(pad_len))
    } else {
        format!("{}{sign_prefix}{radix_prefix}{body}", " ".repeat(pad_len))
    }
}
