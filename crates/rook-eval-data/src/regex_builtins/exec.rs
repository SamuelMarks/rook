// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Match-descriptor execution (`regexpr`, `gregexpr`, `regexec`, `gregexec`).

use super::{
    CaptureRowState, RegexEngineFlags, RegexFlagOpts, build_capture_matrix_attrs,
    build_match_descriptor_rval, compile_cached_r_pattern, extract_scalar_pattern_arg,
    match_captures_to_index_spans, parse_bool_flag,
};
use rook_core::RInteger;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::value::{FlowResult, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_text::{CompiledPattern, RegexEngineMode, byte_span_to_index_span};

/// Evaluates `regexpr`, `gregexpr`, `regexec`, and `gregexec`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"regexpr"`, `"gregexpr"`, `"regexec"`, or `"gregexec"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Annotated `integer` vector (`regexpr`) or `list` of annotated descriptors (`gregexpr`, `regexec`, `gregexec`).
///
/// # Errors
/// Propagates missing argument, coercion, or regex syntax errors.
pub(super) fn eval_regexpr_family(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let pat_opt = extract_scalar_pattern_arg(
        args,
        "pattern",
        0,
        "argument 'pattern' has length > 1 and only the first element will be used",
        warns,
    )?;
    let text_val = Vm::arg_by_tag_or_pos(args, "text", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"text\" is missing, with no default"))?;
    let opts = RegexFlagOpts {
        ignore_case: parse_bool_flag(vm, args, "ignore.case", 2, false)?,
        engine: RegexEngineFlags {
            perl: parse_bool_flag(vm, args, "perl", 3, false)?,
            fixed: parse_bool_flag(vm, args, "fixed", 4, false)?,
        },
        use_bytes: parse_bool_flag(vm, args, "useBytes", 5, false)?,
        invert: false,
    };
    let use_bytes = opts.use_bytes;
    let chrs = to_chr_vec(text_val)?;

    let Some(pat) = pat_opt else {
        return Ok(build_na_regexpr_output(name, chrs.len(), use_bytes));
    };

    let compiled = compile_cached_r_pattern(vm, &pat, opts, warns)?;
    let attach_perl_caps =
        compiled.mode() == RegexEngineMode::PerlCompatible && compiled.capture_count() > 0;

    match name {
        "regexpr" => Ok(eval_regexpr_single(
            &compiled,
            &chrs,
            use_bytes,
            attach_perl_caps,
        )),
        "gregexpr" => Ok(eval_gregexpr_list(
            &compiled,
            &chrs,
            use_bytes,
            attach_perl_caps,
        )),
        "regexec" => Ok(eval_regexec_list(&compiled, &chrs, use_bytes)),
        _ => Ok(eval_gregexec_list(&compiled, &chrs, use_bytes)),
    }
}

/// Builds `NA`-filled match descriptors when `pattern` is `NA_character_`.
///
/// # Arguments
/// * `name` - `"regexpr"`, `"gregexpr"`, `"regexec"`, or `"gregexec"`.
/// * `n` - Input vector length.
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// `NA` match descriptor vector or list [`RVal`].
#[must_use]
fn build_na_regexpr_output(name: &str, n: usize, use_bytes: bool) -> RVal {
    if name == "regexpr" {
        return build_match_descriptor_rval(
            vec![RInteger::NA; n],
            vec![RInteger::NA; n],
            RAttrs::default(),
            use_bytes,
            None,
        );
    }
    let na_desc = build_match_descriptor_rval(
        vec![RInteger::NA],
        vec![RInteger::NA],
        RAttrs::default(),
        use_bytes,
        None,
    );
    RVal::list_with_names(vec![na_desc; n], None)
}

/// Evaluates `regexpr` across `chrs` using `compiled`.
///
/// # Arguments
/// * `compiled` - Compiled [`CompiledPattern`].
/// * `chrs` - Input character elements.
/// * `use_bytes` - Byte-coordinate flag.
/// * `attach_perl_caps` - Whether PCRE capture matrices should be attached.
///
/// # Returns
/// Annotated integer vector [`RVal`].
#[must_use]
fn eval_regexpr_single(
    compiled: &CompiledPattern,
    chrs: &[Option<String>],
    use_bytes: bool,
    attach_perl_caps: bool,
) -> RVal {
    let mut starts = Vec::with_capacity(chrs.len());
    let mut lengths = Vec::with_capacity(chrs.len());
    let mut cap_rows = Vec::with_capacity(chrs.len());

    for opt in chrs {
        let Some(s) = opt else {
            starts.push(RInteger::NA);
            lengths.push(RInteger::NA);
            if attach_perl_caps {
                cap_rows.push(CaptureRowState::NaRow);
            }
            continue;
        };
        if let Some(m) = compiled.find_first(s) {
            let sp = byte_span_to_index_span(s, m.full, use_bytes);
            starts.push(RInteger::from_raw_abi(sp.start_1based));
            lengths.push(RInteger::from_raw_abi(sp.length));
            if attach_perl_caps {
                cap_rows.push(CaptureRowState::Matched(match_captures_to_index_spans(
                    s, &m, use_bytes,
                )));
            }
        } else {
            starts.push(RInteger::from_raw_abi(-1));
            lengths.push(RInteger::from_raw_abi(-1));
            if attach_perl_caps {
                cap_rows.push(CaptureRowState::NoMatch);
            }
        }
    }

    let cap_attrs =
        attach_perl_caps.then(|| build_capture_matrix_attrs(&cap_rows, compiled.capture_names()));
    build_match_descriptor_rval(starts, lengths, RAttrs::default(), use_bytes, cap_attrs)
}

/// Evaluates `gregexpr` across `chrs` using `compiled`.
///
/// # Arguments
/// * `compiled` - Compiled [`CompiledPattern`].
/// * `chrs` - Input character elements.
/// * `use_bytes` - Byte-coordinate flag.
/// * `attach_perl_caps` - Whether PCRE capture matrices should be attached.
///
/// # Returns
/// List of annotated integer descriptors [`RVal`].
#[must_use]
fn eval_gregexpr_list(
    compiled: &CompiledPattern,
    chrs: &[Option<String>],
    use_bytes: bool,
    attach_perl_caps: bool,
) -> RVal {
    let mut elems = Vec::with_capacity(chrs.len());
    for opt in chrs {
        let Some(s) = opt else {
            let cap_attrs = attach_perl_caps.then(|| {
                build_capture_matrix_attrs(&[CaptureRowState::NaRow], compiled.capture_names())
            });
            elems.push(build_match_descriptor_rval(
                vec![RInteger::NA],
                vec![RInteger::NA],
                RAttrs::default(),
                use_bytes,
                cap_attrs,
            ));
            continue;
        };
        let matches = compiled.find_all(s);
        if matches.is_empty() {
            let cap_attrs = attach_perl_caps.then(|| {
                build_capture_matrix_attrs(&[CaptureRowState::NoMatch], compiled.capture_names())
            });
            elems.push(build_match_descriptor_rval(
                vec![RInteger::from_raw_abi(-1)],
                vec![RInteger::from_raw_abi(-1)],
                RAttrs::default(),
                use_bytes,
                cap_attrs,
            ));
        } else {
            let mut starts = Vec::with_capacity(matches.len());
            let mut lengths = Vec::with_capacity(matches.len());
            let mut cap_rows = Vec::with_capacity(matches.len());
            for m in &matches {
                let sp = byte_span_to_index_span(s, m.full, use_bytes);
                starts.push(RInteger::from_raw_abi(sp.start_1based));
                lengths.push(RInteger::from_raw_abi(sp.length));
                if attach_perl_caps {
                    cap_rows.push(CaptureRowState::Matched(match_captures_to_index_spans(
                        s, m, use_bytes,
                    )));
                }
            }
            let cap_attrs = attach_perl_caps
                .then(|| build_capture_matrix_attrs(&cap_rows, compiled.capture_names()));
            elems.push(build_match_descriptor_rval(
                starts,
                lengths,
                RAttrs::default(),
                use_bytes,
                cap_attrs,
            ));
        }
    }
    RVal::list_with_names(elems, None)
}

/// Builds optional row names `c("", cap_names...)` for `regexec` and `gregexec` descriptors.
///
/// # Arguments
/// * `compiled` - Compiled [`CompiledPattern`].
///
/// # Returns
/// `Some(names)` when named capture groups exist, otherwise `None`.
#[must_use]
fn build_exec_row_names(compiled: &CompiledPattern) -> Option<Vec<Option<String>>> {
    compiled.has_named_captures().then(|| {
        let mut v = Vec::with_capacity(compiled.capture_count().saturating_add(1));
        v.push(Some(String::new()));
        for nm in compiled.capture_names() {
            v.push(Some(nm.clone()));
        }
        v
    })
}

/// Evaluates `regexec` across `chrs` using `compiled`.
///
/// # Arguments
/// * `compiled` - Compiled [`CompiledPattern`].
/// * `chrs` - Input character elements.
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// List of first-match group descriptors [`RVal`].
#[must_use]
fn eval_regexec_list(compiled: &CompiledPattern, chrs: &[Option<String>], use_bytes: bool) -> RVal {
    let exec_row_names = build_exec_row_names(compiled);
    let mut elems = Vec::with_capacity(chrs.len());
    for opt in chrs {
        let Some(s) = opt else {
            elems.push(build_match_descriptor_rval(
                vec![RInteger::NA],
                vec![RInteger::NA],
                RAttrs::default(),
                use_bytes,
                None,
            ));
            continue;
        };
        if let Some(m) = compiled.find_first(s) {
            let rows = compiled.capture_count().saturating_add(1);
            let mut starts = Vec::with_capacity(rows);
            let mut lengths = Vec::with_capacity(rows);
            let full_sp = byte_span_to_index_span(s, m.full, use_bytes);
            starts.push(RInteger::from_raw_abi(full_sp.start_1based));
            lengths.push(RInteger::from_raw_abi(full_sp.length));
            for sp in match_captures_to_index_spans(s, &m, use_bytes) {
                starts.push(RInteger::from_raw_abi(sp.start_1based));
                lengths.push(RInteger::from_raw_abi(sp.length));
            }
            elems.push(build_match_descriptor_rval(
                starts,
                lengths,
                RAttrs {
                    names: exec_row_names.clone(),
                    ..RAttrs::default()
                },
                use_bytes,
                None,
            ));
        } else {
            elems.push(build_match_descriptor_rval(
                vec![RInteger::from_raw_abi(-1)],
                vec![RInteger::from_raw_abi(-1)],
                RAttrs::default(),
                use_bytes,
                None,
            ));
        }
    }
    RVal::list_with_names(elems, None)
}

/// Evaluates `gregexec` across `chrs` using `compiled` (`(1 + K) x M` integer matrix per element).
///
/// # Arguments
/// * `compiled` - Compiled [`CompiledPattern`].
/// * `chrs` - Input character elements.
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// List of matrix descriptors [`RVal`].
#[must_use]
fn eval_gregexec_list(
    compiled: &CompiledPattern,
    chrs: &[Option<String>],
    use_bytes: bool,
) -> RVal {
    let exec_row_names = build_exec_row_names(compiled);
    let mut elems = Vec::with_capacity(chrs.len());
    let rows = compiled.capture_count().saturating_add(1);
    for opt in chrs {
        let Some(s) = opt else {
            elems.push(build_match_descriptor_rval(
                vec![RInteger::NA],
                vec![RInteger::NA],
                RAttrs::default(),
                use_bytes,
                None,
            ));
            continue;
        };
        let matches = compiled.find_all(s);
        if matches.is_empty() {
            elems.push(build_match_descriptor_rval(
                vec![RInteger::from_raw_abi(-1)],
                vec![RInteger::from_raw_abi(-1)],
                RAttrs::default(),
                use_bytes,
                None,
            ));
        } else {
            let cols = matches.len();
            let mut starts = Vec::with_capacity(rows.saturating_mul(cols));
            let mut lengths = Vec::with_capacity(rows.saturating_mul(cols));
            for m in &matches {
                let full_sp = byte_span_to_index_span(s, m.full, use_bytes);
                starts.push(RInteger::from_raw_abi(full_sp.start_1based));
                lengths.push(RInteger::from_raw_abi(full_sp.length));
                for sp in match_captures_to_index_spans(s, m, use_bytes) {
                    starts.push(RInteger::from_raw_abi(sp.start_1based));
                    lengths.push(RInteger::from_raw_abi(sp.length));
                }
            }
            let dn = exec_row_names
                .as_ref()
                .map(|rn| vec![Some(rn.clone()), None]);
            elems.push(build_match_descriptor_rval(
                starts,
                lengths,
                RAttrs {
                    dim: Some(vec![rows, cols]),
                    dimnames: dn,
                    ..RAttrs::default()
                },
                use_bytes,
                None,
            ));
        }
    }
    RVal::list_with_names(elems, None)
}
