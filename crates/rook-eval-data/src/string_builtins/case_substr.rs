// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! String inspection, translation, wrapping, abbreviation, and approximate matching builtins.
//!
//! Implements `nzchar`, `nchar`, `startsWith`, `endsWith`, `chartr`, `strrep`, `strtrim`,
//! `strwrap`, `abbreviate`, `agrep`, and `agrepl`.

use super::{
    build_encoded_chr_rval, clone_shape_and_names_attrs, extract_encoded_chr_vec, opt_bool_arg,
    opt_str_arg, parse_edit_costs, require_chr_vecbox,
};
use rook_core::{EncodingTag, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_text::{
    EditCosts, EncodedStringElem, NcharCountKind, abbreviate_strings, apply_chartr,
    build_chartr_map, extract_comparison_units, myers_bit_parallel_distance, str_display_width,
    strtrim_to_width, strwrap_element, weighted_edit_distance_with_counts,
};
use std::rc::Rc;

/// Evaluates `nzchar(x, keepNA = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Logical [`EvalOutput`].
///
/// # Errors
/// Propagates coercion or invalid `keepNA` errors.
pub(super) fn eval_nzchar(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let keep_na = opt_bool_arg(vm, args, "keepNA", 1, false)?;
    let elems = extract_encoded_chr_vec(x)?;
    let out: Vec<RLogical> = elems
        .into_iter()
        .map(|opt| match opt {
            Some(el) => RLogical::from_bool(!el.bytes.is_empty()),
            None => {
                if keep_na {
                    RLogical::Na
                } else {
                    RLogical::True
                }
            }
        })
        .collect();
    let attrs = clone_shape_and_names_attrs(x);
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(out),
        attrs,
    )))))
}

/// Evaluates `nchar(x, type = "chars", allowNA = FALSE, keepNA = NA)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Integer [`EvalOutput`].
///
/// # Errors
/// Rejects `factor` inputs and invalid `"bytes"`/multibyte elements when `allowNA == false`.
pub(super) fn eval_nchar(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    if x.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == "factor"))
    {
        return Err(rt_err("'nchar()' requires a character vector").into());
    }
    let type_str = opt_str_arg(args, "type", 1, "chars")?;
    let count_kind = NcharCountKind::from_r_str(&type_str)?;
    let allow_na = opt_bool_arg(vm, args, "allowNA", 2, false)?;
    let keep_na = resolve_nchar_keep_na(args, count_kind)?;

    let elems = extract_encoded_chr_vec(x)?;
    let mut out = Vec::with_capacity(elems.len());
    for (idx, opt_el) in elems.into_iter().enumerate() {
        let Some(el) = opt_el else {
            let na_val = if keep_na {
                RInteger::NA
            } else {
                RInteger::from_finite_i32(2).unwrap_or(RInteger::NA)
            };
            out.push(na_val);
            continue;
        };
        let count_opt = measure_nchar_elem(&el, count_kind, allow_na, idx)?;
        let ri = count_opt
            .and_then(|n| i32::try_from(n).ok())
            .and_then(RInteger::from_finite_i32)
            .unwrap_or(RInteger::NA);
        out.push(ri);
    }

    let attrs = clone_shape_and_names_attrs(x);
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(out),
        attrs,
    )))))
}

/// Resolves R's 3-valued `keepNA` default (`NA` -> `type != "width"`) for `nchar()`.
///
/// # Arguments
/// * `args` - Evaluated `nchar` arguments.
/// * `count_kind` - Active [`NcharCountKind`].
///
/// # Returns
/// Resolved `keep_na` boolean.
///
/// # Errors
/// Returns runtime error if `keepNA` is not a length-1 logical value.
fn resolve_nchar_keep_na(
    args: &[(Option<String>, RVal)],
    count_kind: NcharCountKind,
) -> RookResult<bool> {
    match Vm::arg_by_tag_or_pos(args, "keepNA", 3).filter(|v| !matches!(v, RVal::MissingArg)) {
        None => Ok(count_kind != NcharCountKind::Width),
        Some(v) => {
            let lv = to_lgl_vec(v)?;
            let [only] = lv.as_slice() else {
                return Err(rt_err("invalid 'keepNA' value"));
            };
            Ok(match only {
                RLogical::Na => count_kind != NcharCountKind::Width,
                RLogical::True => true,
                RLogical::False => false,
            })
        }
    }
}

/// Measures a single non-`NA` [`EncodedStringElem`] under `count_kind`.
///
/// # Arguments
/// * `el` - Encoded string element.
/// * `count_kind` - `bytes`, `chars`, or `width`.
/// * `allow_na` - Return `Ok(None)` instead of error on invalid sequences when `true`.
/// * `idx` - 0-based element index for diagnostic messages.
///
/// # Returns
/// `Ok(Some(count))` or `Ok(None)` (`NA_integer_`).
///
/// # Errors
/// Returns runtime error on `"bytes"` or invalid multibyte UTF-8 when `!allow_na`.
fn measure_nchar_elem(
    el: &EncodedStringElem,
    count_kind: NcharCountKind,
    allow_na: bool,
    idx: usize,
) -> RookResult<Option<usize>> {
    match count_kind {
        NcharCountKind::Bytes => Ok(Some(el.bytes.len())),
        NcharCountKind::Chars => match el.effective_tag() {
            EncodingTag::Bytes => {
                if allow_na {
                    Ok(None)
                } else {
                    Err(rt_err(
                        "number of characters is not computable in \"bytes\" encoding",
                    ))
                }
            }
            EncodingTag::Latin1 => Ok(Some(el.bytes.len())),
            EncodingTag::NativeUtf8 | EncodingTag::Utf8 => core::str::from_utf8(&el.bytes)
                .map_or_else(
                    |_| {
                        if allow_na {
                            Ok(None)
                        } else {
                            Err(rt_err(format!(
                                "invalid multibyte string, element {}",
                                idx.saturating_add(1)
                            )))
                        }
                    },
                    |s| Ok(Some(s.chars().count())),
                ),
        },
        NcharCountKind::Width => match el.effective_tag() {
            EncodingTag::Bytes => Ok((!allow_na).then(|| str_display_width(&el.display_utf8()))),
            EncodingTag::Latin1 => Ok(Some(str_display_width(&el.display_utf8()))),
            EncodingTag::NativeUtf8 | EncodingTag::Utf8 => core::str::from_utf8(&el.bytes)
                .map_or_else(
                    |_| {
                        if allow_na {
                            Ok(None)
                        } else {
                            Err(rt_err(format!(
                                "invalid multibyte string, element {}",
                                idx.saturating_add(1)
                            )))
                        }
                    },
                    |s| Ok(Some(str_display_width(s))),
                ),
        },
    }
}

/// Evaluates `startsWith(x, prefix)` and `endsWith(x, suffix)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_starts` - `true` for `startsWith`, `false` for `endsWith`.
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Recycled logical [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `x` or `prefix`/`suffix` is not a character vector.
pub(super) fn eval_starts_ends_with(
    vm: &mut Vm,
    is_starts: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let pat_tag = if is_starts { "prefix" } else { "suffix" };
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let pat = Vm::arg_by_tag_or_pos(args, pat_tag, 1).unwrap_or(&RVal::Null);
    let (_, xv) = require_chr_vecbox(x, "non-character object(s)")?;
    let (_, pv) = require_chr_vecbox(pat, "non-character object(s)")?;
    if xv.is_empty() || pv.is_empty() {
        return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
    }
    let max_len = xv.len().max(pv.len());
    let min_len = xv.len().min(pv.len());
    let mut warns = Vec::new();
    if max_len.checked_rem(min_len) != Some(0) {
        warns.push("longer object length is not a multiple of shorter object length");
    }
    let mut out = Vec::with_capacity(max_len);
    for i in 0..max_len {
        let s_opt = xv
            .get(i.checked_rem(xv.len()).unwrap_or(0))
            .and_then(Option::as_deref);
        let p_opt = pv
            .get(i.checked_rem(pv.len()).unwrap_or(0))
            .and_then(Option::as_deref);
        let elem = match (s_opt, p_opt) {
            (Some(s), Some(p)) => RLogical::from_bool(if is_starts {
                s.starts_with(p)
            } else {
                s.ends_with(p)
            }),
            _ => RLogical::Na,
        };
        out.push(elem);
    }
    vm.flush_warnings(warns, env_id)?;
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `chartr(old, new, x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Translated character [`EvalOutput`].
///
/// # Errors
/// Propagates range or length errors (`'old' is longer than 'new'`).
pub(super) fn eval_chartr(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let old_v = Vm::arg_by_tag_or_pos(args, "old", 0)
        .ok_or_else(|| rt_err("argument \"old\" is missing, with no default"))?;
    let new_v = Vm::arg_by_tag_or_pos(args, "new", 1)
        .ok_or_else(|| rt_err("argument \"new\" is missing, with no default"))?;
    let x = Vm::arg_by_tag_or_pos(args, "x", 2)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;

    let old_vec = to_chr_vec(old_v)?;
    let new_vec = to_chr_vec(new_v)?;
    if old_vec.is_empty() || new_vec.is_empty() {
        return Err(rt_err("invalid 'old' or 'new' argument in chartr").into());
    }
    let mut warns = Vec::new();
    if old_vec.len() > 1 {
        warns.push("argument 'old' has length > 1 and only the first element will be used");
    }
    if new_vec.len() > 1 {
        warns.push("argument 'new' has length > 1 and only the first element will be used");
    }
    let xv = to_chr_vec(x)?;
    let attrs = clone_shape_and_names_attrs(x);
    let (Some(old_s), Some(new_s)) = (
        old_vec.first().and_then(Option::as_deref),
        new_vec.first().and_then(Option::as_deref),
    ) else {
        vm.flush_warnings(warns, env_id)?;
        return Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(vec![None; xv.len()]),
            attrs,
        )))));
    };
    let cmap = build_chartr_map(old_s, new_s)?;
    let out: Vec<Option<String>> = xv
        .into_iter()
        .map(|opt| opt.map(|s| apply_chartr(&s, &cmap)))
        .collect();
    vm.flush_warnings(warns, env_id)?;
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        attrs,
    )))))
}

/// Evaluates `strrep(x, times)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Repeated character [`EvalOutput`].
///
/// # Errors
/// Returns runtime error on negative `times`.
pub(super) fn eval_strrep(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let times_v = Vm::arg_by_tag_or_pos(args, "times", 1)
        .ok_or_else(|| rt_err("argument \"times\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let xv = to_chr_vec(x)?;
    let tv = to_int_vec(times_v, &mut warns)?;
    if xv.is_empty() || tv.is_empty() {
        vm.flush_warnings(warns, env_id)?;
        return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
    }
    let max_len = xv.len().max(tv.len());
    let min_len = xv.len().min(tv.len());
    if max_len.checked_rem(min_len) != Some(0) {
        warns.push("longer object length is not a multiple of shorter object length");
    }
    let mut out = Vec::with_capacity(max_len);
    for i in 0..max_len {
        let s_opt = xv
            .get(i.checked_rem(xv.len()).unwrap_or(0))
            .and_then(Option::as_deref);
        let t_ri = tv
            .get(i.checked_rem(tv.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RInteger::NA);
        match (s_opt, t_ri.to_finite_i32()) {
            (_, None) | (None, _) => out.push(None),
            (Some(s), Some(n)) => {
                let count = usize::try_from(n)
                    .map_err(|_| EvalFlow::from(rt_err("invalid 'times' value")))?;
                out.push(Some(s.repeat(count)));
            }
        }
    }
    vm.flush_warnings(warns, env_id)?;
    let mut attrs = RAttrs::default();
    if out.len() == xv.len() {
        attrs.names = x.attrs().and_then(|a| a.names.clone());
    }
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        attrs,
    )))))
}

/// Evaluates `strtrim(x, width)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Display-width-truncated character [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `width` is empty when `x` is non-empty.
pub(super) fn eval_strtrim(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let width_v = Vm::arg_by_tag_or_pos(args, "width", 1)
        .ok_or_else(|| rt_err("argument \"width\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let xv = to_chr_vec(x)?;
    let wv = to_int_vec(width_v, &mut warns)?;
    if xv.is_empty() {
        vm.flush_warnings(warns, env_id)?;
        return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
    }
    if wv.is_empty() {
        return Err(rt_err("invalid 'width' argument").into());
    }
    let mut out = Vec::with_capacity(xv.len());
    for (i, s_opt) in xv.into_iter().enumerate() {
        let w_ri = wv
            .get(i.checked_rem(wv.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RInteger::NA);
        let trimmed = match (s_opt, w_ri.to_finite_i32()) {
            (Some(s), Some(w)) => {
                let max_w = usize::try_from(w).unwrap_or(0);
                Some(strtrim_to_width(&s, max_w))
            }
            _ => None,
        };
        out.push(trimmed);
    }
    vm.flush_warnings(warns, env_id)?;
    let attrs = clone_shape_and_names_attrs(x);
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        attrs,
    )))))
}

/// Evaluates `strwrap(x, width, indent, exdent, prefix, simplify, initial)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Character vector (`simplify = TRUE`) or `list` of character vectors (`simplify = FALSE`).
///
/// # Errors
/// Propagates coercion errors.
pub(super) fn eval_strwrap(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut warns = Vec::new();
    let default_opt_width = vm
        .options
        .get("width")
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .unwrap_or(80);
    let default_target = usize::try_from(default_opt_width)
        .unwrap_or(80)
        .saturating_mul(9)
        / 10;
    let target_width = Vm::arg_by_tag_or_pos(args, "width", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(|v| to_int_vec(v, &mut warns))
        .transpose()?
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .map_or(default_target, |w| usize::try_from(w.max(1)).unwrap_or(1));
    let indent = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "indent", 2), env_id)?
        .unwrap_or(0);
    let exdent = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "exdent", 3), env_id)?
        .unwrap_or(0);
    let prefix = opt_str_arg(args, "prefix", 4, "")?;
    let simplify = opt_bool_arg(vm, args, "simplify", 5, true)?;
    let initial = opt_str_arg(args, "initial", 6, &prefix)?;

    let xv = to_chr_vec(x)?;
    vm.flush_warnings(warns, env_id)?;
    let per_elem: Vec<Vec<String>> = xv
        .into_iter()
        .map(|opt| {
            let s = opt.unwrap_or_else(|| "NA".to_owned());
            strwrap_element(&s, target_width, indent, exdent, &prefix, &initial)
        })
        .collect();

    if simplify {
        let flat: Vec<Option<String>> = per_elem.into_iter().flatten().map(Some).collect();
        Ok(EvalOutput::vis(RVal::chr_vec(flat)))
    } else {
        let list_elems: Vec<RVal> = per_elem
            .into_iter()
            .map(|lines| RVal::chr_vec(lines.into_iter().map(Some).collect()))
            .collect();
        Ok(EvalOutput::vis(RVal::list_with_names(list_elems, None)))
    }
}

/// Evaluates `abbreviate(names.arg, minlength = 4, use.classes = TRUE, dot = FALSE, strict = FALSE, method = "left.kept", named = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Abbreviated character [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `minlength` or `method` errors.
pub(super) fn eval_abbreviate(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let names_arg = Vm::arg_by_tag_or_pos(args, "names.arg", 0).unwrap_or(&RVal::Null);
    let minlen = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "minlength", 1), env_id)?
        .unwrap_or(4);
    let _use_classes = opt_bool_arg(vm, args, "use.classes", 2, true)?;
    let dot = opt_bool_arg(vm, args, "dot", 3, false)?;
    let strict = opt_bool_arg(vm, args, "strict", 4, false)?;
    let method_s = opt_str_arg(args, "method", 5, "left.kept")?;
    let both_sides = if !method_s.is_empty() && "left.kept".starts_with(&method_s) {
        false
    } else if !method_s.is_empty() && "both.sides".starts_with(&method_s) {
        true
    } else {
        return Err(rt_err("invalid 'method' in abbreviate").into());
    };
    let named = opt_bool_arg(vm, args, "named", 6, true)?;

    let inputs = to_chr_vec(names_arg)?;
    let abbrs = abbreviate_strings(&inputs, minlen, dot, strict, both_sides);
    let attrs = RAttrs {
        names: named.then_some(inputs),
        ..RAttrs::default()
    };
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(abbrs),
        attrs,
    )))))
}

/// Resolves `max.distance` in `agrep` / `agrepl` (`0 <= f < 1` fraction, whole number, or named `list`).
///
/// # Arguments
/// * `max_arg` - Optional `max.distance` [`RVal`].
/// * `pat_len` - Pattern symbol length (`>= 1`).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Maximum allowed total edit distance (`usize`).
///
/// # Errors
/// Returns runtime error on negative, `NA`, or malformed `max.distance`.
fn parse_agrep_max_distance(
    max_arg: Option<&RVal>,
    pat_len: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<usize> {
    let compute_bound = |d: f64| -> RookResult<usize> {
        if !d.is_finite() || d < 0.0 {
            return Err(rt_err("invalid 'max.distance' value"));
        }
        let raw = if d > 0.0 && d < 1.0 {
            let pf = pat_len.to_string().parse::<f64>().unwrap_or(1.0);
            d.mul_add(pf, 1e-9).floor()
        } else {
            d.floor()
        };
        let clamped = raw.min(1_000_000_000.0);
        Ok(format!("{clamped:.0}")
            .parse::<usize>()
            .unwrap_or(usize::MAX))
    };

    let Some(mv) = max_arg.filter(|v| !matches!(v, RVal::MissingArg)) else {
        return compute_bound(0.1);
    };
    if let RVal::List(lb) = mv {
        for (idx, el) in lb.elems.iter().enumerate() {
            let tag = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(idx))
                .and_then(Option::as_deref)
                .unwrap_or("");
            if tag.is_empty() || "cost".starts_with(tag) || "all".starts_with(tag) {
                let dv = to_dbl_vec(el, warns)?
                    .first()
                    .copied()
                    .unwrap_or(RDouble::NA);
                if dv.is_na_or_nan() {
                    return Err(rt_err("invalid 'max.distance' value"));
                }
                return compute_bound(dv.to_f64());
            }
        }
        return compute_bound(0.1);
    }
    let dv = to_dbl_vec(mv, warns)?
        .first()
        .copied()
        .unwrap_or(RDouble::NA);
    if dv.is_na_or_nan() {
        return Err(rt_err("invalid 'max.distance' value"));
    }
    compute_bound(dv.to_f64())
}

/// Configured approximate matching specification for `agrep` / `agrepl`.
struct AgrepMatcher {
    /// Pre-extracted pattern comparison units.
    pat_units: Vec<u32>,
    /// Weighted edit operation costs.
    costs: EditCosts,
    /// Maximum allowed distance threshold.
    max_dist: usize,
    /// Case-folding flag.
    ignore_case: bool,
    /// Byte-unit comparison flag.
    use_bytes: bool,
}

impl AgrepMatcher {
    /// Tests whether `opt_el` matches `self.pat_units` within `self.max_dist`.
    ///
    /// # Arguments
    /// * `opt_el` - Candidate optional encoded string element.
    ///
    /// # Returns
    /// `true` when non-`NA` and distance `<= self.max_dist`.
    #[must_use]
    fn matches(&self, opt_el: Option<&EncodedStringElem>) -> bool {
        let Some(el) = opt_el else {
            return false;
        };
        let t_units = extract_comparison_units(&el.bytes, self.use_bytes, self.ignore_case);
        let dist = if self.costs.is_unit() {
            myers_bit_parallel_distance(&self.pat_units, &t_units, true)
        } else {
            weighted_edit_distance_with_counts(&self.pat_units, &t_units, self.costs, true).distance
        };
        dist <= self.max_dist
    }
}

/// Evaluates `agrep` and `agrepl` using Myers (1999) bit-parallel approximate substring matching.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_logical` - `true` for `agrepl`, `false` for `agrep`.
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Logical (`agrepl`), 1-based integer (`agrep`), or character (`agrep(value = TRUE)`) [`EvalOutput`].
///
/// # Errors
/// Propagates empty-pattern, invalid `max.distance`, or coercion errors.
pub(super) fn eval_agrep(
    vm: &mut Vm,
    is_logical: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let pat_v = Vm::arg_by_tag_or_pos(args, "pattern", 0)
        .ok_or_else(|| rt_err("argument \"pattern\" is missing, with no default"))?;
    let x_v = Vm::arg_by_tag_or_pos(args, "x", 1)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let pat_elems = extract_encoded_chr_vec(pat_v)?;
    if pat_elems.is_empty() {
        return Err(rt_err("invalid 'pattern' argument").into());
    }
    if pat_elems.len() > 1 {
        warns.push("argument 'pattern' has length > 1 and only the first element will be used");
    }
    let costs = parse_edit_costs(Vm::arg_by_tag_or_pos(args, "costs", 3), &mut warns)?;
    let ignore_case = opt_bool_arg(vm, args, "ignore.case", 4, false)?;
    let (value_mode, _fixed, use_bytes) = if is_logical {
        let fx = opt_bool_arg(vm, args, "fixed", 5, true)?;
        let ub = opt_bool_arg(vm, args, "useBytes", 6, false)?;
        (false, fx, ub)
    } else {
        let val_m = opt_bool_arg(vm, args, "value", 5, false)?;
        let fx = opt_bool_arg(vm, args, "fixed", 6, true)?;
        let ub = opt_bool_arg(vm, args, "useBytes", 7, false)?;
        (val_m, fx, ub)
    };

    let orig_names = x_v.attrs().and_then(|a| a.names.clone());
    let x_elems = extract_encoded_chr_vec(x_v)?;

    let Some(pat_el) = pat_elems.first().and_then(Option::as_ref) else {
        vm.flush_warnings(warns, env_id)?;
        let n = x_elems.len();
        return Ok(EvalOutput::vis(if is_logical {
            RVal::lgl_vec(vec![RLogical::Na; n])
        } else if value_mode {
            RVal::chr_vec(vec![None; n])
        } else {
            RVal::int_vec(vec![RInteger::NA; n])
        }));
    };
    if pat_el.bytes.is_empty() {
        return Err(rt_err("'pattern' must be a non-empty character string").into());
    }

    let pat_units = extract_comparison_units(&pat_el.bytes, use_bytes, ignore_case);
    let max_dist = parse_agrep_max_distance(
        Vm::arg_by_tag_or_pos(args, "max.distance", 2),
        pat_units.len(),
        &mut warns,
    )?;
    vm.flush_warnings(warns, env_id)?;

    let matcher = AgrepMatcher {
        pat_units,
        costs,
        max_dist,
        ignore_case,
        use_bytes,
    };
    Ok(EvalOutput::vis(collect_agrep_output(
        &matcher, x_elems, orig_names, is_logical, value_mode,
    )))
}

/// Materializes `agrep` / `agrepl` output vector from `matcher` results over `x_elems`.
///
/// # Arguments
/// * `matcher` - Prepared [`AgrepMatcher`].
/// * `x_elems` - Encoded input string elements.
/// * `orig_names` - Optional input `names` attribute.
/// * `is_logical` - `true` for `agrepl`.
/// * `value_mode` - `true` for `agrep(value = TRUE)`.
///
/// # Returns
/// Output [`RVal`].
#[must_use]
fn collect_agrep_output(
    matcher: &AgrepMatcher,
    x_elems: Vec<Option<EncodedStringElem>>,
    orig_names: Option<Vec<Option<String>>>,
    is_logical: bool,
    value_mode: bool,
) -> RVal {
    if is_logical {
        let lgl = x_elems
            .iter()
            .map(|el| RLogical::from_bool(matcher.matches(el.as_ref())))
            .collect();
        return RVal::lgl_vec(lgl);
    }
    if value_mode {
        let mut kept_elems = Vec::new();
        let mut kept_names = Vec::new();
        for (idx, el) in x_elems.into_iter().enumerate() {
            if matcher.matches(el.as_ref()) {
                kept_elems.push(el);
                if let Some(nms) = &orig_names {
                    kept_names.push(nms.get(idx).cloned().flatten());
                }
            }
        }
        let attrs = RAttrs {
            names: orig_names.map(|_| kept_names),
            ..RAttrs::default()
        };
        return build_encoded_chr_rval(kept_elems, attrs);
    }

    let mut hits = Vec::new();
    for (idx, el) in x_elems.iter().enumerate() {
        if matcher.matches(el.as_ref()) {
            let i1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
            hits.push(RInteger::from_finite_i32(i1).unwrap_or(RInteger::NA));
        }
    }
    RVal::int_vec(hits)
}
