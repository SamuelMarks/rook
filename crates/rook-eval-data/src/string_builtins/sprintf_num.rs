// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vectorized C99 `sprintf`, `formatC`, and `prettyNum` number/string formatting builtins.

use super::{clone_shape_and_names_attrs, opt_bool_arg, opt_str_arg, require_chr_vecbox};
use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::CompactSeqDesc;
use rook_rt_text::{
    NumericMarkSpec, SprintfAlign, SprintfConversion, SprintfPadMode, SprintfParamSource,
    SprintfSignStyle, SprintfToken, apply_sprintf_padding, decorate_numeric_marks,
    format_c99_general_unsigned, format_c99_scientific_unsigned, format_ieee_hex_float_unsigned,
    parse_sprintf_template,
};
use std::rc::Rc;

/// Padding and alternate-form flags for `formatC()`.
#[derive(Clone, Copy)]
struct FormatCPadFlags {
    /// Left-justify output within `width_usize`.
    left_align: bool,
    /// Alternate `#` form (retain trailing decimal point).
    alt_hash: bool,
    /// Zero-pad numeric fields on the left.
    zero_pad: bool,
}

/// Parsed style options controlling `formatC()` integer and floating-point formatting.
struct FormatCStyle {
    /// Decimal digits or significant figures (`digits`).
    digits_opt: Option<i32>,
    /// Target field width (`0` when omitted).
    width_usize: usize,
    /// Effective conversion specifier (`"s"`, `"d"`, `"f"`, `"e"`, `"E"`, `"g"`, `"G"`).
    eff_fmt: String,
    /// Padding and alternate-form flags (`-`, `#`, `0`).
    pad: FormatCPadFlags,
    /// Prefix positive numbers with `'+'`.
    always_plus: bool,
    /// Prefix positive numbers with `' '`.
    space_pos: bool,
    /// Thousands separator string.
    big_mark: String,
    /// Thousands grouping interval.
    big_interval: usize,
    /// Fractional grouping separator string.
    small_mark: String,
    /// Fractional grouping interval.
    small_interval: usize,
    /// Output decimal separator string.
    decimal_mark: String,
    /// Optional replacement string for exact `0`.
    zero_print: Option<String>,
    /// Strip trailing fractional zeros when `true`.
    drop0: bool,
}

/// Evaluates `formatC(x, digits, width, format, flag, mode, big.mark, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Character [`EvalOutput`] preserving `names`, `dim`, and `dimnames`.
///
/// # Errors
/// Propagates invalid flag or coercion errors.
pub(super) fn eval_format_c(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let style = parse_format_c_style(vm, x, args, env_id, &mut warns)?;
    let attrs = clone_shape_and_names_attrs(x);

    let out: Vec<Option<String>> = if style.eff_fmt == "s" {
        to_chr_vec(x)?
            .into_iter()
            .map(|opt| {
                opt.map(|s| {
                    apply_sprintf_padding(
                        "",
                        "",
                        &s,
                        style.width_usize,
                        SprintfPadMode::from_align(style.pad.left_align),
                    )
                })
            })
            .collect()
    } else if style.eff_fmt == "d" {
        let ints = to_int_vec(x, &mut warns)?;
        ints.into_iter()
            .map(|ri| Some(format_c_int_elem(ri, &style)))
            .collect()
    } else {
        let prec = usize::try_from(style.digits_opt.unwrap_or(4).max(0)).unwrap_or(4);
        let dbls = to_dbl_vec(x, &mut warns)?;
        dbls.into_iter()
            .map(|rd| Some(format_c_dbl_elem(rd, prec, &style)))
            .collect()
    };

    vm.flush_warnings(warns, env_id)?;
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        attrs,
    )))))
}

/// Parses all `formatC()` formatting flags and mark options into a [`FormatCStyle`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Primary input [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active environment id.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Parsed [`FormatCStyle`].
///
/// # Errors
/// Propagates invalid integer/string/boolean option errors.
fn parse_format_c_style(
    vm: &mut Vm,
    x: &RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<FormatCStyle> {
    let digits_opt = Vm::arg_by_tag_or_pos(args, "digits", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(|v| to_int_vec(v, warns))
        .transpose()?
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()));
    let width_opt = Vm::arg_by_tag_or_pos(args, "width", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(|v| to_int_vec(v, warns))
        .transpose()?
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()));
    let fmt_arg = Vm::arg_by_tag_or_pos(args, "format", 3)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let flag = opt_str_arg(args, "flag", 4, "")?;
    let mode_arg = Vm::arg_by_tag_or_pos(args, "mode", 5)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let big_mark = opt_str_arg(args, "big.mark", 6, "")?;
    let big_interval = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "big.interval", 7), env_id)?
        .unwrap_or(3);
    let small_mark = opt_str_arg(args, "small.mark", 8, "")?;
    let small_interval = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "small.interval", 9), env_id)?
        .unwrap_or(5);
    let decimal_mark = opt_str_arg(args, "decimal.mark", 10, ".")?;
    let _preserve_w = opt_str_arg(args, "preserve.width", 11, "individual")?;
    let zero_print = Vm::arg_by_tag_or_pos(args, "zero.print", 12)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let _replace_zero = opt_bool_arg(vm, args, "replace.zero", 13, true)?;
    let drop0 = opt_bool_arg(vm, args, "drop0trailing", 14, false)?;

    let mut left_align = flag.contains('-');
    let width_usize = width_opt.map_or(0_usize, |w| {
        if w < 0 {
            left_align = true;
        }
        usize::try_from(w.unsigned_abs()).unwrap_or(0)
    });
    let eff_mode = mode_arg.as_deref().unwrap_or_else(|| x.typeof_str());
    let eff_fmt = fmt_arg.unwrap_or_else(|| {
        match eff_mode {
            "integer" | "logical" => "d",
            "character" => "s",
            _ => "g",
        }
        .to_owned()
    });

    Ok(FormatCStyle {
        digits_opt,
        width_usize,
        eff_fmt,
        pad: FormatCPadFlags {
            left_align,
            alt_hash: flag.contains('#'),
            zero_pad: flag.contains('0') && !left_align,
        },
        always_plus: flag.contains('+'),
        space_pos: flag.contains(' '),
        big_mark,
        big_interval,
        small_mark,
        small_interval,
        decimal_mark,
        zero_print,
        drop0,
    })
}

/// Formats a single [`RInteger`] under `"d"` mode for `formatC()`.
///
/// # Arguments
/// * `ri` - Input [`RInteger`].
/// * `st` - [`FormatCStyle`].
///
/// # Returns
/// Formatted string.
#[must_use]
fn format_c_int_elem(ri: RInteger, st: &FormatCStyle) -> String {
    let Some(v) = ri.to_finite_i32() else {
        return apply_sprintf_padding(
            "",
            "",
            "NA",
            st.width_usize.max(2),
            SprintfPadMode::from_align(st.pad.left_align),
        );
    };
    if v == 0
        && let Some(ref zp) = st.zero_print
    {
        return apply_sprintf_padding(
            "",
            "",
            zp,
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        );
    }
    let sign = if v < 0 {
        "-"
    } else if st.always_plus {
        "+"
    } else if st.space_pos {
        " "
    } else {
        ""
    };
    let body = v.unsigned_abs().to_string();
    if st.big_mark.is_empty() {
        apply_sprintf_padding(
            sign,
            "",
            &body,
            st.width_usize,
            SprintfPadMode::from_numeric_flags(st.pad.left_align, st.pad.zero_pad),
        )
    } else {
        let marked = decorate_numeric_marks(
            &format!("{sign}{body}"),
            &NumericMarkSpec {
                big_mark: &st.big_mark,
                big_interval: st.big_interval,
                small_mark: &st.small_mark,
                small_interval: st.small_interval,
                decimal_mark: &st.decimal_mark,
                input_decimal_mark: ".",
                drop0trailing: st.drop0,
            },
        );
        apply_sprintf_padding(
            "",
            "",
            &marked,
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        )
    }
}

/// Formats a single [`RDouble`] under `"f"`, `"e"`, `"E"`, `"g"`, or `"G"` mode for `formatC()`.
///
/// # Arguments
/// * `rd` - Input [`RDouble`].
/// * `prec` - Precision digits.
/// * `st` - [`FormatCStyle`].
///
/// # Returns
/// Formatted string.
#[must_use]
fn format_c_dbl_elem(rd: RDouble, prec: usize, st: &FormatCStyle) -> String {
    if rd.is_na_real() {
        return apply_sprintf_padding(
            "",
            "",
            "NA",
            st.width_usize.max(2),
            SprintfPadMode::from_align(st.pad.left_align),
        );
    }
    if rd.is_nan_not_na() {
        return apply_sprintf_padding(
            "",
            "",
            "NaN",
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        );
    }
    let fv = rd.to_f64();
    if fv.is_infinite() {
        let inf_s = if fv.is_sign_negative() { "-Inf" } else { "Inf" };
        return apply_sprintf_padding(
            "",
            "",
            inf_s,
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        );
    }
    if fv == 0.0
        && let Some(ref zp) = st.zero_print
    {
        return apply_sprintf_padding(
            "",
            "",
            zp,
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        );
    }
    let sign = if fv.is_sign_negative() && fv != 0.0 {
        "-"
    } else if st.always_plus {
        "+"
    } else if st.space_pos {
        " "
    } else {
        ""
    };
    let abs_v = fv.abs();
    let body = match st.eff_fmt.as_str() {
        "f" => {
            let mut s = format!("{abs_v:.prec$}");
            if prec == 0 && st.pad.alt_hash {
                s.push('.');
            }
            s
        }
        "e" | "E" => {
            format_c99_scientific_unsigned(abs_v, prec, st.eff_fmt == "E", st.pad.alt_hash, false)
        }
        _ => format_c99_general_unsigned(abs_v, prec.max(1), st.eff_fmt == "G", st.pad.alt_hash),
    };
    let decorated = decorate_numeric_marks(
        &format!("{sign}{body}"),
        &NumericMarkSpec {
            big_mark: &st.big_mark,
            big_interval: st.big_interval,
            small_mark: &st.small_mark,
            small_interval: st.small_interval,
            decimal_mark: &st.decimal_mark,
            input_decimal_mark: ".",
            drop0trailing: st.drop0,
        },
    );
    if st.pad.zero_pad && st.big_mark.is_empty() {
        let rest = decorated.strip_prefix(sign).unwrap_or(&decorated);
        apply_sprintf_padding(
            sign,
            "",
            rest,
            st.width_usize,
            SprintfPadMode::from_numeric_flags(st.pad.left_align, true),
        )
    } else {
        apply_sprintf_padding(
            "",
            "",
            &decorated,
            st.width_usize,
            SprintfPadMode::from_align(st.pad.left_align),
        )
    }
}

/// Evaluates vectorized multi-argument `sprintf(fmt, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[fmt, ...]` arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Vectorized character [`EvalOutput`].
///
/// # Errors
/// Returns runtime error on malformed format strings, missing `%n$` arguments, or uncoercible types.
pub(super) fn eval_sprintf_vectorized(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let fmt_val = Vm::arg_by_tag_or_pos(args, "fmt", 0)
        .ok_or_else(|| rt_err("argument \"fmt\" is missing, with no default"))?;
    let (_, fmt_vec) = require_chr_vecbox(fmt_val, "'fmt' is not a character vector")?;
    let has_named_fmt = args.iter().any(|(t, _)| t.as_deref() == Some("fmt"));
    let val_args: Vec<&RVal> = args
        .iter()
        .enumerate()
        .filter_map(|(i, (t, v))| {
            let is_fmt = if has_named_fmt {
                t.as_deref() == Some("fmt")
            } else {
                i == 0
            };
            (!is_fmt).then_some(v)
        })
        .collect();

    if fmt_vec.is_empty() || val_args.iter().any(|av| av.r_len_u64() == 0) {
        return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
    }

    let mut parsed_templates: Vec<Option<Vec<SprintfToken>>> = Vec::with_capacity(fmt_vec.len());
    for opt_f in fmt_vec {
        match opt_f {
            Some(f) => parsed_templates.push(Some(parse_sprintf_template(f)?)),
            None => parsed_templates.push(None),
        }
    }

    let mut max_len = fmt_vec.len();
    for av in &val_args {
        let n = usize::try_from(av.r_len_u64())
            .ok()
            .filter(|&len| {
                u64::try_from(len).unwrap_or(u64::MAX) <= CompactSeqDesc::MAX_MATERIALIZE_LEN
            })
            .ok_or_else(|| rt_err("vector too long in sprintf"))?;
        if n > max_len {
            max_len = n;
        }
    }

    let mut warns = Vec::new();
    let mut out = Vec::with_capacity(max_len);
    for row in 0..max_len {
        let tpl_idx = row.checked_rem(parsed_templates.len()).unwrap_or(0);
        let Some(Some(tokens)) = parsed_templates.get(tpl_idx) else {
            out.push(None);
            continue;
        };
        let mut rendered = String::new();
        let mut seq_cursor = 0_usize;
        for tok in tokens {
            match tok {
                SprintfToken::Literal(lit) => rendered.push_str(lit),
                SprintfToken::Conversion(conv) => {
                    let piece = render_one_sprintf_conversion(
                        *conv,
                        &val_args,
                        row,
                        &mut seq_cursor,
                        &mut warns,
                    )?;
                    rendered.push_str(&piece);
                }
            }
        }
        out.push(Some(rendered));
    }

    vm.flush_warnings(warns, env_id)?;
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}

/// Resolved field geometry and padding flags for a single [`SprintfConversion`] instance.
#[derive(Clone, Copy)]
struct ResolvedSprintfPad {
    /// Target field width.
    width_usize: usize,
    /// Optional precision digits or character limit.
    prec_opt: Option<usize>,
    /// Left-align flag.
    left_align: bool,
    /// Zero-pad flag.
    zero_pad: bool,
    /// Positive number sign prefix (`""`, `"+"`, or `" "`).
    pos_sign: &'static str,
}

/// Formats one [`SprintfConversion`] directive at vector index `row`.
///
/// # Arguments
/// * `conv` - Parsed [`SprintfConversion`].
/// * `val_args` - Slice of variadic `...` [`RVal`] references.
/// * `row` - 0-based output row index.
/// * `seq_cursor` - Mutable 0-based sequential argument cursor.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Formatted conversion field string.
///
/// # Errors
/// Returns runtime error if too few arguments were supplied or coercion fails.
fn render_one_sprintf_conversion(
    conv: SprintfConversion,
    val_args: &[&RVal],
    row: usize,
    seq_cursor: &mut usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<String> {
    let mut fetch_arg = |explicit_1based: Option<usize>| -> RookResult<&RVal> {
        let idx0 = explicit_1based.map_or_else(
            || {
                let cur = *seq_cursor;
                *seq_cursor = seq_cursor.saturating_add(1);
                cur
            },
            |pos1| pos1.saturating_sub(1),
        );
        val_args
            .get(idx0)
            .copied()
            .ok_or_else(|| rt_err("too few arguments in sprintf"))
    };

    let mut align = conv.align;
    let width_usize: usize = match conv.width {
        SprintfParamSource::Omitted => 0,
        SprintfParamSource::Fixed(w) => w,
        SprintfParamSource::DynamicArg(pos_opt) => {
            let w_vec = to_int_vec(fetch_arg(pos_opt)?, warns)?;
            let wi = w_vec
                .get(row.checked_rem(w_vec.len()).unwrap_or(0))
                .and_then(|x| x.to_finite_i32())
                .ok_or_else(|| rt_err("invalid '*' width argument in sprintf"))?;
            if wi < 0 {
                align = SprintfAlign::Left;
            }
            usize::try_from(wi.unsigned_abs()).unwrap_or(0)
        }
    };

    let prec_opt: Option<usize> = match conv.precision {
        SprintfParamSource::Omitted => None,
        SprintfParamSource::Fixed(p) => Some(p),
        SprintfParamSource::DynamicArg(pos_opt) => {
            let p_vec = to_int_vec(fetch_arg(pos_opt)?, warns)?;
            let pi = p_vec
                .get(row.checked_rem(p_vec.len()).unwrap_or(0))
                .and_then(|x| x.to_finite_i32())
                .ok_or_else(|| rt_err("invalid '.*' precision argument in sprintf"))?;
            usize::try_from(pi).ok()
        }
    };

    let val_rval = fetch_arg(conv.value_arg_1based)?;
    let pad = ResolvedSprintfPad {
        width_usize,
        prec_opt,
        left_align: align == SprintfAlign::Left,
        zero_pad: align == SprintfAlign::RightZero,
        pos_sign: match conv.sign_style {
            SprintfSignStyle::NegativeOnly => "",
            SprintfSignStyle::AlwaysPlus => "+",
            SprintfSignStyle::SpacePositive => " ",
        },
    };

    match conv.spec {
        's' => render_sprintf_str_conv(val_rval, row, pad),
        'd' | 'i' | 'o' | 'x' | 'X' => render_sprintf_int_conv(conv, val_rval, row, pad, warns),
        _ => render_sprintf_float_conv(conv, val_rval, row, pad, warns),
    }
}

/// Renders a `%s` string conversion for `sprintf()`.
///
/// # Arguments
/// * `val_rval` - Source [`RVal`].
/// * `row` - 0-based recycled element index.
/// * `pad` - [`ResolvedSprintfPad`].
///
/// # Returns
/// Padded string field.
///
/// # Errors
/// Propagates character coercion errors.
fn render_sprintf_str_conv(
    val_rval: &RVal,
    row: usize,
    pad: ResolvedSprintfPad,
) -> RookResult<String> {
    let chrs = to_chr_vec(val_rval)?;
    let raw_s = chrs
        .get(row.checked_rem(chrs.len()).unwrap_or(0))
        .and_then(Option::as_deref)
        .unwrap_or("NA");
    let body: String = pad.prec_opt.map_or_else(
        || raw_s.to_owned(),
        |max_c| raw_s.chars().take(max_c).collect(),
    );
    Ok(apply_sprintf_padding(
        "",
        "",
        &body,
        pad.width_usize,
        SprintfPadMode::from_align(pad.left_align),
    ))
}

/// Renders an integer (`%d`, `%i`, `%o`, `%x`, `%X`) conversion for `sprintf()`.
///
/// # Arguments
/// * `conv` - [`SprintfConversion`].
/// * `val_rval` - Source [`RVal`].
/// * `row` - 0-based recycled element index.
/// * `pad` - [`ResolvedSprintfPad`].
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Padded integer field.
///
/// # Errors
/// Propagates integer coercion errors.
fn render_sprintf_int_conv(
    conv: SprintfConversion,
    val_rval: &RVal,
    row: usize,
    pad: ResolvedSprintfPad,
    warns: &mut Vec<&'static str>,
) -> RookResult<String> {
    let ints = to_int_vec(val_rval, warns)?;
    let ri = ints
        .get(row.checked_rem(ints.len()).unwrap_or(0))
        .copied()
        .unwrap_or(RInteger::NA);
    let Some(iv) = ri.to_finite_i32() else {
        return Ok(apply_sprintf_padding(
            "",
            "",
            "NA",
            pad.width_usize,
            SprintfPadMode::from_align(pad.left_align),
        ));
    };
    let (sign_str, radix_pref, mut digits) = match conv.spec {
        'd' | 'i' => {
            let sgn = if iv < 0 { "-" } else { pad.pos_sign };
            (sgn, "", iv.unsigned_abs().to_string())
        }
        'o' => {
            let u = u32::from_ne_bytes(iv.to_ne_bytes());
            let pref = if conv.alt_hash && u != 0 { "0" } else { "" };
            ("", pref, format!("{u:o}"))
        }
        'x' => {
            let u = u32::from_ne_bytes(iv.to_ne_bytes());
            let pref = if conv.alt_hash && u != 0 { "0x" } else { "" };
            ("", pref, format!("{u:x}"))
        }
        _ => {
            let u = u32::from_ne_bytes(iv.to_ne_bytes());
            let pref = if conv.alt_hash && u != 0 { "0X" } else { "" };
            ("", pref, format!("{u:X}"))
        }
    };
    if let Some(min_d) = pad.prec_opt {
        if min_d == 0 && digits == "0" {
            digits.clear();
        } else if digits.len() < min_d {
            digits = format!("{}{digits}", "0".repeat(min_d.saturating_sub(digits.len())));
        }
    }
    Ok(apply_sprintf_padding(
        sign_str,
        radix_pref,
        &digits,
        pad.width_usize,
        SprintfPadMode::from_numeric_flags(pad.left_align, pad.zero_pad && pad.prec_opt.is_none()),
    ))
}

/// Formats a finite unsigned magnitude `abs_v` for `%a`/`%A`/`%e`/`%E`/`%f`/`%F`/`%g`/`%G`.
///
/// # Arguments
/// * `conv` - Parsed [`SprintfConversion`].
/// * `abs_v` - Non-negative finite magnitude.
/// * `sign_str` - Prefix sign (`"-"`, `"+"`, `" "`, or `""`).
/// * `pad` - [`ResolvedSprintfPad`].
///
/// # Returns
/// Padded formatted numeric string.
#[must_use]
fn format_finite_sprintf_float(
    conv: SprintfConversion,
    abs_v: f64,
    sign_str: &str,
    pad: ResolvedSprintfPad,
) -> String {
    if matches!(conv.spec, 'a' | 'A') {
        let upper = conv.spec == 'A';
        let full = format_ieee_hex_float_unsigned(abs_v, pad.prec_opt, upper, conv.alt_hash);
        let ox = if upper { "0X" } else { "0x" };
        let body = full.strip_prefix(ox).unwrap_or(&full);
        return apply_sprintf_padding(
            sign_str,
            ox,
            body,
            pad.width_usize,
            SprintfPadMode::from_numeric_flags(pad.left_align, pad.zero_pad),
        );
    }
    let body = match conv.spec {
        'e' | 'E' => format_c99_scientific_unsigned(
            abs_v,
            pad.prec_opt.unwrap_or(6),
            conv.spec == 'E',
            conv.alt_hash,
            false,
        ),
        'g' | 'G' => format_c99_general_unsigned(
            abs_v,
            pad.prec_opt.unwrap_or(6).max(1),
            conv.spec == 'G',
            conv.alt_hash,
        ),
        _ => {
            let prec = pad.prec_opt.unwrap_or(6);
            let mut s = format!("{abs_v:.prec$}");
            if prec == 0 && conv.alt_hash {
                s.push('.');
            }
            s
        }
    };
    apply_sprintf_padding(
        sign_str,
        "",
        &body,
        pad.width_usize,
        SprintfPadMode::from_numeric_flags(pad.left_align, pad.zero_pad),
    )
}

/// Renders one `%f`, `%F`, `%e`, `%E`, `%g`, `%G`, `%a`, or `%A` conversion field.
///
/// # Arguments
/// * `conv` - Parsed [`SprintfConversion`].
/// * `val_rval` - Value argument [`RVal`].
/// * `row` - Output element index.
/// * `pad` - [`ResolvedSprintfPad`].
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Padded floating-point field.
///
/// # Errors
/// Propagates double coercion errors.
fn render_sprintf_float_conv(
    conv: SprintfConversion,
    val_rval: &RVal,
    row: usize,
    pad: ResolvedSprintfPad,
    warns: &mut Vec<&'static str>,
) -> RookResult<String> {
    let dbls = to_dbl_vec(val_rval, warns)?;
    let rd = dbls
        .get(row.checked_rem(dbls.len()).unwrap_or(0))
        .copied()
        .unwrap_or(RDouble::NA);
    if rd.is_na_real() {
        return Ok(apply_sprintf_padding(
            "",
            "",
            "NA",
            pad.width_usize,
            SprintfPadMode::from_align(pad.left_align),
        ));
    }
    if rd.is_nan_not_na() {
        return Ok(apply_sprintf_padding(
            "",
            "",
            "NaN",
            pad.width_usize,
            SprintfPadMode::from_align(pad.left_align),
        ));
    }
    let fv = rd.to_f64();
    let sign_str = if fv.is_sign_negative() {
        "-"
    } else {
        pad.pos_sign
    };
    if fv.is_infinite() {
        return Ok(apply_sprintf_padding(
            sign_str,
            "",
            "Inf",
            pad.width_usize,
            SprintfPadMode::from_align(pad.left_align),
        ));
    }
    Ok(format_finite_sprintf_float(conv, fv.abs(), sign_str, pad))
}
