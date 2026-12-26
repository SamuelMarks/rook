// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Interval discretization and binary-search binning (`findInterval`, `cut`, `cut.default`).

use super::factors::{FactorParts, build_factor_rval};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_text::hash_index::{
    IntervalSearchFlags, find_interval_f64, validate_non_decreasing_no_na,
};

/// Evaluates `findInterval(x, vec, rightmost.closed = FALSE, all.inside = FALSE, left.open = FALSE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// 1-based interval index vector [`RVal`] (`0` for values below `vec[1]`).
///
/// # Errors
/// Returns runtime error if `vec` contains `NA` or is not sorted non-decreasingly.
pub fn eval_find_interval_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let vec_val = Vm::arg_by_tag_or_pos(args, "vec", 1)
        .ok_or_else(|| rt_err("argument \"vec\" is missing, with no default"))?;
    let rightmost_closed = Vm::arg_by_tag_or_pos(args, "rightmost.closed", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let all_inside = Vm::arg_by_tag_or_pos(args, "all.inside", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let left_open = Vm::arg_by_tag_or_pos(args, "left.open", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let mut warns = Vec::new();
    let x_dbl = to_dbl_vec(x_val, &mut warns)?;
    let bp_dbl = to_dbl_vec(vec_val, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;

    if !validate_non_decreasing_no_na(&bp_dbl) {
        return Err(rt_err("'vec' must be sorted non-decreasingly and not contain NAs").into());
    }
    let indices = find_interval_f64(
        &x_dbl,
        &bp_dbl,
        IntervalSearchFlags {
            rightmost_closed,
            all_inside,
            left_open,
        },
    );
    Ok(RVal::int_vec(indices))
}

/// Evaluates `cut` or `cut.default(x, breaks, labels = NULL, include.lowest = FALSE, right = TRUE, dig.lab = 3L, ordered_result = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"cut"` or `"cut.default"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Discretized factor (or integer code vector when `labels = FALSE`) [`EvalOutput`].
///
/// # Errors
/// Propagates non-numeric `x`, invalid/duplicate `breaks`, or mismatched `labels` length errors.
pub fn eval_cut_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "cut"
        && x.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("cut", None, &x, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "cut".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    if !matches!(x.typeof_str(), "integer" | "double") {
        return Err(rt_err("'x' must be numeric").into());
    }
    let breaks_val = Vm::arg_by_tag_or_pos(&args, "breaks", 1)
        .ok_or_else(|| rt_err("argument \"breaks\" is missing, with no default"))?;
    let labels_opt = Vm::arg_by_tag_or_pos(&args, "labels", 2);
    let include_lowest = Vm::arg_by_tag_or_pos(&args, "include.lowest", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let right_closed = Vm::arg_by_tag_or_pos(&args, "right", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let dig_lab = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(&args, "dig.lab", 5), env_id)?
        .unwrap_or(3)
        .clamp(1, 50);
    let ordered_result = Vm::arg_by_tag_or_pos(&args, "ordered_result", 6)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let mut warns = Vec::new();
    let x_dbls = to_dbl_vec(&x, &mut warns)?;
    let raw_breaks = to_dbl_vec(breaks_val, &mut warns)?;
    let breaks = resolve_cut_breakpoints(vm, &x_dbls, raw_breaks, warns, env_id)?;

    let n_bins = breaks.len().saturating_sub(1);
    let n_bins_i32 = i32::try_from(n_bins).unwrap_or(i32::MAX);
    let raw_idx = find_interval_f64(
        &x_dbls,
        &breaks,
        IntervalSearchFlags {
            rightmost_closed: include_lowest,
            all_inside: false,
            left_open: right_closed,
        },
    );
    let codes: Vec<RInteger> = raw_idx
        .into_iter()
        .map(|ri| {
            ri.to_finite_i32()
                .filter(|&c| c >= 1 && c <= n_bins_i32)
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();

    if let Some(RVal::Atomic(vb)) = labels_opt
        && let AtomicStorage::Logical(lgls) = &vb.storage
        && lgls.len() == 1
        && lgls.first().copied() == Some(RLogical::False)
    {
        return Ok(EvalOutput::vis(RVal::int_vec(codes)));
    }

    let levels =
        resolve_cut_factor_levels(labels_opt, &breaks, right_closed, include_lowest, dig_lab)?;
    Ok(EvalOutput::vis(build_factor_rval(FactorParts {
        codes,
        levels,
        is_ordered: ordered_result,
    })))
}

/// Resolves explicit or synthesized interval labels for `cut.default`.
///
/// # Arguments
/// * `labels_opt` - Optional `labels` argument.
/// * `breaks` - Sorted unique breakpoints.
/// * `right_closed` - `right` flag.
/// * `include_lowest` - `include.lowest` flag.
/// * `dig_lab` - Formatting digits (`1..=50`).
///
/// # Returns
/// Level label vector of length `breaks.len() - 1`.
///
/// # Errors
/// Returns runtime error if explicit `labels` length differs from bin count.
fn resolve_cut_factor_levels(
    labels_opt: Option<&RVal>,
    breaks: &[RDouble],
    right_closed: bool,
    include_lowest: bool,
    dig_lab: usize,
) -> RookResult<Vec<String>> {
    let n_bins = breaks.len().saturating_sub(1);
    match labels_opt {
        Some(lv) if !matches!(lv, RVal::Null | RVal::MissingArg) => {
            let parsed: Vec<String> = to_chr_vec(lv)?
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect();
            if parsed.len() != n_bins {
                return Err(rt_err("lengths of 'breaks' and 'labels' differ"));
            }
            Ok(parsed)
        }
        _ => Ok(synthesize_cut_interval_labels(
            breaks,
            right_closed,
            include_lowest,
            dig_lab,
        )),
    }
}

/// Resolves `breaks` (either a scalar bin count `>= 2` or an explicit vector of unique cut points).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_dbls` - Input numeric values.
/// * `raw_breaks` - Coerced `breaks` values.
/// * `warns` - Accumulated coercion warnings.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Ascending unique [`RDouble`] breakpoints (`len >= 3` for scalar count, `>= 2` for explicit vector).
///
/// # Errors
/// Rejects `nb < 2`, all-non-finite `x`, `NA` breaks, or duplicate breaks.
fn resolve_cut_breakpoints(
    vm: &mut Vm,
    x_dbls: &[RDouble],
    raw_breaks: Vec<RDouble>,
    mut warns: Vec<&'static str>,
    env_id: u32,
) -> FlowResult<Vec<RDouble>> {
    if raw_breaks.len() == 1 {
        let nb_ints = to_int_vec(&RVal::dbl_vec(raw_breaks), &mut warns).unwrap_or_default();
        vm.flush_warnings(warns, env_id)?;
        let nb_i32 = nb_ints.first().and_then(|r| r.to_finite_i32()).unwrap_or(0);
        if nb_i32 < 2 {
            return Err(rt_err("invalid number of intervals").into());
        }
        let nb = usize::try_from(nb_i32).unwrap_or(2);
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for &d in x_dbls {
            if !d.is_na_or_nan() && d.to_f64().is_finite() {
                min_x = min_x.min(d.to_f64());
                max_x = max_x.max(d.to_f64());
            }
        }
        if !min_x.is_finite() {
            return Err(rt_err("cannot cut when 'x' contains no finite values").into());
        }
        let bins_flt = f64::from(u32::try_from(nb).unwrap_or(2));
        if max_x > min_x {
            let span = max_x - min_x;
            let mut bps: Vec<f64> = (0..=nb)
                .map(|i| {
                    let frac = f64::from(u32::try_from(i).unwrap_or(0)) / bins_flt;
                    frac.mul_add(span, min_x)
                })
                .collect();
            let _ = bps
                .first_mut()
                .map(|first| *first = 0.001_f64.mul_add(-span, *first));
            let _ = bps
                .last_mut()
                .map(|last| *last = 0.001_f64.mul_add(span, *last));
            return Ok(bps.into_iter().map(RDouble::from_f64).collect());
        }
        let pad = if min_x.abs() <= 0.0 {
            0.001
        } else {
            min_x.abs() / 1000.0
        };
        let lo = min_x - pad;
        let span = 2.0 * pad;
        return Ok((0..=nb)
            .map(|i| {
                let frac = f64::from(u32::try_from(i).unwrap_or(0)) / bins_flt;
                RDouble::from_f64(frac.mul_add(span, lo))
            })
            .collect());
    }

    vm.flush_warnings(warns, env_id)?;
    if raw_breaks.len() < 2 {
        return Err(rt_err("'breaks' must contain at least two values").into());
    }
    if raw_breaks.iter().any(|d| d.is_na_or_nan()) {
        return Err(rt_err("'breaks' cannot contain NA/NaN values").into());
    }
    let mut sorted: Vec<f64> = raw_breaks.into_iter().map(RDouble::to_f64).collect();
    sorted.sort_by(f64::total_cmp);
    for pair in sorted.windows(2) {
        let lo = pair.first().copied().unwrap_or(0.0);
        let hi = pair.get(1).copied().unwrap_or(1.0);
        if hi <= lo {
            return Err(rt_err("'breaks' are not unique").into());
        }
    }
    Ok(sorted.into_iter().map(RDouble::from_f64).collect())
}

/// Synthesizes R's interval notation labels (`"(a,b]"`, `"[a,b)"`, `"[a,b]"`).
///
/// # Arguments
/// * `breaks` - Sorted distinct breakpoints (`len >= 2`).
/// * `right_closed` - `true` for `(a, b]`, `false` for `[a, b)`.
/// * `include_lowest` - Whether the outermost boundary interval is closed at both ends.
/// * `dig_lab` - Minimum significant digits.
///
/// # Returns
/// `Vec<String>` of length `breaks.len() - 1`.
#[must_use]
fn synthesize_cut_interval_labels(
    breaks: &[RDouble],
    right_closed: bool,
    include_lowest: bool,
    dig_lab: usize,
) -> Vec<String> {
    let mut formatted_bps = Vec::new();
    let max_dig = dig_lab.max(12);
    for dig in dig_lab..=max_dig {
        let candidate: Vec<String> = breaks
            .iter()
            .map(|d| format_cut_endpoint(d.to_f64(), dig))
            .collect();
        let all_distinct = candidate.windows(2).all(|w| w.first() != w.get(1));
        formatted_bps = candidate;
        if all_distinct {
            break;
        }
    }

    let n_bins = breaks.len().saturating_sub(1);
    let mut out = Vec::with_capacity(n_bins);
    for k in 0..n_bins {
        let lo = formatted_bps.get(k).map_or("", String::as_str);
        let hi = formatted_bps
            .get(k.saturating_add(1))
            .map_or("", String::as_str);
        let left_ch = if !right_closed || (k == 0 && include_lowest) {
            '['
        } else {
            '('
        };
        let right_ch = if right_closed || (k.saturating_add(1) == n_bins && include_lowest) {
            ']'
        } else {
            ')'
        };
        out.push(format!("{left_ch}{lo},{hi}{right_ch}"));
    }
    out
}

/// Formats a finite `f64` breakpoint to `sig_digits` significant digits matching R's `formatC(..., format = "fg")`.
///
/// # Arguments
/// * `val` - Breakpoint value.
/// * `sig_digits` - Significant digit count (`>= 1`).
///
/// # Returns
/// Clean decimal or scientific string without trailing fractional zeros.
#[must_use]
fn format_cut_endpoint(val: f64, sig_digits: usize) -> String {
    if !val.is_finite() {
        return if val.is_sign_negative() {
            "-Inf".to_owned()
        } else {
            "Inf".to_owned()
        };
    }
    if val.abs() <= 0.0 {
        return "0".to_owned();
    }
    let abs_v = val.abs();
    let exp_i32: i32 = format!("{abs_v:e}")
        .split_once('e')
        .and_then(|(_, e)| e.parse().ok())
        .unwrap_or(0);
    let sig_i32 = i32::try_from(sig_digits).unwrap_or(3);
    if exp_i32 < -4 || exp_i32 >= sig_i32.max(6) {
        let prec = sig_digits.saturating_sub(1);
        let sci = format!("{val:.prec$e}");
        let (mant, exp_part) = sci.split_once('e').unwrap_or((&sci, "0"));
        let clean_m = trim_decimal_zeros(mant);
        let exp_num: i32 = exp_part.parse().unwrap_or(0);
        return format!("{clean_m}e{exp_num:+03}");
    }
    let frac_digits =
        usize::try_from((sig_i32.saturating_sub(1).saturating_sub(exp_i32)).max(0)).unwrap_or(0);
    let fixed = format!("{val:.frac_digits$}");
    trim_decimal_zeros(&fixed).to_owned()
}

/// Strips redundant trailing zeros (and trailing `.`) from a formatted fixed-point decimal string.
///
/// # Arguments
/// * `s` - Fixed-point string.
///
/// # Returns
/// Trimmed string slice.
#[must_use]
fn trim_decimal_zeros(s: &str) -> &str {
    if !s.contains('.') {
        return s;
    }
    let trimmed = s.trim_end_matches('0');
    trimmed.strip_suffix('.').unwrap_or(trimmed)
}
