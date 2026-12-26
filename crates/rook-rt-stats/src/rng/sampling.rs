// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vose `AliasTable`, Fisher-Yates, and segment-tree discrete samplers (`sample.int`).

use super::{SessionRng, u64_to_f64_exact_53};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

impl SessionRng {
    /// Executes `sample.int(n, size, replace, prob, useHash)` returning 1-based R indices in `1..=n`.
    ///
    /// # Arguments
    /// * `n` - Population size (`>= 0`).
    /// * `size` - Requested sample count (`>= 0`).
    /// * `replace` - `true` for sampling with replacement, `false` for without replacement.
    /// * `prob` - Optional unnormalized non-negative probability weight slice of length `n`.
    /// * `use_hash` - Optional override enabling sparse hash-swap mode for unweighted `replace = FALSE`.
    ///
    /// # Returns
    /// Vector of `size` 1-based indices in `1..=n`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid `n`/`size` combinations (`size > 0 && n == 0`,
    /// `size > n` without replacement, mismatched/negative/`NA` weights, or too few positive weights).
    pub fn sample_int_1based(
        &mut self,
        n: usize,
        size: usize,
        replace: bool,
        prob: Option<&[f64]>,
        use_hash: Option<bool>,
    ) -> RookResult<Vec<usize>> {
        if size == 0 {
            if let Some(weights) = prob {
                let _ = validate_weights(weights, n, 0, replace)?;
            }
            return Ok(Vec::new());
        }
        if n == 0 {
            return Err(RookError::Runtime {
                message: "cannot take a sample of size > 0 from an empty population".to_owned(),
                span: None,
            });
        }
        if !replace && size > n {
            return Err(RookError::Runtime {
                message: "cannot take a sample larger than the population when 'replace = FALSE'"
                    .to_owned(),
                span: None,
            });
        }
        if let Some(weights) = prob {
            let total_w = validate_weights(weights, n, size, replace)?;
            return if replace {
                let alias = AliasTable::build(weights, total_w);
                let mut out = Vec::with_capacity(size);
                for _ in 0..size {
                    out.push(alias.sample_0based(self).saturating_add(1));
                }
                Ok(out)
            } else {
                Ok(sample_weighted_without_replacement(self, weights, size))
            };
        }
        if replace {
            let mut out = Vec::with_capacity(size);
            for _ in 0..size {
                out.push(self.next_index(n).saturating_add(1));
            }
            return Ok(out);
        }
        let sparse = use_hash.unwrap_or_else(|| n > 65_536 && size.saturating_mul(4) < n);
        Ok(if sparse {
            sample_unweighted_sparse_hash(self, n, size)
        } else {
            sample_unweighted_dense_pool(self, n, size)
        })
    }
}

/// Validates probability weights passed to `sample` / `sample.int`.
///
/// # Arguments
/// * `weights` - Candidate weight vector.
/// * `n` - Population size (`weights.len()` must equal `n`).
/// * `size` - Requested sample size.
/// * `replace` - Whether sampling is with replacement.
///
/// # Returns
/// Positive sum of all weights (`> 0.0` when `size > 0`).
///
/// # Errors
/// Returns [`RookError::Runtime`] on length mismatch, `NA`/`NaN`/`Inf`, negative weights,
/// or fewer positive weights than required for `size`.
fn validate_weights(weights: &[f64], n: usize, size: usize, replace: bool) -> RookResult<f64> {
    if weights.len() != n {
        return Err(RookError::Runtime {
            message: "incorrect number of probabilities".to_owned(),
            span: None,
        });
    }
    let mut sum = 0.0_f64;
    let mut pos_count = 0_usize;
    for &w in weights {
        if !w.is_finite() {
            return Err(RookError::Runtime {
                message: "NA or non-finite values not allowed in 'prob'".to_owned(),
                span: None,
            });
        }
        if w < 0.0 {
            return Err(RookError::Runtime {
                message: "negative probability".to_owned(),
                span: None,
            });
        }
        if w > 0.0 {
            sum += w;
            pos_count = pos_count.saturating_add(1);
        }
    }
    if size > 0 && pos_count == 0 {
        return Err(RookError::Runtime {
            message: "too few positive probabilities".to_owned(),
            span: None,
        });
    }
    if !replace && size > pos_count {
        return Err(RookError::Runtime {
            message: "too few positive probabilities".to_owned(),
            span: None,
        });
    }
    Ok(sum)
}

/// Vose's (1991) `O(n)` build / `O(1)` draw discrete probability alias table.
#[derive(Debug, Clone)]
pub struct AliasTable {
    /// Scaled acceptance probabilities `q[i]` in `[0, 1]`.
    prob: Vec<f64>,
    /// Fallback alias bucket indices.
    alias: Vec<usize>,
}

impl AliasTable {
    /// Builds an [`AliasTable`] from validated non-negative `weights` with positive `total_weight`.
    ///
    /// # Arguments
    /// * `weights` - Non-negative finite weight slice (`!weights.is_empty()`).
    /// * `total_weight` - Positive sum of `weights`.
    ///
    /// # Returns
    /// Constructed [`AliasTable`].
    #[must_use]
    pub fn build(weights: &[f64], total_weight: f64) -> Self {
        let n = weights.len();
        let n_f64 = u64_to_f64_exact_53(u64::try_from(n).unwrap_or(1));
        let scale = n_f64 / total_weight;
        let mut prob: Vec<f64> = weights.iter().map(|&w| w * scale).collect();
        let mut alias = vec![0_usize; n];
        let mut small = Vec::with_capacity(n);
        let mut large = Vec::with_capacity(n);
        for (idx, &p) in prob.iter().enumerate() {
            if p < 1.0 {
                small.push(idx);
            } else {
                large.push(idx);
            }
        }
        while let (Some(s_idx), Some(l_idx)) = (small.pop(), large.pop()) {
            let _ = alias
                .get_mut(s_idx)
                .map(|a_slot| core::mem::replace(a_slot, l_idx));
            let ps = prob.get(s_idx).copied().unwrap_or(0.0);
            let pl = prob.get(l_idx).copied().unwrap_or(1.0);
            let updated_pl = (pl + ps) - 1.0;
            let _ = prob
                .get_mut(l_idx)
                .map(|l_slot| core::mem::replace(l_slot, updated_pl));
            if updated_pl < 1.0 {
                small.push(l_idx);
            } else {
                large.push(l_idx);
            }
        }
        for idx in large.into_iter().chain(small) {
            let _ = prob.get_mut(idx).map(|slot| core::mem::replace(slot, 1.0));
        }
        Self { prob, alias }
    }

    /// Draws one 0-based discrete outcome in `O(1)` time.
    ///
    /// # Arguments
    /// * `rng` - Active [`SessionRng`].
    ///
    /// # Returns
    /// 0-based outcome index in `0..self.prob.len()`.
    pub fn sample_0based(&self, rng: &mut SessionRng) -> usize {
        let col = rng.next_index(self.prob.len());
        let p = self.prob.get(col).copied().unwrap_or(1.0);
        if p >= 1.0 || rng.next_unit_open_f64() < p {
            col
        } else {
            self.alias.get(col).copied().unwrap_or(col)
        }
    }
}

/// Samples `size` unique 1-based indices without replacement via partial Fisher-Yates swaps.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n` - Population size (`>= size`).
/// * `size` - Number of draws (`<= n`).
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_unweighted_dense_pool(rng: &mut SessionRng, n: usize, size: usize) -> Vec<usize> {
    let mut pool: Vec<usize> = (1..=n).collect();
    let mut out = Vec::with_capacity(size);
    for step in 0..size {
        let remaining = n.saturating_sub(step);
        let offset = rng.next_index(remaining);
        let pick_pos = step.saturating_add(offset);
        let chosen = pool.get(pick_pos).copied().unwrap_or(1);
        pool.swap(step, pick_pos);
        out.push(chosen);
    }
    out
}

/// Samples `size` unique 1-based indices without replacement using a sparse virtual Fisher-Yates map.
///
/// Runs in `O(size log size)` memory and time (`useHash = TRUE`).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n` - Population size (`>= size`).
/// * `size` - Number of draws (`<= n`).
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_unweighted_sparse_hash(rng: &mut SessionRng, n: usize, size: usize) -> Vec<usize> {
    let mut table: BTreeMap<usize, usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(size);
    for step in 0..size {
        let remaining = n.saturating_sub(step);
        let pick_pos = step.saturating_add(rng.next_index(remaining));
        let chosen = table
            .get(&pick_pos)
            .copied()
            .unwrap_or_else(|| pick_pos.saturating_add(1));
        let head = table
            .get(&step)
            .copied()
            .unwrap_or_else(|| step.saturating_add(1));
        let _ = table.insert(pick_pos, head);
        out.push(chosen);
    }
    out
}

/// Samples `size` unique 1-based indices without replacement by sequential weight renormalization.
///
/// Uses an exact bottom-up binary segment tree (`O((n + size) log n)`).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `weights` - Validated non-negative weight slice with `>= size` positive entries.
/// * `size` - Number of draws.
///
/// # Returns
/// Vector of `size` unique 1-based indices.
fn sample_weighted_without_replacement(
    rng: &mut SessionRng,
    weights: &[f64],
    size: usize,
) -> Vec<usize> {
    let base = weights.len().next_power_of_two();
    let mut seg = vec![0.0_f64; base.saturating_mul(2)];
    for (idx_0, &w) in weights.iter().enumerate() {
        let leaf = base.saturating_add(idx_0);
        let _ = seg.get_mut(leaf).map(|slot| core::mem::replace(slot, w));
    }
    for internal in (1..base).rev() {
        let left_v = seg.get(internal.saturating_mul(2)).copied().unwrap_or(0.0);
        let right_v = seg
            .get(internal.saturating_mul(2).saturating_add(1))
            .copied()
            .unwrap_or(0.0);
        let _ = seg
            .get_mut(internal)
            .map(|slot| core::mem::replace(slot, left_v + right_v));
    }
    let mut out = Vec::with_capacity(size);
    for _ in 0..size {
        let root_sum = seg.get(1).copied().unwrap_or(0.0);
        let mut target = rng.next_unit_open_f64() * root_sum;
        let mut node = 1_usize;
        while node < base {
            let left = node.saturating_mul(2);
            let right = left.saturating_add(1);
            let left_w = seg.get(left).copied().unwrap_or(0.0);
            let right_w = seg.get(right).copied().unwrap_or(0.0);
            if left_w > 0.0 && (right_w <= 0.0 || target < left_w) {
                node = left;
            } else {
                target -= left_w;
                node = right;
            }
        }
        let chosen_0 = node.saturating_sub(base);
        out.push(chosen_0.saturating_add(1));
        let _ = seg.get_mut(node).map(|slot| core::mem::replace(slot, 0.0));
        let mut cur = node >> 1;
        while cur >= 1 {
            let lw = seg.get(cur.saturating_mul(2)).copied().unwrap_or(0.0);
            let rw = seg
                .get(cur.saturating_mul(2).saturating_add(1))
                .copied()
                .unwrap_or(0.0);
            let _ = seg
                .get_mut(cur)
                .map(|slot| core::mem::replace(slot, lw + rw));
            cur >>= 1;
        }
    }
    out
}
