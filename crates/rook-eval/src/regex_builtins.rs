// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 regular-expression builtins backed by `rook_rt::regex_engine`.
//!
//! Implements `grep`, `grepl`, R 4.5-4.6 `grepv`, `sub`, `gsub`, `regexpr`, `gregexpr`,
//! `regexec`, `gregexec`, `regmatches`, `regmatches<-`, and multi-engine `strsplit`.

use crate::coerce::{to_chr_vec, to_int_vec, to_list_elems};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::{
    ByteSpan, CompiledPattern, IndexSpan, RegexEngineMode, RegexMatch, RegexMatchFlags,
    byte_span_to_index_span, extract_index_span_str, index_span_to_byte_span,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates an optional scalar boolean flag argument by `tag` or `pos`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional fallback index.
/// * `default` - Default value when omitted or `MissingArg`.
///
/// # Returns
/// Resolved `bool`.
///
/// # Errors
/// Propagates `NA` or invalid logical condition errors.
fn parse_bool_flag(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: bool,
) -> FlowResult<bool> {
    Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()
        .map(|opt| opt.unwrap_or(default))
}

/// Extracts a required scalar character argument (`pattern` or `replacement`), emitting R 4.6's
/// length-`> 1` truncation warning when a multi-element vector is supplied.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Formal parameter name (`"pattern"` or `"replacement"`).
/// * `pos` - 0-based positional fallback index.
/// * `len_warn` - Static warning message emitted when `length > 1`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(Some(String))` for a non-`NA` scalar string, `Ok(None)` for `NA_character_`.
///
/// # Errors
/// Returns runtime error if the argument is missing, uncoercible, or has length `0`.
fn extract_scalar_pattern_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    len_warn: &'static str,
    warns: &mut Vec<&'static str>,
) -> RookResult<Option<String>> {
    let raw = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err(format!("argument \"{tag}\" is missing, with no default")))?;
    let chrs = to_chr_vec(raw)?;
    if chrs.is_empty() {
        return Err(rt_err(format!("invalid '{tag}' argument")));
    }
    if chrs.len() > 1 {
        warns.push(len_warn);
    }
    Ok(chrs.into_iter().next().flatten())
}

/// Resolves R `(ignore.case, perl, fixed, useBytes, invert)` flags with R 4.6 precedence warnings
/// and retrieves or compiles `pattern` via `vm.regex_cache`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pattern` - Non-`NA` pattern string.
/// * `ignore_case` - `ignore.case` flag.
/// * `perl` - `perl` flag.
/// * `fixed` - `fixed` flag.
/// * `use_bytes` - `useBytes` flag.
/// * `invert` - `invert` flag.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Cached [`Rc<CompiledPattern>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::RegexPatternInvalid`] on syntax errors.
#[allow(clippy::too_many_arguments, clippy::fn_params_excessive_bools)]
fn compile_cached_r_pattern(
    vm: &mut Vm,
    pattern: &str,
    ignore_case: bool,
    perl: bool,
    fixed: bool,
    use_bytes: bool,
    invert: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<Rc<CompiledPattern>> {
    let (mode, mode_warn) = RegexEngineMode::from_r_flags(perl, fixed);
    if let Some(w) = mode_warn {
        warns.push(w);
    }
    let eff_ignore_case = if fixed && ignore_case {
        warns.push("argument 'ignore.case = TRUE' will be ignored");
        false
    } else {
        ignore_case
    };
    let flags = RegexMatchFlags::new(eff_ignore_case, use_bytes, invert);
    vm.regex_cache.get_or_compile(pattern, mode, flags)
}

/// Evaluates `grep`, `grepl`, and R 4.5-4.6 `grepv`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"grep"`, `"grepl"`, or `"grepv"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Logical (`grepl`), 1-based integer (`grep` with `value = FALSE`), or character (`grepv` / `grep` with `value = TRUE`) [`RVal`].
///
/// # Errors
/// Propagates missing argument, coercion, or regex syntax errors.
fn eval_grep_family(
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
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let ignore_case = parse_bool_flag(vm, args, "ignore.case", 2, false)?;
    let perl = parse_bool_flag(vm, args, "perl", 3, false)?;

    let (value_mode, fixed, use_bytes, invert) = if name == "grepl" {
        let fx = parse_bool_flag(vm, args, "fixed", 4, false)?;
        let ub = parse_bool_flag(vm, args, "useBytes", 5, false)?;
        (false, fx, ub, false)
    } else {
        let vm_flag = parse_bool_flag(vm, args, "value", 4, name == "grepv")?;
        let fx = parse_bool_flag(vm, args, "fixed", 5, false)?;
        let ub = parse_bool_flag(vm, args, "useBytes", 6, false)?;
        let inv = parse_bool_flag(vm, args, "invert", 7, false)?;
        (vm_flag, fx, ub, inv)
    };

    let orig_names = x_val.attrs().and_then(|a| a.names.clone());
    let chrs = to_chr_vec(x_val)?;

    let Some(pat) = pat_opt else {
        let n = chrs.len();
        if name == "grepl" {
            return Ok(RVal::lgl_vec(vec![RLogical::Na; n]));
        }
        if value_mode {
            return Ok(RVal::chr_vec(vec![None; n]));
        }
        return Ok(RVal::int_vec(vec![RInteger::NA; n]));
    };

    let compiled =
        compile_cached_r_pattern(vm, &pat, ignore_case, perl, fixed, use_bytes, invert, warns)?;

    if name == "grepl" {
        let out = chrs
            .into_iter()
            .map(|opt| RLogical::from_bool(opt.is_some_and(|s| compiled.is_match(&s))))
            .collect();
        return Ok(RVal::lgl_vec(out));
    }

    if !value_mode {
        let mut hits = Vec::new();
        for (i, opt) in chrs.into_iter().enumerate() {
            let raw_hit = opt.as_deref().is_some_and(|s| compiled.is_match(s));
            if raw_hit != invert {
                let idx1 = i32::try_from(i.saturating_add(1)).unwrap_or(i32::MAX);
                hits.push(RInteger::from_raw_abi(idx1));
            }
        }
        return Ok(RVal::int_vec(hits));
    }

    let mut kept_vals = Vec::new();
    let mut kept_names: Option<Vec<Option<String>>> = orig_names.as_ref().map(|_| Vec::new());
    for (i, opt) in chrs.into_iter().enumerate() {
        let raw_hit = opt.as_deref().is_some_and(|s| compiled.is_match(s));
        if raw_hit != invert {
            kept_vals.push(opt);
            if let (Some(dst), Some(src)) = (&mut kept_names, &orig_names) {
                dst.push(src.get(i).cloned().flatten());
            }
        }
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(kept_vals),
        RAttrs {
            names: kept_names,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `sub` (`is_global = false`) and `gsub` (`is_global = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_global` - `true` for `gsub`, `false` for `sub`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Substituted `character` [`RVal`].
///
/// # Errors
/// Propagates missing argument, coercion, or regex syntax errors.
fn eval_sub_family(
    vm: &mut Vm,
    is_global: bool,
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
    let rep_opt = extract_scalar_pattern_arg(
        args,
        "replacement",
        1,
        "argument 'replacement' has length > 1 and only the first element will be used",
        warns,
    )?;
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 2)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let ignore_case = parse_bool_flag(vm, args, "ignore.case", 3, false)?;
    let perl = parse_bool_flag(vm, args, "perl", 4, false)?;
    let fixed = parse_bool_flag(vm, args, "fixed", 5, false)?;
    let use_bytes = parse_bool_flag(vm, args, "useBytes", 6, false)?;

    let preserved_attrs = if x_val.typeof_str() == "character" {
        RAttrs {
            names: x_val.attrs().and_then(|a| a.names.clone()),
            dim: x_val.attrs().and_then(|a| a.dim.clone()),
            dimnames: x_val.attrs().and_then(|a| a.dimnames.clone()),
            ..RAttrs::default()
        }
    } else {
        RAttrs::default()
    };
    let chrs = to_chr_vec(x_val)?;

    let Some(pat) = pat_opt else {
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(vec![None; chrs.len()]),
            preserved_attrs,
        ))));
    };

    let compiled =
        compile_cached_r_pattern(vm, &pat, ignore_case, perl, fixed, use_bytes, false, warns)?;

    let out: Vec<Option<String>> = chrs
        .into_iter()
        .map(|opt| {
            let s = opt?;
            match &rep_opt {
                None => {
                    if compiled.is_match(&s) {
                        None
                    } else {
                        Some(s)
                    }
                }
                Some(rep) => Some(if is_global {
                    compiled.replace_all(&s, rep)
                } else {
                    compiled.replace_first(&s, rep)
                }),
            }
        })
        .collect();

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        preserved_attrs,
    ))))
}

/// Per-row capture state used to populate PCRE `"capture.start"` / `"capture.length"` matrices.
enum CaptureRowState {
    /// Input string element was `NA_character_` (fills row with `NA_integer_`).
    NaRow,
    /// Pattern did not match this element (fills row with `-1L`).
    NoMatch,
    /// Pattern matched with `K` capture group [`IndexSpan`]s.
    Matched(
        /// Ordered capture spans for groups `1..=K`.
        Vec<IndexSpan>,
    ),
}

/// Optional PCRE capture-matrix metadata `(capture.start, capture.length, capture.names)` attached
/// to `regexpr` and `gregexpr` outputs.
struct CaptureMatrixAttrs {
    /// `rows x K` integer matrix of 1-based capture starts.
    start_mat: RVal,
    /// `rows x K` integer matrix of capture lengths.
    length_mat: RVal,
    /// `character(K)` vector of capture group names (`""` for unnamed groups).
    names_vec: RVal,
}

/// Builds `(capture.start, capture.length, capture.names)` attributes for `rows` matches across
/// `cap_names` (`K` capture groups).
///
/// # Arguments
/// * `row_spans` - Per-row [`CaptureRowState`] outcomes.
/// * `cap_names` - Capture group names slice of length `K`.
///
/// # Returns
/// [`CaptureMatrixAttrs`].
#[must_use]
fn build_capture_matrix_attrs(
    row_spans: &[CaptureRowState],
    cap_names: &[String],
) -> CaptureMatrixAttrs {
    let nr = row_spans.len();
    let nc = cap_names.len();
    let mut starts = Vec::with_capacity(nr.saturating_mul(nc));
    let mut lengths = Vec::with_capacity(nr.saturating_mul(nc));

    for col in 0..nc {
        for row in row_spans {
            match row {
                CaptureRowState::NaRow => {
                    starts.push(RInteger::NA);
                    lengths.push(RInteger::NA);
                }
                CaptureRowState::NoMatch => {
                    starts.push(RInteger::from_raw_abi(-1));
                    lengths.push(RInteger::from_raw_abi(-1));
                }
                CaptureRowState::Matched(caps) => {
                    let sp = caps
                        .get(col)
                        .copied()
                        .unwrap_or_else(IndexSpan::unmatched_capture);
                    starts.push(RInteger::from_raw_abi(sp.start_1based));
                    lengths.push(RInteger::from_raw_abi(sp.length));
                }
            }
        }
    }

    let col_labels: Vec<Option<String>> = cap_names.iter().cloned().map(Some).collect();
    let dn = Some(vec![None, Some(col_labels.clone())]);
    let mat_attrs = RAttrs {
        dim: Some(vec![nr, nc]),
        dimnames: dn,
        ..RAttrs::default()
    };
    CaptureMatrixAttrs {
        start_mat: RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(starts),
            mat_attrs.clone(),
        ))),
        length_mat: RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(lengths),
            mat_attrs,
        ))),
        names_vec: RVal::chr_vec(col_labels),
    }
}

/// Constructs an `integer` match descriptor [`RVal`] carrying `"match.length"`, `"index.type"`,
/// `"useBytes"`, and optional `"capture.start"` / `"capture.length"` / `"capture.names"`.
///
/// # Arguments
/// * `starts` - 1-based start offsets.
/// * `lengths` - Match lengths.
/// * `shape_attrs` - Optional `names`, `dim`, and `dimnames` shared with `"match.length"`.
/// * `use_bytes` - Byte-mode flag.
/// * `cap_attrs` - Optional PCRE capture matrix attributes.
///
/// # Returns
/// Annotated `integer` [`RVal`].
#[must_use]
fn build_match_descriptor_rval(
    starts: Vec<RInteger>,
    lengths: Vec<RInteger>,
    shape_attrs: RAttrs,
    use_bytes: bool,
    cap_attrs: Option<CaptureMatrixAttrs>,
) -> RVal {
    let match_len_rval = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(lengths),
        shape_attrs.clone(),
    )));
    let mut custom = BTreeMap::new();
    custom.insert("match.length".to_owned(), match_len_rval);
    custom.insert(
        "index.type".to_owned(),
        RVal::scalar_str(if use_bytes { "bytes" } else { "chars" }),
    );
    custom.insert("useBytes".to_owned(), RVal::scalar_bool(use_bytes));
    if let Some(ca) = cap_attrs {
        custom.insert("capture.start".to_owned(), ca.start_mat);
        custom.insert("capture.length".to_owned(), ca.length_mat);
        custom.insert("capture.names".to_owned(), ca.names_vec);
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(starts),
        RAttrs {
            custom,
            ..shape_attrs
        },
    )))
}

/// Converts capture group [`ByteSpan`]s of `m` into R 1-based [`IndexSpan`]s (`(0, 0)` for unmatched optional groups).
///
/// # Arguments
/// * `haystack` - Matched string.
/// * `m` - [`RegexMatch`].
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// `Vec<IndexSpan>` of length `m.captures.len()`.
#[must_use]
fn match_captures_to_index_spans(
    haystack: &str,
    m: &RegexMatch,
    use_bytes: bool,
) -> Vec<IndexSpan> {
    m.captures
        .iter()
        .map(|opt| {
            opt.map_or_else(IndexSpan::unmatched_capture, |bs| {
                byte_span_to_index_span(haystack, bs, use_bytes)
            })
        })
        .collect()
}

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
#[allow(clippy::too_many_lines)]
fn eval_regexpr_family(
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
    let ignore_case = parse_bool_flag(vm, args, "ignore.case", 2, false)?;
    let perl = parse_bool_flag(vm, args, "perl", 3, false)?;
    let fixed = parse_bool_flag(vm, args, "fixed", 4, false)?;
    let use_bytes = parse_bool_flag(vm, args, "useBytes", 5, false)?;

    let chrs = to_chr_vec(text_val)?;

    let Some(pat) = pat_opt else {
        if name == "regexpr" {
            let n = chrs.len();
            return Ok(build_match_descriptor_rval(
                vec![RInteger::NA; n],
                vec![RInteger::NA; n],
                RAttrs::default(),
                use_bytes,
                None,
            ));
        }
        let na_desc = build_match_descriptor_rval(
            vec![RInteger::NA],
            vec![RInteger::NA],
            RAttrs::default(),
            use_bytes,
            None,
        );
        return Ok(RVal::list_with_names(vec![na_desc; chrs.len()], None));
    };

    let compiled =
        compile_cached_r_pattern(vm, &pat, ignore_case, perl, fixed, use_bytes, false, warns)?;
    let attach_perl_caps =
        compiled.mode() == RegexEngineMode::PerlCompatible && compiled.capture_count() > 0;

    if name == "regexpr" {
        let mut starts = Vec::with_capacity(chrs.len());
        let mut lengths = Vec::with_capacity(chrs.len());
        let mut cap_rows = Vec::with_capacity(chrs.len());

        for opt in &chrs {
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

        let cap_attrs = attach_perl_caps
            .then(|| build_capture_matrix_attrs(&cap_rows, compiled.capture_names()));
        return Ok(build_match_descriptor_rval(
            starts,
            lengths,
            RAttrs::default(),
            use_bytes,
            cap_attrs,
        ));
    }

    if name == "gregexpr" {
        let mut elems = Vec::with_capacity(chrs.len());
        for opt in &chrs {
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
                    build_capture_matrix_attrs(
                        &[CaptureRowState::NoMatch],
                        compiled.capture_names(),
                    )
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
        return Ok(RVal::list_with_names(elems, None));
    }

    let exec_row_names: Option<Vec<Option<String>>> = compiled.has_named_captures().then(|| {
        let mut v = Vec::with_capacity(compiled.capture_count().saturating_add(1));
        v.push(Some(String::new()));
        for nm in compiled.capture_names() {
            v.push(Some(nm.clone()));
        }
        v
    });

    if name == "regexec" {
        let mut elems = Vec::with_capacity(chrs.len());
        for opt in &chrs {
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
        return Ok(RVal::list_with_names(elems, None));
    }

    // `gregexec`: `(1 + K) x M` integer matrix per matched element!
    let mut elems = Vec::with_capacity(chrs.len());
    let rows = compiled.capture_count().saturating_add(1);
    for opt in &chrs {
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
    Ok(RVal::list_with_names(elems, None))
}

/// Decoded single-element match descriptor `(starts, lengths, use_bytes, shape_attrs)`.
struct DecodedMatchItem {
    /// 1-based start offsets (`NA`, `-1`, `0`, or `>= 1`).
    starts: Vec<RInteger>,
    /// Match lengths.
    lengths: Vec<RInteger>,
    /// Whether coordinates are 1-based byte positions.
    use_bytes: bool,
    /// Shape attributes (`names`, `dim`, `dimnames`) preserved for `regexec` / `gregexec`.
    shape_attrs: RAttrs,
}

/// Unpacks an integer match descriptor [`RVal`] and its `"match.length"` / `"useBytes"` / `"index.type"` attributes.
///
/// # Arguments
/// * `desc` - Match descriptor [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// [`DecodedMatchItem`].
///
/// # Errors
/// Returns runtime error if `"match.length"` is missing or differs in length from `desc`.
fn decode_match_descriptor(
    desc: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<DecodedMatchItem> {
    let starts = to_int_vec(desc, warns)?;
    let attrs = desc
        .attrs()
        .ok_or_else(|| rt_err("invalid 'm' argument: missing 'match.length' attribute"))?;
    let ml_val = attrs
        .custom
        .get("match.length")
        .ok_or_else(|| rt_err("invalid 'm' argument: missing 'match.length' attribute"))?;
    let lengths = to_int_vec(ml_val, warns)?;
    if starts.len() != lengths.len() {
        return Err(rt_err(
            "'m' and its 'match.length' attribute must have the same length",
        ));
    }
    let ub_flag = attrs.custom.get("useBytes").is_some_and(|v| {
        matches!(v, RVal::Atomic(vb) if matches!(&vb.storage, AtomicStorage::Logical(l) if l.first() == Some(&RLogical::True)))
    });
    let idx_bytes = attrs.custom.get("index.type").is_some_and(|v| {
        to_chr_vec(v)
            .ok()
            .and_then(|c| c.first().cloned().flatten())
            .as_deref()
            == Some("bytes")
    });
    let shape_attrs = RAttrs {
        names: attrs.names.clone(),
        dim: attrs.dim.clone(),
        dimnames: attrs.dimnames.clone(),
        ..RAttrs::default()
    };
    Ok(DecodedMatchItem {
        starts,
        lengths,
        use_bytes: ub_flag || idx_bytes,
        shape_attrs,
    })
}

/// Resolves ordered, non-overlapping [`ByteSpan`]s from `(starts, lengths)` for `invert = TRUE`
/// or `regmatches<-`.
///
/// # Arguments
/// * `s` - Target string.
/// * `starts` - 1-based start offsets (`> 0`).
/// * `lengths` - Match lengths (`>= 0`).
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// Ordered non-overlapping `Vec<ByteSpan>`.
///
/// # Errors
/// Returns runtime error if spans are out of bounds or overlap (`start < prev_end`).
fn resolve_non_overlapping_spans(
    s: &str,
    starts: &[RInteger],
    lengths: &[RInteger],
    use_bytes: bool,
) -> RookResult<Vec<ByteSpan>> {
    if starts.len() == 1 && starts.first().and_then(|r| r.to_finite_i32()) == Some(-1) {
        return Ok(Vec::new());
    }
    let mut pairs: Vec<(i32, i32)> = Vec::with_capacity(starts.len());
    for (st_r, ln_r) in starts.iter().zip(lengths.iter()) {
        let st = st_r
            .to_finite_i32()
            .filter(|&k| k >= 1)
            .ok_or_else(|| rt_err("need non-overlapping positive match positions"))?;
        let ln = ln_r
            .to_finite_i32()
            .filter(|&k| k >= 0)
            .ok_or_else(|| rt_err("invalid negative 'match.length'"))?;
        pairs.push((st, ln));
    }
    pairs.sort_by_key(|&(st, _)| st);

    let mut out = Vec::with_capacity(pairs.len());
    let mut prev_end = 0_usize;
    for (st, ln) in pairs {
        let bs = index_span_to_byte_span(s, st, ln, use_bytes)
            .ok_or_else(|| rt_err("match position out of bounds for string"))?;
        if bs.start < prev_end {
            return Err(rt_err(
                "need non-overlapping matches for 'invert = TRUE' or replacement",
            ));
        }
        prev_end = bs.end;
        out.push(bs);
    }
    Ok(out)
}

/// Slices `s[start..end]` as UTF-8 (or lossy UTF-8 if `useBytes` cut inside a multi-byte sequence).
///
/// # Arguments
/// * `s` - Source string.
/// * `start` - Start byte offset.
/// * `end` - End byte offset.
///
/// # Returns
/// Extracted `String`.
#[must_use]
fn slice_bytes_safe(s: &str, start: usize, end: usize) -> String {
    s.get(start..end).map_or_else(
        || {
            s.as_bytes()
                .get(start..end)
                .map_or_else(String::new, |b| String::from_utf8_lossy(b).into_owned())
        },
        str::to_owned,
    )
}

/// Evaluates `regmatches(x, m, invert = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted `character` vector (`regexpr` with `invert = FALSE`) or `list` of `character` vectors/matrices.
///
/// # Errors
/// Propagates missing argument, length mismatch, missing `"match.length"`, or overlapping-span errors.
#[allow(clippy::too_many_lines)]
fn eval_regmatches_extract(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let m_val = Vm::arg_by_tag_or_pos(args, "m", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let invert = parse_bool_flag(vm, args, "invert", 2, false)?;

    let chrs = to_chr_vec(x_val)?;
    let m_len = usize::try_from(m_val.r_len_u64()).unwrap_or(0);
    if chrs.len() != m_len {
        return Err(rt_err("'x' and 'm' must have the same length").into());
    }

    // Case 1: Atomic `regexpr` match vector
    let RVal::List(mlb) = m_val else {
        let dec = decode_match_descriptor(m_val, warns)?;
        if !invert {
            let mut extracted = Vec::new();
            for (i, opt_s) in chrs.iter().enumerate() {
                let st_opt = dec.starts.get(i).and_then(|r| r.to_finite_i32());
                let ln_opt = dec.lengths.get(i).and_then(|r| r.to_finite_i32());
                if let (Some(s), Some(st), Some(ln)) = (opt_s, st_opt, ln_opt)
                    && st >= 1
                {
                    let sub = extract_index_span_str(s, st, ln, dec.use_bytes)
                        .ok_or_else(|| rt_err("match position out of bounds for string"))?;
                    extracted.push(Some(sub));
                }
            }
            return Ok(RVal::chr_vec(extracted));
        }

        // `invert = TRUE` on atomic `regexpr` vector returns a `list` of length `length(x)`!
        let mut out_list = Vec::with_capacity(chrs.len());
        for (i, opt_s) in chrs.iter().enumerate() {
            let st_r = dec.starts.get(i).copied().unwrap_or(RInteger::NA);
            let ln_r = dec.lengths.get(i).copied().unwrap_or(RInteger::NA);
            let (Some(s), Some(st), Some(_)) = (opt_s, st_r.to_finite_i32(), ln_r.to_finite_i32())
            else {
                out_list.push(RVal::scalar_chr(None));
                continue;
            };
            if st == -1 {
                out_list.push(RVal::chr_vec(vec![Some(s.clone())]));
            } else {
                let spans = resolve_non_overlapping_spans(
                    s,
                    core::slice::from_ref(&st_r),
                    core::slice::from_ref(&ln_r),
                    dec.use_bytes,
                )?;
                let mut pieces = Vec::with_capacity(spans.len().saturating_add(1));
                let mut cur = 0_usize;
                for sp in spans {
                    pieces.push(Some(slice_bytes_safe(s, cur, sp.start)));
                    cur = sp.end;
                }
                pieces.push(Some(slice_bytes_safe(s, cur, s.len())));
                out_list.push(RVal::chr_vec(pieces));
            }
        }
        return Ok(RVal::list_with_names(out_list, None));
    };

    // Case 2: `List` match object (`gregexpr`, `regexec`, or `gregexec`)
    let mut out_list = Vec::with_capacity(chrs.len());
    for (opt_s, item_m) in chrs.iter().zip(mlb.elems.iter()) {
        let dec = decode_match_descriptor(item_m, warns)?;
        let any_na_m =
            dec.starts.iter().any(|r| r.is_na()) || dec.lengths.iter().any(|r| r.is_na());
        let Some(s) = opt_s.as_ref().filter(|_| !any_na_m) else {
            out_list.push(RVal::scalar_chr(None));
            continue;
        };
        let is_no_match =
            dec.starts.len() == 1 && dec.starts.first().and_then(|r| r.to_finite_i32()) == Some(-1);

        if invert {
            if dec
                .shape_attrs
                .dim
                .as_ref()
                .is_some_and(|d| d.first().copied().unwrap_or(0) > 1)
            {
                return Err(rt_err("need non-overlapping matches for 'invert = TRUE'").into());
            }
            let spans = resolve_non_overlapping_spans(s, &dec.starts, &dec.lengths, dec.use_bytes)?;
            if spans.is_empty() {
                out_list.push(RVal::chr_vec(vec![Some(s.clone())]));
                continue;
            }
            let mut pieces = Vec::with_capacity(spans.len().saturating_add(1));
            let mut cur = 0_usize;
            for sp in spans {
                pieces.push(Some(slice_bytes_safe(s, cur, sp.start)));
                cur = sp.end;
            }
            pieces.push(Some(slice_bytes_safe(s, cur, s.len())));
            out_list.push(RVal::chr_vec(pieces));
        } else {
            if is_no_match {
                out_list.push(RVal::chr_vec(Vec::new()));
                continue;
            }
            let mut subs = Vec::with_capacity(dec.starts.len());
            for (st_r, ln_r) in dec.starts.iter().zip(dec.lengths.iter()) {
                let st = st_r.to_finite_i32().unwrap_or(0);
                let ln = ln_r.to_finite_i32().unwrap_or(0);
                let sub = extract_index_span_str(s, st, ln, dec.use_bytes)
                    .ok_or_else(|| rt_err("match position out of bounds for string"))?;
                subs.push(Some(sub));
            }
            out_list.push(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(subs),
                dec.shape_attrs,
            ))));
        }
    }
    Ok(RVal::list_with_names(out_list, None))
}

/// Splices replacement strings into matched spans (`invert = false`) or non-matched gaps (`invert = true`).
///
/// # Arguments
/// * `s` - Original string.
/// * `spans` - Non-overlapping matched [`ByteSpan`]s.
/// * `replacements` - Replacement `Option<String>` slice.
/// * `invert` - `false` to replace `spans` (`replacements.len() == spans.len()`), `true` to replace gaps (`replacements.len() == spans.len() + 1`).
///
/// # Returns
/// `Ok(Some(updated_string))`, or `Ok(None)` (`NA_character_`) if any used replacement is `NA`.
///
/// # Errors
/// Returns runtime error if `replacements.len()` does not match the required slot count.
fn splice_regmatches_one(
    s: &str,
    spans: &[ByteSpan],
    replacements: &[Option<String>],
    invert: bool,
) -> RookResult<Option<String>> {
    if !invert {
        if spans.is_empty() {
            return Ok(Some(s.to_owned()));
        }
        if replacements.len() != spans.len() {
            return Err(rt_err(
                "replacement values and match positions do not have the same length",
            ));
        }
        let mut out = String::with_capacity(s.len());
        let mut cur = 0_usize;
        for (sp, rep_opt) in spans.iter().zip(replacements.iter()) {
            let Some(rep) = rep_opt else {
                return Ok(None);
            };
            out.push_str(&slice_bytes_safe(s, cur, sp.start));
            out.push_str(rep);
            cur = sp.end;
        }
        out.push_str(&slice_bytes_safe(s, cur, s.len()));
        return Ok(Some(out));
    }

    let needed = spans.len().saturating_add(1);
    if replacements.len() != needed {
        return Err(rt_err(
            "replacement values and non-match gaps do not have the same length",
        ));
    }
    let mut out = String::with_capacity(s.len());
    for (idx, sp) in spans.iter().enumerate() {
        let Some(Some(gap_rep)) = replacements.get(idx) else {
            return Ok(None);
        };
        out.push_str(gap_rep);
        out.push_str(&slice_bytes_safe(s, sp.start, sp.end));
    }
    let Some(Some(last_rep)) = replacements.get(spans.len()) else {
        return Ok(None);
    };
    out.push_str(last_rep);
    Ok(Some(out))
}

/// Evaluates `regmatches<-(x, m, invert = FALSE, value)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Updated `character` [`RVal`].
///
/// # Errors
/// Propagates missing argument, length mismatch, or invalid replacement errors.
#[allow(clippy::too_many_lines)]
fn eval_regmatches_assign(
    vm: &Vm,
    args: Vec<(Option<String>, RVal)>,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let mut x_opt: Option<RVal> = None;
    let mut m_opt: Option<RVal> = None;
    let mut invert_opt: Option<RVal> = None;
    let mut value_opt: Option<RVal> = None;
    let mut unnamed_tail: Vec<RVal> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("x") => x_opt = Some(val),
            Some("m") => m_opt = Some(val),
            Some("invert") => invert_opt = Some(val),
            Some("value") => value_opt = Some(val),
            _ if x_opt.is_none() => x_opt = Some(val),
            _ if m_opt.is_none() => m_opt = Some(val),
            _ => unnamed_tail.push(val),
        }
    }
    match (unnamed_tail.first(), unnamed_tail.get(1)) {
        (Some(inv_v), Some(val_v)) => {
            invert_opt = Some(inv_v.clone());
            value_opt = Some(val_v.clone());
        }
        (Some(only_v), None) => {
            value_opt = Some(only_v.clone());
        }
        _ => {}
    }

    let x_val = x_opt.ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let m_val = m_opt.ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let value_val =
        value_opt.ok_or_else(|| rt_err("argument \"value\" is missing, with no default"))?;
    let invert = invert_opt
        .as_ref()
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let orig_names = x_val.attrs().and_then(|a| a.names.clone());
    let mut chrs = to_chr_vec(&x_val)?;
    let m_len = usize::try_from(m_val.r_len_u64()).unwrap_or(0);
    if chrs.len() != m_len {
        return Err(rt_err("'x' and 'm' must have the same length").into());
    }

    // Atomic `regexpr` match vector with `invert = FALSE`: `value` is a character vector recycled over matched entries!
    if !matches!(m_val, RVal::List(_)) && !invert {
        let dec = decode_match_descriptor(&m_val, warns)?;
        let val_chrs = to_chr_vec(&value_val)?;
        let mut rep_cursor = 0_usize;
        for (i, slot) in chrs.iter_mut().enumerate() {
            let st_r = dec.starts.get(i).copied().unwrap_or(RInteger::NA);
            let ln_r = dec.lengths.get(i).copied().unwrap_or(RInteger::NA);
            if let (Some(s), Some(st)) = (slot.clone(), st_r.to_finite_i32())
                && st >= 1
            {
                if val_chrs.is_empty() {
                    return Err(rt_err("'value' must have positive length").into());
                }
                let spans = resolve_non_overlapping_spans(
                    &s,
                    core::slice::from_ref(&st_r),
                    core::slice::from_ref(&ln_r),
                    dec.use_bytes,
                )?;
                let rep = val_chrs
                    .get(rep_cursor.checked_rem(val_chrs.len()).unwrap_or(0))
                    .cloned()
                    .unwrap_or(None);
                rep_cursor = rep_cursor.saturating_add(1);
                *slot = splice_regmatches_one(&s, &spans, &[rep], false).unwrap_or(None);
            }
        }
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(chrs),
            RAttrs {
                names: orig_names,
                ..RAttrs::default()
            },
        ))));
    }

    // List `m` (`gregexpr`) OR `invert = TRUE`: `value` is coerced to a list of character vectors recycled across `x`!
    let val_items = to_list_elems(&value_val)?;
    if !chrs.is_empty() && val_items.is_empty() {
        return Err(rt_err("'value' must have positive length").into());
    }

    if let RVal::List(mlb) = &m_val {
        for (i, (slot, item_m)) in chrs.iter_mut().zip(mlb.elems.iter()).enumerate() {
            let dec = decode_match_descriptor(item_m, warns)?;
            let any_na_m =
                dec.starts.iter().any(|r| r.is_na()) || dec.lengths.iter().any(|r| r.is_na());
            if any_na_m {
                *slot = None;
                continue;
            }
            let Some(s) = slot.clone() else {
                continue;
            };
            let spans =
                resolve_non_overlapping_spans(&s, &dec.starts, &dec.lengths, dec.use_bytes)?;
            let rep_rval = val_items
                .get(i.checked_rem(val_items.len()).unwrap_or(0))
                .unwrap_or(&RVal::Null);
            let rep_vec = to_chr_vec(rep_rval)?;
            *slot = splice_regmatches_one(&s, &spans, &rep_vec, invert)?;
        }
    } else {
        // Atomic `regexpr` with `invert = TRUE`
        let dec = decode_match_descriptor(&m_val, warns)?;
        for (i, slot) in chrs.iter_mut().enumerate() {
            let st_r = dec.starts.get(i).copied().unwrap_or(RInteger::NA);
            let ln_r = dec.lengths.get(i).copied().unwrap_or(RInteger::NA);
            if st_r.is_na() || ln_r.is_na() {
                *slot = None;
                continue;
            }
            let Some(s) = slot.clone() else {
                continue;
            };
            let spans = resolve_non_overlapping_spans(
                &s,
                core::slice::from_ref(&st_r),
                core::slice::from_ref(&ln_r),
                dec.use_bytes,
            )?;
            let rep_rval = val_items
                .get(i.checked_rem(val_items.len()).unwrap_or(0))
                .unwrap_or(&RVal::Null);
            let rep_vec = to_chr_vec(rep_rval)?;
            *slot = splice_regmatches_one(&s, &spans, &rep_vec, invert)?;
        }
    }

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(chrs),
        RAttrs {
            names: orig_names,
            ..RAttrs::default()
        },
    ))))
}

/// Evaluates `strsplit(x, split, fixed = FALSE, perl = FALSE, useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `list` of split `character` vectors [`RVal`].
///
/// # Errors
/// Propagates non-character `x`/`split` or regex syntax errors.
fn eval_strsplit_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if x_val.typeof_str() != "character" {
        return Err(rt_err("non-character argument").into());
    }
    let split_val = Vm::arg_by_tag_or_pos(args, "split", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err("argument \"split\" is missing, with no default"))?;
    if split_val.typeof_str() != "character" {
        return Err(rt_err("non-character argument").into());
    }

    let fixed = parse_bool_flag(vm, args, "fixed", 2, false)?;
    let perl = parse_bool_flag(vm, args, "perl", 3, false)?;
    let use_bytes = parse_bool_flag(vm, args, "useBytes", 4, false)?;

    let (mode, mode_warn) = RegexEngineMode::from_r_flags(perl, fixed);
    if let Some(w) = mode_warn {
        warns.push(w);
    }
    let flags = RegexMatchFlags::new(false, use_bytes, false);

    let orig_names = x_val.attrs().and_then(|a| a.names.clone());
    let x_chrs = to_chr_vec(x_val).unwrap_or_default();
    let mut split_chrs = to_chr_vec(split_val).unwrap_or_default();
    if split_chrs.is_empty() {
        split_chrs.push(Some(String::new()));
    }

    let mut out_elems = Vec::with_capacity(x_chrs.len());
    for (i, opt_s) in x_chrs.into_iter().enumerate() {
        let Some(s) = opt_s else {
            out_elems.push(RVal::scalar_chr(None));
            continue;
        };
        let sp_opt = split_chrs
            .get(i.checked_rem(split_chrs.len()).unwrap_or(0))
            .cloned()
            .unwrap_or(None);
        let Some(sp) = sp_opt else {
            // `NA_character_` split delimiter leaves `s` unsplit (or `character(0)` if `s == ""`)!
            if s.is_empty() {
                out_elems.push(RVal::chr_vec(Vec::new()));
            } else {
                out_elems.push(RVal::chr_vec(vec![Some(s)]));
            }
            continue;
        };
        let compiled = vm.regex_cache.get_or_compile(&sp, mode, flags)?;
        let pieces: Vec<Option<String>> = compiled.split(&s).into_iter().map(Some).collect();
        out_elems.push(RVal::chr_vec(pieces));
    }

    Ok(RVal::list_with_names(out_elems, orig_names))
}

impl Vm {
    /// Dispatches all Phase 4.1 regular-expression builtins (`grep`, `grepl`, `grepv`, `sub`,
    /// `gsub`, `regexpr`, `gregexpr`, `regexec`, `gregexec`, `regmatches`, `regmatches<-`, `strsplit`).
    ///
    /// # Arguments
    /// * `name` - Regex builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates regex compilation, coercion, and validation errors.
    pub fn eval_regex_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns: Vec<&'static str> = Vec::new();
        let (val, invisible) = match name {
            "grep" | "grepl" | "grepv" => {
                if name == "grepv"
                    && !self
                        .lang_version
                        .supports(rook_core::RLanguageVersion::R4_5)
                {
                    return Err(crate::value::EvalFlow::Error(
                        rook_error::RookError::FeatureRequiresNewerRVersion {
                            feature: "base 'grepv()'",
                            required: rook_core::RLanguageVersion::R4_5,
                            selected: self.lang_version,
                            span: rook_core::Span::point(
                                rook_core::FileId::MIN,
                                rook_core::BytePos::ZERO,
                            ),
                        },
                    ));
                }
                (eval_grep_family(self, name, &args, &mut warns)?, false)
            }
            "sub" | "gsub" => (
                eval_sub_family(self, name == "gsub", &args, &mut warns)?,
                false,
            ),
            "regexpr" | "gregexpr" | "regexec" | "gregexec" => {
                (eval_regexpr_family(self, name, &args, &mut warns)?, false)
            }
            "regmatches" => (eval_regmatches_extract(self, &args, &mut warns)?, false),
            "regmatches<-" => (eval_regmatches_assign(self, args, &mut warns)?, true),
            _ => (eval_strsplit_builtin(self, &args, &mut warns)?, false),
        };
        self.flush_warnings(warns, env_id)?;
        if invisible {
            Ok(EvalOutput::invis(val))
        } else {
            Ok(EvalOutput::vis(val))
        }
    }
}
