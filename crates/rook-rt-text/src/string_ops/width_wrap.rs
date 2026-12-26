// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unicode East Asian display-width tables, `chartr`, `strwrap`, and `abbreviate` kernels.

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

/// Computes the terminal display column width (`0`, `1`, or `2`) of a Unicode scalar value.
///
/// Uses clean-room Unicode East Asian Width (`W` / `F`) and combining-mark (`Mn` / `Me` / `Cf`) ranges.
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

/// Truncates `text` at character boundaries so its display width does not exceed `max_width`.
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
/// Returns [`RookError::Runtime`] if a range is decreasing or expanded `old` exceeds expanded `new`.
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

/// Abbreviates optional strings (`abbreviate`) to at least `minlength` characters.
///
/// Preserves distinctness among non-identical inputs whenever `!strict`.
///
/// # Arguments
/// * `inputs` - Slice of optional strings (`None` = `NA_character_`).
/// * `minlength` - Target minimum abbreviation length.
/// * `dot` - Append `'.'` when an element was shortened.
/// * `strict` - Enforce strict `<= minlength` truncation even if duplicates arise.
/// * `both_sides` - Alternate removals from both ends (`"both.sides"`) instead of right-to-left.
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

/// Orders candidate removal indices either alternating both ends or right-to-left.
///
/// # Arguments
/// * `candidates` - Candidate character indices to reorder in place.
/// * `both_sides` - Interleave from back/front when `true`, or reverse right-to-left when `false`.
fn order_removal_candidates(candidates: &mut Vec<usize>, both_sides: bool) {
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
        *candidates = interleaved;
    } else {
        candidates.reverse();
    }
}

/// Shortens `chars` toward `target_len` by dropping spaces, vowels, consonants, and trailing chars.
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

        order_removal_candidates(&mut candidates, both_sides);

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
