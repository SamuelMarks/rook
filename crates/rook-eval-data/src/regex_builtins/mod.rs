// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 regular-expression builtins backed by [`rook_rt_text::regex_engine`].
//!
//! Implements `grep`, `grepl`, R 4.5-4.6 `grepv`, `sub`, `gsub`, `regexpr`, `gregexpr`,
//! `regexec`, `gregexec`, `regmatches`, `regmatches<-`, and multi-engine `strsplit`.

/// Match-descriptor extraction (`regexpr`, `gregexpr`, `regexec`, `gregexec`).
///
pub mod exec;
/// Substring extraction and splicing against match descriptors (`regmatches`, `regmatches<-`).
///
mod regmatches;

use self::exec::eval_regexpr_family;
use self::regmatches::{eval_regmatches_assign, eval_regmatches_extract};
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_text::{
    CompiledPattern, IndexSpan, RegexEngineMode, RegexMatch, RegexMatchFlags,
    byte_span_to_index_span,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Regex engine selection flags (`perl` vs `fixed`).
#[derive(Debug, Clone, Copy)]
pub(super) struct RegexEngineFlags {
    /// Use Perl-compatible regular expression engine (`perl`).
    pub(super) perl: bool,
    /// Literal byte/character substring matching (`fixed`).
    pub(super) fixed: bool,
}

/// Bundled boolean flags controlling R regular-expression compilation and matching.
#[derive(Debug, Clone, Copy)]
pub(super) struct RegexFlagOpts {
    /// Engine selection flags (`perl`, `fixed`).
    pub(super) engine: RegexEngineFlags,
    /// Case-insensitive matching (`ignore.case`).
    pub(super) ignore_case: bool,
    /// Match byte-by-byte instead of UTF-8 codepoints (`useBytes`).
    pub(super) use_bytes: bool,
    /// Invert match predicate (`invert`).
    pub(super) invert: bool,
}

/// Returns `true` when `name` is a regular-expression builtin handled by [`eval_regex_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin symbol name.
///
/// # Returns
/// `true` for `grep*`, `*sub`, `*regexpr`, `*regexec`, `regmatches*`, and `strsplit`.
#[must_use]
pub fn is_regex_builtin(name: &str) -> bool {
    matches!(
        name,
        "grep"
            | "grepl"
            | "grepv"
            | "sub"
            | "gsub"
            | "regexpr"
            | "gregexpr"
            | "regexec"
            | "gregexec"
            | "regmatches"
            | "regmatches<-"
            | "strsplit"
    )
}

/// Dispatches all regular-expression builtins (`grep*`, `*sub`, `*regexpr`, `*regexec`, `regmatches*`, `strsplit`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Regex builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates regex compilation, version-gate, coercion, and validation errors.
pub fn eval_regex_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let mut warns: Vec<&'static str> = Vec::new();
    let (val, invisible) = match name {
        "grep" | "grepl" | "grepv" => {
            if name == "grepv" && !vm.lang_version.supports(rook_core::RLanguageVersion::R4_5) {
                return Err(EvalFlow::Error(
                    rook_error::RookError::FeatureRequiresNewerRVersion {
                        feature: "base 'grepv()'",
                        required: rook_core::RLanguageVersion::R4_5,
                        selected: vm.lang_version,
                        span: rook_core::Span::point(
                            rook_core::FileId::MIN,
                            rook_core::BytePos::ZERO,
                        ),
                    },
                ));
            }
            (eval_grep_family(vm, name, &args, &mut warns)?, false)
        }
        "sub" | "gsub" => (
            eval_sub_family(vm, name == "gsub", &args, &mut warns)?,
            false,
        ),
        "regexpr" | "gregexpr" | "regexec" | "gregexec" => {
            (eval_regexpr_family(vm, name, &args, &mut warns)?, false)
        }
        "regmatches" => (eval_regmatches_extract(vm, &args, &mut warns)?, false),
        "regmatches<-" => (eval_regmatches_assign(vm, args, &mut warns)?, true),
        _ => (eval_strsplit_builtin(vm, &args, &mut warns)?, false),
    };
    vm.flush_warnings(warns, env_id)?;
    if invisible {
        Ok(EvalOutput::invis(val))
    } else {
        Ok(EvalOutput::vis(val))
    }
}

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
pub(super) fn parse_bool_flag(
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

/// Extracts a required scalar character argument (`pattern` or `replacement`) with R 4.6 truncation warnings.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Formal parameter name (`"pattern"` or `"replacement"`).
/// * `pos` - 0-based positional fallback index.
/// * `len_warn` - Static warning message emitted when `length > 1`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(Some(String))` for a non-`NA` scalar string, or `Ok(None)` for `NA_character_`.
///
/// # Errors
/// Returns runtime error if the argument is missing, uncoercible, or has length `0`.
pub(super) fn extract_scalar_pattern_arg(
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

/// Resolves R regex flags with R 4.6 precedence warnings and compiles `pattern` via `vm.regex_cache`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pattern` - Non-`NA` pattern string.
/// * `opts` - Bundled [`RegexFlagOpts`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Cached [`Rc<CompiledPattern>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::RegexPatternInvalid`] on syntax errors.
pub(super) fn compile_cached_r_pattern(
    vm: &mut Vm,
    pattern: &str,
    opts: RegexFlagOpts,
    warns: &mut Vec<&'static str>,
) -> RookResult<Rc<CompiledPattern>> {
    let (mode, mode_warn) = RegexEngineMode::from_r_flags(opts.engine.perl, opts.engine.fixed);
    if let Some(w) = mode_warn {
        warns.push(w);
    }
    let eff_ignore_case = if opts.engine.fixed && opts.ignore_case {
        warns.push("argument 'ignore.case = TRUE' will be ignored");
        false
    } else {
        opts.ignore_case
    };
    let flags = RegexMatchFlags::new(eff_ignore_case, opts.use_bytes, opts.invert);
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
/// Logical (`grepl`), 1-based integer (`grep`), or character (`grepv` / `value = TRUE`) [`RVal`].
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
        return Ok(build_na_grep_output(name, value_mode, chrs.len()));
    };

    let compiled = compile_cached_r_pattern(
        vm,
        &pat,
        RegexFlagOpts {
            engine: RegexEngineFlags { perl, fixed },
            ignore_case,
            use_bytes,
            invert,
        },
        warns,
    )?;
    Ok(collect_grep_matches(
        name,
        value_mode,
        invert,
        &compiled,
        chrs,
        orig_names.as_deref(),
    ))
}

/// Builds the `NA`-filled output vector when `grep*` receives `pattern = NA_character_`.
///
/// # Arguments
/// * `name` - `"grep"`, `"grepl"`, or `"grepv"`.
/// * `value_mode` - Whether character values are returned instead of indices.
/// * `n` - Input character vector length.
///
/// # Returns
/// `NA`-filled logical, character, or integer [`RVal`].
#[must_use]
fn build_na_grep_output(name: &str, value_mode: bool, n: usize) -> RVal {
    if name == "grepl" {
        RVal::lgl_vec(vec![RLogical::Na; n])
    } else if value_mode {
        RVal::chr_vec(vec![None; n])
    } else {
        RVal::int_vec(vec![RInteger::NA; n])
    }
}

/// Filters or tests `chrs` against `compiled` for `grep`, `grepl`, and `grepv`.
///
/// # Arguments
/// * `name` - `"grep"`, `"grepl"`, or `"grepv"`.
/// * `value_mode` - Return matched elements instead of 1-based positions when `true`.
/// * `invert` - Invert match sense when `true`.
/// * `compiled` - Compiled [`CompiledPattern`].
/// * `chrs` - Coerced character elements.
/// * `orig_names` - Optional input `names` preserved in `value = TRUE` mode.
///
/// # Returns
/// Result [`RVal`].
#[must_use]
fn collect_grep_matches(
    name: &str,
    value_mode: bool,
    invert: bool,
    compiled: &CompiledPattern,
    chrs: Vec<Option<String>>,
    orig_names: Option<&[Option<String>]>,
) -> RVal {
    if name == "grepl" {
        let out = chrs
            .into_iter()
            .map(|opt| RLogical::from_bool(opt.is_some_and(|s| compiled.is_match(&s))))
            .collect();
        return RVal::lgl_vec(out);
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
        return RVal::int_vec(hits);
    }

    let mut kept_vals = Vec::new();
    let mut kept_names: Option<Vec<Option<String>>> = orig_names.map(|_| Vec::new());
    for (i, opt) in chrs.into_iter().enumerate() {
        let raw_hit = opt.as_deref().is_some_and(|s| compiled.is_match(s));
        if raw_hit != invert {
            kept_vals.push(opt);
            if let (Some(dst), Some(src)) = (&mut kept_names, orig_names) {
                dst.push(src.get(i).cloned().flatten());
            }
        }
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(kept_vals),
        RAttrs {
            names: kept_names,
            ..RAttrs::default()
        },
    )))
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
    let opts = RegexFlagOpts {
        ignore_case: parse_bool_flag(vm, args, "ignore.case", 3, false)?,
        engine: RegexEngineFlags {
            perl: parse_bool_flag(vm, args, "perl", 4, false)?,
            fixed: parse_bool_flag(vm, args, "fixed", 5, false)?,
        },
        use_bytes: parse_bool_flag(vm, args, "useBytes", 6, false)?,
        invert: false,
    };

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

    let compiled = compile_cached_r_pattern(vm, &pat, opts, warns)?;
    let out: Vec<Option<String>> = chrs
        .into_iter()
        .map(|opt| {
            let s = opt?;
            match &rep_opt {
                None => (!compiled.is_match(&s)).then_some(s),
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

/// Per-row capture state used to populate PCRE `"capture.start"` / `"capture.length"` matrices.
pub(super) enum CaptureRowState {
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

/// Optional PCRE capture-matrix metadata attached to `regexpr` and `gregexpr` outputs.
pub(super) struct CaptureMatrixAttrs {
    /// `rows x K` integer matrix of 1-based capture starts.
    pub(super) start_mat: RVal,
    /// `rows x K` integer matrix of capture lengths.
    pub(super) length_mat: RVal,
    /// `character(K)` vector of capture group names (`""` for unnamed groups).
    pub(super) names_vec: RVal,
}

/// Builds `(capture.start, capture.length, capture.names)` attributes across `cap_names` groups.
///
/// # Arguments
/// * `row_spans` - Per-row [`CaptureRowState`] outcomes.
/// * `cap_names` - Capture group names slice of length `K`.
///
/// # Returns
/// [`CaptureMatrixAttrs`].
#[must_use]
pub(super) fn build_capture_matrix_attrs(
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

/// Constructs an `integer` match descriptor [`RVal`] carrying `"match.length"` and capture metadata.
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
pub(super) fn build_match_descriptor_rval(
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

/// Converts capture group byte spans of `m` into R 1-based [`IndexSpan`]s.
///
/// # Arguments
/// * `haystack` - Matched string.
/// * `m` - [`RegexMatch`].
/// * `use_bytes` - Byte-coordinate flag.
///
/// # Returns
/// `Vec<IndexSpan>` of length `m.captures.len()`.
#[must_use]
pub(super) fn match_captures_to_index_spans(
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
