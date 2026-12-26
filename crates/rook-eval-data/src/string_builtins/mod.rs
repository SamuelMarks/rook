// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 string manipulation, character encoding, `iconv`, locale, and `sprintf` builtins.
//!
//! Implements character widths (`nchar`, `nzchar`), prefix/suffix and translation (`startsWith`,
//! `endsWith`, `chartr`, `strrep`, `strtrim`, `strwrap`, `abbreviate`), approximate matching
//! (`agrep`, `agrepl`, `adist`), C99 formatting (`sprintf`, `formatC`, `prettyNum`, `strtoi`),
//! and multi-encoding / locale primitives (`Encoding*`, `enc2*`, `valid*`, `iconv*`, `Sys.*locale`).

/// Character width, prefix/suffix, translation, wrapping, abbreviation, and `agrep`/`agrepl` builtins.
///
pub mod case_substr;
/// Character encoding tags, `iconv`, `utf8ToInt`/`intToUtf8`, `rawToChar`, locale, `strtoi`, and `adist`.
///
pub mod encoding_sprintf;
/// Vectorized `sprintf`, `formatC`, and `prettyNum` number/string formatting builtins.
///
mod sprintf_num;

pub use rook_eval_core::core_types::HIDDEN_ENC_ATTR_KEY;

use self::case_substr::{
    eval_abbreviate, eval_agrep, eval_chartr, eval_nchar, eval_nzchar, eval_starts_ends_with,
    eval_strrep, eval_strtrim, eval_strwrap,
};
use self::encoding_sprintf::{
    eval_adist, eval_char_to_raw, eval_enc_to_utf8, eval_encoding_get, eval_encoding_set,
    eval_iconv, eval_int_to_utf8, eval_raw_to_char, eval_strtoi, eval_sys_getlocale,
    eval_sys_setlocale, eval_utf8_to_int, eval_valid_utf8_or_enc,
};
use self::sprintf_num::{eval_format_c, eval_sprintf_vectorized};
use rook_core::EncodingTag;
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_text::{
    EditCosts, EncodedStringElem, ICONV_SUPPORTED_LIST, NumericMarkSpec, decorate_numeric_marks,
    str_display_width,
};
use std::rc::Rc;

/// Returns `true` when `name` is a string, encoding, formatting, or locale builtin owned by [`eval_phase4_string_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin symbol name.
///
/// # Returns
/// `true` when handled by `string_builtins`.
#[must_use]
pub fn is_phase4_string_builtin(name: &str) -> bool {
    matches!(
        name,
        "nzchar"
            | "nchar"
            | "startsWith"
            | "endsWith"
            | "chartr"
            | "strrep"
            | "strtrim"
            | "strwrap"
            | "abbreviate"
            | "adist"
            | "agrep"
            | "agrepl"
            | "strtoi"
            | "formatC"
            | "prettyNum"
            | "sprintf"
            | "Encoding"
            | "Encoding<-"
            | "enc2utf8"
            | "enc2native"
            | "validUTF8"
            | "validEnc"
            | "utf8ToInt"
            | "intToUtf8"
            | "iconv"
            | "iconvlist"
            | "charToRaw"
            | "rawToChar"
            | "Sys.getlocale"
            | "Sys.setlocale"
    )
}

/// Dispatches string, encoding, `iconv`, `sprintf`/`formatC`/`prettyNum`, and locale builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates argument validation, encoding, or formatting errors.
pub fn eval_phase4_string_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "nzchar" => eval_nzchar(vm, args),
        "nchar" => eval_nchar(vm, args),
        "startsWith" | "endsWith" => eval_starts_ends_with(vm, name == "startsWith", args, env_id),
        "chartr" => eval_chartr(vm, args, env_id),
        "strrep" => eval_strrep(vm, args, env_id),
        "strtrim" => eval_strtrim(vm, args, env_id),
        "strwrap" => eval_strwrap(vm, args, env_id),
        "abbreviate" => eval_abbreviate(vm, args, env_id),
        "adist" => eval_adist(vm, args, env_id),
        "agrep" | "agrepl" => eval_agrep(vm, name == "agrepl", args, env_id),
        "strtoi" => eval_strtoi(vm, args, env_id),
        "formatC" => eval_format_c(vm, args, env_id),
        "prettyNum" => eval_pretty_num(vm, args, env_id),
        "sprintf" => eval_sprintf_vectorized(vm, args, env_id),
        "Encoding" => eval_encoding_get(args),
        "Encoding<-" => eval_encoding_set(vm, args),
        "enc2utf8" | "enc2native" => eval_enc_to_utf8(args),
        "validUTF8" | "validEnc" => eval_valid_utf8_or_enc(name == "validUTF8", args),
        "utf8ToInt" => eval_utf8_to_int(vm, args, env_id),
        "intToUtf8" => eval_int_to_utf8(vm, args, env_id),
        "iconv" => eval_iconv(vm, args),
        "iconvlist" => Ok(EvalOutput::vis(RVal::chr_vec(
            ICONV_SUPPORTED_LIST
                .iter()
                .map(|&s| Some(s.to_owned()))
                .collect(),
        ))),
        "charToRaw" => eval_char_to_raw(args),
        "rawToChar" => eval_raw_to_char(vm, args),
        "Sys.getlocale" => eval_sys_getlocale(&vm.locale, args),
        _ => eval_sys_setlocale(vm, args, env_id),
    }
}

/// Encodes an [`EncodingTag`] into a compact 1-byte discriminant for [`HIDDEN_ENC_ATTR_KEY`].
///
/// # Arguments
/// * `tag` - [`EncodingTag`] to serialize.
///
/// # Returns
/// Discriminant byte (`0..=3`).
const fn encoding_tag_to_byte(tag: EncodingTag) -> u8 {
    match tag {
        EncodingTag::NativeUtf8 => 0,
        EncodingTag::Utf8 => 1,
        EncodingTag::Latin1 => 2,
        EncodingTag::Bytes => 3,
    }
}

/// Decodes a 1-byte discriminant from [`HIDDEN_ENC_ATTR_KEY`] back into an [`EncodingTag`].
///
/// # Arguments
/// * `disc` - Discriminant byte.
///
/// # Returns
/// Decoded [`EncodingTag`].
const fn byte_to_encoding_tag(disc: u8) -> EncodingTag {
    match disc {
        1 => EncodingTag::Utf8,
        2 => EncodingTag::Latin1,
        3 => EncodingTag::Bytes,
        _ => EncodingTag::NativeUtf8,
    }
}

/// Verifies that `x` is an [`RVal::Atomic`] character vector and borrows its [`VecBox`] and slice.
///
/// # Arguments
/// * `x` - Candidate [`RVal`].
/// * `err_msg` - Error message returned when `x` is not a character vector.
///
/// # Returns
/// `(&VecBox, &[Option<String>])` borrow pair.
///
/// # Errors
/// Returns runtime error `err_msg` when `x` is not `AtomicStorage::Character`.
pub(super) fn require_chr_vecbox<'a>(
    x: &'a RVal,
    err_msg: &'static str,
) -> RookResult<(&'a VecBox, &'a [Option<String>])> {
    if let RVal::Atomic(vb) = x
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        Ok((vb, chrs))
    } else {
        Err(rt_err(err_msg))
    }
}

/// Extracts per-element [`EncodedStringElem`] values from an already-verified `Character` [`VecBox`].
///
/// # Arguments
/// * `vb` - Source character [`VecBox`].
/// * `chrs` - Underlying `Option<String>` slice inside `vb.storage`.
///
/// # Returns
/// Vector of `Option<EncodedStringElem>` (`None` for `NA_character_`).
pub(super) fn extract_encoded_from_known_chr(
    vb: &VecBox,
    chrs: &[Option<String>],
) -> Vec<Option<EncodedStringElem>> {
    let meta_list = vb.attrs.custom.get(HIDDEN_ENC_ATTR_KEY).and_then(|v| {
        if let RVal::List(lb) = v {
            Some(&lb.elems)
        } else {
            None
        }
    });
    let mut out = Vec::with_capacity(chrs.len());
    for (idx, opt_s) in chrs.iter().enumerate() {
        let Some(s) = opt_s else {
            out.push(None);
            continue;
        };
        if let Some(RVal::Atomic(raw_vb)) = meta_list.and_then(|el| el.get(idx))
            && let AtomicStorage::Raw(buf) = &raw_vb.storage
            && let Some((&disc, payload)) = buf.split_first()
        {
            out.push(Some(EncodedStringElem::from_bytes_and_tag(
                payload.to_vec(),
                byte_to_encoding_tag(disc),
            )));
        } else {
            out.push(Some(EncodedStringElem::from_utf8_str(s)));
        }
    }
    out
}

/// Extracts per-element [`EncodedStringElem`] values from `x` after character coercion.
///
/// # Arguments
/// * `x` - Input [`RVal`].
///
/// # Returns
/// Vector of `Option<EncodedStringElem>` (`None` for `NA_character_`).
///
/// # Errors
/// Propagates character coercion failures.
pub fn extract_encoded_chr_vec(x: &RVal) -> RookResult<Vec<Option<EncodedStringElem>>> {
    if let RVal::Atomic(vb) = x
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        return Ok(extract_encoded_from_known_chr(vb, chrs));
    }

    Ok(to_chr_vec(x)?
        .into_iter()
        .map(|opt| opt.map(|s| EncodedStringElem::from_utf8_str(&s)))
        .collect())
}

/// Returns `true` when `elem` requires an explicit [`HIDDEN_ENC_ATTR_KEY`] metadata slot.
///
/// # Arguments
/// * `elem` - Candidate [`EncodedStringElem`].
///
/// # Returns
/// `true` if `elem` must be persisted in [`HIDDEN_ENC_ATTR_KEY`].
fn elem_requires_hidden_meta(elem: &EncodedStringElem) -> bool {
    if !elem.is_valid_utf8() {
        return true;
    }
    if elem.bytes.is_ascii() {
        return false;
    }
    elem.effective_tag() != EncodingTag::Utf8
}

/// Builds a character [`RVal`] from `elems` and `mut_attrs`, attaching [`HIDDEN_ENC_ATTR_KEY`] when needed.
///
/// # Arguments
/// * `elems` - Optional encoded string elements.
/// * `mut_attrs` - Base [`RAttrs`] (such as `names`, `dim`, `dimnames`) to preserve.
///
/// # Returns
/// Character [`RVal`].
#[must_use]
pub fn build_encoded_chr_rval(
    elems: Vec<Option<EncodedStringElem>>,
    mut mut_attrs: RAttrs,
) -> RVal {
    let needs_meta = elems.iter().flatten().any(elem_requires_hidden_meta);
    let display_strings: Vec<Option<String>> = elems
        .iter()
        .map(|opt| opt.as_ref().map(EncodedStringElem::display_utf8))
        .collect();

    if needs_meta {
        let meta_slots: Vec<RVal> = elems
            .into_iter()
            .map(|opt| {
                opt.filter(elem_requires_hidden_meta)
                    .map_or(RVal::Null, |el| {
                        let mut buf = Vec::with_capacity(el.bytes.len().saturating_add(1));
                        buf.push(encoding_tag_to_byte(el.effective_tag()));
                        buf.extend_from_slice(&el.bytes);
                        RVal::raw_vec(buf)
                    })
            })
            .collect();
        mut_attrs.custom.insert(
            HIDDEN_ENC_ATTR_KEY.to_owned(),
            RVal::list_with_names(meta_slots, None),
        );
    } else {
        mut_attrs.custom.remove(HIDDEN_ENC_ATTR_KEY);
    }

    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(display_strings),
        mut_attrs,
    )))
}

/// Clones shape and name attributes (`names`, `dim`, `dimnames`) from `src` without copying S3 `class`.
///
/// # Arguments
/// * `src` - Source [`RVal`].
///
/// # Returns
/// [`RAttrs`] carrying `names`, `dim`, `dimnames`, and optional `.dnn`.
pub(super) fn clone_shape_and_names_attrs(src: &RVal) -> RAttrs {
    let mut attrs = RAttrs {
        names: src.attrs().and_then(|a| a.names.clone()),
        dim: src.attrs().and_then(|a| a.dim.clone()),
        dimnames: src.attrs().and_then(|a| a.dimnames.clone()),
        ..RAttrs::default()
    };
    if let Some(dnn) = src.attrs().and_then(|a| a.custom.get(".dnn").cloned()) {
        attrs.custom.insert(".dnn".to_owned(), dnn);
    }
    attrs
}

/// Evaluates an optional scalar boolean flag argument by `tag` or `pos`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Default boolean when omitted or `MissingArg`.
///
/// # Returns
/// Resolved `bool`.
///
/// # Errors
/// Propagates `NA` or non-logical condition errors.
pub(super) fn opt_bool_arg(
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

/// Extracts an optional scalar `String` argument by `tag` or `pos`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index.
/// * `default` - Default string slice when omitted or `MissingArg`.
///
/// # Returns
/// Resolved `String`.
///
/// # Errors
/// Returns runtime error if supplied argument is empty, `NA`, or non-character-coercible.
pub(super) fn opt_str_arg(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default: &str,
) -> RookResult<String> {
    let Some(val) =
        Vm::arg_by_tag_or_pos(args, tag, pos).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Ok(default.to_owned());
    };
    to_chr_vec(val)?
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err(format!("invalid '{tag}' argument")))
}

/// Parses R's optional `costs` argument (`list` or numeric vector) into [`EditCosts`].
///
/// # Arguments
/// * `costs_opt` - Optional `costs` [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Validated [`EditCosts`].
///
/// # Errors
/// Returns runtime error on negative or `NA` edit costs.
pub(super) fn parse_edit_costs(
    costs_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<EditCosts> {
    let Some(cv) = costs_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(EditCosts::default());
    };
    if let RVal::List(lb) = cv {
        let mut ec = EditCosts::default();
        for (idx, val) in lb.elems.iter().enumerate() {
            let tag = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(idx))
                .and_then(Option::as_deref)
                .unwrap_or("");
            let c_int = to_int_vec(val, warns)?
                .first()
                .and_then(|i| i.to_finite_i32())
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| rt_err("invalid 'costs' value"))?;
            if !tag.is_empty() && "insertions".starts_with(tag) {
                ec.insertion = c_int;
            } else if !tag.is_empty() && "deletions".starts_with(tag) {
                ec.deletion = c_int;
            } else if !tag.is_empty() && "substitutions".starts_with(tag) {
                ec.substitution = c_int;
            }
        }
        return Ok(ec);
    }
    let iv = to_int_vec(cv, warns)?;
    let get_cost = |pos: usize| -> RookResult<usize> {
        iv.get(pos)
            .or_else(|| iv.first())
            .and_then(|i| i.to_finite_i32())
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| rt_err("invalid 'costs' value"))
    };
    Ok(EditCosts {
        insertion: get_cost(0)?,
        deletion: get_cost(1)?,
        substitution: get_cost(2)?,
    })
}

/// Evaluates `prettyNum(x, big.mark, big.interval, small.mark, small.interval, decimal.mark, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Decorated character [`EvalOutput`] preserving `names`, `dim`, and `dimnames`.
///
/// # Errors
/// Propagates argument validation or coercion errors.
fn eval_pretty_num(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let big_mark = opt_str_arg(args, "big.mark", 1, "")?;
    let big_interval = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "big.interval", 2), env_id)?
        .unwrap_or(3);
    let small_mark = opt_str_arg(args, "small.mark", 3, "")?;
    let small_interval = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "small.interval", 4), env_id)?
        .unwrap_or(5);
    let decimal_mark = opt_str_arg(args, "decimal.mark", 5, ".")?;
    let input_d_mark = opt_str_arg(args, "input.d.mark", 6, ".")?;
    let preserve_w = opt_str_arg(args, "preserve.width", 7, "common")?;
    let zero_print = Vm::arg_by_tag_or_pos(args, "zero.print", 8)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let drop0 = opt_bool_arg(vm, args, "drop0trailing", 9, false)?;

    let raw_strs = to_chr_vec(x)?;
    let orig_widths: Vec<usize> = raw_strs
        .iter()
        .map(|opt| opt.as_deref().map_or(2, str_display_width))
        .collect();
    let mut decorated: Vec<Option<String>> = raw_strs
        .into_iter()
        .zip(&orig_widths)
        .map(|(opt, &orig_w)| {
            opt.map(|s| {
                if let Some(ref zp) = zero_print
                    && s.trim().parse::<f64>().ok() == Some(0.0)
                {
                    return zp.clone();
                }
                let mut dec = decorate_numeric_marks(
                    &s,
                    &NumericMarkSpec {
                        big_mark: &big_mark,
                        big_interval,
                        small_mark: &small_mark,
                        small_interval,
                        decimal_mark: &decimal_mark,
                        input_decimal_mark: &input_d_mark,
                        drop0trailing: drop0,
                    },
                );
                if "individual".starts_with(&preserve_w) {
                    let cur_w = str_display_width(&dec);
                    if cur_w < orig_w {
                        dec = format!("{}{dec}", " ".repeat(orig_w.saturating_sub(cur_w)));
                    }
                }
                dec
            })
        })
        .collect();

    if !preserve_w.is_empty() && "common".starts_with(&preserve_w) {
        pad_common_pretty_num_width(&mut decorated, orig_widths);
    }

    let attrs = clone_shape_and_names_attrs(x);
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(decorated),
        attrs,
    )))))
}

/// Pads `decorated` strings to a common width when `preserve.width = "common"` expanded elements.
///
/// # Arguments
/// * `decorated` - Mutable decorated string vector.
/// * `orig_widths` - Original per-element display widths.
fn pad_common_pretty_num_width(decorated: &mut [Option<String>], orig_widths: Vec<usize>) {
    let max_orig = orig_widths.into_iter().max().unwrap_or(0);
    let max_cur = decorated
        .iter()
        .flatten()
        .map(|s| str_display_width(s))
        .max()
        .unwrap_or(0);
    let target_w = max_cur.max(max_orig);
    if max_orig > 0 && decorated.len() > 1 && max_cur > max_orig {
        for s in decorated.iter_mut().flatten() {
            let w = str_display_width(s);
            if w < target_w {
                *s = format!("{}{s}", " ".repeat(target_w.saturating_sub(w)));
            }
        }
    }
}
