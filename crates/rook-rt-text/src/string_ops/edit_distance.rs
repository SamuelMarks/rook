// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Myers (1999) bit-parallel Levenshtein and weighted dynamic-programming edit distance (`adist`).

use std::collections::BTreeMap;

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
    /// Returns `true` when all three edit operations have unit cost (`1, 1, 1`).
    ///
    /// Unit costs enable the Myers (1999) bit-parallel $O(\lceil m / 64 \rceil \cdot n)$ fast path.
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

/// Normalizes a string into `u32` comparison units (Unicode scalars or raw bytes, optionally folded).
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

/// Computes unit-cost Levenshtein or Seller's substring distance via Myers (1999) bit-parallel DP.
///
/// Runs in $O(\lceil m / 64 \rceil \cdot n)$ word operations.
///
/// # Arguments
/// * `pattern` - Pattern symbol sequence of length $m$.
/// * `text` - Target symbol sequence of length $n$.
/// * `partial` - `false` for global Levenshtein distance; `true` for minimum substring distance.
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

/// Dynamic-programming state tuple `(cost, insertions, deletions, substitutions, start_col_0based)`.
type EditDpCell = (usize, usize, usize, usize, usize);

/// Computes the optimal transition cell at `(i, j)` from `diag`, `up`, and `left` neighbors.
///
/// # Arguments
/// * `diag` - `(i - 1, j - 1)` diagonal predecessor cell.
/// * `up` - `(i - 1, j)` deletion predecessor cell.
/// * `left` - `(i, j - 1)` insertion predecessor cell.
/// * `s_sym` - Source symbol `source[i - 1]`.
/// * `t_sym` - Target symbol `target[j - 1]`.
/// * `costs` - [`EditCosts`] weights.
///
/// # Returns
/// Optimal [`EditDpCell`] for `(i, j)`.
const fn step_edit_dp_cell(
    diag: EditDpCell,
    up: EditDpCell,
    left: EditDpCell,
    s_sym: u32,
    t_sym: u32,
    costs: EditCosts,
) -> EditDpCell {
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
    best
}

/// Extracts the final [`DetailedEditResult`] from the bottom row `m` of `dp`.
///
/// # Arguments
/// * `dp` - Completed `(m + 1) * (n + 1)` DP table.
/// * `m` - Source pattern length.
/// * `n` - Target text length.
/// * `partial` - `true` for free-boundary substring alignment, `false` for global alignment.
///
/// # Returns
/// [`DetailedEditResult`] carrying minimum distance, operation counts, and 1-based target span.
fn finalize_edit_dp_result(
    dp: &[EditDpCell],
    m: usize,
    n: usize,
    partial: bool,
) -> DetailedEditResult {
    let cols = n.saturating_add(1);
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

/// Computes weighted edit distance and alignment counts (`adist(..., costs = ..., counts = TRUE)`).
///
/// In R's `adist(x, y)`, `x` is transformed into `y`:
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
    let mut dp: Vec<EditDpCell> = vec![(0, 0, 0, 0, 0); m.saturating_add(1).saturating_mul(cols)];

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
            let best = step_edit_dp_cell(diag, up, left, s_sym, t_sym, costs);
            let _ = dp
                .get_mut(row_off.saturating_add(j))
                .map(|slot| *slot = best);
        }
    }

    finalize_edit_dp_result(&dp, m, n, partial)
}
