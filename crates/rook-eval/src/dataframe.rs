// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed Copy-On-Modify (`COW`) R 4.6 `data.frame` engine (`rook-eval::dataframe`).
//!
//! Implements `O(1)` negative-integer compact row names (`RowNamesStorage::CompactAuto`),
//! R 4.6 `stringsAsFactors = FALSE` tabular construction, column recycling with `E1101`
//! (`RookError::DataFrameRowLengthMismatch`), single-owner (`Rc::strong_count == 1`) zero-copy
//! column mutations, 1-D/2-D `[.data.frame` slicing, `cbind`/`rbind`, tabular formatting and
//! `summary`, row-wise `duplicated`/`unique`, and NSE helpers (`with`, `within`, `subset`, `transform`).

use crate::arith::round_half_even;
use crate::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::format::{deparse_val, format_rval_for_print, is_syntactic_ident};
use crate::subset::{apply_subassign_single, eval_subset_double, eval_subset_single};
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{S3ActiveContext, VarSlot, Vm};
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Strongly-typed non-negative row count of a `data.frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(transparent)]
pub struct RowCount(
    /// Underlying row cardinality.
    usize,
);

impl RowCount {
    /// Zero-row `data.frame` cardinality (`0`).
    pub const ZERO: Self = Self(0);

    /// Wraps a `usize` row count in [`RowCount`].
    ///
    /// # Arguments
    /// * `rows` - Number of rows.
    ///
    /// # Returns
    /// Typed [`RowCount`].
    #[must_use]
    pub const fn new(rows: usize) -> Self {
        Self(rows)
    }

    /// Returns the raw `usize` row count.
    ///
    /// # Returns
    /// Row count.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// Strongly-typed `row.names` representation backing an R 4.6 `data.frame`.
///
/// Uses `O(1)` `c(NA_integer_, -n)` negative-integer compact storage for automatic `1:n` row names
/// so million-row data frames allocate **zero** row-name strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowNamesStorage {
    /// Automatic `1..=n` row names encoded in `O(1)` space as `c(NA_integer_, -n)`.
    CompactAuto(
        /// Number of rows represented compactly.
        RowCount,
    ),
    /// Explicit non-missing unique 32-bit integer row names.
    ExplicitInt(
        /// Explicit integer row identifiers.
        Vec<RInteger>,
    ),
    /// Explicit non-missing unique UTF-8 character row names.
    ExplicitChr(
        /// Explicit character row identifiers.
        Vec<String>,
    ),
}

impl RowNamesStorage {
    /// Returns the number of rows described by this [`RowNamesStorage`].
    ///
    /// # Returns
    /// [`RowCount`].
    #[must_use]
    pub const fn row_count(&self) -> RowCount {
        match self {
            Self::CompactAuto(rc) => *rc,
            Self::ExplicitInt(v) => RowCount::new(v.len()),
            Self::ExplicitChr(v) => RowCount::new(v.len()),
        }
    }

    /// Encodes this [`RowNamesStorage`] into the internal `"row.names"` attribute [`RVal`]
    /// (`c(NA_integer_, -n)` for `CompactAuto` per R 4.x internals).
    ///
    /// # Returns
    /// Attribute [`RVal`] stored at `attrs.custom["row.names"]`.
    #[must_use]
    pub fn to_attr_rval(&self) -> RVal {
        match self {
            Self::CompactAuto(rc) => {
                let n_i32 = i32::try_from(rc.get()).unwrap_or(i32::MAX);
                let neg =
                    RInteger::from_finite_i32(n_i32.saturating_neg()).unwrap_or(RInteger::ZERO);
                RVal::int_vec(vec![RInteger::NA, neg])
            }
            Self::ExplicitInt(ints) => RVal::int_vec(ints.clone()),
            Self::ExplicitChr(strs) => RVal::chr_vec(strs.iter().cloned().map(Some).collect()),
        }
    }

    /// Materializes user-visible character `row.names(df)` on demand (`"1"`, `"2"`, ..., `"n"` for `CompactAuto`).
    ///
    /// # Returns
    /// Character [`RVal`] of length `self.row_count().get()`.
    #[must_use]
    pub fn to_character_rval(&self) -> RVal {
        match self {
            Self::CompactAuto(rc) => {
                let n = rc.get();
                let out = (1..=n).map(|i| Some(i.to_string())).collect();
                RVal::chr_vec(out)
            }
            Self::ExplicitInt(ints) => {
                let out = ints
                    .iter()
                    .map(|ri| ri.to_finite_i32().map(|v| v.to_string()))
                    .collect();
                RVal::chr_vec(out)
            }
            Self::ExplicitChr(strs) => RVal::chr_vec(strs.iter().cloned().map(Some).collect()),
        }
    }

    /// Returns the string label for 0-based row `row_idx`.
    ///
    /// # Arguments
    /// * `row_idx` - 0-based row index.
    ///
    /// # Returns
    /// Row label string.
    #[must_use]
    pub fn label_at(&self, row_idx: usize) -> String {
        match self {
            Self::CompactAuto(_) => row_idx.saturating_add(1).to_string(),
            Self::ExplicitInt(ints) => ints
                .get(row_idx)
                .and_then(|ri| ri.to_finite_i32())
                .map_or_else(|| "NA".to_owned(), |v| v.to_string()),
            Self::ExplicitChr(strs) => strs.get(row_idx).cloned().unwrap_or_default(),
        }
    }

    /// Decodes [`RowNamesStorage`] from a `data.frame` [`ListBox`]'s `"row.names"` custom attribute.
    ///
    /// # Arguments
    /// * `lb` - Underlying `data.frame` column [`ListBox`].
    ///
    /// # Returns
    /// Decoded [`RowNamesStorage`].
    #[must_use]
    pub fn from_list_box(lb: &ListBox) -> Self {
        if let Some(rn_attr) = lb.attrs.custom.get("row.names") {
            if let RVal::Atomic(vb) = rn_attr {
                match &vb.storage {
                    AtomicStorage::Integer(ints) => {
                        if let [first, second] = ints.as_slice()
                            && first.is_na()
                        {
                            let raw_n = second.to_finite_i32().unwrap_or(0);
                            if raw_n <= 0 {
                                let mag = usize::try_from(raw_n.unsigned_abs()).unwrap_or(0);
                                return Self::CompactAuto(RowCount::new(mag));
                            }
                            let pos_n = usize::try_from(raw_n).unwrap_or(0);
                            let seq_ints = (1..=pos_n)
                                .map(|i| {
                                    RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1))
                                        .unwrap_or(RInteger::ONE)
                                })
                                .collect();
                            return Self::ExplicitInt(seq_ints);
                        }
                        return Self::ExplicitInt(ints.clone());
                    }
                    AtomicStorage::Character(chrs) => {
                        let strs = chrs
                            .iter()
                            .map(|opt| opt.clone().unwrap_or_else(|| "NA".to_owned()))
                            .collect();
                        return Self::ExplicitChr(strs);
                    }
                    AtomicStorage::Raw(_)
                    | AtomicStorage::Logical(_)
                    | AtomicStorage::Double(_)
                    | AtomicStorage::Complex(_) => {}
                }
            }
            if let Ok(chrs) = to_chr_vec(rn_attr) {
                let strs = chrs
                    .into_iter()
                    .map(|opt| opt.unwrap_or_else(|| "NA".to_owned()))
                    .collect();
                return Self::ExplicitChr(strs);
            }
        }
        let fallback_rows = lb.elems.first().map_or(0, column_obs_len);
        Self::CompactAuto(RowCount::new(fallback_rows))
    }

    /// Validates and parses an explicit `row.names` [`RVal`] against `expected_rows`.
    ///
    /// # Arguments
    /// * `val` - Supplied `row.names` [`RVal`] (`NULL` resets to `CompactAuto`).
    /// * `expected_rows` - Required row count.
    ///
    /// # Returns
    /// Validated [`RowNamesStorage`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on length mismatch, missing (`NA`) values, or duplicate row names.
    pub fn parse_validated(val: &RVal, expected_rows: RowCount) -> RookResult<Self> {
        let n = expected_rows.get();
        if matches!(val, RVal::Null) {
            return Ok(Self::CompactAuto(expected_rows));
        }
        if matches!(
            val,
            RVal::Atomic(vb) if matches!(vb.storage, AtomicStorage::Integer(_))
        ) || matches!(val, RVal::CompactSeq(_, CompactSeqMode::Integer, _))
        {
            let mut warns = Vec::new();
            let ints = to_int_vec(val, &mut warns)?;
            if ints.len() != n {
                return Err(rt_err("invalid 'row.names' length"));
            }
            let mut seen = BTreeSet::new();
            for &ri in &ints {
                let Some(fin) = ri.to_finite_i32() else {
                    return Err(rt_err("missing values in 'row.names' are not allowed"));
                };
                if !seen.insert(fin) {
                    return Err(rt_err(format!(
                        "duplicate 'row.names' are not allowed: {fin}"
                    )));
                }
            }
            return Ok(Self::ExplicitInt(ints));
        }
        let chrs = to_chr_vec(val)?;
        if chrs.len() != n {
            return Err(rt_err("invalid 'row.names' length"));
        }
        let mut seen = BTreeSet::new();
        let mut out = Vec::with_capacity(n);
        for item in chrs {
            let Some(s) = item else {
                return Err(rt_err("missing values in 'row.names' are not allowed"));
            };
            if !seen.insert(s.clone()) {
                return Err(rt_err(format!(
                    "duplicate 'row.names' are not allowed: '{s}'"
                )));
            }
            out.push(s);
        }
        Ok(Self::ExplicitChr(out))
    }
}

/// Extracts the underlying [`ListBox`] reference when `val` inherits from S3 class `"data.frame"`.
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
///
/// # Returns
/// `Some(&ListBox)` when `val` is a `data.frame`, else `None`.
#[must_use]
pub fn as_data_frame_list(val: &RVal) -> Option<&ListBox> {
    let RVal::List(lb) = val else {
        return None;
    };
    lb.attrs
        .class
        .as_ref()
        .is_some_and(|cls| cls.iter().any(|c| c == "data.frame"))
        .then_some(lb.as_ref())
}

/// Returns `true` when `val` inherits from S3 class `"data.frame"`.
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
///
/// # Returns
/// `true` when `val` is a `List` carrying `"data.frame"` in `attrs.class`.
#[must_use]
pub fn is_data_frame(val: &RVal) -> bool {
    as_data_frame_list(val).is_some()
}

/// Returns `(nrows, ncols)` for a `data.frame` [`RVal`] in `O(1)` time without materializing row names.
///
/// # Arguments
/// * `val` - Candidate `data.frame` [`RVal`].
///
/// # Returns
/// `Some((nrows, ncols))` when `val` is a `data.frame`, else `None`.
#[must_use]
pub fn data_frame_dims(val: &RVal) -> Option<(usize, usize)> {
    as_data_frame_list(val).map(|lb| {
        let rows = RowNamesStorage::from_list_box(lb).row_count().get();
        (rows, lb.elems.len())
    })
}

/// Computes the observation (row) count of a single candidate column value (`nrow` for matrices/data frames, else `length`).
///
/// # Arguments
/// * `col` - Candidate column [`RVal`].
///
/// # Returns
/// Observation count.
#[must_use]
pub fn column_obs_len(col: &RVal) -> usize {
    if crate::temporal::has_s3_class(col, "POSIXlt") {
        return crate::temporal::posixlt_obs_len(col);
    }
    if let Some((nr, _)) = data_frame_dims(col) {
        return nr;
    }
    if let Some(dims) = col.attrs().and_then(|a| a.dim.as_deref())
        && dims.len() >= 2
    {
        return dims.first().copied().unwrap_or(0);
    }
    usize::try_from(col.r_len_u64()).unwrap_or(0)
}

/// Assemble a canonical `data.frame` [`RVal`] from validated columns, column names, row names, and optional S3 class hierarchy.
///
/// # Arguments
/// * `cols` - Column vectors, all having length `row_names.row_count().get()`.
/// * `col_names` - Column names (`len == cols.len()`).
/// * `row_names` - Validated [`RowNamesStorage`].
/// * `classes` - S3 class vector (defaults to `vec!["data.frame"]` when `None`).
///
/// # Returns
/// `RVal::List` with `"data.frame"` class and `"row.names"` attribute.
#[must_use]
pub fn build_data_frame_rval(
    cols: Vec<RVal>,
    col_names: Vec<String>,
    row_names: &RowNamesStorage,
    classes: Option<Vec<String>>,
) -> RVal {
    let mut custom = BTreeMap::new();
    custom.insert("row.names".to_owned(), row_names.to_attr_rval());
    let names_opt = Some(col_names.into_iter().map(Some).collect());
    let class_vec = classes.unwrap_or_else(|| vec!["data.frame".to_owned()]);
    RVal::List(Rc::new(ListBox {
        elems: cols,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: names_opt,
            dim: None,
            dimnames: None,
            class: Some(class_vec),
            custom,
        },
    }))
}

/// Converts a single raw string (`None` == `NA_character_`) into a syntactically valid R name per `make.names`.
///
/// # Arguments
/// * `raw_opt` - Optional input string (`None` produces `"NA."`).
/// * `allow_underscore` - Whether `'_'` is permitted (`allow_ = TRUE` in R 4.x).
///
/// # Returns
/// Syntactically valid R identifier.
#[must_use]
pub fn make_single_r_name(raw_opt: Option<&str>, allow_underscore: bool) -> String {
    let Some(raw) = raw_opt else {
        return "NA.".to_owned();
    };
    if raw.is_empty() {
        return "X".to_owned();
    }
    let mut cleaned = String::with_capacity(raw.len().saturating_add(2));
    for ch in raw.chars() {
        if ch.is_alphabetic() || ch.is_ascii_digit() || ch == '.' || (allow_underscore && ch == '_')
        {
            cleaned.push(ch);
        } else {
            cleaned.push('.');
        }
    }
    let needs_x_prefix = {
        let mut it = cleaned.chars();
        let c1 = it.next().unwrap_or('0');
        if c1 == '.' {
            it.next().is_some_and(|c2| c2.is_ascii_digit())
        } else {
            !c1.is_alphabetic()
        }
    };
    if needs_x_prefix {
        cleaned.insert(0, 'X');
    }
    let is_dots_reserved = cleaned == "..."
        || cleaned
            .strip_prefix("..")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()));
    if !is_syntactic_ident(&cleaned) || is_dots_reserved {
        cleaned.push('.');
    }
    cleaned
}

/// Deduplicates `names` in order by appending `<sep>1`, `<sep>2`, ... matching `base::make.unique`.
///
/// # Arguments
/// * `names` - Input string vector.
/// * `sep` - Separator string (default `"."`).
///
/// # Returns
/// Deduplicated `Vec<String>`.
#[must_use]
pub fn make_unique_vec(names: Vec<String>, sep: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(names.len());
    for nm in names {
        if seen.insert(nm.clone()) {
            out.push(nm);
        } else {
            let mut k = counts.get(&nm).copied().unwrap_or(1);
            loop {
                let candidate = format!("{nm}{sep}{k}");
                k = k.saturating_add(1);
                if seen.insert(candidate.clone()) {
                    counts.insert(nm, k);
                    out.push(candidate);
                    break;
                }
            }
        }
    }
    out
}

/// Converts a character column [`RVal`] into an R `"factor"` vector (sorted unique non-`NA` levels).
///
/// # Arguments
/// * `chr_col` - Character [`RVal`].
///
/// # Returns
/// Factor [`RVal`] (`typeof == "integer"`, `class = "factor"`, `levels` attribute).
#[must_use]
fn character_to_factor(chr_col: &RVal) -> RVal {
    let chrs = to_chr_vec(chr_col).unwrap_or_default();
    let mut level_set = BTreeSet::new();
    for s in chrs.iter().flatten() {
        level_set.insert(s.clone());
    }
    let levels: Vec<String> = level_set.into_iter().collect();
    let mut level_index = BTreeMap::new();
    for (i, lv) in levels.iter().enumerate() {
        let code_i32 = i32::try_from(i.saturating_add(1)).unwrap_or(1);
        level_index.insert(
            lv.as_str(),
            RInteger::from_finite_i32(code_i32).unwrap_or(RInteger::NA),
        );
    }
    let codes: Vec<RInteger> = chrs
        .iter()
        .map(|opt| {
            opt.as_deref()
                .and_then(|s| level_index.get(s).copied())
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let mut custom = BTreeMap::new();
    custom.insert(
        "levels".to_owned(),
        RVal::chr_vec(levels.into_iter().map(Some).collect()),
    );
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(codes),
        RAttrs {
            names: None,
            dim: None,
            dimnames: None,
            class: Some(vec!["factor".to_owned()]),
            custom,
        },
    )))
}

/// Recycles a length-1 column `col` to `target_rows` rows (or returns `col` unchanged if already `target_rows`).
///
/// # Arguments
/// * `col` - Column vector (`len == 1` or `len == target_rows`).
/// * `col_name` - Column name for `E1101` diagnostic reporting.
/// * `target_rows` - Target row count.
///
/// # Returns
/// Column of length `target_rows`.
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) if `len != 1 && len != target_rows`.
pub fn recycle_column_to_rows(col: &RVal, col_name: &str, target_rows: usize) -> RookResult<RVal> {
    let actual = column_obs_len(col);
    if actual == target_rows {
        return Ok(col.clone());
    }
    if actual != 1 || target_rows == 0 {
        return Err(RookError::DataFrameRowLengthMismatch {
            expected_rows: target_rows,
            column: col_name.to_owned(),
            actual_rows: actual,
        });
    }
    let mut warns = Vec::new();
    let idx: Vec<RInteger> = vec![RInteger::ONE; target_rows];
    eval_subset_single(col, &[RVal::int_vec(idx)], true, &mut warns)
}

/// Expands a single `(optional_tag, RVal)` argument passed to `data.frame(...)` into one or more
/// `(column_name, column_rval, candidate_row_names)` entries.
///
/// # Arguments
/// * `tag_opt` - Optional explicit argument name (`a = 1:3`).
/// * `val` - Argument [`RVal`].
/// * `pos_idx` - 1-based argument position for fallback naming.
/// * `fix_empty_names` - Whether unnamed columns receive synthesized `"Var.<k>"` names.
/// * `strings_as_factors` - Whether character columns convert to `"factor"`.
/// * `out_cols` - Output `(col_name, col_val)` accumulator.
/// * `inferred_rn` - First non-trivial row names discovered on an input `data.frame`, `matrix`, or named vector.
///
/// # Returns
/// `Ok(())` once columns are appended to `out_cols`.
///
/// # Errors
/// Propagates coercion errors.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn expand_df_constructor_arg(
    tag_opt: Option<&str>,
    val: &RVal,
    pos_idx: usize,
    fix_empty_names: bool,
    strings_as_factors: bool,
    out_cols: &mut Vec<(String, RVal)>,
    inferred_rn: &mut Option<RowNamesStorage>,
) -> RookResult<()> {
    let clean_tag = tag_opt.filter(|s| !s.is_empty());
    if let Some(lb) = as_data_frame_list(val) {
        let rn = RowNamesStorage::from_list_box(lb);
        if inferred_rn.is_none() && !matches!(rn, RowNamesStorage::CompactAuto(_)) {
            *inferred_rn = Some(rn);
        }
        for (i, sub_col) in lb.elems.iter().enumerate() {
            let sub_nm = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(Option::as_deref)
                .unwrap_or("");
            let nm = match clean_tag {
                Some(prefix) if lb.elems.len() > 1 => {
                    format!("{prefix}.{sub_nm}")
                }
                Some(prefix) => prefix.to_owned(),
                None => sub_nm.to_owned(),
            };
            out_cols.push((nm, sub_col.clone()));
        }
        return Ok(());
    }

    if let Some(dims) = val.attrs().and_then(|a| a.dim.clone())
        && dims.len() == 2
    {
        let nrows = dims.first().copied().unwrap_or(0);
        let ncols = dims.get(1).copied().unwrap_or(0);
        if inferred_rn.is_none()
            && let Some(Some(rn_vec)) = val.attrs().and_then(|a| a.dimnames.as_ref()?.first())
            && rn_vec.len() == nrows
            && rn_vec.iter().all(Option::is_some)
        {
            let strs: Vec<String> = rn_vec
                .iter()
                .map(|o| o.clone().unwrap_or_default())
                .collect();
            if strs.iter().collect::<BTreeSet<_>>().len() == nrows {
                *inferred_rn = Some(RowNamesStorage::ExplicitChr(strs));
            }
        }
        let col_dimnames = val
            .attrs()
            .and_then(|a| a.dimnames.as_ref()?.get(1))
            .and_then(Option::as_ref);
        let mut warns = Vec::new();
        for j in 0..ncols {
            let j_1 = RInteger::from_finite_i32(i32::try_from(j.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE);
            let mut slice = eval_subset_single(
                val,
                &[RVal::MissingArg, RVal::scalar_int(j_1)],
                true,
                &mut warns,
            )?;
            let mut dummy = 0_u64;
            let _ = slice.attrs_mut(&mut dummy).map(|at| {
                at.dim = None;
                at.dimnames = None;
                at.names = None;
            });
            if strings_as_factors && slice.typeof_str() == "character" {
                slice = character_to_factor(&slice);
            }
            let base_cn = col_dimnames
                .and_then(|v| v.get(j))
                .and_then(Option::as_deref)
                .map_or_else(
                    || {
                        if ncols == 1 {
                            clean_tag.unwrap_or("V1").to_owned()
                        } else {
                            format!("X{}", j.saturating_add(1))
                        }
                    },
                    str::to_owned,
                );
            let nm = match clean_tag {
                Some(prefix) if ncols > 1 => format!("{prefix}.{base_cn}"),
                _ => base_cn,
            };
            out_cols.push((nm, slice));
        }
        return Ok(());
    }

    if let RVal::List(lb) = val
        && !lb.is_pairlist
        && !lb.is_expr_vec
        && !val.is_object()
    {
        for (i, elem) in lb.elems.iter().enumerate() {
            let sub_tag = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(i))
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty());
            let combined_tag = match (clean_tag, sub_tag) {
                (Some(p), Some(s)) => Some(format!("{p}.{s}")),
                (Some(p), None) => Some(p.to_owned()),
                (None, Some(s)) => Some(s.to_owned()),
                (None, None) => None,
            };
            expand_df_constructor_arg(
                combined_tag.as_deref(),
                elem,
                pos_idx.saturating_add(i),
                fix_empty_names,
                strings_as_factors,
                out_cols,
                inferred_rn,
            )?;
        }
        return Ok(());
    }

    let mut col_val = val.clone();
    if inferred_rn.is_none()
        && let Some(nms) = col_val.attrs().and_then(|a| a.names.clone())
        && !nms.is_empty()
        && nms.iter().all(Option::is_some)
    {
        let strs: Vec<String> = nms.into_iter().map(Option::unwrap_or_default).collect();
        if strs.iter().collect::<BTreeSet<_>>().len() == strs.len() {
            *inferred_rn = Some(RowNamesStorage::ExplicitChr(strs));
        }
    }
    if !col_val.is_object() {
        let mut dummy = 0_u64;
        let _ = col_val.attrs_mut(&mut dummy).map(|at| {
            at.names = None;
        });
    }
    if strings_as_factors && !col_val.is_object() && col_val.typeof_str() == "character" {
        col_val = character_to_factor(&col_val);
    }
    let col_name = match clean_tag {
        Some(s) => s.to_owned(),
        None if fix_empty_names => format!("Var.{pos_idx}"),
        None => String::new(),
    };
    out_cols.push((col_name, col_val));
    Ok(())
}

/// Evaluates `data.frame(..., row.names = NULL, check.rows = FALSE, check.names = TRUE, fix.empty.names = TRUE, stringsAsFactors = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` argument list.
///
/// # Returns
/// Constructed `data.frame` [`RVal`].
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) on incompatible column lengths or
/// [`RookError::Runtime`] on invalid `row.names`.
#[allow(clippy::too_many_lines)]
pub fn construct_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let mut row_names_arg: Option<RVal> = None;
    let mut check_names = true;
    let mut fix_empty_names = true;
    let mut strings_as_factors = false;
    let mut data_items: Vec<(Option<&str>, &RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("row.names") => row_names_arg = Some(val.clone()),
            Some("check.rows") => {
                let _ = vm.eval_scalar_cond(val)?;
            }
            Some("check.names") => check_names = vm.eval_scalar_cond(val)?,
            Some("fix.empty.names") => fix_empty_names = vm.eval_scalar_cond(val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(val)?,
            other => data_items.push((other, val)),
        }
    }

    let mut raw_cols: Vec<(String, RVal)> = Vec::new();
    let mut inferred_rn: Option<RowNamesStorage> = None;
    for (idx, (tag_opt, val)) in data_items.into_iter().enumerate() {
        if matches!(val, RVal::Null) && tag_opt.is_none() {
            continue;
        }
        expand_df_constructor_arg(
            tag_opt,
            val,
            idx.saturating_add(1),
            fix_empty_names,
            strings_as_factors,
            &mut raw_cols,
            &mut inferred_rn,
        )?;
    }

    // Handle `row.names = <single col index or single col name>` extraction before sizing
    let mut extracted_rn_col: Option<RVal> = None;
    if let Some(ref rn_spec) = row_names_arg
        && !matches!(rn_spec, RVal::Null)
        && rn_spec.r_len_u64() == 1
        && raw_cols.iter().any(|(_, c)| column_obs_len(c) != 1)
        && let RVal::Atomic(vb) = rn_spec
    {
        match &vb.storage {
            AtomicStorage::Character(cv) => {
                if let Some(Some(cname)) = cv.first()
                    && let Some(found_idx) = raw_cols.iter().position(|(n, _)| n == cname)
                {
                    extracted_rn_col = Some(raw_cols.remove(found_idx).1);
                }
            }
            AtomicStorage::Integer(_) | AtomicStorage::Double(_) => {
                let mut warns = Vec::new();
                let iv = to_int_vec(rn_spec, &mut warns).unwrap_or_default();
                if let Some(pos1) = iv.first().and_then(|i| i.to_finite_i32())
                    && let Ok(u1) = usize::try_from(pos1)
                    && u1 >= 1
                    && u1 <= raw_cols.len()
                {
                    extracted_rn_col = Some(raw_cols.remove(u1.saturating_sub(1)).1);
                }
            }
            AtomicStorage::Raw(_) | AtomicStorage::Logical(_) | AtomicStorage::Complex(_) => {}
        }
    }

    // Determine target row count (`0` if empty or any 0-row column, verifying compatibility)
    let target_rows = if raw_cols.is_empty() {
        row_names_arg
            .as_ref()
            .filter(|v| !matches!(v, RVal::Null))
            .map_or(0, |v| usize::try_from(v.r_len_u64()).unwrap_or(0))
    } else if raw_cols.iter().any(|(_, c)| column_obs_len(c) == 0) {
        for (nm, c) in &raw_cols {
            let clen = column_obs_len(c);
            if clen != 0 {
                return Err(RookError::DataFrameRowLengthMismatch {
                    expected_rows: 0,
                    column: nm.clone(),
                    actual_rows: clen,
                }
                .into());
            }
        }
        0
    } else {
        raw_cols
            .iter()
            .map(|(_, c)| column_obs_len(c))
            .max()
            .unwrap_or(0)
    };

    let mut cols = Vec::with_capacity(raw_cols.len());
    let mut names = Vec::with_capacity(raw_cols.len());
    for (nm, col) in raw_cols {
        let recycled = recycle_column_to_rows(&col, &nm, target_rows)?;
        names.push(nm);
        cols.push(recycled);
    }

    if check_names {
        let sanitized: Vec<String> = names
            .into_iter()
            .map(|s| {
                if !fix_empty_names && s.is_empty() {
                    s
                } else {
                    make_single_r_name(Some(s.as_str()), true)
                }
            })
            .collect();
        names = make_unique_vec(sanitized, ".");
    }

    let rc = RowCount::new(target_rows);
    let final_rn = if let Some(rn_col) = extracted_rn_col {
        RowNamesStorage::parse_validated(&rn_col, rc)?
    } else if let Some(ref rn_spec) = row_names_arg {
        RowNamesStorage::parse_validated(rn_spec, rc)?
    } else if let Some(inf) = inferred_rn
        && inf.row_count() == rc
    {
        inf
    } else {
        RowNamesStorage::CompactAuto(rc)
    };

    Ok(build_data_frame_rval(cols, names, &final_rn, None))
}

/// Resolves 1-D column subscripts (`integer`, `double`, `logical`, `character`, or `MissingArg`)
/// against `ncols` and `col_names`.
///
/// # Arguments
/// * `sub` - Column subscript [`RVal`].
/// * `ncols` - Number of columns in the `data.frame`.
/// * `col_names` - Column names slice.
///
/// # Returns
/// Ordered 0-based selected column indices.
///
/// # Errors
/// Returns [`RookError::Runtime`] on undefined column names, `NA` subscripts, mixed signs, or out-of-bounds indices.
pub fn resolve_df_col_indices(
    sub: &RVal,
    ncols: usize,
    col_names: &[Option<String>],
) -> RookResult<Vec<usize>> {
    if matches!(sub, RVal::MissingArg) {
        return Ok((0..ncols).collect());
    }
    if matches!(sub, RVal::Null) {
        return Ok(Vec::new());
    }
    if let RVal::Atomic(vb) = sub
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        let mut out = Vec::with_capacity(chrs.len());
        for opt_s in chrs {
            let Some(target) = opt_s else {
                return Err(rt_err("undefined columns selected"));
            };
            let pos = col_names
                .iter()
                .position(|n| n.as_deref() == Some(target.as_str()))
                .ok_or_else(|| rt_err(format!("undefined columns selected: '{target}'")))?;
            out.push(pos);
        }
        return Ok(out);
    }
    if let RVal::Atomic(vb) = sub
        && let AtomicStorage::Logical(lgls) = &vb.storage
    {
        if lgls.is_empty() {
            return Ok(Vec::new());
        }
        if lgls.len() > ncols {
            return Err(rt_err("logical subscript too long"));
        }
        let mut out = Vec::new();
        for j in 0..ncols {
            let lv = lgls
                .get(j.checked_rem(lgls.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RLogical::False);
            match lv {
                RLogical::True => out.push(j),
                RLogical::False => {}
                RLogical::Na => return Err(rt_err("undefined columns selected (NA subscript)")),
            }
        }
        return Ok(out);
    }

    let mut warns = Vec::new();
    let ints = to_int_vec(sub, &mut warns)?;
    let mut has_pos = false;
    let mut has_neg = false;
    let mut raw_vals = Vec::with_capacity(ints.len());
    for ri in ints {
        let v = ri
            .to_finite_i32()
            .ok_or_else(|| rt_err("undefined columns selected (NA index)"))?;
        if v > 0 {
            has_pos = true;
        } else if v < 0 {
            has_neg = true;
        }
        raw_vals.push(v);
    }
    if has_pos && has_neg {
        return Err(rt_err("only 0's may be mixed with negative subscripts"));
    }
    if has_neg {
        let mut drop_set = BTreeSet::new();
        for v in raw_vals {
            if v < 0 {
                let u = usize::try_from(v.unsigned_abs()).unwrap_or(0);
                if u <= ncols {
                    drop_set.insert(u.saturating_sub(1));
                }
            }
        }
        return Ok((0..ncols).filter(|j| !drop_set.contains(j)).collect());
    }
    let mut out = Vec::new();
    for v in raw_vals {
        if v > 0 {
            let u = usize::try_from(v).unwrap_or(usize::MAX);
            if u > ncols {
                return Err(rt_err("undefined columns selected"));
            }
            out.push(u.saturating_sub(1));
        }
    }
    Ok(out)
}

/// Slices a single column vector `col` (`1-D` vector or `2-D` embedded matrix/data.frame) by `row_sub`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `row_sub` - Row subscript [`RVal`].
///
/// # Returns
/// Row-sliced column [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
fn slice_column_by_rows(col: &RVal, row_sub: &RVal) -> RookResult<RVal> {
    if matches!(row_sub, RVal::MissingArg) {
        return Ok(col.clone());
    }
    let mut warns = Vec::new();
    if col
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2)
    {
        eval_subset_single(col, &[row_sub.clone(), RVal::MissingArg], false, &mut warns)
    } else {
        eval_subset_single(col, core::slice::from_ref(row_sub), false, &mut warns)
    }
}

/// Slices [`RowNamesStorage`] by `row_sub` (`MissingArg` preserves storage; character row subscripts
/// map row names to 1-based positions; repeated or `NA` selections deduplicate via `make.unique`).
///
/// # Arguments
/// * `rn` - Source [`RowNamesStorage`].
/// * `row_sub` - Row subscript [`RVal`].
///
/// # Returns
/// Pair `(normalized_1based_row_sub_for_cols, new_row_names)`.
///
/// # Errors
/// Propagates subscript coercion errors.
fn slice_row_names_and_normalize_sub(
    rn: &RowNamesStorage,
    row_sub: &RVal,
) -> RookResult<(RVal, RowNamesStorage)> {
    if matches!(row_sub, RVal::MissingArg) {
        return Ok((RVal::MissingArg, rn.clone()));
    }
    let nrows = rn.row_count().get();
    if let RVal::Atomic(vb) = row_sub
        && let AtomicStorage::Character(wanted) = &vb.storage
    {
        let mut label_to_idx = BTreeMap::new();
        for i in 0..nrows {
            label_to_idx.insert(rn.label_at(i), i);
        }
        let mut idx_ints = Vec::with_capacity(wanted.len());
        let mut out_labels = Vec::with_capacity(wanted.len());
        for opt_k in wanted {
            if let Some(k) = opt_k
                && let Some(&pos0) = label_to_idx.get(k)
            {
                let i1 = i32::try_from(pos0.saturating_add(1)).unwrap_or(1);
                idx_ints.push(RInteger::from_finite_i32(i1).unwrap_or(RInteger::NA));
                out_labels.push(k.clone());
            } else {
                idx_ints.push(RInteger::NA);
                out_labels.push("NA".to_owned());
            }
        }
        let dedup = make_unique_vec(out_labels, ".");
        return Ok((RVal::int_vec(idx_ints), RowNamesStorage::ExplicitChr(dedup)));
    }

    // Slice a 1..=nrows index probe using `eval_subset_single` so all 7 R index modes (negative, logical,
    // zero-drop, out-of-bounds->NA, CompactSeq) behave identically to vector subsetting!
    let probe: Vec<RInteger> = (1..=nrows)
        .map(|i| RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE))
        .collect();
    let mut warns = Vec::new();
    let selected_probe = eval_subset_single(
        &RVal::int_vec(probe),
        core::slice::from_ref(row_sub),
        true,
        &mut warns,
    )?;
    let sel_ints = to_int_vec(&selected_probe, &mut warns).unwrap_or_default();
    if sel_ints.is_empty() {
        return Ok((
            RVal::int_vec(Vec::new()),
            RowNamesStorage::CompactAuto(RowCount::ZERO),
        ));
    }
    let mut raw_labels = Vec::with_capacity(sel_ints.len());
    for &ri in &sel_ints {
        let lbl = ri
            .to_finite_i32()
            .and_then(|pos1| usize::try_from(pos1.saturating_sub(1)).ok())
            .map_or_else(|| "NA".to_owned(), |idx0| rn.label_at(idx0));
        raw_labels.push(lbl);
    }
    let dedup = make_unique_vec(raw_labels, ".");
    Ok((selected_probe, RowNamesStorage::ExplicitChr(dedup)))
}

/// Evaluates `[.data.frame(x, i, j, drop = ...)` supporting both 1-arg column selection (`df[cols]`)
/// and 2-arg tabular slicing (`df[rows, cols, drop = ...]`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments (`args[0]` is `df`).
///
/// # Returns
/// Sliced `data.frame` or dropped column vector [`RVal`].
///
/// # Errors
/// Propagates undefined column or subscript errors.
pub fn subset_single_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let df = args.first().map_or(&RVal::Null, |(_, v)| v);
    let RVal::List(lb) = df else {
        return Err(rt_err("'[.data.frame' applied to non-list").into());
    };
    let mut drop_opt: Option<bool> = None;
    let mut subs: Vec<&RVal> = Vec::new();
    for (tag, val) in args.iter().skip(1) {
        if tag.as_deref() == Some("drop") {
            drop_opt = Some(vm.eval_scalar_cond(val)?);
        } else {
            subs.push(val);
        }
    }

    let col_names_slice = lb.attrs.names.as_deref().unwrap_or(&[]);
    let ncols = lb.elems.len();
    let rn = RowNamesStorage::from_list_box(lb);
    let classes = lb.attrs.class.clone();

    if subs.is_empty() {
        return Ok(df.clone());
    }

    // 1-argument `df[cols]` (e.g., `df[1:2]` or `df["a"]`, without a comma!)
    if subs.len() == 1 {
        let c_sub = subs.first().copied().unwrap_or(&RVal::MissingArg);
        let col_idxs = resolve_df_col_indices(c_sub, ncols, col_names_slice)?;
        let mut out_cols = Vec::with_capacity(col_idxs.len());
        let mut out_names = Vec::with_capacity(col_idxs.len());
        for &j in &col_idxs {
            out_cols.push(lb.elems.get(j).cloned().unwrap_or(RVal::Null));
            out_names.push(
                col_names_slice
                    .get(j)
                    .and_then(Option::clone)
                    .unwrap_or_else(|| format!("V{}", j.saturating_add(1))),
            );
        }
        let dedup_names = make_unique_vec(out_names, ".");
        return Ok(build_data_frame_rval(out_cols, dedup_names, &rn, classes));
    }

    // 2-argument `df[rows, cols, drop = ...]`
    let row_sub = subs.first().copied().unwrap_or(&RVal::MissingArg);
    let col_sub = subs.get(1).copied().unwrap_or(&RVal::MissingArg);
    let col_is_missing = matches!(col_sub, RVal::MissingArg);
    let col_idxs = resolve_df_col_indices(col_sub, ncols, col_names_slice)?;
    let (norm_row_sub, new_rn) = slice_row_names_and_normalize_sub(&rn, row_sub)?;

    let mut out_cols = Vec::with_capacity(col_idxs.len());
    let mut out_names = Vec::with_capacity(col_idxs.len());
    for &j in &col_idxs {
        let orig_col = lb.elems.get(j).unwrap_or(&RVal::Null);
        out_cols.push(slice_column_by_rows(orig_col, &norm_row_sub)?);
        out_names.push(
            col_names_slice
                .get(j)
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1))),
        );
    }

    // R 4.6 rule: default `drop = FALSE` when `j` is omitted (`df[1:2, ]`), else `col_idxs.len() == 1`
    let should_drop = drop_opt.unwrap_or(!col_is_missing && out_cols.len() == 1);
    if should_drop && out_cols.len() == 1 {
        return Ok(out_cols.into_iter().next().unwrap_or(RVal::Null));
    }
    let dedup_names = make_unique_vec(out_names, ".");
    Ok(build_data_frame_rval(
        out_cols,
        dedup_names,
        &new_rn,
        classes,
    ))
}

/// Evaluates `[[.data.frame(x, i, j, exact = TRUE)` supporting 1-arg column extraction (`df[[col]]`)
/// and 2-arg scalar cell extraction (`df[[row, col]]`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Extracted column or cell [`RVal`].
///
/// # Errors
/// Propagates subscript bounds errors.
pub fn subset_double_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let df = args.first().map_or(&RVal::Null, |(_, v)| v);
    let mut exact = true;
    let mut subs: Vec<RVal> = Vec::new();
    for (tag, val) in args.iter().skip(1) {
        if tag.as_deref() == Some("exact") {
            exact = vm.eval_scalar_cond(val)?;
        } else {
            subs.push(val.clone());
        }
    }
    let mut warns = Vec::new();
    if subs.len() == 2 {
        let row_sub = subs.first().cloned().unwrap_or(RVal::Null);
        let col_sub = subs.get(1).cloned().unwrap_or(RVal::Null);
        let col = eval_subset_double(df, &[col_sub], exact, &mut warns)?;
        let cell = eval_subset_double(&col, &[row_sub], exact, &mut warns)?;
        return Ok(cell);
    }
    let first_sub = subs.first().cloned().unwrap_or(RVal::Null);
    Ok(eval_subset_double(df, &[first_sub], exact, &mut warns)?)
}

/// Evaluates `$.data.frame(x, name)` with exact match first, then unique prefix match.
///
/// # Arguments
/// * `df` - Receiver `data.frame` [`RVal`].
/// * `field_name` - Requested column name.
///
/// # Returns
/// Matched column [`RVal`] or [`RVal::Null`] when unmatched or ambiguous.
#[must_use]
pub fn dollar_data_frame(df: &RVal, field_name: &str) -> RVal {
    let RVal::List(lb) = df else {
        return RVal::Null;
    };
    let Some(nms) = lb.attrs.names.as_deref() else {
        return RVal::Null;
    };
    if let Some(exact_idx) = nms.iter().position(|n| n.as_deref() == Some(field_name)) {
        return lb.elems.get(exact_idx).cloned().unwrap_or(RVal::Null);
    }
    let mut partial_hit: Option<usize> = None;
    for (idx, opt_n) in nms.iter().enumerate() {
        if let Some(n) = opt_n
            && n.starts_with(field_name)
        {
            if partial_hit.is_some() {
                return RVal::Null;
            }
            partial_hit = Some(idx);
        }
    }
    partial_hit
        .and_then(|idx| lb.elems.get(idx).cloned())
        .unwrap_or(RVal::Null)
}

/// Mutates a single column (`$<-.data.frame` or 1-arg `[[<-.data.frame`) in place when `df` is
/// uniquely owned (`Rc::strong_count == 1`), supporting `NULL` column deletion and length-1 recycling!
///
/// # Arguments
/// * `df` - Mutable `data.frame` [`RVal`].
/// * `col_selector` - Column name (`Character(1)`) or 1-based column index (`Integer(1)` / `Double(1)`).
/// * `rhs` - Replacement column [`RVal`] (`NULL` deletes the column).
/// * `cow_copies` - Session COW copy counter (incremented **only** when `Rc::strong_count > 1`).
///
/// # Returns
/// `Ok(())` on valid column mutation or deletion.
///
/// # Errors
/// Returns [`RookError::DataFrameRowLengthMismatch`] (`E1101`) if `rhs` length is neither `1` nor `nrow(df)`.
pub fn assign_column_in_place(
    df: &mut RVal,
    col_selector: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
) -> RookResult<()> {
    let nrows = data_frame_dims(df).map_or(0, |(r, _)| r);
    let target_col: Option<RVal> = if matches!(rhs, RVal::Null) {
        None
    } else {
        Some(recycle_column_to_rows(rhs, "value", nrows)?)
    };

    let RVal::List(rc) = df else {
        return Err(rt_err("column assignment applied to non-data.frame"));
    };
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let lb = Rc::make_mut(rc);
    let ncols = lb.elems.len();
    let names_vec = lb.attrs.names.get_or_insert_with(|| {
        (0..ncols)
            .map(|i| Some(format!("V{}", i.saturating_add(1))))
            .collect()
    });

    if let RVal::Atomic(vb) = col_selector
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        let key = chrs
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("missing column name in replacement"))?;
        let existing = names_vec
            .iter()
            .position(|n| n.as_deref() == Some(key.as_str()));
        match (existing, target_col) {
            (Some(idx), Some(col_v)) => {
                let _ = lb.elems.get_mut(idx).map(|slot| *slot = col_v);
            }
            (Some(idx), None) => {
                let _ = lb.elems.remove(idx);
                let _ = names_vec.remove(idx);
            }
            (None, Some(col_v)) => {
                lb.elems.push(col_v);
                names_vec.push(Some(key));
            }
            (None, None) => {}
        }
        return Ok(());
    }

    let mut warns = Vec::new();
    let idx1 = to_int_vec(col_selector, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&u| u >= 1)
        .ok_or_else(|| rt_err("invalid column index in '[[<-.data.frame'"))?;
    let idx0 = idx1.saturating_sub(1);

    match target_col {
        Some(col_v) => match idx0.cmp(&ncols) {
            core::cmp::Ordering::Less => {
                let _ = lb.elems.get_mut(idx0).map(|slot| *slot = col_v);
            }
            core::cmp::Ordering::Equal => {
                lb.elems.push(col_v);
                names_vec.push(Some(format!("V{idx1}")));
            }
            core::cmp::Ordering::Greater => {
                return Err(rt_err(
                    "new columns would leave holes after existing columns",
                ));
            }
        },
        None => {
            if idx0 < ncols {
                let _ = lb.elems.remove(idx0);
                let _ = names_vec.remove(idx0);
            }
        }
    }
    Ok(())
}

/// Mutates a 1-D or 2-D slice of `df` (`[<-.data.frame`) in place when uniquely owned (`Rc::strong_count == 1`).
///
/// # Arguments
/// * `df` - Mutable `data.frame` [`RVal`].
/// * `subs` - `[cols]` (1-arg) or `[rows, cols]` (2-arg) subscript slice.
/// * `rhs` - Replacement [`RVal`] (`NULL` deletes columns when all rows are selected).
/// * `cow_copies` - Session COW copy counter.
///
/// # Returns
/// `Ok(())` on valid tabular subassignment.
///
/// # Errors
/// Propagates subscript or row-length mismatch errors.
pub fn subassign_single_data_frame_in_place(
    df: &mut RVal,
    subs: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
) -> RookResult<()> {
    let (nrows, ncols) = data_frame_dims(df).unwrap_or((0, 0));
    let (row_sub, col_sub) = match subs {
        [only_cols] => (&RVal::MissingArg, only_cols),
        [r_sub, c_sub, ..] => (r_sub, c_sub),
        [] => (&RVal::MissingArg, &RVal::MissingArg),
    };
    if matches!(row_sub, RVal::MissingArg)
        && let RVal::Atomic(vb) = col_sub
        && let AtomicStorage::Character(chrs) = &vb.storage
        && chrs.len() == 1
    {
        return assign_column_in_place(df, col_sub, rhs, cow_copies);
    }

    let RVal::List(rc) = df else {
        return Err(rt_err("'[<-.data.frame' applied to non-list"));
    };

    // Full-row column replacement / deletion (`df[cols] <- rhs` or `df[, cols] <- rhs`)
    if matches!(row_sub, RVal::MissingArg) {
        let col_idxs =
            resolve_df_col_indices(col_sub, ncols, rc.attrs.names.as_deref().unwrap_or(&[]))?;
        if matches!(rhs, RVal::Null) {
            if Rc::strong_count(rc) > 1 {
                *cow_copies = cow_copies.saturating_add(1);
            }
            let lb = Rc::make_mut(rc);
            for &j in col_idxs.iter().rev() {
                let _ = lb.elems.remove(j);
                if let Some(ref mut nms) = lb.attrs.names {
                    let _ = nms.remove(j);
                }
            }
            return Ok(());
        }
        let mut updates = Vec::with_capacity(col_idxs.len());
        for (k, &j) in col_idxs.iter().enumerate() {
            updates.push((
                j,
                extract_rhs_col_for_subassign(rhs, k, col_idxs.len(), nrows)?,
            ));
        }
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        for (j, rhs_col) in updates {
            let _ = lb.elems.get_mut(j).map(|slot| *slot = rhs_col);
        }
        return Ok(());
    }

    // 2-arg cell/sub-block replacement `df[rows, cols] <- rhs`
    let (norm_row_sub, col_idxs) = {
        let rn = RowNamesStorage::from_list_box(rc);
        let (norm_r, _) = slice_row_names_and_normalize_sub(&rn, row_sub)?;
        let c_names = rc.attrs.names.as_deref().unwrap_or(&[]);
        let idxs = resolve_df_col_indices(col_sub, ncols, c_names)?;
        (norm_r, idxs)
    };
    let sel_row_len = usize::try_from(norm_row_sub.r_len_u64()).unwrap_or(0);
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let lb = Rc::make_mut(rc);
    let mut warns = Vec::new();
    for (k, &j) in col_idxs.iter().enumerate() {
        let col_piece = extract_rhs_col_for_subassign(rhs, k, col_idxs.len(), sel_row_len)?;
        let _ = lb
            .elems
            .get_mut(j)
            .map(|col_slot| {
                apply_subassign_single(
                    col_slot,
                    core::slice::from_ref(&norm_row_sub),
                    &col_piece,
                    cow_copies,
                    &mut warns,
                )
            })
            .transpose()?;
    }
    Ok(())
}

/// Extracts the `k`-th column replacement slice from `rhs` (`data.frame`, `list`, or recycled vector).
///
/// # Arguments
/// * `rhs` - Replacement value.
/// * `k` - 0-based index among selected target columns.
/// * `num_target_cols` - Number of target columns being replaced.
/// * `target_rows` - Number of target rows per column.
///
/// # Returns
/// Replacement vector for target column `k`.
///
/// # Errors
/// Propagates length mismatch errors.
fn extract_rhs_col_for_subassign(
    rhs: &RVal,
    k: usize,
    num_target_cols: usize,
    target_rows: usize,
) -> RookResult<RVal> {
    if let RVal::List(rlb) = rhs
        && !rlb.elems.is_empty()
        && (is_data_frame(rhs) || num_target_cols > 1)
    {
        let idx = k.checked_rem(rlb.elems.len()).unwrap_or(0);
        let piece = rlb.elems.get(idx).cloned().unwrap_or(RVal::Null);
        return recycle_column_to_rows(&piece, "value", target_rows);
    }
    let rhs_len = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    if num_target_cols > 1
        && rhs_len == target_rows.saturating_mul(num_target_cols)
        && target_rows > 0
    {
        let start = k.saturating_mul(target_rows).saturating_add(1);
        let end = start.saturating_add(target_rows).saturating_sub(1);
        let idxs: Vec<RInteger> = (start..=end)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect();
        let mut warns = Vec::new();
        return eval_subset_single(rhs, &[RVal::int_vec(idxs)], true, &mut warns);
    }
    recycle_column_to_rows(rhs, "value", target_rows)
}

/// Coerces an arbitrary R value `x` into a `data.frame` (`as.data.frame.*` family).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments (`x`, optional `row.names`, `optional`, `stringsAsFactors`).
///
/// # Returns
/// Coerced `data.frame` [`RVal`].
///
/// # Errors
/// Propagates construction or invalid `row.names` errors.
pub fn coerce_as_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let rn_opt = Vm::arg_by_tag_or_pos(args, "row.names", 1).cloned();
    let optional = Vm::arg_by_tag_or_pos(args, "optional", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let strings_as_factors = Vm::arg_by_tag_or_pos(args, "stringsAsFactors", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    if let Some(lb) = as_data_frame_list(x) {
        if let Some(rn_val) = rn_opt
            && !matches!(rn_val, RVal::Null)
        {
            let nrows = RowNamesStorage::from_list_box(lb).row_count();
            let validated_rn = RowNamesStorage::parse_validated(&rn_val, nrows)?;
            let col_names = lb.attrs.names.as_ref().map_or_default(|v| {
                v.iter()
                    .enumerate()
                    .map(|(i, o)| {
                        o.clone()
                            .unwrap_or_else(|| format!("V{}", i.saturating_add(1)))
                    })
                    .collect()
            });
            return Ok(build_data_frame_rval(
                lb.elems.clone(),
                col_names,
                &validated_rn,
                lb.attrs.class.clone(),
            ));
        }
        return Ok(x.clone());
    }

    if matches!(x, RVal::Null) {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    }

    let mut df_args = Vec::new();
    if let Some(dims) = x.attrs().and_then(|a| a.dim.as_deref())
        && dims.len() == 2
    {
        df_args.push((None, x.clone()));
    } else if let RVal::List(_) = x {
        df_args.push((None, x.clone()));
    } else {
        let default_col_name = if optional { "" } else { "x" };
        df_args.push((Some(default_col_name.to_owned()), x.clone()));
    }
    if let Some(rn_v) = rn_opt {
        df_args.push((Some("row.names".to_owned()), rn_v));
    }
    df_args.push((Some("check.names".to_owned()), RVal::scalar_bool(!optional)));
    df_args.push((
        Some("fix.empty.names".to_owned()),
        RVal::scalar_bool(!optional),
    ));
    df_args.push((
        Some("stringsAsFactors".to_owned()),
        RVal::scalar_bool(strings_as_factors),
    ));
    construct_data_frame(vm, &df_args)
}

/// Evaluates `cbind.data.frame(..., deparse.level = 1)` combining tabular and vector inputs horizontally.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Combined `data.frame` [`RVal`].
///
/// # Errors
/// Propagates row-length mismatch errors.
pub fn cbind_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let filtered: Vec<(Option<String>, RVal)> = args
        .iter()
        .filter(|(t, _)| t.as_deref() != Some("deparse.level"))
        .cloned()
        .collect();
    construct_data_frame(vm, &filtered)
}

/// Evaluates `rbind.data.frame(..., make.row.names = TRUE, stringsAsFactors = FALSE)` combining
/// `data.frame`s (and named/positional lists or vectors) vertically.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Vertically concatenated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates missing column or type coercion errors.
pub fn rbind_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let mut make_row_names = true;
    let mut strings_as_factors = false;
    for (tag, val) in args {
        match tag.as_deref() {
            Some("make.row.names") => make_row_names = vm.eval_scalar_cond(val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(val)?,
            _ => {}
        }
    }
    let mut frames: Vec<Rc<ListBox>> = Vec::new();
    for (tag, val) in args {
        if matches!(
            tag.as_deref(),
            Some("deparse.level" | "make.row.names" | "stringsAsFactors")
        ) || matches!(val, RVal::Null)
        {
            continue;
        }
        if let Some(lb) = as_data_frame_list(val) {
            frames.push(Rc::new(lb.clone()));
        } else {
            frames.push(row_like_to_single_row_df(val, strings_as_factors)?);
        }
    }
    let Some(first_lb) = frames.first() else {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    };
    let ncols = first_lb.elems.len();
    let schema_names: Vec<String> = (0..ncols)
        .map(|j| {
            first_lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1)))
        })
        .collect();

    let mut per_col_pieces: Vec<Vec<RVal>> = vec![Vec::with_capacity(frames.len()); ncols];
    let mut total_rows: usize = 0;
    let mut all_compact_rn = true;
    let mut collected_rn: Vec<String> = Vec::new();

    for flb in &frames {
        let f_rn = RowNamesStorage::from_list_box(flb);
        let f_rows = f_rn.row_count().get();
        if !matches!(f_rn, RowNamesStorage::CompactAuto(_)) {
            all_compact_rn = false;
        }
        if make_row_names {
            for r in 0..f_rows {
                collected_rn.push(f_rn.label_at(r));
            }
        }
        total_rows = total_rows.saturating_add(f_rows);

        let f_names = flb.attrs.names.as_deref();
        if flb.elems.len() != ncols {
            return Err(rt_err("numbers of columns of arguments do not match").into());
        }
        for ((j, target_nm), bucket) in schema_names
            .iter()
            .enumerate()
            .zip(per_col_pieces.iter_mut())
        {
            let matched_col = if let Some(nms) = f_names
                && nms.iter().any(Option::is_some)
            {
                let pos = nms
                    .iter()
                    .position(|n| n.as_deref() == Some(target_nm.as_str()))
                    .unwrap_or(j);
                flb.elems.get(pos).cloned().unwrap_or(RVal::Null)
            } else {
                flb.elems.get(j).cloned().unwrap_or(RVal::Null)
            };
            bucket.push(matched_col);
        }
    }

    let mut warns = Vec::new();
    let mut merged_cols = Vec::with_capacity(ncols);
    for pieces in per_col_pieces {
        merged_cols.push(combine_columns_for_rbind(&pieces, &mut warns)?);
    }

    let out_rn = if !make_row_names || all_compact_rn {
        RowNamesStorage::CompactAuto(RowCount::new(total_rows))
    } else {
        RowNamesStorage::ExplicitChr(make_unique_vec(collected_rn, ""))
    };
    Ok(build_data_frame_rval(
        merged_cols,
        schema_names,
        &out_rn,
        first_lb.attrs.class.clone(),
    ))
}

/// Converts a 1-row `list` or atomic vector passed to `rbind.data.frame` into a 1-row [`ListBox`].
///
/// # Arguments
/// * `val` - Row-like [`RVal`].
/// * `strings_as_factors` - Whether character elements become factors.
///
/// # Returns
/// 1-row `data.frame` [`Rc<ListBox>`].
///
/// # Errors
/// Propagates coercion errors.
fn row_like_to_single_row_df(val: &RVal, strings_as_factors: bool) -> RookResult<Rc<ListBox>> {
    let elems = to_list_elems(val)?;
    let names: Vec<Option<String>> = val.attrs().and_then(|a| a.names.as_ref()).map_or_else(
        || {
            (0..elems.len())
                .map(|i| Some(format!("V{}", i.saturating_add(1))))
                .collect()
        },
        |nms| {
            nms.iter()
                .enumerate()
                .map(|(i, o)| {
                    Some(
                        o.clone()
                            .unwrap_or_else(|| format!("V{}", i.saturating_add(1))),
                    )
                })
                .collect()
        },
    );
    let mut cols = Vec::with_capacity(elems.len());
    for mut el in elems {
        if strings_as_factors && !el.is_object() && el.typeof_str() == "character" {
            el = character_to_factor(&el);
        }
        cols.push(el);
    }
    let nrows = usize::from(!cols.is_empty());
    let mut custom = BTreeMap::new();
    custom.insert(
        "row.names".to_owned(),
        RowNamesStorage::CompactAuto(RowCount::new(nrows)).to_attr_rval(),
    );
    Ok(Rc::new(ListBox {
        elems: cols,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            dim: None,
            dimnames: None,
            class: Some(vec!["data.frame".to_owned()]),
            custom,
        },
    }))
}

/// Concatenates column segments vertically for `rbind.data.frame`, preserving `"factor"` levels when all
/// segments are factors!
///
/// # Arguments
/// * `pieces` - Column slices across stacked `data.frame`s.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Concatenated column [`RVal`].
///
/// # Errors
/// Propagates `combine_c` errors.
fn combine_columns_for_rbind(pieces: &[RVal], warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let all_factors = pieces.iter().all(|p| {
        p.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| c.iter().any(|s| s == "factor"))
    });
    if all_factors {
        let mut unified_levels: Vec<String> = Vec::new();
        let mut seen_lv = BTreeSet::new();
        for p in pieces {
            if let Some(lv_val) = p.attrs().and_then(|a| a.custom.get("levels"))
                && let Ok(lvs) = to_chr_vec(lv_val)
            {
                for lv in lvs.into_iter().flatten() {
                    if seen_lv.insert(lv.clone()) {
                        unified_levels.push(lv);
                    }
                }
            }
        }
        let mut lv_map = BTreeMap::new();
        for (idx, lv) in unified_levels.iter().enumerate() {
            let code = i32::try_from(idx.saturating_add(1)).unwrap_or(1);
            lv_map.insert(
                lv.clone(),
                RInteger::from_finite_i32(code).unwrap_or(RInteger::NA),
            );
        }
        let mut out_codes = Vec::new();
        for p in pieces {
            let p_lvs = p
                .attrs()
                .and_then(|a| a.custom.get("levels"))
                .and_then(|v| to_chr_vec(v).ok())
                .unwrap_or_default();
            let ints = to_int_vec(p, warns)?;
            for ri in ints {
                let mapped = ri
                    .to_finite_i32()
                    .and_then(|c| usize::try_from(c).ok())
                    .filter(|&u| u >= 1)
                    .and_then(|u| p_lvs.get(u.saturating_sub(1)))
                    .and_then(Option::as_ref)
                    .and_then(|s| lv_map.get(s).copied())
                    .unwrap_or(RInteger::NA);
                out_codes.push(mapped);
            }
        }
        let mut custom = BTreeMap::new();
        custom.insert(
            "levels".to_owned(),
            RVal::chr_vec(unified_levels.into_iter().map(Some).collect()),
        );
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(out_codes),
            RAttrs {
                names: None,
                dim: None,
                dimnames: None,
                class: Some(vec!["factor".to_owned()]),
                custom,
            },
        ))));
    }
    let tagged: Vec<(Option<String>, RVal)> = pieces.iter().cloned().map(|v| (None, v)).collect();
    combine_c(&tagged, warns)
}

/// Formats each cell of a single column `col` (`nrows` rows) as plain display strings + right-align flag.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `nrows` - Expected row count.
///
/// # Returns
/// Pair `(formatted_cells, right_align)`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn format_df_column_cells(col: &RVal, nrows: usize) -> (Vec<String>, bool) {
    let is_factor = col
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"));
    if is_factor {
        let levels = col
            .attrs()
            .and_then(|a| a.custom.get("levels"))
            .and_then(|v| to_chr_vec(v).ok())
            .unwrap_or_default();
        let mut warns = Vec::new();
        let ints = to_int_vec(col, &mut warns).unwrap_or_default();
        let cells = (0..nrows)
            .map(|i| {
                ints.get(i)
                    .and_then(|ri| ri.to_finite_i32())
                    .and_then(|c| usize::try_from(c).ok())
                    .filter(|&u| u >= 1)
                    .and_then(|u| levels.get(u.saturating_sub(1)))
                    .and_then(Option::clone)
                    .unwrap_or_else(|| "<NA>".to_owned())
            })
            .collect();
        return (cells, false);
    }

    match col {
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Character(chrs) => {
                let cells = (0..nrows)
                    .map(|i| {
                        chrs.get(i)
                            .and_then(Option::clone)
                            .unwrap_or_else(|| "<NA>".to_owned())
                    })
                    .collect();
                (cells, false)
            }
            AtomicStorage::Logical(lgls) => {
                let cells = (0..nrows)
                    .map(|i| match lgls.get(i).copied().unwrap_or(RLogical::Na) {
                        RLogical::True => "TRUE".to_owned(),
                        RLogical::False => "FALSE".to_owned(),
                        RLogical::Na => "NA".to_owned(),
                    })
                    .collect();
                (cells, true)
            }
            AtomicStorage::Integer(ints) => {
                let cells = (0..nrows)
                    .map(|i| {
                        ints.get(i)
                            .and_then(|ri| ri.to_finite_i32())
                            .map_or_else(|| "NA".to_owned(), |v| v.to_string())
                    })
                    .collect();
                (cells, true)
            }
            AtomicStorage::Double(dbls) => {
                let cells = (0..nrows)
                    .map(|i| {
                        let d = dbls.get(i).copied().unwrap_or(RDouble::NA);
                        format_df_double(d)
                    })
                    .collect();
                (cells, true)
            }
            AtomicStorage::Complex(cplx) => {
                let cells = (0..nrows)
                    .map(|i| {
                        cplx.get(i).map_or_else(
                            || "NA".to_owned(),
                            |c| {
                                format_rval_for_print(&RVal::scalar_cplx(*c))
                                    .trim_start_matches("[1] ")
                                    .to_owned()
                            },
                        )
                    })
                    .collect();
                (cells, true)
            }
            AtomicStorage::Raw(raws) => {
                let cells = (0..nrows)
                    .map(|i| format!("{:02x}", raws.get(i).copied().unwrap_or(0)))
                    .collect();
                (cells, true)
            }
        },
        RVal::CompactSeq(seq, mode, _) => {
            let cells = (0..nrows)
                .map(|i| {
                    let v = seq
                        .get_zero_based(u64::try_from(i).unwrap_or(0))
                        .unwrap_or(0);
                    match mode {
                        CompactSeqMode::Integer => v.to_string(),
                        CompactSeqMode::Double => {
                            format_df_double(RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(v)))
                        }
                    }
                })
                .collect();
            (cells, true)
        }
        RVal::List(lb) => {
            let cells = (0..nrows)
                .map(|i| {
                    lb.elems
                        .get(i)
                        .map_or_else(|| "NULL".to_owned(), deparse_val)
                })
                .collect();
            (cells, false)
        }
        RVal::AltRep(ab) => crate::coerce::materialize_altrep_to_atomic(ab).map_or_else(
            |_| (vec!["<NA>".to_owned(); nrows], false),
            |mat| format_df_column_cells(&mat, nrows),
        ),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => (vec![deparse_val(col); nrows], false),
    }
}

/// Formats a scalar [`RDouble`] cleanly for tabular display and summaries.
///
/// # Arguments
/// * `d` - Input [`RDouble`].
///
/// # Returns
/// Formatted numeric string (`"NA"`, `"NaN"`, `"Inf"`, `"-Inf"`, or 7-significant-digit decimal).
#[must_use]
fn format_df_double(d: RDouble) -> String {
    if d.is_na_real() {
        return "NA".to_owned();
    }
    if d.is_nan_not_na() {
        return "NaN".to_owned();
    }
    let f = d.to_f64();
    if f.is_infinite() {
        return if f.is_sign_positive() {
            "Inf".to_owned()
        } else {
            "-Inf".to_owned()
        };
    }
    let rounded = round_half_even(f, 6);
    if rounded == 0.0 {
        "0".to_owned()
    } else {
        format!("{rounded}")
    }
}

/// Renders `print.data.frame(df)` into its multi-line R 4.6 console string.
///
/// # Arguments
/// * `df` - `data.frame` [`RVal`].
/// * `show_row_names` - `row.names = TRUE` flag (`false` hides the row-name column).
///
/// # Returns
/// Formatted tabular output string (without trailing newline).
#[must_use]
pub fn render_data_frame_for_print(df: &RVal, show_row_names: bool) -> String {
    let RVal::List(lb) = df else {
        return format_rval_for_print(df);
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    if ncols == 0 {
        return format!("data frame with 0 columns and {nrows} rows");
    }
    let col_names: Vec<String> = (0..ncols)
        .map(|j| {
            lb.attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1)))
        })
        .collect();
    if nrows == 0 {
        return format!(
            "[1] {}\n<0 rows> (or 0-length row.names)",
            col_names.join(" ")
        );
    }

    let mut formatted_cols: Vec<(Vec<String>, bool, usize)> = Vec::with_capacity(ncols);
    for (j, col) in lb.elems.iter().enumerate() {
        let (cells, right_align) = format_df_column_cells(col, nrows);
        let hdr_w = col_names.get(j).map_or(0, |s| s.chars().count());
        let max_cell_w = cells.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        formatted_cols.push((cells, right_align, hdr_w.max(max_cell_w)));
    }

    let rn_labels: Vec<String> = if show_row_names {
        (0..nrows).map(|r| rn.label_at(r)).collect()
    } else {
        Vec::new()
    };
    let rn_width = rn_labels
        .iter()
        .map(|s| s.chars().count())
        .max()
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(nrows.saturating_add(1));
    let mut header = String::new();
    if show_row_names {
        let _ = write!(header, "{:width$}", "", width = rn_width);
    }
    for (j, cname) in col_names.iter().enumerate() {
        let (_, right_align, w) = formatted_cols
            .get(j)
            .map_or((false, false, cname.len()), |(_, ra, wid)| {
                (false, *ra, *wid)
            });
        if show_row_names || j > 0 {
            header.push(' ');
        }
        if right_align {
            let _ = write!(header, "{cname:>w$}");
        } else {
            let _ = write!(header, "{cname:<w$}");
        }
    }
    lines.push(header.trim_end().to_owned());

    for r in 0..nrows {
        let mut row_line = String::new();
        if show_row_names {
            let rlbl = rn_labels.get(r).map_or("", String::as_str);
            let _ = write!(row_line, "{rlbl:<rn_width$}");
        }
        for (j, (cells, right_align, w)) in formatted_cols.iter().enumerate() {
            let cell = cells.get(r).map_or("", String::as_str);
            if show_row_names || j > 0 {
                row_line.push(' ');
            }
            if *right_align {
                let _ = write!(row_line, "{cell:>w$}");
            } else {
                let _ = write!(row_line, "{cell:<w$}");
            }
        }
        lines.push(row_line.trim_end().to_owned());
    }
    lines.join("\n")
}

/// Evaluates `format.data.frame(df)` returning a `data.frame` of padded character columns.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// Formatted character-column `data.frame` [`RVal`].
#[must_use]
pub fn format_data_frame_rval(df: &RVal) -> RVal {
    let RVal::List(lb) = df else {
        return RVal::Null;
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    let mut out_cols = Vec::with_capacity(ncols);
    let mut col_names = Vec::with_capacity(ncols);
    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::clone)
            .unwrap_or_else(|| format!("V{}", j.saturating_add(1)));
        let (cells, right_align) = format_df_column_cells(col, nrows);
        let w = cells.iter().map(|c| c.chars().count()).max().unwrap_or(0);
        let padded: Vec<Option<String>> = cells
            .into_iter()
            .map(|c| {
                Some(if right_align {
                    format!("{c:>w$}")
                } else {
                    format!("{c:<w$}")
                })
            })
            .collect();
        col_names.push(cname);
        out_cols.push(RVal::chr_vec(padded));
    }
    build_data_frame_rval(out_cols, col_names, &rn, None)
}

/// Renders `str.data.frame(df)` returning the structured diagnostic summary text.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// Multi-line `str()` summary string (without trailing newline).
#[must_use]
pub fn render_str_data_frame(df: &RVal) -> String {
    let RVal::List(lb) = df else {
        return deparse_val(df);
    };
    let rn = RowNamesStorage::from_list_box(lb);
    let nrows = rn.row_count().get();
    let ncols = lb.elems.len();
    let var_word = if ncols == 1 { "variable" } else { "variables" };
    let mut out = format!("'data.frame':\t{nrows} obs. of  {ncols} {var_word}:");
    let max_preview = nrows.min(10);
    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::as_deref)
            .unwrap_or("V");
        let is_fac = col
            .attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| c.iter().any(|s| s == "factor"));
        let ty_tag = if is_fac {
            let n_lv = col
                .attrs()
                .and_then(|a| a.custom.get("levels"))
                .map_or(0, RVal::r_len_u64);
            format!("Factor w/ {n_lv} levels")
        } else {
            match col.typeof_str() {
                "integer" => "int".to_owned(),
                "double" => "num".to_owned(),
                "character" => "chr".to_owned(),
                "logical" => "logi".to_owned(),
                other => other.to_owned(),
            }
        };
        let (cells, _) = format_df_column_cells(col, max_preview);
        let preview = if col.typeof_str() == "character" {
            cells
                .into_iter()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            cells.join(" ")
        };
        let suffix = if nrows > max_preview { " ..." } else { "" };
        let _ = write!(out, "\n $ {cname}: {ty_tag}  {preview}{suffix}");
    }
    out
}

/// Computes `summary.default(x)` for a single vector (6-number summary for numeric, counts for logical/factor,
/// or `Length`/`Class`/`Mode` for character/other).
///
/// # Arguments
/// * `x` - Input vector [`RVal`].
///
/// # Returns
/// Named summary [`RVal`].
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn summary_default_rval(x: &RVal) -> RVal {
    let is_fac = x
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"));
    if is_fac {
        let levels = x
            .attrs()
            .and_then(|a| a.custom.get("levels"))
            .and_then(|v| to_chr_vec(v).ok())
            .unwrap_or_default();
        let mut counts = vec![0_i32; levels.len()];
        let mut na_cnt = 0_i32;
        let mut warns = Vec::new();
        for ri in to_int_vec(x, &mut warns).unwrap_or_default() {
            if let Some(c) = ri.to_finite_i32()
                && let Ok(u) = usize::try_from(c)
                && u >= 1
                && let Some(slot) = counts.get_mut(u.saturating_sub(1))
            {
                *slot = slot.saturating_add(1);
            } else {
                na_cnt = na_cnt.saturating_add(1);
            }
        }
        let mut names: Vec<Option<String>> = levels
            .into_iter()
            .map(|o| Some(o.unwrap_or_else(|| "NA".to_owned())))
            .collect();
        let mut vals: Vec<RInteger> = counts
            .into_iter()
            .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::ZERO))
            .collect();
        if na_cnt > 0 {
            names.push(Some("NA's".to_owned()));
            vals.push(RInteger::from_finite_i32(na_cnt).unwrap_or(RInteger::ZERO));
        }
        return RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(vals),
            RAttrs {
                names: Some(names),
                class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
                ..RAttrs::default()
            },
        )));
    }

    match x.typeof_str() {
        "integer" | "double" => {
            let mut warns = Vec::new();
            let raw_dbls = to_dbl_vec(x, &mut warns).unwrap_or_default();
            let mut finite: Vec<f64> = Vec::new();
            let mut na_cnt: usize = 0;
            for d in raw_dbls {
                if d.is_na_or_nan() {
                    na_cnt = na_cnt.saturating_add(1);
                } else {
                    finite.push(d.to_f64());
                }
            }
            finite.sort_by(f64::total_cmp);
            let stats: [RDouble; 6] = if finite.is_empty() {
                [RDouble::NA; 6]
            } else {
                let min_v = finite.first().copied().unwrap_or(0.0);
                let max_v = finite.last().copied().unwrap_or(0.0);
                let q1 = quantile_type7_sorted(&finite, 0.25);
                let med = quantile_type7_sorted(&finite, 0.50);
                let q3 = quantile_type7_sorted(&finite, 0.75);
                let n_f = u32::try_from(finite.len()).map_or(1.0, f64::from);
                let mean_v = finite.iter().copied().sum::<f64>() / n_f;
                [
                    RDouble::from_f64(min_v),
                    RDouble::from_f64(q1),
                    RDouble::from_f64(med),
                    RDouble::from_f64(mean_v),
                    RDouble::from_f64(q3),
                    RDouble::from_f64(max_v),
                ]
            };
            let mut names = vec![
                Some("Min.".to_owned()),
                Some("1st Qu.".to_owned()),
                Some("Median".to_owned()),
                Some("Mean".to_owned()),
                Some("3rd Qu.".to_owned()),
                Some("Max.".to_owned()),
            ];
            let mut out = stats.to_vec();
            if na_cnt > 0 {
                names.push(Some("NA's".to_owned()));
                let na_f = u32::try_from(na_cnt).map_or(0.0, f64::from);
                out.push(RDouble::from_f64(na_f));
            }
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(out),
                RAttrs {
                    names: Some(names),
                    class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
                    ..RAttrs::default()
                },
            )))
        }
        "logical" => {
            let lgls = to_lgl_vec(x).unwrap_or_default();
            let mut f_cnt = 0_usize;
            let mut t_cnt = 0_usize;
            let mut na_cnt = 0_usize;
            for l in lgls {
                match l {
                    RLogical::False => f_cnt = f_cnt.saturating_add(1),
                    RLogical::True => t_cnt = t_cnt.saturating_add(1),
                    RLogical::Na => na_cnt = na_cnt.saturating_add(1),
                }
            }
            let mut names = vec![Some("Mode".to_owned())];
            let mut vals = vec![Some("logical".to_owned())];
            if f_cnt > 0 {
                names.push(Some("FALSE".to_owned()));
                vals.push(Some(f_cnt.to_string()));
            }
            if t_cnt > 0 {
                names.push(Some("TRUE".to_owned()));
                vals.push(Some(t_cnt.to_string()));
            }
            if na_cnt > 0 {
                names.push(Some("NA's".to_owned()));
                vals.push(Some(na_cnt.to_string()));
            }
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(vals),
                RAttrs {
                    names: Some(names),
                    class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
                    ..RAttrs::default()
                },
            )))
        }
        other => {
            let len_str = x.r_len_u64().to_string();
            let names = vec![
                Some("Length".to_owned()),
                Some("Class".to_owned()),
                Some("Mode".to_owned()),
            ];
            let vals = vec![
                Some(len_str),
                Some(other.to_owned()),
                Some(other.to_owned()),
            ];
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(vals),
                RAttrs {
                    names: Some(names),
                    class: Some(vec!["summaryDefault".to_owned(), "table".to_owned()]),
                    ..RAttrs::default()
                },
            )))
        }
    }
}

/// Computes R's default Hyndman-Fan `type = 7` linear-interpolated quantile on a non-empty sorted slice.
///
/// # Arguments
/// * `sorted` - Non-empty ascending `f64` slice.
/// * `prob` - Quantile probability in `[0.0, 1.0]`.
///
/// # Returns
/// Interpolated quantile `f64`.
#[must_use]
fn quantile_type7_sorted(sorted: &[f64], prob: f64) -> f64 {
    let n = sorted.len();
    if n <= 1 {
        return sorted.first().copied().unwrap_or(0.0);
    }
    let span = u32::try_from(n.saturating_sub(1)).map_or(0.0, f64::from);
    let h = span * prob;
    let lo = (0..n.saturating_sub(1))
        .rfind(|&k| u32::try_from(k.saturating_add(1)).is_ok_and(|u| f64::from(u) <= h))
        .map_or(0, |k| k.saturating_add(1));
    let lo_f = u32::try_from(lo).map_or(0.0, f64::from);
    let frac = (h - lo_f).clamp(0.0, 1.0);
    let v_lo = sorted.get(lo).copied().unwrap_or(0.0);
    let v_hi = sorted
        .get(lo.saturating_add(1).min(n.saturating_sub(1)))
        .copied()
        .unwrap_or(v_lo);
    frac.mul_add(v_hi - v_lo, v_lo)
}

/// Computes `summary.data.frame(df)` returning an R `"table"` character matrix summarizing each column.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
///
/// # Returns
/// 2-D character `"table"` [`RVal`].
#[must_use]
pub fn summary_data_frame_rval(df: &RVal) -> RVal {
    let RVal::List(lb) = df else {
        return summary_default_rval(df);
    };
    let ncols = lb.elems.len();
    if ncols == 0 {
        return RVal::chr_vec(Vec::new());
    }
    let mut col_entries: Vec<Vec<String>> = Vec::with_capacity(ncols);
    let mut col_headers: Vec<Option<String>> = Vec::with_capacity(ncols);
    let mut max_rows: usize = 0;

    for (j, col) in lb.elems.iter().enumerate() {
        let cname = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(j))
            .and_then(Option::clone)
            .unwrap_or_else(|| format!("V{}", j.saturating_add(1)));
        col_headers.push(Some(format!(" {cname}")));

        let s_val = summary_default_rval(col);
        let labels = s_val
            .attrs()
            .and_then(|a| a.names.clone())
            .unwrap_or_default();
        let (val_strs, _) = format_df_column_cells(&s_val, labels.len());
        let lines: Vec<String> = labels
            .into_iter()
            .zip(val_strs)
            .map(|(l_opt, v_s)| {
                let lbl = l_opt.unwrap_or_default();
                format!("{lbl:<8}:{v_s}")
            })
            .collect();
        max_rows = max_rows.max(lines.len());
        col_entries.push(lines);
    }

    let mut flat_col_major: Vec<Option<String>> =
        Vec::with_capacity(max_rows.saturating_mul(ncols));
    for lines in col_entries {
        for r in 0..max_rows {
            flat_col_major.push(lines.get(r).cloned());
        }
    }
    let row_blanks = vec![Some(String::new()); max_rows];
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(flat_col_major),
        RAttrs {
            names: None,
            dim: Some(vec![max_rows, ncols]),
            dimnames: Some(vec![Some(row_blanks), Some(col_headers)]),
            class: Some(vec!["table".to_owned()]),
            custom: BTreeMap::new(),
        },
    )))
}

/// Computes row-wise duplicate flags for `duplicated.data.frame(df, fromLast = FALSE)`.
///
/// # Arguments
/// * `df` - Input `data.frame` [`RVal`].
/// * `from_last` - When `true`, scans rows from bottom (`nrow - 1`) to top (`0`).
///
/// # Returns
/// `Vec<bool>` of length `nrow(df)` (`true` where a row duplicates an earlier seen row).
#[must_use]
pub fn duplicated_data_frame_flags(df: &RVal, from_last: bool) -> Vec<bool> {
    let RVal::List(lb) = df else {
        return Vec::new();
    };
    let nrows = RowNamesStorage::from_list_box(lb).row_count().get();
    if nrows == 0 {
        return Vec::new();
    }
    let ncols = lb.elems.len();
    if ncols == 0 {
        return vec![false; nrows];
    }

    // Build exact per-row structural keys distinguishing NA_real_, NaN, -0.0/+0.0, and types
    let mut keys: Vec<Vec<u8>> = vec![Vec::new(); nrows];
    for col in &lb.elems {
        append_col_row_signatures(col, nrows, &mut keys);
    }

    let mut seen: BTreeSet<Vec<u8>> = BTreeSet::new();
    let mut flags = vec![false; nrows];
    if from_last {
        for (k, f) in keys.into_iter().zip(flags.iter_mut()).rev() {
            if !seen.insert(k) {
                *f = true;
            }
        }
    } else {
        for (k, f) in keys.into_iter().zip(flags.iter_mut()) {
            if !seen.insert(k) {
                *f = true;
            }
        }
    }
    flags
}

/// Appends canonical row-signature bytes for `col` onto each row's key buffer in `keys`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `nrows` - Number of rows.
/// * `keys` - Mutable per-row byte buffers.
#[allow(clippy::too_many_lines)]
fn append_col_row_signatures(col: &RVal, nrows: usize, keys: &mut [Vec<u8>]) {
    match col {
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Integer(ints) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    let raw = ints.get(r).map_or(i32::MIN, |i| i.raw_abi());
                    buf.push(1);
                    buf.extend_from_slice(&raw.to_le_bytes());
                }
            }
            AtomicStorage::Double(dbls) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    let d = dbls.get(r).copied().unwrap_or(RDouble::NA);
                    let norm_bits = if !d.is_na_or_nan() && d.to_f64() == 0.0 {
                        0_u64
                    } else {
                        d.to_bits()
                    };
                    buf.push(2);
                    buf.extend_from_slice(&norm_bits.to_le_bytes());
                }
            }
            AtomicStorage::Logical(lgls) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    let code = match lgls.get(r).copied().unwrap_or(RLogical::Na) {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => 2,
                    };
                    buf.extend_from_slice(&[3, code]);
                }
            }
            AtomicStorage::Character(chrs) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    match chrs.get(r).and_then(Option::as_ref) {
                        Some(s) => {
                            buf.push(4);
                            let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
                            buf.extend_from_slice(&len_u32.to_le_bytes());
                            buf.extend_from_slice(s.as_bytes());
                        }
                        None => buf.push(5),
                    }
                }
            }
            AtomicStorage::Raw(raws) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    buf.extend_from_slice(&[6, raws.get(r).copied().unwrap_or(0)]);
                }
            }
            AtomicStorage::Complex(cplx) => {
                for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                    let c = cplx.get(r).copied().unwrap_or(rook_core::RComplex::NA);
                    buf.push(7);
                    buf.extend_from_slice(&c.re.to_bits().to_le_bytes());
                    buf.extend_from_slice(&c.im.to_bits().to_le_bytes());
                }
            }
        },
        RVal::CompactSeq(seq, mode, _) => {
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let v = seq
                    .get_zero_based(u64::try_from(r).unwrap_or(0))
                    .unwrap_or(0);
                match mode {
                    CompactSeqMode::Integer => {
                        let i = i32::try_from(v).unwrap_or(0);
                        buf.push(1);
                        buf.extend_from_slice(&i.to_le_bytes());
                    }
                    CompactSeqMode::Double => {
                        let bits = rook_rt::seq::i64_to_f64_approx(v).to_bits();
                        buf.push(2);
                        buf.extend_from_slice(&bits.to_le_bytes());
                    }
                }
            }
        }
        RVal::AltRep(ab) => {
            if let Ok(mat) = crate::coerce::materialize_altrep_to_atomic(ab) {
                append_col_row_signatures(&mat, nrows, keys);
            }
        }
        RVal::List(_)
        | RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            let (cells, _) = format_df_column_cells(col, nrows);
            for (r, buf) in keys.iter_mut().enumerate().take(nrows) {
                let s = cells.get(r).map_or("", String::as_str);
                buf.push(8);
                let len_u32 = u32::try_from(s.len()).unwrap_or(u32::MAX);
                buf.extend_from_slice(&len_u32.to_le_bytes());
                buf.extend_from_slice(s.as_bytes());
            }
        }
    }
}

/// Evaluates `head.data.frame(df, n = 6L)` or `tail.data.frame(df, n = 6L)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `df` - Input `data.frame` [`RVal`].
/// * `n` - Signed row count (`>= 0` selects `n` rows; `< 0` drops `|n|` rows).
/// * `is_head` - `true` for `head`, `false` for `tail`.
///
/// # Returns
/// Row-sliced `data.frame` [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
pub fn head_tail_data_frame(vm: &Vm, df: &RVal, n: i32, is_head: bool) -> FlowResult<RVal> {
    let nrows = data_frame_dims(df).map_or(0, |(r, _)| r);
    let nrows_i32 = i32::try_from(nrows).unwrap_or(i32::MAX);
    let keep = if n >= 0 {
        usize::try_from(n.min(nrows_i32)).unwrap_or(0)
    } else {
        let drop_cnt = usize::try_from(n.unsigned_abs()).unwrap_or(0);
        nrows.saturating_sub(drop_cnt)
    };
    let row_idxs: Vec<RInteger> = if is_head {
        (1..=keep)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect()
    } else {
        let start = nrows.saturating_sub(keep).saturating_add(1);
        (start..=nrows)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect()
    };
    subset_single_data_frame(
        vm,
        &[
            (None, df.clone()),
            (None, RVal::int_vec(row_idxs)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ],
    )
}

impl Vm {
    /// Dispatches all Phase 3.1 `data.frame` and tabular `base` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin symbol name.
    /// * `args` - Evaluated `(optional_tag, RVal)` argument list.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates validation, subsetting, or [`RookError::DataFrameRowLengthMismatch`] (`E1101`) errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_dataframe_builtin(
        &mut self,
        name: &str,
        mut args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "data.frame" => Ok(EvalOutput::vis(construct_data_frame(self, &args)?)),
            "is.data.frame" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(is_data_frame(x))))
            }
            "as.data.frame"
            | "as.data.frame.default"
            | "as.data.frame.data.frame"
            | "as.data.frame.list"
            | "as.data.frame.matrix"
            | "as.data.frame.vector"
            | "as.data.frame.character"
            | "as.data.frame.numeric"
            | "as.data.frame.integer"
            | "as.data.frame.logical"
            | "as.data.frame.factor" => Ok(EvalOutput::vis(coerce_as_data_frame(self, &args)?)),
            "row.names" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(lb) = as_data_frame_list(x) {
                    return Ok(EvalOutput::vis(
                        RowNamesStorage::from_list_box(lb).to_character_rval(),
                    ));
                }
                if let Some(Some(nms)) = x.attrs().and_then(|a| a.dimnames.as_ref()?.first()) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms.clone())));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "row.names<-" => {
                let val = args.pop().map_or(RVal::Null, |(_, v)| v);
                let mut x = args.into_iter().next().map_or(RVal::Null, |(_, v)| v);
                let is_df = is_data_frame(&x);
                let RVal::List(rc) = &mut x else {
                    return Err(rt_err("attempt to set 'row.names' on a non-data.frame").into());
                };
                if !is_df {
                    return Err(rt_err("attempt to set 'row.names' on a non-data.frame").into());
                }
                let nrows = RowNamesStorage::from_list_box(rc).row_count();
                let parsed = RowNamesStorage::parse_validated(&val, nrows)?;
                if Rc::strong_count(rc) > 1 {
                    self.cow_copies = self.cow_copies.saturating_add(1);
                }
                Rc::make_mut(rc)
                    .attrs
                    .custom
                    .insert("row.names".to_owned(), parsed.to_attr_rval());
                Ok(EvalOutput::invis(x))
            }
            ".row_names_info" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let info_ty = Self::arg_by_tag_or_pos(&args, "type", 1)
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(1);
                let RVal::List(lb) = x else {
                    return Ok(EvalOutput::vis(RVal::Null));
                };
                let rn = RowNamesStorage::from_list_box(lb);
                let n_i32 = i32::try_from(rn.row_count().get()).unwrap_or(i32::MAX);
                let out = match info_ty {
                    0 => rn.to_attr_rval(),
                    1 => {
                        let signed = match rn {
                            RowNamesStorage::CompactAuto(_) => n_i32.saturating_neg(),
                            RowNamesStorage::ExplicitInt(_) | RowNamesStorage::ExplicitChr(_) => {
                                n_i32
                            }
                        };
                        RVal::scalar_int(
                            RInteger::from_finite_i32(signed).unwrap_or(RInteger::ZERO),
                        )
                    }
                    _ => {
                        RVal::scalar_int(RInteger::from_finite_i32(n_i32).unwrap_or(RInteger::ZERO))
                    }
                };
                Ok(EvalOutput::vis(out))
            }
            "dim.data.frame" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some((nr, nc)) = data_frame_dims(x) {
                    let r_i = RInteger::from_finite_i32(i32::try_from(nr).unwrap_or(0))
                        .unwrap_or(RInteger::NA);
                    let c_i = RInteger::from_finite_i32(i32::try_from(nc).unwrap_or(0))
                        .unwrap_or(RInteger::NA);
                    return Ok(EvalOutput::vis(RVal::int_vec(vec![r_i, c_i])));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "NROW" | "NCOL" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let count = if let Some((nr, nc)) = data_frame_dims(x) {
                    if name == "NROW" { nr } else { nc }
                } else if let Some(dims) = x.attrs().and_then(|a| a.dim.as_deref())
                    && dims.len() >= 2
                {
                    if name == "NROW" {
                        dims.first().copied().unwrap_or(0)
                    } else {
                        dims.get(1).copied().unwrap_or(1)
                    }
                } else if name == "NROW" {
                    usize::try_from(x.r_len_u64()).unwrap_or(0)
                } else {
                    1
                };
                let ri = RInteger::from_finite_i32(i32::try_from(count).unwrap_or(i32::MAX))
                    .unwrap_or(RInteger::NA);
                Ok(EvalOutput::vis(RVal::scalar_int(ri)))
            }
            "make.names" => {
                let x = Self::arg_by_tag_or_pos(&args, "names", 0).unwrap_or(&RVal::Null);
                let unique = Self::arg_by_tag_or_pos(&args, "unique", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let allow_u = Self::arg_by_tag_or_pos(&args, "allow_", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let raw_chrs = to_chr_vec(x)?;
                let mut out: Vec<String> = raw_chrs
                    .into_iter()
                    .map(|opt| make_single_r_name(opt.as_deref(), allow_u))
                    .collect();
                if unique {
                    out = make_unique_vec(out, ".");
                }
                Ok(EvalOutput::vis(RVal::chr_vec(
                    out.into_iter().map(Some).collect(),
                )))
            }
            "make.unique" => {
                let x = Self::arg_by_tag_or_pos(&args, "names", 0).unwrap_or(&RVal::Null);
                let sep = Self::arg_by_tag_or_pos(&args, "sep", 1)
                    .and_then(|v| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_else(|| ".".to_owned());
                let raw_chrs = to_chr_vec(x)?;
                let mut plain = Vec::with_capacity(raw_chrs.len());
                for opt in raw_chrs {
                    let Some(s) = opt else {
                        return Err(rt_err("'names' must be a character vector without NA").into());
                    };
                    plain.push(s);
                }
                let dedup = make_unique_vec(plain, &sep);
                Ok(EvalOutput::vis(RVal::chr_vec(
                    dedup.into_iter().map(Some).collect(),
                )))
            }
            "[.data.frame" => Ok(EvalOutput::vis(subset_single_data_frame(self, &args)?)),
            "[[.data.frame" => Ok(EvalOutput::vis(subset_double_data_frame(self, &args)?)),
            "$.data.frame" => {
                let df = args.first().map_or(&RVal::Null, |(_, v)| v);
                let key = args
                    .get(1)
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                Ok(EvalOutput::vis(dollar_data_frame(df, &key)))
            }
            "$<-.data.frame" | "[[<-.data.frame" => {
                let mut df = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let sel = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                assign_column_in_place(&mut df, sel, rhs, &mut self.cow_copies)?;
                Ok(EvalOutput::invis(df))
            }
            "[<-.data.frame" => {
                let mut df = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mid_len = args.len().saturating_sub(2);
                let subs: Vec<RVal> = args
                    .iter()
                    .skip(1)
                    .take(mid_len)
                    .map(|(_, v)| v.clone())
                    .collect();
                subassign_single_data_frame_in_place(&mut df, &subs, rhs, &mut self.cow_copies)?;
                Ok(EvalOutput::invis(df))
            }
            "cbind.data.frame" => Ok(EvalOutput::vis(cbind_data_frame(self, &args)?)),
            "rbind.data.frame" => Ok(EvalOutput::vis(rbind_data_frame(self, &args)?)),
            "head.data.frame" | "tail.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let n = Self::arg_by_tag_or_pos(&args, "n", 1)
                    .map(|v| to_int_vec(v, &mut warns))
                    .transpose()?
                    .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
                    .unwrap_or(6);
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(head_tail_data_frame(
                    self,
                    df,
                    n,
                    name == "head.data.frame",
                )?))
            }
            "print.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "x", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let show_rn = Self::arg_by_tag_or_pos(&args, "row.names", 3)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                let rendered = render_data_frame_for_print(&df, show_rn);
                self.emit_stdout_str(&format!("{rendered}\n"));
                Ok(EvalOutput::invis(df))
            }
            "format.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                Ok(EvalOutput::vis(format_data_frame_rval(df)))
            }
            "str.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                let rendered = render_str_data_frame(df);
                self.emit_stdout_str(&format!("{rendered}\n"));
                Ok(EvalOutput::invis(RVal::Null))
            }
            "summary" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                if obj.is_object()
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("summary", None, &obj, env_id)
                {
                    let ctx = S3ActiveContext {
                        generic: "summary".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args,
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                Ok(EvalOutput::vis(summary_default_rval(&obj)))
            }
            "summary.default" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                Ok(EvalOutput::vis(summary_default_rval(obj)))
            }
            "summary.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
                Ok(EvalOutput::vis(summary_data_frame_rval(df)))
            }
            "duplicated.data.frame" => {
                let df = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let from_last = Self::arg_by_tag_or_pos(&args, "fromLast", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let flags = duplicated_data_frame_flags(df, from_last);
                let lgls = flags
                    .into_iter()
                    .map(|b| if b { RLogical::True } else { RLogical::False })
                    .collect();
                Ok(EvalOutput::vis(RVal::lgl_vec(lgls)))
            }
            _ => {
                // `unique.data.frame(x, incomparables = FALSE, fromLast = FALSE)`
                let df = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let from_last = Self::arg_by_tag_or_pos(&args, "fromLast", 2)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                let flags = duplicated_data_frame_flags(df, from_last);
                let keep_lgl: Vec<RLogical> = flags
                    .into_iter()
                    .map(|dup| if dup { RLogical::False } else { RLogical::True })
                    .collect();
                Ok(EvalOutput::vis(subset_single_data_frame(
                    self,
                    &[
                        (None, df.clone()),
                        (None, RVal::lgl_vec(keep_lgl)),
                        (None, RVal::MissingArg),
                        (Some("drop".to_owned()), RVal::scalar_bool(false)),
                    ],
                )?))
            }
        }
    }

    /// Evaluates NSE tabular special forms (`with`, `within`, `subset`, `transform`) against `data.frame`
    /// or `list` environments chained directly to `caller_env`.
    ///
    /// # Arguments
    /// * `name` - `"with"`, `"within"`, `"subset"`, or `"transform"`.
    /// * `raw_args` - Unevaluated `(optional_tag, expr)` call arguments.
    /// * `caller_env` - Active caller lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates inner expression, condition, or column-selection errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_dataframe_nse_special(
        &mut self,
        name: &str,
        raw_args: &[(Option<String>, RVal)],
        caller_env: u32,
    ) -> FlowResult {
        match name {
            "with" => {
                let data_expr = Self::arg_by_tag_or_pos(raw_args, "data", 0)
                    .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
                let body_expr = Self::arg_by_tag_or_pos(raw_args, "expr", 1)
                    .ok_or_else(|| rt_err("argument \"expr\" is missing, with no default"))?;
                let data_val = self.eval_expr(data_expr, caller_env)?.value;
                let data_env = self.populate_data_mask_env(&data_val, caller_env);
                self.eval_expr(body_expr, data_env)
            }
            "within" => {
                let data_expr = Self::arg_by_tag_or_pos(raw_args, "data", 0)
                    .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
                let body_expr = Self::arg_by_tag_or_pos(raw_args, "expr", 1)
                    .ok_or_else(|| rt_err("argument \"expr\" is missing, with no default"))?;
                let mut data_val = self.eval_expr(data_expr, caller_env)?.value;
                let RVal::List(orig_lb) = &data_val else {
                    return Err(rt_err("'within' requires a 'list' or 'data.frame'").into());
                };
                let orig_names: Vec<String> = orig_lb
                    .attrs
                    .names
                    .as_ref()
                    .map_or_default(|nms| nms.iter().flatten().cloned().collect());
                let eval_env = self.populate_data_mask_env(&data_val, caller_env);
                let _ = self.eval_expr(body_expr, eval_env)?;

                let post_bindings: BTreeMap<String, RVal> = usize::try_from(eval_env)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .map_or_default(|e| {
                        e.bindings
                            .iter()
                            .filter_map(|(k, vs)| match vs {
                                VarSlot::Eager(v) => Some((k.clone(), v.clone())),
                                VarSlot::Promise { .. }
                                | VarSlot::Missing
                                | VarSlot::Dots(_)
                                | VarSlot::ActiveBinding { .. } => None,
                            })
                            .collect()
                    });

                let is_df = is_data_frame(&data_val);
                for old_nm in &orig_names {
                    let updated_or_null = post_bindings.get(old_nm).unwrap_or(&RVal::Null);
                    self.update_or_delete_list_or_df_field(
                        &mut data_val,
                        is_df,
                        old_nm,
                        updated_or_null,
                    )?;
                }
                let mut added: Vec<(String, RVal)> = post_bindings
                    .into_iter()
                    .filter(|(k, v)| !orig_names.contains(k) && !matches!(v, RVal::Null))
                    .collect();
                // R `within` reverses newly assigned variables to preserve assignment order when desired
                added.reverse();
                for (new_nm, new_v) in added {
                    self.update_or_delete_list_or_df_field(&mut data_val, is_df, &new_nm, &new_v)?;
                }
                Ok(EvalOutput::vis(data_val))
            }
            "transform" => {
                let data_expr = Self::arg_by_tag_or_pos(raw_args, "_data", 0)
                    .ok_or_else(|| rt_err("argument \"_data\" is missing, with no default"))?;
                let raw_data = self.eval_expr(data_expr, caller_env)?.value;
                let mut df = if is_data_frame(&raw_data) {
                    raw_data
                } else {
                    coerce_as_data_frame(self, &[(None, raw_data)])?
                };
                let eval_env = self.populate_data_mask_env(&df, caller_env);
                for (idx, (tag_opt, expr)) in raw_args.iter().enumerate() {
                    if idx == 0 && tag_opt.as_deref().is_none_or(|t| t == "_data") {
                        continue;
                    }
                    if tag_opt.as_deref() == Some("_data") {
                        continue;
                    }
                    if let Some(col_name) = tag_opt
                        && !col_name.is_empty()
                    {
                        let val = self.eval_expr(expr, eval_env)?.value;
                        assign_column_in_place(
                            &mut df,
                            &RVal::scalar_str(col_name.clone()),
                            &val,
                            &mut self.cow_copies,
                        )?;
                        if matches!(val, RVal::Null) {
                            let _ = usize::try_from(eval_env)
                                .ok()
                                .and_then(|i| self.envs.get_mut(i))
                                .map(|e| e.bindings.remove(col_name));
                        } else {
                            self.set_var(eval_env, col_name.clone(), val);
                        }
                    }
                }
                Ok(EvalOutput::vis(df))
            }
            _ => {
                // `subset(x, subset, select, drop = FALSE)`
                let x_expr = Self::arg_by_tag_or_pos(raw_args, "x", 0)
                    .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
                let x_val = self.eval_expr(x_expr, caller_env)?.value;
                let subset_expr_opt = Self::arg_by_tag_or_pos(raw_args, "subset", 1)
                    .filter(|e| !matches!(e, RVal::MissingArg));
                let select_expr_opt = Self::arg_by_tag_or_pos(raw_args, "select", 2)
                    .filter(|e| !matches!(e, RVal::MissingArg));
                let drop_flag = if let Some(d_expr) = Self::arg_by_tag_or_pos(raw_args, "drop", 3) {
                    let dv = self.eval_expr(d_expr, caller_env)?.value;
                    self.eval_scalar_cond(&dv)?
                } else {
                    false
                };

                if !is_data_frame(&x_val) {
                    let Some(sub_e) = subset_expr_opt else {
                        return Ok(EvalOutput::vis(x_val));
                    };
                    let pred = self.eval_expr(sub_e, caller_env)?.value;
                    let keep: Vec<RLogical> = to_lgl_vec(&pred)?
                        .into_iter()
                        .map(|l| {
                            if l == RLogical::True {
                                RLogical::True
                            } else {
                                RLogical::False
                            }
                        })
                        .collect();
                    let mut warns = Vec::new();
                    return Ok(EvalOutput::vis(eval_subset_single(
                        &x_val,
                        &[RVal::lgl_vec(keep)],
                        drop_flag,
                        &mut warns,
                    )?));
                }

                let (nrows, ncols) = data_frame_dims(&x_val).unwrap_or((0, 0));
                let row_sub = if let Some(sub_e) = subset_expr_opt {
                    let mask_env = self.populate_data_mask_env(&x_val, caller_env);
                    let pred = self.eval_expr(sub_e, mask_env)?.value;
                    let raw_lgls = to_lgl_vec(&pred)?;
                    let keep: Vec<RLogical> = if raw_lgls.len() == 1 {
                        let fill = if raw_lgls.first().copied() == Some(RLogical::True) {
                            RLogical::True
                        } else {
                            RLogical::False
                        };
                        vec![fill; nrows]
                    } else {
                        raw_lgls
                            .into_iter()
                            .map(|l| {
                                if l == RLogical::True {
                                    RLogical::True
                                } else {
                                    RLogical::False
                                }
                            })
                            .collect()
                    };
                    RVal::lgl_vec(keep)
                } else {
                    RVal::MissingArg
                };

                let col_sub = if let Some(sel_e) = select_expr_opt {
                    let sel_env = self.alloc_env(Some(caller_env));
                    if let Some(nms) =
                        as_data_frame_list(&x_val).and_then(|lb| lb.attrs.names.as_ref())
                    {
                        for (j, opt_nm) in nms.iter().enumerate() {
                            if let Some(nm) = opt_nm {
                                let j1 = RInteger::from_finite_i32(
                                    i32::try_from(j.saturating_add(1)).unwrap_or(1),
                                )
                                .unwrap_or(RInteger::ONE);
                                self.set_var(sel_env, nm.clone(), RVal::scalar_int(j1));
                            }
                        }
                    }
                    let _ = ncols;
                    self.eval_expr(sel_e, sel_env)?.value
                } else {
                    RVal::MissingArg
                };

                Ok(EvalOutput::vis(subset_single_data_frame(
                    self,
                    &[
                        (None, x_val),
                        (None, row_sub),
                        (None, col_sub),
                        (Some("drop".to_owned()), RVal::scalar_bool(drop_flag)),
                    ],
                )?))
            }
        }
    }

    /// Allocates a transient child environment of `parent_env` populated with named elements of `data_val`.
    ///
    /// # Arguments
    /// * `data_val` - `data.frame`, `list`, or [`RVal::Env`] mask source.
    /// * `parent_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Populated mask environment id.
    pub(crate) fn populate_data_mask_env(&mut self, data_val: &RVal, parent_env: u32) -> u32 {
        if let RVal::Env(eid) = data_val {
            return *eid;
        }
        let mask_env = self.alloc_env(Some(parent_env));
        if let RVal::List(lb) = data_val
            && let Some(nms) = &lb.attrs.names
        {
            for (opt_nm, val) in nms.iter().zip(&lb.elems) {
                if let Some(nm) = opt_nm
                    && !nm.is_empty()
                {
                    self.set_var(mask_env, nm.clone(), val.clone());
                }
            }
        }
        mask_env
    }

    /// Updates or deletes (`val == RVal::Null`) field `key` on a `data.frame` or `list` inside `within()`.
    ///
    /// # Arguments
    /// * `target` - Mutable `data.frame` or `list` [`RVal`].
    /// * `is_df` - `true` when `target` is a `data.frame`.
    /// * `key` - Element/column name.
    /// * `val` - Updated value (`NULL` removes `key`).
    ///
    /// # Returns
    /// `Ok(())` once `target` is updated.
    ///
    /// # Errors
    /// Propagates `data.frame` row-length validation errors.
    fn update_or_delete_list_or_df_field(
        &mut self,
        target: &mut RVal,
        is_df: bool,
        key: &str,
        val: &RVal,
    ) -> RookResult<()> {
        let sel = RVal::scalar_str(key.to_owned());
        if is_df {
            return assign_column_in_place(target, &sel, val, &mut self.cow_copies);
        }
        let mut warns = Vec::new();
        crate::subset::apply_subassign_double(target, &sel, val, &mut self.cow_copies, &mut warns)
    }
}
