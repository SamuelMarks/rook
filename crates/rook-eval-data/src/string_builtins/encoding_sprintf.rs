// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Character encoding tags, `iconv`, code-point conversions, locale builtins, `strtoi`, and `adist`.

use super::{
    HIDDEN_ENC_ATTR_KEY, build_encoded_chr_rval, clone_shape_and_names_attrs,
    extract_encoded_chr_vec, extract_encoded_from_known_chr, opt_bool_arg, opt_str_arg,
    parse_edit_costs, require_chr_vecbox,
};
use rook_core::{EncodingTag, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_text::{
    CanonicalCharset, DetailedEditResult, EditCosts, EncodedStringElem, IconvSubPolicy,
    IconvTargetSpec, LocaleCategory, RegexEngineMode, RegexMatchFlags, SessionLocaleState,
    byte_span_to_index_span, codepoints_to_utf8_strings, extract_comparison_units,
    iconv_transcode_elem, myers_bit_parallel_distance, parse_strtoi_scalar,
    utf8_elem_to_codepoints, weighted_edit_distance_with_counts,
};
use std::rc::Rc;

/// Text unit comparison flags (`ignore.case`, `useBytes`) for `adist()`.
#[derive(Clone, Copy)]
struct AdistUnitFlags {
    /// Case-insensitive comparison (`ignore.case`).
    ignore_case: bool,
    /// Byte-wise comparison (`useBytes`).
    use_bytes: bool,
}

/// Configuration options for `adist()` cell evaluation.
#[derive(Clone, Copy)]
struct AdistOpts {
    /// Weighted edit operation costs.
    costs: EditCosts,
    /// Record per-operation `"counts"` and `"offsets"` planes when `true`.
    counts: bool,
    /// Literal comparison (`fixed = TRUE`) vs regex match (`fixed = FALSE`).
    fixed: bool,
    /// Substring distance (`partial = TRUE`) vs full-string distance (`partial = FALSE`).
    partial: bool,
    /// Unit comparison flags (`ignore.case`, `useBytes`).
    units: AdistUnitFlags,
}

/// Optional `"counts"` (`nx x ny x 3`) and `"offsets"` (`first`, `last`) accumulators for `adist(counts = TRUE)`.
struct AdistCountPlanes {
    /// Insertion counts per `(i, j)`.
    ins: Vec<RInteger>,
    /// Deletion counts per `(i, j)`.
    del: Vec<RInteger>,
    /// Substitution counts per `(i, j)`.
    sub: Vec<RInteger>,
    /// 1-based start offset per `(i, j)`.
    first: Vec<RInteger>,
    /// 1-based end offset per `(i, j)`.
    last: Vec<RInteger>,
}

impl AdistCountPlanes {
    /// Allocates `total`-sized `NA_integer_` planes when `enabled`, or empty planes otherwise.
    ///
    /// # Arguments
    /// * `enabled` - Whether `counts = TRUE` was requested.
    /// * `total` - Matrix cardinality `nx * ny`.
    ///
    /// # Returns
    /// Initialized [`AdistCountPlanes`].
    #[must_use]
    fn new(enabled: bool, total: usize) -> Self {
        let len = if enabled { total } else { 0 };
        Self {
            ins: vec![RInteger::NA; len],
            del: vec![RInteger::NA; len],
            sub: vec![RInteger::NA; len],
            first: vec![RInteger::NA; len],
            last: vec![RInteger::NA; len],
        }
    }

    /// Records `detail` at column-major index `cell_idx`.
    ///
    /// # Arguments
    /// * `cell_idx` - Column-major cell index `j * nx + i`.
    /// * `detail` - Computed [`DetailedEditResult`].
    fn record(&mut self, cell_idx: usize, detail: DetailedEditResult) {
        let to_ri = |v: usize| {
            i32::try_from(v)
                .ok()
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        };
        let _ = self
            .ins
            .get_mut(cell_idx)
            .map(|s| *s = to_ri(detail.insertions));
        let _ = self
            .del
            .get_mut(cell_idx)
            .map(|s| *s = to_ri(detail.deletions));
        let _ = self
            .sub
            .get_mut(cell_idx)
            .map(|s| *s = to_ri(detail.substitutions));
        let _ = self.first.get_mut(cell_idx).map(|s| {
            *s = RInteger::from_finite_i32(detail.first_1based).unwrap_or(RInteger::NA);
        });
        let _ = self.last.get_mut(cell_idx).map(|s| {
            *s = RInteger::from_finite_i32(detail.last_1based).unwrap_or(RInteger::NA);
        });
    }

    /// Attaches `"counts"` (`nx x ny x 3`) and `"offsets"` (`list(first, last)`) attributes to `attrs`.
    ///
    /// # Arguments
    /// * `self` - Populated planes.
    /// * `nx` - Row count.
    /// * `ny` - Column count.
    /// * `attrs` - Target matrix [`RAttrs`].
    fn attach_into_attrs(self, nx: usize, ny: usize, attrs: &mut RAttrs) {
        let total = nx.saturating_mul(ny);
        let mut counts_data = Vec::with_capacity(total.saturating_mul(3));
        counts_data.extend(self.ins);
        counts_data.extend(self.del);
        counts_data.extend(self.sub);
        let counts_arr = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(counts_data),
            RAttrs {
                dim: Some(vec![nx, ny, 3]),
                dimnames: Some(vec![
                    None,
                    None,
                    Some(vec![
                        Some("ins".to_owned()),
                        Some("del".to_owned()),
                        Some("sub".to_owned()),
                    ]),
                ]),
                ..RAttrs::default()
            },
        )));
        let mk_off_mat = |vec_i: Vec<RInteger>| {
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(vec_i),
                RAttrs {
                    dim: Some(vec![nx, ny]),
                    ..RAttrs::default()
                },
            )))
        };
        let offsets_arr = RVal::list_with_names(
            vec![mk_off_mat(self.first), mk_off_mat(self.last)],
            Some(vec![Some("first".to_owned()), Some("last".to_owned())]),
        );
        attrs.custom.insert("counts".to_owned(), counts_arr);
        attrs.custom.insert("offsets".to_owned(), offsets_arr);
    }
}

/// Evaluates `adist(x, y = NULL, costs = NULL, counts = FALSE, fixed = TRUE, partial = !fixed, ignore.case = FALSE, useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// `length(x) x length(y)` `double` edit-distance matrix [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `costs`, regex, or coercion errors.
pub(super) fn eval_adist(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let y_opt =
        Vm::arg_by_tag_or_pos(args, "y", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let mut warns = Vec::new();
    let costs = parse_edit_costs(Vm::arg_by_tag_or_pos(args, "costs", 2), &mut warns)?;
    let counts = opt_bool_arg(vm, args, "counts", 3, false)?;
    let fixed = opt_bool_arg(vm, args, "fixed", 4, true)?;
    let opts = AdistOpts {
        costs,
        counts,
        fixed,
        partial: opt_bool_arg(vm, args, "partial", 5, !fixed)?,
        units: AdistUnitFlags {
            ignore_case: opt_bool_arg(vm, args, "ignore.case", 6, false)?,
            use_bytes: opt_bool_arg(vm, args, "useBytes", 7, false)?,
        },
    };

    let x_elems = extract_encoded_chr_vec(x)?;
    let y_elems = match y_opt {
        Some(yv) => extract_encoded_chr_vec(yv)?,
        None => x_elems.clone(),
    };
    let nx = x_elems.len();
    let ny = y_elems.len();
    let total = nx.saturating_mul(ny);

    let x_units: Vec<Option<Vec<u32>>> = x_elems
        .iter()
        .map(|opt| {
            opt.as_ref().map(|el| {
                extract_comparison_units(&el.bytes, opts.units.use_bytes, opts.units.ignore_case)
            })
        })
        .collect();
    let y_units: Vec<Option<Vec<u32>>> = y_elems
        .iter()
        .map(|opt| {
            opt.as_ref().map(|el| {
                extract_comparison_units(&el.bytes, opts.units.use_bytes, opts.units.ignore_case)
            })
        })
        .collect();

    let mut dist_mat = vec![RDouble::NA; total];
    let mut planes = AdistCountPlanes::new(opts.counts, total);

    for j in 0..ny {
        let y_pair = y_units
            .get(j)
            .and_then(Option::as_deref)
            .zip(y_elems.get(j).and_then(Option::as_ref));
        for i in 0..nx {
            let cell_idx = j.saturating_mul(nx).saturating_add(i);
            let x_pair = x_units
                .get(i)
                .and_then(Option::as_deref)
                .zip(x_elems.get(i).and_then(Option::as_ref));
            let (Some((xu, xel)), Some((yu, yel))) = (x_pair, y_pair) else {
                continue;
            };
            let detail = compute_adist_cell(vm, (xu, xel), (yu, yel), opts)?;
            let d_f64 = detail.distance.to_string().parse::<f64>().unwrap_or(0.0);
            let _ = dist_mat
                .get_mut(cell_idx)
                .map(|slot| *slot = RDouble::from_f64(d_f64));
            if opts.counts {
                planes.record(cell_idx, detail);
            }
        }
    }

    vm.flush_warnings(warns, env_id)?;
    let mut attrs = RAttrs {
        dim: Some(vec![nx, ny]),
        ..RAttrs::default()
    };
    if opts.counts {
        planes.attach_into_attrs(nx, ny, &mut attrs);
    }
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(dist_mat),
        attrs,
    )))))
}

/// Computes a single `(x[i], y[j])` edit-distance cell for `adist()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `lhs` - `(x_units, x_elem)` pair.
/// * `rhs` - `(y_units, y_elem)` pair.
/// * `opts` - [`AdistOpts`].
///
/// # Returns
/// [`DetailedEditResult`].
///
/// # Errors
/// Propagates regex compilation errors when `!opts.fixed`.
fn compute_adist_cell(
    vm: &mut Vm,
    lhs: (&[u32], &EncodedStringElem),
    rhs: (&[u32], &EncodedStringElem),
    opts: AdistOpts,
) -> RookResult<DetailedEditResult> {
    let (xu, xel) = lhs;
    let (yu, yel) = rhs;
    if !opts.fixed {
        let pat_s = xel.display_utf8();
        let hay_s = yel.display_utf8();
        let flags = RegexMatchFlags::new(opts.units.ignore_case, opts.units.use_bytes, false);
        let compiled =
            vm.regex_cache
                .get_or_compile(&pat_s, RegexEngineMode::PosixExtended, flags)?;
        if let Some(m) = compiled.find_first(&hay_s)
            && (opts.partial || (m.full.start == 0 && m.full.end == hay_s.len()))
        {
            let sp = byte_span_to_index_span(&hay_s, m.full, opts.units.use_bytes);
            return Ok(DetailedEditResult {
                distance: 0,
                insertions: 0,
                deletions: 0,
                substitutions: 0,
                first_1based: sp.start_1based,
                last_1based: sp.start_1based.saturating_add(sp.length).saturating_sub(1),
            });
        }
        return Ok(weighted_edit_distance_with_counts(
            xu,
            yu,
            opts.costs,
            opts.partial,
        ));
    }
    if opts.costs.is_unit() && !opts.counts {
        let d = myers_bit_parallel_distance(xu, yu, opts.partial);
        return Ok(DetailedEditResult {
            distance: d,
            insertions: 0,
            deletions: 0,
            substitutions: 0,
            first_1based: 1,
            last_1based: 0,
        });
    }
    Ok(weighted_edit_distance_with_counts(
        xu,
        yu,
        opts.costs,
        opts.partial,
    ))
}

/// Evaluates `strtoi(x, base = 0L)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Integer [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `base` is not `0` or in `2..=36`.
pub(super) fn eval_strtoi(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let raw_base = Vm::arg_by_tag_or_pos(args, "base", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(|v| to_int_vec(v, &mut warns))
        .transpose()?
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .unwrap_or(0);
    if raw_base != 0 && !(2..=36).contains(&raw_base) {
        return Err(rt_err("invalid 'base' argument in strtoi").into());
    }
    let radix = u32::try_from(raw_base).unwrap_or(0);
    let chrs = to_chr_vec(x)?;
    vm.flush_warnings(warns, env_id)?;
    let out: Vec<RInteger> = chrs
        .into_iter()
        .map(|opt| {
            opt.and_then(|s| parse_strtoi_scalar(&s, radix))
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::int_vec(out)))
}

/// Evaluates `Encoding(x)`.
///
/// # Arguments
/// * `args` - Evaluated `[x]` argument.
///
/// # Returns
/// Character vector of `"unknown"`, `"UTF-8"`, `"latin1"`, or `"bytes"` labels.
///
/// # Errors
/// Returns runtime error if `x` is not a character vector.
pub(super) fn eval_encoding_get(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let (vb, chrs) = require_chr_vecbox(x, "a character vector argument expected")?;
    let elems = extract_encoded_from_known_chr(vb, chrs);
    let labels: Vec<Option<String>> = elems
        .into_iter()
        .map(|opt| {
            let tag = opt.map_or(EncodingTag::NativeUtf8, |el| el.effective_tag());
            Some(tag.as_r_label().to_owned())
        })
        .collect();
    Ok(EvalOutput::vis(RVal::chr_vec(labels)))
}

/// Evaluates `Encoding(x) <- value`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[x, value]` arguments.
///
/// # Returns
/// Invisible relabeled character vector [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_error::RookError::EncodingConversionFailed`] (`E1103`) on invalid encoding labels.
pub(super) fn eval_encoding_set(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = args.first().map_or(&RVal::Null, |(_, v)| v);
    let val = args.last().map_or(&RVal::Null, |(_, v)| v);
    let (x_vb, x_chrs) = require_chr_vecbox(x, "a character vector argument expected")?;
    let (_, raw_labels) =
        require_chr_vecbox(val, "'value' must be a character vector of length >= 1")?;
    if raw_labels.is_empty() {
        return Err(rt_err("'value' must be of positive length").into());
    }
    let mut parsed_tags = Vec::with_capacity(raw_labels.len());
    for opt_lbl in raw_labels {
        let tag = match opt_lbl {
            Some(lbl) => EncodingTag::from_r_label(lbl)?,
            None => EncodingTag::NativeUtf8,
        };
        parsed_tags.push(tag);
    }

    let elems = extract_encoded_from_known_chr(x_vb, x_chrs);
    let relabeled: Vec<Option<EncodedStringElem>> = elems
        .into_iter()
        .enumerate()
        .map(|(i, opt_el)| {
            let new_tag = parsed_tags
                .get(i.checked_rem(parsed_tags.len()).unwrap_or(0))
                .copied()
                .unwrap_or(EncodingTag::NativeUtf8);
            opt_el.map(|el| el.with_relabelled_tag(new_tag))
        })
        .collect();
    let mut attrs = x.attrs().cloned().unwrap_or_default();
    let _ = &mut vm.cow_copies;
    attrs.custom.remove(HIDDEN_ENC_ATTR_KEY);
    Ok(EvalOutput::invis(build_encoded_chr_rval(relabeled, attrs)))
}

/// Evaluates `enc2utf8(x)` and `enc2native(x)`.
///
/// # Arguments
/// * `args` - Evaluated `[x]` argument.
///
/// # Returns
/// `UTF-8`-normalized character [`EvalOutput`] preserving attributes.
///
/// # Errors
/// Returns runtime error if `x` is not a character vector.
pub(super) fn eval_enc_to_utf8(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let (vb, chrs) = require_chr_vecbox(x, "argument is not a character vector")?;
    let elems = extract_encoded_from_known_chr(vb, chrs);
    let converted: Vec<Option<EncodedStringElem>> = elems
        .into_iter()
        .map(|opt| opt.map(|el| el.enc_to_utf8()))
        .collect();
    let mut attrs = x.attrs().cloned().unwrap_or_default();
    attrs.custom.remove(HIDDEN_ENC_ATTR_KEY);
    Ok(EvalOutput::vis(build_encoded_chr_rval(converted, attrs)))
}

/// Evaluates `validUTF8(x)` and `validEnc(x)`.
///
/// # Arguments
/// * `utf8_only` - `true` for `validUTF8`, `false` for `validEnc`.
/// * `args` - Evaluated `[x]` argument.
///
/// # Returns
/// Logical vector (`NA_character_` yields `TRUE`, matching R 4.6).
///
/// # Errors
/// Returns runtime error if `x` is not a character vector.
pub(super) fn eval_valid_utf8_or_enc(
    utf8_only: bool,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let (vb, chrs) = require_chr_vecbox(x, "argument is not a character vector")?;
    let elems = extract_encoded_from_known_chr(vb, chrs);
    let res: Vec<RLogical> = elems
        .into_iter()
        .map(|opt| {
            let ok = opt.is_none_or(|el| {
                if utf8_only {
                    el.is_valid_utf8()
                } else {
                    el.is_valid_enc()
                }
            });
            RLogical::from_bool(ok)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::lgl_vec(res)))
}

/// Evaluates `utf8ToInt(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[x]` argument.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Integer code-point vector [`EvalOutput`].
///
/// # Errors
/// Rejects non-character or length-0 inputs and `"bytes"` / invalid `UTF-8` sequences.
pub(super) fn eval_utf8_to_int(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let (vb, chrs) = require_chr_vecbox(x, "argument must be a character vector of length 1")?;
    let elems = extract_encoded_from_known_chr(vb, chrs);
    if elems.is_empty() {
        return Err(rt_err("argument must be a character vector of length 1").into());
    }
    let mut warns = Vec::new();
    if elems.len() > 1 {
        warns.push(
            "argument should be a character vector of length 1\nall but the first element will be ignored",
        );
    }
    vm.flush_warnings(warns, env_id)?;
    let Some(el) = elems.first().and_then(Option::as_ref) else {
        return Ok(EvalOutput::vis(RVal::scalar_int(RInteger::NA)));
    };
    let cps = utf8_elem_to_codepoints(el)?;
    let ints: Vec<RInteger> = cps
        .into_iter()
        .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::NA))
        .collect();
    Ok(EvalOutput::vis(RVal::int_vec(ints)))
}

/// Evaluates `intToUtf8(x, multiple = FALSE, allow_surrogate_pairs = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Character [`EvalOutput`].
///
/// # Errors
/// Propagates invalid code-point (`E1103`) or coercion errors.
pub(super) fn eval_int_to_utf8(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let multiple = opt_bool_arg(vm, args, "multiple", 1, false)?;
    let allow_surrogates = opt_bool_arg(vm, args, "allow_surrogate_pairs", 2, false)?;
    let mut warns = Vec::new();
    let ints = to_int_vec(x, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;
    let codes: Vec<Option<i32>> = ints.into_iter().map(RInteger::to_finite_i32).collect();
    let strings = codepoints_to_utf8_strings(&codes, multiple, allow_surrogates)?;
    Ok(EvalOutput::vis(RVal::chr_vec(strings)))
}

/// Evaluates `iconv(x, from = "", to = "", sub = NA, mark = TRUE, toRaw = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Character vector (`toRaw = FALSE`) or `list` of `raw` byte vectors (`toRaw = TRUE`).
///
/// # Errors
/// Propagates [`rook_error::RookError::EncodingConversionFailed`] (`E1103`) on unsupported charset names.
pub(super) fn eval_iconv(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let from_str = opt_str_arg(args, "from", 1, "")?;
    let to_str = opt_str_arg(args, "to", 2, "")?;
    let sub_policy =
        match Vm::arg_by_tag_or_pos(args, "sub", 3).filter(|v| !matches!(v, RVal::MissingArg)) {
            None => IconvSubPolicy::ReturnNa,
            Some(sv) => {
                let chrs = to_chr_vec(sv)?;
                let first = chrs.first().cloned().flatten();
                IconvSubPolicy::from_r_arg(first.as_deref())
            }
        };
    let mark = opt_bool_arg(vm, args, "mark", 4, true)?;
    let to_raw = opt_bool_arg(vm, args, "toRaw", 5, false)?;

    let explicit_from = if from_str.trim().is_empty() {
        None
    } else {
        Some(CanonicalCharset::parse(&from_str)?)
    };
    let target_spec = IconvTargetSpec::parse(&to_str)?;
    let input_elems = extract_iconv_input_elems(x)?;

    let orig_names = x.attrs().and_then(|a| a.names.clone());
    let transcoded: Vec<Option<EncodedStringElem>> = input_elems
        .into_iter()
        .map(|opt_el| {
            opt_el.and_then(|el| {
                iconv_transcode_elem(&el, explicit_from, target_spec, &sub_policy, mark)
            })
        })
        .collect();

    if to_raw {
        let raw_list: Vec<RVal> = transcoded
            .into_iter()
            .map(|opt| opt.map_or(RVal::Null, |el| RVal::raw_vec(el.bytes)))
            .collect();
        return Ok(EvalOutput::vis(RVal::list_with_names(raw_list, orig_names)));
    }

    let attrs = clone_shape_and_names_attrs(x);
    Ok(EvalOutput::vis(build_encoded_chr_rval(transcoded, attrs)))
}

/// Extracts `iconv()` input elements from either a character vector or a list of `raw` vectors.
///
/// # Arguments
/// * `x` - Input [`RVal`].
///
/// # Returns
/// Vector of optional [`EncodedStringElem`] items.
///
/// # Errors
/// Returns runtime error if `x` is a list containing non-`raw`/non-`NULL` items.
fn extract_iconv_input_elems(x: &RVal) -> RookResult<Vec<Option<EncodedStringElem>>> {
    if let RVal::List(lb) = x {
        let mut raw_items = Vec::with_capacity(lb.elems.len());
        for el in &lb.elems {
            match el {
                RVal::Null => raw_items.push(None),
                RVal::Atomic(vb) => {
                    let AtomicStorage::Raw(bytes) = &vb.storage else {
                        return Err(rt_err(
                            "'x' must be a character vector or a list of raw vectors",
                        ));
                    };
                    raw_items.push(Some(EncodedStringElem::from_bytes_and_tag(
                        bytes.clone(),
                        EncodingTag::Bytes,
                    )));
                }
                RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::CompactSeq(..)
                | RVal::AltRep(_)
                | RVal::List(_)
                | RVal::Call(_)
                | RVal::Closure(_)
                | RVal::Builtin(_)
                | RVal::Env(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_)
                | RVal::WeakRef(_) => {
                    return Err(rt_err(
                        "'x' must be a character vector or a list of raw vectors",
                    ));
                }
            }
        }
        Ok(raw_items)
    } else {
        extract_encoded_chr_vec(x)
    }
}

/// Evaluates `charToRaw(x)`.
///
/// # Arguments
/// * `args` - Evaluated `[x]` argument.
///
/// # Returns
/// `raw` byte vector [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `x` is not a length-1 non-`NA` character string.
pub(super) fn eval_char_to_raw(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let (vb, chrs) = require_chr_vecbox(x, "argument must be a character vector of length 1")?;
    let elems = extract_encoded_from_known_chr(vb, chrs);
    let [Some(el)] = elems.as_slice() else {
        return Err(rt_err("argument must be a non-NA character vector of length 1").into());
    };
    Ok(EvalOutput::vis(RVal::raw_vec(el.bytes.clone())))
}

/// Evaluates `rawToChar(x, multiple = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[x, multiple]` arguments.
///
/// # Returns
/// Character [`EvalOutput`] preserving exact non-NUL bytes.
///
/// # Errors
/// Returns runtime error if `x` is not a `raw` vector or contains embedded `0x00` when `!multiple`.
pub(super) fn eval_raw_to_char(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let bytes = if let RVal::Atomic(vb) = x
        && let AtomicStorage::Raw(b) = &vb.storage
    {
        b
    } else {
        return Err(rt_err("argument 'x' must be a raw vector").into());
    };
    let multiple = opt_bool_arg(vm, args, "multiple", 1, false)?;

    let make_elem = |slice: &[u8]| -> EncodedStringElem {
        let tag = if !slice.is_ascii() && core::str::from_utf8(slice).is_ok() {
            EncodingTag::Utf8
        } else {
            EncodingTag::NativeUtf8
        };
        EncodedStringElem::from_bytes_and_tag(slice.to_vec(), tag)
    };

    if multiple {
        let elems: Vec<Option<EncodedStringElem>> = bytes
            .iter()
            .map(|&b| {
                let slice: &[u8] = if b == 0 { &[] } else { &[b] };
                Some(make_elem(slice))
            })
            .collect();
        return Ok(EvalOutput::vis(build_encoded_chr_rval(
            elems,
            RAttrs::default(),
        )));
    }

    if bytes.contains(&0_u8) {
        return Err(rt_err("embedded nul in string").into());
    }
    Ok(EvalOutput::vis(build_encoded_chr_rval(
        vec![Some(make_elem(bytes))],
        RAttrs::default(),
    )))
}

/// Evaluates `Sys.getlocale(category = "LC_ALL")`.
///
/// # Arguments
/// * `locale_state` - Active [`SessionLocaleState`].
/// * `args` - Evaluated `[category]` argument.
///
/// # Returns
/// Character scalar [`EvalOutput`].
///
/// # Errors
/// Propagates invalid `category` errors.
pub(super) fn eval_sys_getlocale(
    locale_state: &SessionLocaleState,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let cat_str = opt_str_arg(args, "category", 0, "LC_ALL")?;
    let cat = LocaleCategory::from_r_str(&cat_str)?;
    Ok(EvalOutput::vis(RVal::scalar_str(locale_state.get(cat))))
}

/// Evaluates `Sys.setlocale(category = "LC_ALL", locale = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[category, locale]` arguments.
/// * `env_id` - Active environment id for warning emission on unsupported locales.
///
/// # Returns
/// Character scalar [`EvalOutput`] (`""` with warning if `locale` cannot be honored).
///
/// # Errors
/// Propagates invalid `category` errors.
pub(super) fn eval_sys_setlocale(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cat_str = opt_str_arg(args, "category", 0, "LC_ALL")?;
    let req_locale = opt_str_arg(args, "locale", 1, "")?;
    let cat = LocaleCategory::from_r_str(&cat_str)?;
    if let Some(applied) = vm.locale.set(cat, &req_locale) {
        Ok(EvalOutput::vis(RVal::scalar_str(applied)))
    } else {
        vm.flush_warnings(
            vec!["OS reports request to set locale cannot be honored"],
            env_id,
        )?;
        Ok(EvalOutput::vis(RVal::scalar_str("")))
    }
}
