// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core `data.frame`, temporal constructor, and string encoding tag helpers.

pub use super::sparse_s4::{
    as_s4_rc, build_s4_dimnames_slot, csc_f64_to_s4, csc_lgl_to_s4, extract_sparse_dimnames,
    is_lgc_s4, is_sparse_s4, register_builtin_sparse_s4_classes, s4_to_csc_f64, s4_to_csc_lgl,
    set_sparse_dimnames, sparse_dim_rval, sparse_dimnames_rval, sparse_length_u64,
};
use crate::coerce::{to_chr_vec, to_int_vec};
use crate::format::is_syntactic_ident;
use crate::value::{AtomicStorage, CompactSeqMode, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_core::{EpochDays, EpochSeconds, RDouble, RInteger, TimeUnit};
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Custom internal attribute key recording per-element character [`rook_core::EncodingTag`] bytes.
pub const HIDDEN_ENC_ATTR_KEY: &str = ".rook_enc";

/// Returns `true` when `val`'s `class` attribute contains `cls_name`.
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
/// * `cls_name` - Target class name (`"Date"`, `"POSIXct"`, `"POSIXlt"`, `"POSIXt"`, `"difftime"`).
///
/// # Returns
/// `true` iff `val`'s `class` attribute contains `cls_name`.
#[must_use]
pub fn has_s3_class(val: &RVal, cls_name: &str) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == cls_name))
}

/// Returns the observation count of a `POSIXlt` list (`length(unclass(x)$sec)`).
///
/// # Arguments
/// * `val` - `POSIXlt` [`RVal`].
///
/// # Returns
/// Number of timestamps stored in `val`.
#[must_use]
pub fn posixlt_obs_len(val: &RVal) -> usize {
    let RVal::List(lb) = val else {
        return 0;
    };
    lb.elems
        .first()
        .map_or(0, |s| usize::try_from(s.r_len_u64()).unwrap_or(0))
}

/// Constructs an R `"Date"` vector [`RVal`] from [`EpochDays`] scalars.
///
/// # Arguments
/// * `days` - Slice of [`EpochDays`].
/// * `names` - Optional element names.
///
/// # Returns
/// `"Date"`-classed double [`RVal`].
#[must_use]
pub fn build_date_rval(days: &[EpochDays], names: Option<Vec<Option<String>>>) -> RVal {
    let raw: Vec<RDouble> = days.iter().copied().map(EpochDays::raw).collect();
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(raw),
        RAttrs {
            names,
            class: Some(vec!["Date".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Constructs an R `c("POSIXct", "POSIXt")` vector [`RVal`] from [`EpochSeconds`] scalars.
///
/// # Arguments
/// * `secs` - Slice of [`EpochSeconds`].
/// * `tz` - Optional `"tzone"` attribute string (stored when non-empty).
/// * `names` - Optional element names.
///
/// # Returns
/// `POSIXct` [`RVal`].
#[must_use]
pub fn build_posixct_rval(
    secs: &[EpochSeconds],
    tz: &str,
    names: Option<Vec<Option<String>>>,
) -> RVal {
    let raw: Vec<RDouble> = secs.iter().copied().map(EpochSeconds::raw).collect();
    let mut custom = BTreeMap::new();
    if !tz.is_empty() {
        custom.insert("tzone".to_owned(), RVal::scalar_str(tz));
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(raw),
        RAttrs {
            names,
            class: Some(vec!["POSIXct".to_owned(), "POSIXt".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Constructs an R `"difftime"` vector [`RVal`] from scaled [`RDouble`] deltas and a [`TimeUnit`].
///
/// # Arguments
/// * `deltas` - Scaled time differences.
/// * `unit` - [`TimeUnit`].
/// * `names` - Optional element names.
///
/// # Returns
/// `"difftime"` [`RVal`].
#[must_use]
pub fn build_difftime_rval(
    deltas: Vec<RDouble>,
    unit: TimeUnit,
    names: Option<Vec<Option<String>>>,
) -> RVal {
    let mut custom = BTreeMap::new();
    custom.insert("units".to_owned(), RVal::scalar_str(unit.as_r_str()));
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(deltas),
        RAttrs {
            names,
            class: Some(vec!["difftime".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    )))
}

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

    /// Encodes this [`RowNamesStorage`] into the internal `"row.names"` attribute [`RVal`].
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

    /// Materializes user-visible character `row.names(df)` on demand.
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
    /// Returns [`rook_error::RookError::Runtime`] on length mismatch, `NA`, or duplicate row names.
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

/// Computes the observation (row) count of a single candidate column value.
///
/// # Arguments
/// * `col` - Candidate column [`RVal`].
///
/// # Returns
/// Observation count.
#[must_use]
pub fn column_obs_len(col: &RVal) -> usize {
    if has_s3_class(col, "POSIXlt") {
        return posixlt_obs_len(col);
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

/// Assembles a canonical `data.frame` [`RVal`] from validated columns, column names, and row names.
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

/// Converts a single raw string (`None` == `NA_character_`) into a syntactically valid R name.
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
            let unique_cand = loop {
                let cand = format!("{nm}{sep}{k}");
                k = k.saturating_add(1);
                if seen.insert(cand.clone()) {
                    break cand;
                }
            };
            counts.insert(nm, k);
            out.push(unique_cand);
        }
    }
    out
}
