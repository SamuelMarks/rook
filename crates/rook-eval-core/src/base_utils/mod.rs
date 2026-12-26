// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Functional combinators, set/run-length/matrix ops, 32-bit bitwise intrinsics, and R 4.6 metadata.

/// 32-bit bitwise intrinsics (`bitw*`), `options`/`getOption`, and R 4.6 `.Platform` / `R.Version` metadata.
///
pub mod bitwise_meta;
/// Cartesian `expand.grid`, `combn` combination generator, and `simplify2array` promotion helpers.
///
pub mod combinatorics;
/// `match.fun`, `mapply`, `eapply`, `rapply`, `Find`, `Position`, `Negate`, and `Vectorize`.
///
pub mod functional;
/// Set operations (`union`/`intersect`/`setdiff`/`setequal`/`is.element`), `append`/`replace`, `rle`, and `diff*`.
///
pub mod sets_runs;

pub use bitwise_meta::{
    ROOK_R_VERSION_STRING, build_platform_list_for_target, build_platform_list_rval,
    build_r_version_list_for_standard, build_r_version_list_rval,
};
pub use combinatorics::simplify_list_to_array;

use crate::arrays::rval_to_dense;
use crate::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec};
use crate::subset::{apply_subassign_single, eval_subset_single};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_rt_core::{CompactSeqDesc, seq};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Returns `true` when `name` is a Phase 3.4 builtin handled by [`Vm::eval_phase34_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` is dispatched by [`Vm::eval_phase34_builtin`].
#[must_use]
pub fn is_phase34_builtin(name: &str) -> bool {
    matches!(
        name,
        "simplify2array"
            | "match.fun"
            | "mapply"
            | "eapply"
            | "rapply"
            | "Find"
            | "Position"
            | "Negate"
            | "Vectorize"
            | ".rook_vectorize_exec"
            | "union"
            | "intersect"
            | "setdiff"
            | "setequal"
            | "is.element"
            | "append"
            | "replace"
            | "rle"
            | "print.rle"
            | "inverse.rle"
            | "diff"
            | "diff.default"
            | "diff.Date"
            | "diff.POSIXt"
            | "scale"
            | "expand.grid"
            | "combn"
            | "max.col"
            | "row"
            | "col"
            | "slice.index"
            | "bitwNot"
            | "bitwAnd"
            | "bitwOr"
            | "bitwXor"
            | "bitwShiftL"
            | "bitwShiftR"
            | "options"
            | "getOption"
            | "R.Version"
            | "capabilities"
            | "extSoftVersion"
            | "print.simple.list"
    )
}

/// Constructs the default per-session R 4.6 options table (`Vm::options`).
///
/// # Returns
/// Pre-populated `BTreeMap<String, RVal>`.
#[must_use]
pub fn default_session_options() -> BTreeMap<String, RVal> {
    let mut m = BTreeMap::new();
    m.insert("OutDec".to_owned(), RVal::scalar_str("."));
    m.insert(
        "digits".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(7)),
    );
    m.insert("encoding".to_owned(), RVal::scalar_str("UTF-8"));
    m.insert("keep.source".to_owned(), RVal::scalar_bool(false));
    m.insert(
        "expressions".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(5_000)),
    );
    m.insert(
        "max.print".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(99_999)),
    );
    m.insert("scipen".to_owned(), RVal::scalar_int(RInteger::ZERO));
    m.insert("stringsAsFactors".to_owned(), RVal::scalar_bool(false));
    m.insert(
        "timeout".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(60)),
    );
    m.insert("warn".to_owned(), RVal::scalar_int(RInteger::ZERO));
    m.insert(
        "width".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(80)),
    );
    m
}

impl Vm {
    /// Populates `.Platform`, `R.version`, and `R.version.string` into `baseenv()`.
    pub fn populate_phase34_base_metadata(&mut self) {
        self.set_var(
            Self::BASE_ENV,
            ".Platform".to_owned(),
            build_platform_list_rval(),
        );
        self.set_var(
            Self::BASE_ENV,
            "R.version".to_owned(),
            build_r_version_list_for_standard(self.lang_version),
        );
        self.set_var(
            Self::BASE_ENV,
            "R.version.string".to_owned(),
            RVal::scalar_str(self.lang_version.version_banner()),
        );
    }

    /// Dispatches all Phase 3.4 functional combinators, set/vector utilities, 32-bit bitwise
    /// intrinsics, and session options / R 4.6 metadata builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows and runtime validation errors.
    pub fn eval_phase34_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns: Vec<&'static str> = Vec::new();
        let out = match name {
            "simplify2array"
            | "match.fun"
            | "mapply"
            | "eapply"
            | "rapply"
            | "Find"
            | "Position"
            | "Negate"
            | "Vectorize"
            | ".rook_vectorize_exec" => {
                functional::dispatch_functional_builtin(self, name, args, env_id, &mut warns)?
            }
            "union" | "intersect" | "setdiff" | "setequal" | "is.element" | "rle"
            | "inverse.rle" | "print.rle" | "diff" | "diff.default" | "diff.Date"
            | "diff.POSIXt" => {
                sets_runs::dispatch_sets_runs_builtin(self, name, args, env_id, &mut warns)?
            }
            "append" | "replace" => {
                EvalOutput::vis(eval_append_or_replace(self, name, &args, &mut warns)?)
            }
            "expand.grid" | "combn" => {
                combinatorics::dispatch_combinatorics_builtin(self, name, args, env_id, &mut warns)?
            }
            "scale" => EvalOutput::vis(eval_scale_builtin(self, &args, &mut warns)?),
            "max.col" => EvalOutput::vis(eval_max_col_builtin(self, &args, &mut warns)?),
            "row" | "col" | "slice.index" => {
                EvalOutput::vis(eval_row_col_slice_index(self, name, &args)?)
            }
            _ => bitwise_meta::dispatch_bitwise_meta_builtin(self, name, args, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }
}

/// Evaluates `max.col(m, ties.method = c("random", "first", "last"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// 1-based column-maximum integer vector [`RVal`] of length `nrow(m)`.
///
/// # Errors
/// Propagates non-numeric matrix or invalid `ties.method` errors.
fn eval_max_col_builtin(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let m = Vm::arg_by_tag_or_pos(args, "m", 0)
        .ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let ties_raw = match Vm::arg_by_tag_or_pos(args, "ties.method", 1) {
        None => "random".to_owned(),
        Some(tv) => to_chr_vec(tv)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default(),
    };
    let ties_mode = match functional::match_choice_prefix(&ties_raw, &["random", "first", "last"]) {
        Some("random") => 0_u8,
        Some("first") => 1_u8,
        Some(_) => 2_u8,
        None => {
            return Err(rt_err(
                "'arg' should be one of \"random\", \"first\", \"last\"",
            ));
        }
    };

    let dense = rval_to_dense(m, warns)?;
    let nr = dense.rows;
    let nc = dense.cols;
    if nc == 0 {
        return Ok(RVal::int_vec(vec![RInteger::NA; nr]));
    }

    let mut prng_state: u64 = 0x9E37_79B9_7F4A_7C15_u64 ^ u64::from(vm.next_id);
    let mut out = Vec::with_capacity(nr);
    for r in 0..nr {
        out.push(select_row_max_col(
            &dense.data,
            nr,
            nc,
            r,
            ties_mode,
            &mut prng_state,
        ));
    }
    Ok(RVal::int_vec(out))
}

/// Computes the 1-based column index of the maximum entry in row `r` under `ties_mode`.
///
/// # Arguments
/// * `data` - Column-major `nr * nc` `f64` matrix buffer.
/// * `nr` - Row count.
/// * `nc` - Column count (`>= 1`).
/// * `r` - 0-based row index.
/// * `ties_mode` - `0` (`"random"`), `1` (`"first"`), or `2` (`"last"`).
/// * `prng_state` - Mutable `SplitMix64` reservoir state.
///
/// # Returns
/// 1-based column [`RInteger`] (`RInteger::NA` if any entry in row `r` is `NA`/`NaN`).
#[must_use]
fn select_row_max_col(
    data: &[f64],
    nr: usize,
    nc: usize,
    r: usize,
    ties_mode: u8,
    prng_state: &mut u64,
) -> RInteger {
    let mut best_val = f64::NEG_INFINITY;
    let mut best_col1: Option<usize> = None;
    let mut tie_count = 0_u64;
    for c in 0..nc {
        let v = data
            .get(c.saturating_mul(nr).saturating_add(r))
            .copied()
            .unwrap_or(f64::NAN);
        if RDouble::from_f64(v).is_na_or_nan() {
            return RInteger::NA;
        }
        if best_col1.is_none() || v > best_val {
            best_val = v;
            best_col1 = Some(c.saturating_add(1));
            tie_count = 1;
        } else if (v - best_val).abs() <= 0.0 {
            tie_count = tie_count.saturating_add(1);
            if ties_mode == 2 {
                best_col1 = Some(c.saturating_add(1));
            } else if ties_mode == 0 {
                *prng_state = prng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = *prng_state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^= z >> 31;
                if z.checked_rem(tie_count) == Some(0) {
                    best_col1 = Some(c.saturating_add(1));
                }
            }
        }
    }
    RInteger::from_raw_abi(i32::try_from(best_col1.unwrap_or(1)).unwrap_or(1))
}

/// Evaluates `row(x, as.factor = FALSE)`, `col(x, as.factor = FALSE)`, and `slice.index(x, MARGIN)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"row"`, `"col"`, or `"slice.index"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Integer matrix/array (or `factor` matrix when `as.factor = TRUE`) [`RVal`].
///
/// # Errors
/// Propagates non-matrix `x` for `row`/`col` or out-of-bounds `MARGIN` for `slice.index`.
fn eval_row_col_slice_index(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "slice.index" {
        return eval_slice_index_builtin(x, args);
    }

    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .filter(|d| d.len() == 2)
        .ok_or_else(|| rt_err("a matrix-like object is required as argument to 'row' / 'col'"))?;
    let as_factor = Vm::arg_by_tag_or_pos(args, "as.factor", 1)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);
    let is_row = name == "row";

    let mut codes = Vec::with_capacity(nr.saturating_mul(nc));
    for c in 0..nc {
        for r in 0..nr {
            let v1 = if is_row {
                r.saturating_add(1)
            } else {
                c.saturating_add(1)
            };
            codes.push(RInteger::from_raw_abi(i32::try_from(v1).unwrap_or(1)));
        }
    }

    if !as_factor {
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(codes),
            RAttrs {
                dim: Some(vec![nr, nc]),
                ..RAttrs::default()
            },
        ))));
    }

    let axis_idx = usize::from(!is_row);
    let extent = if is_row { nr } else { nc };
    let levels: Vec<Option<String>> = x
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(axis_idx))
        .cloned()
        .flatten()
        .filter(|v| v.len() == extent)
        .unwrap_or_else(|| (1..=extent).map(|k| Some(k.to_string())).collect());
    let mut custom = BTreeMap::new();
    custom.insert("levels".to_owned(), RVal::chr_vec(levels));
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(codes),
        RAttrs {
            dim: Some(vec![nr, nc]),
            class: Some(vec!["factor".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `slice.index(x, MARGIN)` across arbitrary N-D arrays or 1-D vectors.
///
/// # Arguments
/// * `x` - Target array or vector [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
///
/// # Returns
/// 1-based slice index array [`RVal`].
///
/// # Errors
/// Propagates missing or out-of-range `MARGIN` errors.
fn eval_slice_index_builtin(x: &RVal, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let margin_val = Vm::arg_by_tag_or_pos(args, "MARGIN", 1)
        .ok_or_else(|| rt_err("argument \"MARGIN\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let margins = to_int_vec(margin_val, &mut warns)?;
    if margins.is_empty() {
        return Ok(RVal::int_vec(Vec::new()));
    }
    let orig_dim = x.attrs().and_then(|a| a.dim.clone());
    let dims: Vec<usize> = orig_dim
        .clone()
        .unwrap_or_else(|| vec![usize::try_from(x.r_len_u64()).unwrap_or(0)]);
    let ndim = dims.len();

    let mut axes0: Vec<usize> = Vec::with_capacity(margins.len());
    for mi in margins {
        let a1 = mi
            .to_finite_i32()
            .filter(|&k| k >= 1)
            .and_then(|k| usize::try_from(k.saturating_sub(1)).ok())
            .filter(|&u| u < ndim)
            .ok_or_else(|| rt_err("incorrect value for 'MARGIN'"))?;
        if !axes0.contains(&a1) {
            axes0.push(a1);
        }
    }

    let total_len: usize = dims.iter().copied().product();
    let mut out = Vec::with_capacity(total_len);
    let mut coords = vec![0_usize; ndim];
    for _ in 0..total_len {
        let mut lin = 0_usize;
        let mut mult = 1_usize;
        for &ax in &axes0 {
            let c = coords.get(ax).copied().unwrap_or(0);
            lin = lin.saturating_add(c.saturating_mul(mult));
            mult = mult.saturating_mul(dims.get(ax).copied().unwrap_or(1));
        }
        out.push(RInteger::from_raw_abi(
            i32::try_from(lin.saturating_add(1)).unwrap_or(1),
        ));
        for (d, slot) in coords.iter_mut().enumerate() {
            let next_c = slot.saturating_add(1);
            if next_c < dims.get(d).copied().unwrap_or(0) {
                *slot = next_c;
                break;
            }
            *slot = 0;
        }
    }

    let orig_dn = x.attrs().and_then(|a| a.dimnames.clone());
    let orig_nms = if orig_dim.is_none() {
        x.attrs().and_then(|a| a.names.clone())
    } else {
        None
    };
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(out),
        RAttrs {
            names: orig_nms,
            dim: orig_dim,
            dimnames: orig_dn,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `scale(x, center = TRUE, scale = TRUE)` attaching `"scaled:center"` / `"scaled:scale"`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Centered/scaled 2-D `double` matrix [`RVal`].
///
/// # Errors
/// Propagates non-numeric `x`, mismatched `center`/`scale` vector lengths, or coercion errors.
fn eval_scale_builtin(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let dense = rval_to_dense(x, warns)?;
    let nr = dense.rows;
    let nc = dense.cols;
    let orig_dn = x.attrs().and_then(|a| a.dimnames.clone());
    let col_names = orig_dn.as_ref().and_then(|dn| dn.get(1)).cloned().flatten();
    let mut data: Vec<RDouble> = dense.data.into_iter().map(RDouble::from_f64).collect();

    let center_vals = resolve_scale_param(
        vm,
        Vm::arg_by_tag_or_pos(args, "center", 1),
        nc,
        "center",
        warns,
        || compute_col_stat(&data, nr, nc, false),
    )?;
    if let Some(ref cvec) = center_vals {
        for c in 0..nc {
            let cv = cvec.get(c).copied().unwrap_or(RDouble::NA);
            let off = c.saturating_mul(nr);
            for slot in data.get_mut(off..off.saturating_add(nr)).unwrap_or(&mut []) {
                *slot = slot.r_sub(cv);
            }
        }
    }

    let scale_vals = resolve_scale_param(
        vm,
        Vm::arg_by_tag_or_pos(args, "scale", 2),
        nc,
        "scale",
        warns,
        || compute_col_stat(&data, nr, nc, true),
    )?;
    if let Some(ref svec) = scale_vals {
        for c in 0..nc {
            let sv = svec.get(c).copied().unwrap_or(RDouble::NA);
            let off = c.saturating_mul(nr);
            for slot in data.get_mut(off..off.saturating_add(nr)).unwrap_or(&mut []) {
                *slot = slot.r_div(sv);
            }
        }
    }

    let mut custom = BTreeMap::new();
    for (attr_key, opt_vec) in [("scaled:center", center_vals), ("scaled:scale", scale_vals)] {
        if let Some(vec_vals) = opt_vec {
            custom.insert(
                attr_key.to_owned(),
                RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Double(vec_vals),
                    RAttrs {
                        names: col_names.clone(),
                        ..RAttrs::default()
                    },
                ))),
            );
        }
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(data),
        RAttrs {
            dim: Some(vec![nr, nc]),
            dimnames: orig_dn,
            custom,
            ..RAttrs::default()
        },
    ))))
}

/// Resolves `center` or `scale` (`TRUE`, `FALSE`, or explicit numeric vector of length `nc`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `arg_opt` - Optional `center` or `scale` [`RVal`].
/// * `nc` - Expected column count.
/// * `label` - `"center"` or `"scale"` for error diagnostics.
/// * `warns` - Mutable coercion warning accumulator.
/// * `default_fn` - Callback computing default per-column statistics when `TRUE` or omitted.
///
/// # Returns
/// Optional `Vec<RDouble>` of length `nc`.
///
/// # Errors
/// Propagates length mismatch or logical condition errors.
fn resolve_scale_param(
    vm: &Vm,
    arg_opt: Option<&RVal>,
    nc: usize,
    label: &str,
    warns: &mut Vec<&'static str>,
    default_fn: impl FnOnce() -> Vec<RDouble>,
) -> FlowResult<Option<Vec<RDouble>>> {
    match arg_opt {
        None => Ok(Some(default_fn())),
        Some(v) if v.typeof_str() == "logical" => Ok(vm.eval_scalar_cond(v)?.then(default_fn)),
        Some(v) => {
            let vec_vals = to_dbl_vec(v, warns)?;
            if vec_vals.len() != nc {
                return Err(rt_err(format!(
                    "length of '{label}' must equal the number of columns of 'x'"
                ))
                .into());
            }
            Ok(Some(vec_vals))
        }
    }
}

/// Computes per-column means (`is_rms = false`) or RMS denominators (`is_rms = true`) for `scale()`.
///
/// # Arguments
/// * `data` - Column-major `nr * nc` [`RDouble`] slice.
/// * `nr` - Row count.
/// * `nc` - Column count.
/// * `is_rms` - `true` for RMS scale `sqrt(sum(v^2) / (cnt - 1))`, `false` for arithmetic mean.
///
/// # Returns
/// `Vec<RDouble>` of length `nc`.
#[must_use]
fn compute_col_stat(data: &[RDouble], nr: usize, nc: usize, is_rms: bool) -> Vec<RDouble> {
    let mut out = Vec::with_capacity(nc);
    for c in 0..nc {
        let off = c.saturating_mul(nr);
        let mut acc = 0.0_f64;
        let mut cnt = 0_usize;
        for &d in data.get(off..off.saturating_add(nr)).unwrap_or(&[]) {
            if !d.is_na_or_nan() {
                let v = d.to_f64();
                acc = if is_rms { v.mul_add(v, acc) } else { acc + v };
                cnt = cnt.saturating_add(1);
            }
        }
        if is_rms {
            if cnt <= 1 {
                out.push(RDouble::NA);
            } else {
                let df = seq::i64_to_f64_approx(i64::try_from(cnt.saturating_sub(1)).unwrap_or(1));
                out.push(RDouble::from_f64((acc / df).sqrt()));
            }
        } else if cnt == 0 {
            out.push(RDouble::NAN);
        } else {
            let cf = seq::i64_to_f64_approx(i64::try_from(cnt).unwrap_or(1));
            out.push(RDouble::from_f64(acc / cf));
        }
    }
    out
}

/// Strips `names`, `dim`, and `dimnames` from a cloned [`RVal`].
///
/// # Arguments
/// * `val` - Source [`RVal`].
///
/// # Returns
/// Shape-stripped [`RVal`].
#[must_use]
pub(super) fn strip_shape_attrs(val: &RVal) -> RVal {
    let mut stripped = val.clone();
    let mut dummy = 0_u64;
    let _ = stripped.attrs_mut(&mut dummy).map(|at| {
        at.names = None;
        at.dim = None;
        at.dimnames = None;
    });
    stripped
}

/// Evaluates `append(x, values, after = length(x))` and `replace(x, list, values)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"append"` or `"replace"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Spliced or updated vector/list [`RVal`].
///
/// # Errors
/// Propagates missing argument, subassignment, or coercion errors.
fn eval_append_or_replace(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if name == "replace" {
        let x = Vm::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let idx = Vm::arg_by_tag_or_pos(args, "list", 1)
            .ok_or_else(|| rt_err("argument \"list\" is missing, with no default"))?;
        let values = Vm::arg_by_tag_or_pos(args, "values", 2)
            .ok_or_else(|| rt_err("argument \"values\" is missing, with no default"))?;
        let mut out = x.clone();
        apply_subassign_single(
            &mut out,
            core::slice::from_ref(idx),
            values,
            &mut vm.cow_copies,
            warns,
        )?;
        return Ok(out);
    }

    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let values = Vm::arg_by_tag_or_pos(args, "values", 1)
        .ok_or_else(|| rt_err("argument \"values\" is missing, with no default"))?;
    let x_len = x.r_len_u64();
    if x_len > CompactSeqDesc::MAX_MATERIALIZE_LEN {
        return Err(rt_err(
            "long vectors are not supported yet: sequence too large to materialize",
        ));
    }
    let n = usize::try_from(x_len).unwrap_or(0);
    let after_i32 = if let Some(av) =
        Vm::arg_by_tag_or_pos(args, "after", 2).filter(|v| !matches!(v, RVal::MissingArg))
    {
        to_int_vec(av, warns)?
            .first()
            .and_then(|i| i.to_finite_i32())
            .ok_or_else(|| rt_err("invalid 'after' argument"))?
    } else {
        i32::try_from(n).unwrap_or(i32::MAX)
    };

    if after_i32 <= 0 {
        combine_c(&[(None, values.clone()), (None, x.clone())], warns)
    } else {
        let after_u = usize::try_from(after_i32).unwrap_or(0);
        if after_u >= n {
            combine_c(&[(None, x.clone()), (None, values.clone())], warns)
        } else {
            let head_idx: Vec<RInteger> = (1..=after_u)
                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                .collect();
            let tail_idx: Vec<RInteger> = (after_u.saturating_add(1)..=n)
                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                .collect();
            let head = eval_subset_single(x, &[RVal::int_vec(head_idx)], false, warns)
                .unwrap_or(RVal::Null);
            let tail = eval_subset_single(x, &[RVal::int_vec(tail_idx)], false, warns)
                .unwrap_or(RVal::Null);
            combine_c(&[(None, head), (None, values.clone()), (None, tail)], warns)
        }
    }
}
