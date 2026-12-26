// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-key `OrderColumn` comparator, radix/UCA single-key ordering, and `identical`/`all.equal`.

use crate::coerce::{CoerceRank, rank_of, to_chr_vec, to_dbl_vec, to_int_vec};
use crate::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal, rt_err};
use crate::vm::Vm;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_rt_core::{CompactSeqDesc, seq};
use rook_rt_text::{
    CollationMode, NaSortPolicy, SortDirection, SortMethod, compare_strings_in_locale,
    encode_f64_radix_key, order_character_slice, radix_order_f64, radix_order_i32,
};

/// Pre-extracted column representation for multi-key `order(x, y, ...)`.
#[derive(Debug, Clone)]
pub enum OrderColumn {
    /// Character key column.
    Char(
        /// Coerced character elements.
        Vec<Option<String>>,
    ),
    /// Numeric key column.
    Double(
        /// Coerced double elements.
        Vec<RDouble>,
    ),
}

impl OrderColumn {
    /// Returns the column length.
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub const fn len(&self) -> usize {
        match self {
            Self::Char(v) => v.len(),
            Self::Double(v) => v.len(),
        }
    }

    /// Returns `true` when this column has length zero.
    ///
    /// # Returns
    /// `true` iff `self.len() == 0`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` if row `idx` is `NA` / `NaN` in this column.
    ///
    /// # Arguments
    /// * `idx` - 0-based row index.
    ///
    /// # Returns
    /// `true` when missing.
    #[must_use]
    pub fn is_na_at(&self, idx: usize) -> bool {
        match self {
            Self::Char(v) => v.get(idx).and_then(Option::as_ref).is_none(),
            Self::Double(v) => v.get(idx).is_none_or(|d| d.is_na_or_nan()),
        }
    }

    /// Compares rows `a` and `b` in this column under `dir`, `na_policy`, and `collation`.
    ///
    /// # Arguments
    /// * `a` - Left 0-based row index.
    /// * `b` - Right 0-based row index.
    /// * `dir` - [`SortDirection`].
    /// * `na_policy` - [`NaSortPolicy`].
    /// * `collation` - Active [`CollationMode`].
    ///
    /// # Returns
    /// [`core::cmp::Ordering`].
    #[must_use]
    pub fn cmp_rows(
        &self,
        a: usize,
        b: usize,
        dir: SortDirection,
        na_policy: NaSortPolicy,
        collation: CollationMode,
    ) -> core::cmp::Ordering {
        let na_less = na_policy == NaSortPolicy::First;
        match self {
            Self::Char(v) => match (
                v.get(a).and_then(Option::as_deref),
                v.get(b).and_then(Option::as_deref),
            ) {
                (Some(sa), Some(sb)) => {
                    let base_ord = compare_strings_in_locale(sa, sb, collation);
                    match dir {
                        SortDirection::Ascending => base_ord,
                        SortDirection::Descending => base_ord.reverse(),
                    }
                }
                (None, None) => core::cmp::Ordering::Equal,
                (None, Some(_)) => {
                    if na_less {
                        core::cmp::Ordering::Less
                    } else {
                        core::cmp::Ordering::Greater
                    }
                }
                (Some(_), None) => {
                    if na_less {
                        core::cmp::Ordering::Greater
                    } else {
                        core::cmp::Ordering::Less
                    }
                }
            },
            Self::Double(v) => {
                let da = v.get(a).copied().unwrap_or(RDouble::NA);
                let db = v.get(b).copied().unwrap_or(RDouble::NA);
                match (da.is_na_or_nan(), db.is_na_or_nan()) {
                    (false, false) => {
                        let ka = encode_f64_radix_key(da.to_f64());
                        let kb = encode_f64_radix_key(db.to_f64());
                        match dir {
                            SortDirection::Ascending => ka.cmp(&kb),
                            SortDirection::Descending => kb.cmp(&ka),
                        }
                    }
                    (true, true) => core::cmp::Ordering::Equal,
                    (true, false) => {
                        if na_less {
                            core::cmp::Ordering::Less
                        } else {
                            core::cmp::Ordering::Greater
                        }
                    }
                    (false, true) => {
                        if na_less {
                            core::cmp::Ordering::Greater
                        } else {
                            core::cmp::Ordering::Less
                        }
                    }
                }
            }
        }
    }
}

/// Computes 1-based `order` indices for a single vector `x` under `dir`, `na_policy`, `method`, and `collation`.
///
/// # Arguments
/// * `x` - Input vector [`RVal`].
/// * `dir` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
/// * `method` - Requested [`SortMethod`].
/// * `collation` - Active [`CollationMode`].
/// * `warns` - Mutable warning accumulator.
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
///
/// # Errors
/// Propagates non-vector or astronomical `CompactSeq` materialization errors.
pub(super) fn single_key_order_indices(
    x: &RVal,
    dir: SortDirection,
    na_policy: NaSortPolicy,
    method: SortMethod,
    collation: CollationMode,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RInteger>> {
    let r = rank_of(x)?;
    if r == CoerceRank::Character {
        let chrs = to_chr_vec(x).unwrap_or_default();
        return Ok(order_character_slice(
            &chrs, dir, na_policy, method, collation,
        ));
    }
    if matches!(
        r,
        CoerceRank::Integer | CoerceRank::Logical | CoerceRank::Raw
    ) {
        if let RVal::Atomic(vb) = x
            && let AtomicStorage::Integer(ints) = &vb.storage
        {
            return Ok(radix_order_i32(ints, dir, na_policy));
        }
        let ints = to_int_vec(x, warns)?;
        return Ok(radix_order_i32(&ints, dir, na_policy));
    }
    if let RVal::Atomic(vb) = x
        && let AtomicStorage::Double(dbls) = &vb.storage
    {
        return Ok(radix_order_f64(dbls, dir, na_policy));
    }
    let dbls = to_dbl_vec(x, warns)?;
    Ok(radix_order_f64(&dbls, dir, na_policy))
}

/// Evaluates multi-key `order(k1, k2, ...)` with lexicographic tie-breaking.
///
/// # Arguments
/// * `key_vecs` - Slice of key [`RVal`] references (`len >= 2`).
/// * `dir` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
/// * `collation` - Active [`CollationMode`].
/// * `warns` - Mutable warning accumulator.
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if key vector lengths differ or coercion fails.
pub(super) fn multi_key_order_indices(
    key_vecs: &[&RVal],
    dir: SortDirection,
    na_policy: NaSortPolicy,
    collation: CollationMode,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<RInteger>> {
    let mut cols = Vec::with_capacity(key_vecs.len());
    for &kv in key_vecs {
        if rank_of(kv)? == CoerceRank::Character {
            cols.push(OrderColumn::Char(to_chr_vec(kv).unwrap_or_default()));
        } else {
            cols.push(OrderColumn::Double(to_dbl_vec(kv, warns)?));
        }
    }
    let n = cols.first().map_or(0, OrderColumn::len);
    if cols.iter().any(|c| c.len() != n) {
        return Err(rt_err("argument lengths differ"));
    }
    if cols.first().is_none_or(OrderColumn::is_empty) {
        return Ok(Vec::new());
    }
    let mut rows: Vec<usize> = (0..n)
        .filter(|&i| na_policy != NaSortPolicy::Omit || !cols.iter().any(|c| c.is_na_at(i)))
        .collect();
    rows.sort_by(|&a, &b| {
        for col in &cols {
            let ord = col.cmp_rows(a, b, dir, na_policy, collation);
            if ord != core::cmp::Ordering::Equal {
                return ord;
            }
        }
        a.cmp(&b)
    });
    Ok(rows
        .into_iter()
        .map(|z| {
            z.checked_add(1)
                .and_then(|o| i32::try_from(o).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect())
}

impl Vm {
    /// Evaluates R's `identical(x, y)` comparing storage kind, `CompactSeq`, `NA_real_` vs `NaN`, and attributes.
    ///
    /// # Arguments
    /// * `x` - Left [`RVal`].
    /// * `y` - Right [`RVal`].
    ///
    /// # Returns
    /// `true` iff `x` and `y` are strictly identical in R semantics.
    #[must_use]
    pub fn r_identical(&self, x: &RVal, y: &RVal) -> bool {
        if !self.attrs_identical(x.attrs(), y.attrs()) {
            return false;
        }
        match (x, y) {
            (RVal::Null, RVal::Null) | (RVal::MissingArg, RVal::MissingArg) => true,
            (RVal::Symbol(a), RVal::Symbol(b)) | (RVal::Builtin(a), RVal::Builtin(b)) => a == b,
            (RVal::Env(a), RVal::Env(b)) => a == b,
            (RVal::Closure(a), RVal::Closure(b)) => a.id == b.id,
            (RVal::CompactSeq(sa, ma, _), RVal::CompactSeq(sb, mb, _)) => {
                ma == mb && sa.start == sb.start && sa.step == sb.step && sa.len == sb.len
            }
            (RVal::CompactSeq(seq_desc, mode, _), RVal::Atomic(vb))
            | (RVal::Atomic(vb), RVal::CompactSeq(seq_desc, mode, _)) => {
                Self::compact_seq_identical_to_atomic(*seq_desc, *mode, &vb.storage)
            }
            (RVal::Atomic(va), RVal::Atomic(vb)) => match (&va.storage, &vb.storage) {
                (AtomicStorage::Double(da), AtomicStorage::Double(db)) => {
                    da.len() == db.len()
                        && da.iter().zip(db).all(|(a, b)| {
                            (a.is_na_real() && b.is_na_real())
                                || (a.is_nan_not_na() && b.is_nan_not_na())
                                || (!a.is_na_or_nan()
                                    && !b.is_na_or_nan()
                                    && (a.to_f64() - b.to_f64()).abs() == 0.0)
                        })
                }
                (sa, sb) => sa == sb,
            },
            (RVal::List(la), RVal::List(lb)) => {
                la.is_pairlist == lb.is_pairlist
                    && la.is_expr_vec == lb.is_expr_vec
                    && la.elems.len() == lb.elems.len()
                    && la
                        .elems
                        .iter()
                        .zip(&lb.elems)
                        .all(|(ea, eb)| self.r_identical(ea, eb))
            }
            (RVal::Call(ca), RVal::Call(cb)) => {
                self.r_identical(&ca.head, &cb.head)
                    && ca.args.len() == cb.args.len()
                    && ca
                        .args
                        .iter()
                        .zip(&cb.args)
                        .all(|((ta, va), (tb, vb))| ta == tb && self.r_identical(va, vb))
            }
            (RVal::S4(sa), RVal::S4(sb)) => {
                sa.class_name == sb.class_name
                    && sa.slots.len() == sb.slots.len()
                    && sa
                        .slots
                        .iter()
                        .all(|(k, v)| sb.slots.get(k).is_some_and(|ov| self.r_identical(v, ov)))
            }
            _ => false,
        }
    }

    /// Compares a [`CompactSeqDesc`] against an [`AtomicStorage`] buffer for `identical`.
    ///
    /// # Arguments
    /// * `seq_desc` - Compact sequence descriptor.
    /// * `mode` - Compact sequence element mode.
    /// * `storage` - Materialized atomic storage.
    ///
    /// # Returns
    /// `true` iff lengths, storage modes, and all element values match.
    #[must_use]
    fn compact_seq_identical_to_atomic(
        seq_desc: CompactSeqDesc,
        mode: CompactSeqMode,
        storage: &AtomicStorage,
    ) -> bool {
        match (mode, storage) {
            (CompactSeqMode::Integer, AtomicStorage::Integer(iv)) => {
                u64::try_from(iv.len()).unwrap_or(u64::MAX) == seq_desc.len
                    && iv.iter().enumerate().all(|(i, ri)| {
                        let exp = seq_desc.get_zero_based(u64::try_from(i).unwrap_or(0));
                        ri.to_finite_i32().map(i64::from) == exp
                    })
            }
            (CompactSeqMode::Double, AtomicStorage::Double(dv)) => {
                u64::try_from(dv.len()).unwrap_or(u64::MAX) == seq_desc.len
                    && dv.iter().enumerate().all(|(i, rd)| {
                        let exp = seq_desc
                            .get_zero_based(u64::try_from(i).unwrap_or(0))
                            .unwrap_or(0);
                        !rd.is_na_or_nan()
                            && (rd.to_f64() - seq::i64_to_f64_approx(exp)).abs() == 0.0
                    })
            }
            _ => false,
        }
    }

    /// Compares optional [`RAttrs`] for `identical`.
    ///
    /// # Arguments
    /// * `a` - Left optional attributes.
    /// * `b` - Right optional attributes.
    ///
    /// # Returns
    /// `true` iff attributes match identically.
    fn attrs_identical(&self, a: Option<&RAttrs>, b: Option<&RAttrs>) -> bool {
        let empty = RAttrs::default();
        let ra = a.unwrap_or(&empty);
        let rb = b.unwrap_or(&empty);
        ra.names == rb.names
            && ra.dim == rb.dim
            && ra.dimnames == rb.dimnames
            && ra.class == rb.class
            && ra.custom.len() == rb.custom.len()
            && ra
                .custom
                .iter()
                .all(|(k, v)| rb.custom.get(k).is_some_and(|ov| self.r_identical(v, ov)))
    }

    /// Evaluates `all.equal(target, current)` (`TRUE` when equal within `1.5e-8`, character diff otherwise).
    ///
    /// # Arguments
    /// * `x` - Target [`RVal`].
    /// * `y` - Current [`RVal`].
    ///
    /// # Returns
    /// `TRUE` or descriptive character scalar.
    #[must_use]
    pub fn r_all_equal(&self, x: &RVal, y: &RVal) -> RVal {
        if self.r_identical(x, y) {
            return RVal::scalar_bool(true);
        }
        let mut warns = Vec::new();
        if let (Ok(dx), Ok(dy)) = (to_dbl_vec(x, &mut warns), to_dbl_vec(y, &mut warns))
            && dx.len() == dy.len()
            && dx.iter().zip(&dy).all(|(a, b)| {
                (a.is_na_real() && b.is_na_real())
                    || (a.is_nan_not_na() && b.is_nan_not_na())
                    || (!a.is_na_or_nan()
                        && !b.is_na_or_nan()
                        && (a.to_f64() - b.to_f64()).abs() <= 1.5e-8)
            })
        {
            return RVal::scalar_bool(true);
        }
        RVal::scalar_str("Objects differ")
    }
}
