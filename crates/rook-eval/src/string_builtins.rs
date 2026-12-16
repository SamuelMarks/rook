// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 string manipulation, character encoding, `iconv`, locale, and `sprintf` builtins.
//!
//! Implements Phases 4.2, 4.3, and 4.4 of the R 4.6 standard library surface backed by
//! `rook_rt::{encoding, collation, string_ops}`.

use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::value::{AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{EncodingTag, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::{
    CanonicalCharset, DetailedEditResult, EditCosts, EncodedStringElem, ICONV_SUPPORTED_LIST,
    IconvSubPolicy, IconvTargetSpec, LocaleCategory, NcharCountKind, SprintfAlign,
    SprintfConversion, SprintfParamSource, SprintfSignStyle, SprintfToken, abbreviate_strings,
    apply_chartr, apply_sprintf_padding, build_chartr_map, codepoints_to_utf8_strings,
    decorate_numeric_marks, extract_comparison_units, format_c99_general_unsigned,
    format_c99_scientific_unsigned, format_ieee_hex_float_unsigned, iconv_transcode_elem,
    myers_bit_parallel_distance, parse_sprintf_template, parse_strtoi_scalar, str_display_width,
    strtrim_to_width, strwrap_element, utf8_elem_to_codepoints, weighted_edit_distance_with_counts,
};
use std::rc::Rc;

/// Internal hidden attribute key storing per-element [`EncodedStringElem`] metadata on `Character` vectors
/// when at least one element carries `latin1`, `bytes`, invalid `UTF-8`, or explicit non-ASCII `unknown` tags.
pub const HIDDEN_ENC_ATTR_KEY: &str = ".rook_enc";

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
fn require_chr_vecbox<'a>(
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
fn extract_encoded_from_known_chr(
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

/// Returns `true` when `elem` requires an explicit [`HIDDEN_ENC_ATTR_KEY`] slot because its bytes
/// or tag differ from the default valid-`UTF-8` invariant.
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

/// Builds an [`RVal::Atomic`] character vector from `elems` and `base_attrs`, attaching
/// [`HIDDEN_ENC_ATTR_KEY`] iff at least one element requires non-default encoding/byte storage.
///
/// # Arguments
/// * `elems` - Optional encoded string elements.
/// * `mut_attrs` - Base [`RAttrs`] (e.g. `names`, `dim`, `dimnames`) to preserve.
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

/// Clones shape/name attributes (`names`, `dim`, `dimnames`) from `src` without copying S3 `class`.
///
/// # Arguments
/// * `src` - Source [`RVal`].
///
/// # Returns
/// [`RAttrs`] carrying `names`, `dim`, `dimnames`, and optional `.dnn`.
fn clone_shape_and_names_attrs(src: &RVal) -> RAttrs {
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
fn opt_bool_arg(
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
fn opt_str_arg(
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

impl Vm {
    /// Dispatches Phase 4.2, 4.3, and 4.4 string, encoding, `iconv`, `sprintf`, and locale builtins.
    ///
    /// # Arguments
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
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "nzchar" => self.eval_nzchar(args),
            "nchar" => self.eval_nchar(args),
            "startsWith" | "endsWith" => {
                self.eval_starts_ends_with(name == "startsWith", args, env_id)
            }
            "chartr" => self.eval_chartr(args, env_id),
            "strrep" => self.eval_strrep(args, env_id),
            "strtrim" => self.eval_strtrim(args, env_id),
            "strwrap" => self.eval_strwrap(args, env_id),
            "abbreviate" => self.eval_abbreviate(args, env_id),
            "adist" => self.eval_adist(args, env_id),
            "agrep" | "agrepl" => self.eval_agrep(name == "agrepl", args, env_id),
            "strtoi" => self.eval_strtoi(args, env_id),
            "formatC" => self.eval_format_c(args, env_id),
            "prettyNum" => self.eval_pretty_num(args, env_id),
            "sprintf" => self.eval_sprintf_vectorized(args, env_id),
            "Encoding" => Self::eval_encoding_get(args),
            "Encoding<-" => self.eval_encoding_set(args),
            "enc2utf8" | "enc2native" => Self::eval_enc_to_utf8(args),
            "validUTF8" | "validEnc" => Self::eval_valid_utf8_or_enc(name == "validUTF8", args),
            "utf8ToInt" => self.eval_utf8_to_int(args, env_id),
            "intToUtf8" => self.eval_int_to_utf8(args, env_id),
            "iconv" => self.eval_iconv(args),
            "iconvlist" => Ok(EvalOutput::vis(RVal::chr_vec(
                ICONV_SUPPORTED_LIST
                    .iter()
                    .map(|&s| Some(s.to_owned()))
                    .collect(),
            ))),
            "charToRaw" => Self::eval_char_to_raw(args),
            "rawToChar" => self.eval_raw_to_char(args),
            "Sys.getlocale" => Self::eval_sys_getlocale(&self.locale, args),
            _ => self.eval_sys_setlocale(args, env_id),
        }
    }

    /// Evaluates `nzchar(x, keepNA = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Logical [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates coercion or invalid `keepNA` errors.
    fn eval_nzchar(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let keep_na = opt_bool_arg(self, args, "keepNA", 1, false)?;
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
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Integer [`EvalOutput`].
    ///
    /// # Errors
    /// Rejects `factor` inputs and invalid `"bytes"`/multibyte elements when `allowNA == false`.
    #[allow(clippy::too_many_lines)]
    fn eval_nchar(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        if x.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| c.iter().any(|s| s == "factor"))
        {
            return Err(rt_err("'nchar()' requires a character vector").into());
        }
        let type_str = opt_str_arg(args, "type", 1, "chars")?;
        let count_kind = NcharCountKind::from_r_str(&type_str)?;
        let allow_na = opt_bool_arg(self, args, "allowNA", 2, false)?;
        let keep_na = match Self::arg_by_tag_or_pos(args, "keepNA", 3)
            .filter(|v| !matches!(v, RVal::MissingArg))
        {
            None => count_kind != NcharCountKind::Width,
            Some(v) => {
                let lv = to_lgl_vec(v)?;
                let [only] = lv.as_slice() else {
                    return Err(rt_err("invalid 'keepNA' value").into());
                };
                match only {
                    RLogical::Na => count_kind != NcharCountKind::Width,
                    RLogical::True => true,
                    RLogical::False => false,
                }
            }
        };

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
            let count_opt: Option<usize> = match count_kind {
                NcharCountKind::Bytes => Some(el.bytes.len()),
                NcharCountKind::Chars => match el.effective_tag() {
                    EncodingTag::Bytes => {
                        if allow_na {
                            None
                        } else {
                            return Err(rt_err(
                                "number of characters is not computable in \"bytes\" encoding",
                            )
                            .into());
                        }
                    }
                    EncodingTag::Latin1 => Some(el.bytes.len()),
                    EncodingTag::NativeUtf8 | EncodingTag::Utf8 => {
                        if let Ok(s) = core::str::from_utf8(&el.bytes) {
                            Some(s.chars().count())
                        } else if allow_na {
                            None
                        } else {
                            return Err(rt_err(format!(
                                "invalid multibyte string, element {}",
                                idx.saturating_add(1)
                            ))
                            .into());
                        }
                    }
                },
                NcharCountKind::Width => match el.effective_tag() {
                    EncodingTag::Bytes => {
                        if allow_na {
                            None
                        } else {
                            Some(str_display_width(&el.display_utf8()))
                        }
                    }
                    EncodingTag::Latin1 => Some(str_display_width(&el.display_utf8())),
                    EncodingTag::NativeUtf8 | EncodingTag::Utf8 => {
                        if let Ok(s) = core::str::from_utf8(&el.bytes) {
                            Some(str_display_width(s))
                        } else if allow_na {
                            None
                        } else {
                            return Err(rt_err(format!(
                                "invalid multibyte string, element {}",
                                idx.saturating_add(1)
                            ))
                            .into());
                        }
                    }
                },
            };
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

    /// Evaluates `startsWith(x, prefix)` and `endsWith(x, suffix)`.
    ///
    /// # Arguments
    /// * `is_starts` - `true` for `startsWith`, `false` for `endsWith`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Recycled logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `x` or `prefix`/`suffix` is not a character vector.
    fn eval_starts_ends_with(
        &mut self,
        is_starts: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pat_tag = if is_starts { "prefix" } else { "suffix" };
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let pat = Self::arg_by_tag_or_pos(args, pat_tag, 1).unwrap_or(&RVal::Null);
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
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `chartr(old, new, x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Translated character [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates range or length errors (`'old' is longer than 'new'`).
    fn eval_chartr(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let old_v = Self::arg_by_tag_or_pos(args, "old", 0)
            .ok_or_else(|| rt_err("argument \"old\" is missing, with no default"))?;
        let new_v = Self::arg_by_tag_or_pos(args, "new", 1)
            .ok_or_else(|| rt_err("argument \"new\" is missing, with no default"))?;
        let x = Self::arg_by_tag_or_pos(args, "x", 2)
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
            self.flush_warnings(warns, env_id)?;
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
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(out),
            attrs,
        )))))
    }

    /// Evaluates `strrep(x, times)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Repeated character [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error on negative `times`.
    fn eval_strrep(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let times_v = Self::arg_by_tag_or_pos(args, "times", 1)
            .ok_or_else(|| rt_err("argument \"times\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let xv = to_chr_vec(x)?;
        let tv = to_int_vec(times_v, &mut warns)?;
        if xv.is_empty() || tv.is_empty() {
            self.flush_warnings(warns, env_id)?;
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
        self.flush_warnings(warns, env_id)?;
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
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Display-width-truncated character [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `width` is empty when `x` is non-empty.
    fn eval_strtrim(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let width_v = Self::arg_by_tag_or_pos(args, "width", 1)
            .ok_or_else(|| rt_err("argument \"width\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let xv = to_chr_vec(x)?;
        let wv = to_int_vec(width_v, &mut warns)?;
        if xv.is_empty() {
            self.flush_warnings(warns, env_id)?;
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
        self.flush_warnings(warns, env_id)?;
        let attrs = clone_shape_and_names_attrs(x);
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(out),
            attrs,
        )))))
    }

    /// Evaluates `strwrap(x, width = 0.9 * getOption("width"), indent = 0, exdent = 0, prefix = "", simplify = TRUE, initial = prefix)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Character vector (`simplify = TRUE`) or `list` of character vectors (`simplify = FALSE`).
    ///
    /// # Errors
    /// Propagates coercion errors.
    fn eval_strwrap(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let mut warns = Vec::new();
        let default_opt_width = self
            .options
            .get("width")
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(80);
        let default_target = usize::try_from(default_opt_width)
            .unwrap_or(80)
            .saturating_mul(9)
            / 10;
        let target_width = Self::arg_by_tag_or_pos(args, "width", 1)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .map(|v| to_int_vec(v, &mut warns))
            .transpose()?
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .map_or(default_target, |w| usize::try_from(w.max(1)).unwrap_or(1));
        let indent = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "indent", 2), env_id)?
            .unwrap_or(0);
        let exdent = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "exdent", 3), env_id)?
            .unwrap_or(0);
        let prefix = opt_str_arg(args, "prefix", 4, "")?;
        let simplify = opt_bool_arg(self, args, "simplify", 5, true)?;
        let initial = opt_str_arg(args, "initial", 6, &prefix)?;

        let xv = to_chr_vec(x)?;
        self.flush_warnings(warns, env_id)?;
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
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Abbreviated character [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `minlength` or `method` errors.
    fn eval_abbreviate(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let names_arg = Self::arg_by_tag_or_pos(args, "names.arg", 0).unwrap_or(&RVal::Null);
        let minlen = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "minlength", 1), env_id)?
            .unwrap_or(4);
        let _use_classes = opt_bool_arg(self, args, "use.classes", 2, true)?;
        let dot = opt_bool_arg(self, args, "dot", 3, false)?;
        let strict = opt_bool_arg(self, args, "strict", 4, false)?;
        let method_s = opt_str_arg(args, "method", 5, "left.kept")?;
        let both_sides = if !method_s.is_empty() && "left.kept".starts_with(&method_s) {
            false
        } else if !method_s.is_empty() && "both.sides".starts_with(&method_s) {
            true
        } else {
            return Err(rt_err("invalid 'method' in abbreviate").into());
        };
        let named = opt_bool_arg(self, args, "named", 6, true)?;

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

    /// Parses R's optional `costs` argument (`list(insertions, deletions, substitutions)` or numeric vector)
    /// into [`EditCosts`].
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
    fn parse_edit_costs(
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

    /// Evaluates `adist(x, y = NULL, costs = NULL, counts = FALSE, fixed = TRUE, partial = !fixed, ignore.case = FALSE, useBytes = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `length(x) x length(y)` `double` edit-distance matrix (with `"counts"` and `"offsets"` attributes when `counts = TRUE`).
    ///
    /// # Errors
    /// Propagates invalid `costs`, regex, or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_adist(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let y_opt = Self::arg_by_tag_or_pos(args, "y", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let mut warns = Vec::new();
        let costs = Self::parse_edit_costs(Self::arg_by_tag_or_pos(args, "costs", 2), &mut warns)?;
        let counts = opt_bool_arg(self, args, "counts", 3, false)?;
        let fixed = opt_bool_arg(self, args, "fixed", 4, true)?;
        let partial = opt_bool_arg(self, args, "partial", 5, !fixed)?;
        let ignore_case = opt_bool_arg(self, args, "ignore.case", 6, false)?;
        let use_bytes = opt_bool_arg(self, args, "useBytes", 7, false)?;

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
                opt.as_ref()
                    .map(|el| extract_comparison_units(&el.bytes, use_bytes, ignore_case))
            })
            .collect();
        let y_units: Vec<Option<Vec<u32>>> = y_elems
            .iter()
            .map(|opt| {
                opt.as_ref()
                    .map(|el| extract_comparison_units(&el.bytes, use_bytes, ignore_case))
            })
            .collect();

        // Column-major `nx x ny` output matrix (`j * nx + i`)
        let mut dist_mat = vec![RDouble::NA; total];
        let mut ins_plane = vec![RInteger::NA; if counts { total } else { 0 }];
        let mut del_plane = vec![RInteger::NA; if counts { total } else { 0 }];
        let mut sub_plane = vec![RInteger::NA; if counts { total } else { 0 }];
        let mut first_mat = vec![RInteger::NA; if counts { total } else { 0 }];
        let mut last_mat = vec![RInteger::NA; if counts { total } else { 0 }];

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

                let detail = if !fixed {
                    let pat_s = xel.display_utf8();
                    let hay_s = yel.display_utf8();
                    let flags = rook_rt::RegexMatchFlags::new(ignore_case, use_bytes, false);
                    let compiled = self.regex_cache.get_or_compile(
                        &pat_s,
                        rook_rt::RegexEngineMode::PosixExtended,
                        flags,
                    )?;
                    if let Some(m) = compiled.find_first(&hay_s)
                        && (partial || (m.full.start == 0 && m.full.end == hay_s.len()))
                    {
                        let sp = rook_rt::byte_span_to_index_span(&hay_s, m.full, use_bytes);
                        DetailedEditResult {
                            distance: 0,
                            insertions: 0,
                            deletions: 0,
                            substitutions: 0,
                            first_1based: sp.start_1based,
                            last_1based: sp
                                .start_1based
                                .saturating_add(sp.length)
                                .saturating_sub(1),
                        }
                    } else {
                        weighted_edit_distance_with_counts(xu, yu, costs, partial)
                    }
                } else if costs.is_unit() && !counts {
                    let d = myers_bit_parallel_distance(xu, yu, partial);
                    DetailedEditResult {
                        distance: d,
                        insertions: 0,
                        deletions: 0,
                        substitutions: 0,
                        first_1based: 1,
                        last_1based: 0,
                    }
                } else {
                    weighted_edit_distance_with_counts(xu, yu, costs, partial)
                };

                let d_f64 = detail.distance.to_string().parse::<f64>().unwrap_or(0.0);
                let _ = dist_mat
                    .get_mut(cell_idx)
                    .map(|slot| *slot = RDouble::from_f64(d_f64));
                if counts {
                    let to_ri = |v: usize| {
                        i32::try_from(v)
                            .ok()
                            .and_then(RInteger::from_finite_i32)
                            .unwrap_or(RInteger::NA)
                    };
                    let _ = ins_plane
                        .get_mut(cell_idx)
                        .map(|s| *s = to_ri(detail.insertions));
                    let _ = del_plane
                        .get_mut(cell_idx)
                        .map(|s| *s = to_ri(detail.deletions));
                    let _ = sub_plane
                        .get_mut(cell_idx)
                        .map(|s| *s = to_ri(detail.substitutions));
                    let _ = first_mat.get_mut(cell_idx).map(|s| {
                        *s = RInteger::from_finite_i32(detail.first_1based).unwrap_or(RInteger::NA);
                    });
                    let _ = last_mat.get_mut(cell_idx).map(|s| {
                        *s = RInteger::from_finite_i32(detail.last_1based).unwrap_or(RInteger::NA);
                    });
                }
            }
        }

        self.flush_warnings(warns, env_id)?;
        let mut attrs = RAttrs {
            dim: Some(vec![nx, ny]),
            ..RAttrs::default()
        };
        if counts {
            let mut counts_data = Vec::with_capacity(total.saturating_mul(3));
            counts_data.extend(ins_plane);
            counts_data.extend(del_plane);
            counts_data.extend(sub_plane);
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
                vec![mk_off_mat(first_mat), mk_off_mat(last_mat)],
                Some(vec![Some("first".to_owned()), Some("last".to_owned())]),
            );
            attrs.custom.insert("counts".to_owned(), counts_arr);
            attrs.custom.insert("offsets".to_owned(), offsets_arr);
        }

        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(dist_mat),
            attrs,
        )))))
    }

    /// Resolves `max.distance` in `agrep` / `agrepl` (`0 <= f < 1` fraction of `pat_len`, whole number, or named `list`).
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

    /// Evaluates `agrep` and `agrepl` using Myers (1999) bit-parallel approximate substring matching.
    ///
    /// # Arguments
    /// * `is_logical` - `true` for `agrepl`, `false` for `agrep`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Logical vector (`agrepl`), 1-based integer index vector (`agrep`), or matched value character vector (`agrep(value = TRUE)`).
    ///
    /// # Errors
    /// Propagates empty-pattern, invalid `max.distance`, or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_agrep(
        &mut self,
        is_logical: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pat_v = Self::arg_by_tag_or_pos(args, "pattern", 0)
            .ok_or_else(|| rt_err("argument \"pattern\" is missing, with no default"))?;
        let x_v = Self::arg_by_tag_or_pos(args, "x", 1)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let pat_elems = extract_encoded_chr_vec(pat_v)?;
        if pat_elems.is_empty() {
            return Err(rt_err("invalid 'pattern' argument").into());
        }
        if pat_elems.len() > 1 {
            warns.push("argument 'pattern' has length > 1 and only the first element will be used");
        }
        let costs = Self::parse_edit_costs(Self::arg_by_tag_or_pos(args, "costs", 3), &mut warns)?;
        let ignore_case = opt_bool_arg(self, args, "ignore.case", 4, false)?;
        let (value_mode, fixed, use_bytes) = if is_logical {
            let fx = opt_bool_arg(self, args, "fixed", 5, true)?;
            let ub = opt_bool_arg(self, args, "useBytes", 6, false)?;
            (false, fx, ub)
        } else {
            let vm = opt_bool_arg(self, args, "value", 5, false)?;
            let fx = opt_bool_arg(self, args, "fixed", 6, true)?;
            let ub = opt_bool_arg(self, args, "useBytes", 7, false)?;
            (vm, fx, ub)
        };
        let _ = fixed;

        let orig_names = x_v.attrs().and_then(|a| a.names.clone());
        let x_elems = extract_encoded_chr_vec(x_v)?;

        let Some(pat_el) = pat_elems.first().and_then(Option::as_ref) else {
            self.flush_warnings(warns, env_id)?;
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
        let max_dist = Self::parse_agrep_max_distance(
            Self::arg_by_tag_or_pos(args, "max.distance", 2),
            pat_units.len(),
            &mut warns,
        )?;
        self.flush_warnings(warns, env_id)?;

        let matches_elem = |opt_el: &Option<EncodedStringElem>| -> bool {
            let Some(el) = opt_el else {
                return false;
            };
            let t_units = extract_comparison_units(&el.bytes, use_bytes, ignore_case);
            let dist = if costs.is_unit() {
                myers_bit_parallel_distance(&pat_units, &t_units, true)
            } else {
                weighted_edit_distance_with_counts(&pat_units, &t_units, costs, true).distance
            };
            dist <= max_dist
        };

        if is_logical {
            let lgl = x_elems
                .iter()
                .map(|el| RLogical::from_bool(matches_elem(el)))
                .collect();
            return Ok(EvalOutput::vis(RVal::lgl_vec(lgl)));
        }

        if value_mode {
            let mut kept_elems = Vec::new();
            let mut kept_names = Vec::new();
            for (idx, el) in x_elems.into_iter().enumerate() {
                if matches_elem(&el) {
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
            return Ok(EvalOutput::vis(build_encoded_chr_rval(kept_elems, attrs)));
        }

        let mut hits = Vec::new();
        for (idx, el) in x_elems.iter().enumerate() {
            if matches_elem(el) {
                let i1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
                hits.push(RInteger::from_finite_i32(i1).unwrap_or(RInteger::NA));
            }
        }
        Ok(EvalOutput::vis(RVal::int_vec(hits)))
    }

    /// Evaluates `strtoi(x, base = 0L)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Integer [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `base` is not `0` or in `2..=36`.
    fn eval_strtoi(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let raw_base = Self::arg_by_tag_or_pos(args, "base", 1)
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
        self.flush_warnings(warns, env_id)?;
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

    /// Evaluates `formatC(x, digits = NULL, width = NULL, format = NULL, flag = "", mode = NULL, big.mark = "", big.interval = 3L, small.mark = "", small.interval = 5L, decimal.mark = ".", preserve.width = "individual", zero.print = NULL, replace.zero = TRUE, drop0trailing = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Character [`EvalOutput`] preserving `names`, `dim`, and `dimnames`.
    ///
    /// # Errors
    /// Propagates invalid flag or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_format_c(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let digits_opt = Self::arg_by_tag_or_pos(args, "digits", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(|v| to_int_vec(v, &mut warns))
            .transpose()?
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()));
        let width_opt = Self::arg_by_tag_or_pos(args, "width", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(|v| to_int_vec(v, &mut warns))
            .transpose()?
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()));
        let fmt_arg = Self::arg_by_tag_or_pos(args, "format", 3)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let flag = opt_str_arg(args, "flag", 4, "")?;
        let mode_arg = Self::arg_by_tag_or_pos(args, "mode", 5)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let big_mark = opt_str_arg(args, "big.mark", 6, "")?;
        let big_interval = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "big.interval", 7), env_id)?
            .unwrap_or(3);
        let small_mark = opt_str_arg(args, "small.mark", 8, "")?;
        let small_interval = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "small.interval", 9), env_id)?
            .unwrap_or(5);
        let decimal_mark = opt_str_arg(args, "decimal.mark", 10, ".")?;
        let _preserve_w = opt_str_arg(args, "preserve.width", 11, "individual")?;
        let zero_print = Self::arg_by_tag_or_pos(args, "zero.print", 12)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let _replace_zero = opt_bool_arg(self, args, "replace.zero", 13, true)?;
        let drop0 = opt_bool_arg(self, args, "drop0trailing", 14, false)?;

        let mut left_align = flag.contains('-');
        let always_plus = flag.contains('+');
        let space_pos = flag.contains(' ');
        let alt_hash = flag.contains('#');
        let zero_pad = flag.contains('0') && !left_align;
        let width_usize = width_opt.map_or(0_usize, |w| {
            if w < 0 {
                left_align = true;
            }
            usize::try_from(w.unsigned_abs()).unwrap_or(0)
        });

        let eff_mode = mode_arg.as_deref().unwrap_or_else(|| x.typeof_str());
        let eff_fmt = fmt_arg.as_deref().unwrap_or(match eff_mode {
            "integer" | "logical" => "d",
            "character" => "s",
            _ => "g",
        });

        let attrs = clone_shape_and_names_attrs(x);
        let out: Vec<Option<String>> = if eff_fmt == "s" {
            to_chr_vec(x)?
                .into_iter()
                .map(|opt| {
                    opt.map(|s| {
                        apply_sprintf_padding("", "", &s, width_usize, left_align, false, true)
                    })
                })
                .collect()
        } else if eff_fmt == "d" {
            let ints = to_int_vec(x, &mut warns)?;
            ints.into_iter()
                .map(|ri| {
                    let Some(v) = ri.to_finite_i32() else {
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            "NA",
                            width_usize.max(2),
                            left_align,
                            false,
                            true,
                        ));
                    };
                    if v == 0
                        && let Some(ref zp) = zero_print
                    {
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            zp,
                            width_usize,
                            left_align,
                            false,
                            true,
                        ));
                    }
                    let sign = if v < 0 {
                        "-"
                    } else if always_plus {
                        "+"
                    } else if space_pos {
                        " "
                    } else {
                        ""
                    };
                    let body = v.unsigned_abs().to_string();
                    if big_mark.is_empty() {
                        Some(apply_sprintf_padding(
                            sign,
                            "",
                            &body,
                            width_usize,
                            left_align,
                            zero_pad,
                            false,
                        ))
                    } else {
                        let marked = decorate_numeric_marks(
                            &format!("{sign}{body}"),
                            &big_mark,
                            big_interval,
                            &small_mark,
                            small_interval,
                            &decimal_mark,
                            ".",
                            drop0,
                        );
                        Some(apply_sprintf_padding(
                            "",
                            "",
                            &marked,
                            width_usize,
                            left_align,
                            false,
                            true,
                        ))
                    }
                })
                .collect()
        } else {
            let prec = usize::try_from(digits_opt.unwrap_or(4).max(0)).unwrap_or(4);
            let dbls = to_dbl_vec(x, &mut warns)?;
            dbls.into_iter()
                .map(|rd| {
                    if rd.is_na_real() {
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            "NA",
                            width_usize.max(2),
                            left_align,
                            false,
                            true,
                        ));
                    }
                    if rd.is_nan_not_na() {
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            "NaN",
                            width_usize,
                            left_align,
                            false,
                            true,
                        ));
                    }
                    let fv = rd.to_f64();
                    if fv.is_infinite() {
                        let inf_s = if fv.is_sign_negative() { "-Inf" } else { "Inf" };
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            inf_s,
                            width_usize,
                            left_align,
                            false,
                            true,
                        ));
                    }
                    if fv == 0.0
                        && let Some(ref zp) = zero_print
                    {
                        return Some(apply_sprintf_padding(
                            "",
                            "",
                            zp,
                            width_usize,
                            left_align,
                            false,
                            true,
                        ));
                    }
                    let sign = if fv.is_sign_negative() && fv != 0.0 {
                        "-"
                    } else if always_plus {
                        "+"
                    } else if space_pos {
                        " "
                    } else {
                        ""
                    };
                    let abs_v = fv.abs();
                    let body = match eff_fmt {
                        "f" => {
                            let mut s = format!("{abs_v:.prec$}");
                            if prec == 0 && alt_hash {
                                s.push('.');
                            }
                            s
                        }
                        "e" | "E" => format_c99_scientific_unsigned(
                            abs_v,
                            prec,
                            eff_fmt == "E",
                            alt_hash,
                            false,
                        ),
                        _ => format_c99_general_unsigned(
                            abs_v,
                            prec.max(1),
                            eff_fmt == "G",
                            alt_hash,
                        ),
                    };
                    let decorated = decorate_numeric_marks(
                        &format!("{sign}{body}"),
                        &big_mark,
                        big_interval,
                        &small_mark,
                        small_interval,
                        &decimal_mark,
                        ".",
                        drop0,
                    );
                    let final_s = if zero_pad && big_mark.is_empty() {
                        let rest = decorated.strip_prefix(sign).unwrap_or(&decorated);
                        apply_sprintf_padding(sign, "", rest, width_usize, left_align, true, false)
                    } else {
                        apply_sprintf_padding(
                            "",
                            "",
                            &decorated,
                            width_usize,
                            left_align,
                            false,
                            true,
                        )
                    };
                    Some(final_s)
                })
                .collect()
        };

        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(out),
            attrs,
        )))))
    }

    /// Evaluates `prettyNum(x, big.mark = "", big.interval = 3L, small.mark = "", small.interval = 5L, decimal.mark = ".", input.d.mark = decimal.mark, preserve.width = "common", zero.print = NULL, drop0trailing = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Decorated character [`EvalOutput`] preserving `names`, `dim`, and `dimnames`.
    ///
    /// # Errors
    /// Propagates argument validation or coercion errors.
    fn eval_pretty_num(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let big_mark = opt_str_arg(args, "big.mark", 1, "")?;
        let big_interval = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "big.interval", 2), env_id)?
            .unwrap_or(3);
        let small_mark = opt_str_arg(args, "small.mark", 3, "")?;
        let small_interval = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "small.interval", 4), env_id)?
            .unwrap_or(5);
        let decimal_mark = opt_str_arg(args, "decimal.mark", 5, ".")?;
        let input_d_mark = opt_str_arg(args, "input.d.mark", 6, ".")?;
        let preserve_w = opt_str_arg(args, "preserve.width", 7, "common")?;
        let zero_print = Self::arg_by_tag_or_pos(args, "zero.print", 8)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let drop0 = opt_bool_arg(self, args, "drop0trailing", 9, false)?;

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
                        &big_mark,
                        big_interval,
                        &small_mark,
                        small_interval,
                        &decimal_mark,
                        &input_d_mark,
                        drop0,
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

        let attrs = clone_shape_and_names_attrs(x);
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(decorated),
            attrs,
        )))))
    }

    /// Evaluates vectorized multi-argument `sprintf(fmt, ...)` supporting `%n$` positional indices,
    /// `*` / `*m$` dynamic width and precision, `%a`/`%A` IEEE-754 hex floats, `%o` octal,
    /// `%x`/`%X`, `%d`/`%i`, `%f`/`%F`, `%e`/`%E`, `%g`/`%G`, `%s`, and `NA` values.
    ///
    /// # Arguments
    /// * `args` - Evaluated `[fmt, ...]` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Vectorized character [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error on malformed format strings, missing `%n$` arguments, or uncoercible types.
    #[allow(clippy::too_many_lines)]
    fn eval_sprintf_vectorized(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let fmt_val = Self::arg_by_tag_or_pos(args, "fmt", 0)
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

        if fmt_vec.is_empty() {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        for av in &val_args {
            if av.r_len_u64() == 0 {
                return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
            }
        }

        // Pre-parse each `fmt` template once outside the vector loop
        let mut parsed_templates: Vec<Option<Vec<SprintfToken>>> =
            Vec::with_capacity(fmt_vec.len());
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
                    u64::try_from(len).unwrap_or(u64::MAX)
                        <= rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN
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
                        let piece = Self::render_one_sprintf_conversion(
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

        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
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
    #[allow(clippy::too_many_lines)]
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
                let w_arg = fetch_arg(pos_opt)?;
                let w_vec = to_int_vec(w_arg, warns)?;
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
                let p_arg = fetch_arg(pos_opt)?;
                let p_vec = to_int_vec(p_arg, warns)?;
                let pi = p_vec
                    .get(row.checked_rem(p_vec.len()).unwrap_or(0))
                    .and_then(|x| x.to_finite_i32())
                    .ok_or_else(|| rt_err("invalid '.*' precision argument in sprintf"))?;
                usize::try_from(pi).ok()
            }
        };

        let val_rval = fetch_arg(conv.value_arg_1based)?;
        let left_align = align == SprintfAlign::Left;
        let zero_pad = align == SprintfAlign::RightZero;
        let pos_sign = match conv.sign_style {
            SprintfSignStyle::NegativeOnly => "",
            SprintfSignStyle::AlwaysPlus => "+",
            SprintfSignStyle::SpacePositive => " ",
        };

        match conv.spec {
            's' => {
                let chrs = to_chr_vec(val_rval)?;
                let raw_s = chrs
                    .get(row.checked_rem(chrs.len()).unwrap_or(0))
                    .and_then(Option::as_deref)
                    .unwrap_or("NA");
                let body: String = prec_opt.map_or_else(
                    || raw_s.to_owned(),
                    |max_c| raw_s.chars().take(max_c).collect(),
                );
                Ok(apply_sprintf_padding(
                    "",
                    "",
                    &body,
                    width_usize,
                    left_align,
                    false,
                    true,
                ))
            }
            'd' | 'i' | 'o' | 'x' | 'X' => {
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
                        width_usize,
                        left_align,
                        false,
                        true,
                    ));
                };
                let (sign_str, radix_pref, mut digits) = match conv.spec {
                    'd' | 'i' => {
                        let sgn = if iv < 0 { "-" } else { pos_sign };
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
                if let Some(min_d) = prec_opt {
                    if min_d == 0 && digits == "0" {
                        digits.clear();
                    } else if digits.len() < min_d {
                        digits =
                            format!("{}{digits}", "0".repeat(min_d.saturating_sub(digits.len())));
                    }
                }
                Ok(apply_sprintf_padding(
                    sign_str,
                    radix_pref,
                    &digits,
                    width_usize,
                    left_align,
                    zero_pad && prec_opt.is_none(),
                    false,
                ))
            }
            _ => {
                // Floating-point conversions: `f`, `F`, `e`, `E`, `g`, `G`, `a`, `A`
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
                        width_usize,
                        left_align,
                        false,
                        true,
                    ));
                }
                if rd.is_nan_not_na() {
                    return Ok(apply_sprintf_padding(
                        "",
                        "",
                        "NaN",
                        width_usize,
                        left_align,
                        false,
                        true,
                    ));
                }
                let fv = rd.to_f64();
                let is_neg = fv.is_sign_negative();
                let sign_str = if is_neg { "-" } else { pos_sign };
                if fv.is_infinite() {
                    return Ok(apply_sprintf_padding(
                        sign_str,
                        "",
                        "Inf",
                        width_usize,
                        left_align,
                        false,
                        true,
                    ));
                }
                let abs_v = fv.abs();
                match conv.spec {
                    'a' | 'A' => {
                        let upper = conv.spec == 'A';
                        let full =
                            format_ieee_hex_float_unsigned(abs_v, prec_opt, upper, conv.alt_hash);
                        let ox = if upper { "0X" } else { "0x" };
                        let body = full.strip_prefix(ox).unwrap_or(&full);
                        Ok(apply_sprintf_padding(
                            sign_str,
                            ox,
                            body,
                            width_usize,
                            left_align,
                            zero_pad,
                            false,
                        ))
                    }
                    'e' | 'E' => {
                        let prec = prec_opt.unwrap_or(6);
                        let body = format_c99_scientific_unsigned(
                            abs_v,
                            prec,
                            conv.spec == 'E',
                            conv.alt_hash,
                            false,
                        );
                        Ok(apply_sprintf_padding(
                            sign_str,
                            "",
                            &body,
                            width_usize,
                            left_align,
                            zero_pad,
                            false,
                        ))
                    }
                    'g' | 'G' => {
                        let prec = prec_opt.unwrap_or(6).max(1);
                        let body = format_c99_general_unsigned(
                            abs_v,
                            prec,
                            conv.spec == 'G',
                            conv.alt_hash,
                        );
                        Ok(apply_sprintf_padding(
                            sign_str,
                            "",
                            &body,
                            width_usize,
                            left_align,
                            zero_pad,
                            false,
                        ))
                    }
                    _ => {
                        let prec = prec_opt.unwrap_or(6);
                        let mut body = format!("{abs_v:.prec$}");
                        if prec == 0 && conv.alt_hash {
                            body.push('.');
                        }
                        Ok(apply_sprintf_padding(
                            sign_str,
                            "",
                            &body,
                            width_usize,
                            left_align,
                            zero_pad,
                            false,
                        ))
                    }
                }
            }
        }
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
    fn eval_encoding_get(args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
    /// * `args` - Evaluated `[x, value]` arguments.
    ///
    /// # Returns
    /// Invisible relabeled character vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::EncodingConversionFailed`] (`E1103`) on invalid encoding labels
    /// or runtime error if `x` / `value` is not a character vector.
    fn eval_encoding_set(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
        let _ = &mut self.cow_copies;
        Ok(EvalOutput::invis(build_encoded_chr_rval(relabeled, {
            attrs.custom.remove(HIDDEN_ENC_ATTR_KEY);
            attrs
        })))
    }

    /// Evaluates `enc2utf8(x)` and `enc2native(x)` (identical on R 4.6 `UTF-8` native sessions).
    ///
    /// # Arguments
    /// * `args` - Evaluated `[x]` argument.
    ///
    /// # Returns
    /// `UTF-8`-normalized character [`EvalOutput`] preserving attributes.
    ///
    /// # Errors
    /// Returns runtime error if `x` is not a character vector.
    fn eval_enc_to_utf8(args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
    /// Logical vector (`NA_character_` -> `TRUE`, matching R 4.6 `validUTF8(NA_character_) == TRUE`!).
    ///
    /// # Errors
    /// Returns runtime error if `x` is not a character vector.
    fn eval_valid_utf8_or_enc(utf8_only: bool, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
    /// * `args` - Evaluated `[x]` argument.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Integer code-point vector [`EvalOutput`].
    ///
    /// # Errors
    /// Rejects non-character or length-0 inputs and `"bytes"` / invalid `UTF-8` sequences.
    fn eval_utf8_to_int(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let (vb, chrs) = require_chr_vecbox(x, "argument must be a character vector of length 1")?;
        let elems = extract_encoded_from_known_chr(vb, chrs);
        if elems.is_empty() {
            return Err(rt_err("argument must be a character vector of length 1").into());
        }
        let mut warns = Vec::new();
        if elems.len() > 1 {
            warns.push("argument should be a character vector of length 1\nall but the first element will be ignored");
        }
        self.flush_warnings(warns, env_id)?;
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
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Character [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid code-point (`E1103`) or coercion errors.
    fn eval_int_to_utf8(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let multiple = opt_bool_arg(self, args, "multiple", 1, false)?;
        let allow_surrogates = opt_bool_arg(self, args, "allow_surrogate_pairs", 2, false)?;
        let mut warns = Vec::new();
        let ints = to_int_vec(x, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let codes: Vec<Option<i32>> = ints.into_iter().map(RInteger::to_finite_i32).collect();
        let strings = codepoints_to_utf8_strings(&codes, multiple, allow_surrogates)?;
        Ok(EvalOutput::vis(RVal::chr_vec(strings)))
    }

    /// Evaluates `iconv(x, from = "", to = "", sub = NA, mark = TRUE, toRaw = FALSE)`.
    ///
    /// Supports both character vectors AND lists of `raw` byte vectors (`x`) as well as
    /// `toRaw = TRUE` (returning a `list` of `raw` vectors / `NULL` on `NA`!).
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Character vector (`toRaw = FALSE`) or `list` of `raw` byte vectors (`toRaw = TRUE`).
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::EncodingConversionFailed`] (`E1103`) on unsupported charset names.
    fn eval_iconv(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let from_str = opt_str_arg(args, "from", 1, "")?;
        let to_str = opt_str_arg(args, "to", 2, "")?;
        let sub_policy = match Self::arg_by_tag_or_pos(args, "sub", 3)
            .filter(|v| !matches!(v, RVal::MissingArg))
        {
            None => IconvSubPolicy::ReturnNa,
            Some(sv) => {
                let chrs = to_chr_vec(sv)?;
                let first = chrs.first().cloned().flatten();
                IconvSubPolicy::from_r_arg(first.as_deref())
            }
        };
        let mark = opt_bool_arg(self, args, "mark", 4, true)?;
        let to_raw = opt_bool_arg(self, args, "toRaw", 5, false)?;

        let explicit_from = if from_str.trim().is_empty() {
            None
        } else {
            Some(CanonicalCharset::parse(&from_str)?)
        };
        let target_spec = IconvTargetSpec::parse(&to_str)?;

        let input_elems: Vec<Option<EncodedStringElem>> = if let RVal::List(lb) = x {
            let mut raw_items = Vec::with_capacity(lb.elems.len());
            for el in &lb.elems {
                match el {
                    RVal::Null => raw_items.push(None),
                    RVal::Atomic(vb) => {
                        let AtomicStorage::Raw(bytes) = &vb.storage else {
                            return Err(rt_err(
                                "'x' must be a character vector or a list of raw vectors",
                            )
                            .into());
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
                        )
                        .into());
                    }
                }
            }
            raw_items
        } else {
            extract_encoded_chr_vec(x)?
        };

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
    fn eval_char_to_raw(args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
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
    /// * `args` - Evaluated `[x, multiple]` arguments.
    ///
    /// # Returns
    /// Character [`EvalOutput`] preserving exact non-NUL bytes (`Encoding == "UTF-8"` if valid non-ASCII `UTF-8`, else `"unknown"`).
    ///
    /// # Errors
    /// Returns runtime error if `x` is not a `raw` vector or contains embedded `0x00` bytes when `multiple = FALSE`.
    fn eval_raw_to_char(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
        let bytes = if let RVal::Atomic(vb) = x
            && let AtomicStorage::Raw(b) = &vb.storage
        {
            b
        } else {
            return Err(rt_err("argument 'x' must be a raw vector").into());
        };
        let multiple = opt_bool_arg(self, args, "multiple", 1, false)?;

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
    /// * `locale_state` - Active [`rook_rt::SessionLocaleState`].
    /// * `args` - Evaluated `[category]` argument.
    ///
    /// # Returns
    /// Character scalar [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `category` errors.
    fn eval_sys_getlocale(
        locale_state: &rook_rt::SessionLocaleState,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let cat_str = opt_str_arg(args, "category", 0, "LC_ALL")?;
        let cat = LocaleCategory::from_r_str(&cat_str)?;
        Ok(EvalOutput::vis(RVal::scalar_str(locale_state.get(cat))))
    }

    /// Evaluates `Sys.setlocale(category = "LC_ALL", locale = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `[category, locale]` arguments.
    /// * `env_id` - Active environment id for warning emission on unsupported locales.
    ///
    /// # Returns
    /// Character scalar [`EvalOutput`] (`""` with warning if `locale` cannot be honored).
    ///
    /// # Errors
    /// Propagates invalid `category` errors.
    fn eval_sys_setlocale(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cat_str = opt_str_arg(args, "category", 0, "LC_ALL")?;
        let req_locale = opt_str_arg(args, "locale", 1, "")?;
        let cat = LocaleCategory::from_r_str(&cat_str)?;
        if let Some(applied) = self.locale.set(cat, &req_locale) {
            Ok(EvalOutput::vis(RVal::scalar_str(applied)))
        } else {
            self.flush_warnings(
                vec!["OS reports request to set locale cannot be honored"],
                env_id,
            )?;
            Ok(EvalOutput::vis(RVal::scalar_str("")))
        }
    }
}
