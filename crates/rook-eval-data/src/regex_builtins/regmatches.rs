// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Match-descriptor extraction (`regmatches`) and splicing replacement (`regmatches<-`).

use super::parse_bool_flag;
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_list_elems};
use rook_eval_core::value::{AtomicStorage, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_text::{ByteSpan, extract_index_span_str, index_span_to_byte_span};
use std::rc::Rc;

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

/// Unpacks an integer match descriptor [`RVal`] and its `"match.length"` / `"useBytes"` attributes.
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

/// Resolves ordered, non-overlapping [`ByteSpan`]s from `(starts, lengths)`.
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

/// Slices `s[start..end]` as UTF-8 (or lossy UTF-8 when `useBytes` cuts inside a codepoint).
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
/// Extracted `character` vector or `list` of `character` vectors/matrices.
///
/// # Errors
/// Propagates missing argument, length mismatch, missing `"match.length"`, or overlapping-span errors.
pub(super) fn eval_regmatches_extract(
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

    if let RVal::List(mlb) = m_val {
        Ok(extract_list_regmatches(&chrs, mlb, invert, warns)?)
    } else {
        Ok(extract_atomic_regmatches(&chrs, m_val, invert, warns)?)
    }
}

/// Extracts `regmatches` when `m` is an atomic `regexpr` descriptor vector.
///
/// # Arguments
/// * `chrs` - Input character elements.
/// * `m_val` - Atomic match descriptor [`RVal`].
/// * `invert` - Invert extraction when `true`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted character vector or list [`RVal`].
///
/// # Errors
/// Propagates invalid match descriptor or out-of-bounds span errors.
fn extract_atomic_regmatches(
    chrs: &[Option<String>],
    m_val: &RVal,
    invert: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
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
    Ok(RVal::list_with_names(out_list, None))
}

/// Extracts `regmatches` when `m` is a list of `gregexpr` / `regexec` / `gregexec` descriptors.
///
/// # Arguments
/// * `chrs` - Input character elements.
/// * `mlb` - Match descriptor [`ListBox`].
/// * `invert` - Invert extraction when `true`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// List of extracted character vectors/matrices [`RVal`].
///
/// # Errors
/// Propagates invalid match descriptor, overlapping-span, or out-of-bounds span errors.
fn extract_list_regmatches(
    chrs: &[Option<String>],
    mlb: &ListBox,
    invert: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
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
                return Err(rt_err("need non-overlapping matches for 'invert = TRUE'"));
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
        } else if is_no_match {
            out_list.push(RVal::chr_vec(Vec::new()));
        } else {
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
/// * `invert` - `false` to replace `spans`, `true` to replace gaps.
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
pub(super) fn eval_regmatches_assign(
    vm: &Vm,
    args: Vec<(Option<String>, RVal)>,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let (x_val, m_val, value_val, invert) = parse_regmatches_assign_args(vm, args)?;
    let orig_names = x_val.attrs().and_then(|a| a.names.clone());
    let mut chrs = to_chr_vec(&x_val)?;
    let m_len = usize::try_from(m_val.r_len_u64()).unwrap_or(0);
    if chrs.len() != m_len {
        return Err(rt_err("'x' and 'm' must have the same length").into());
    }

    if !matches!(m_val, RVal::List(_)) && !invert {
        assign_atomic_direct_regmatches(&mut chrs, &m_val, &value_val, warns)?;
    } else {
        assign_list_or_inverted_regmatches(&mut chrs, &m_val, &value_val, invert, warns)?;
    }

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(chrs),
        RAttrs {
            names: orig_names,
            ..RAttrs::default()
        },
    ))))
}

/// Parses `(x, m, value, invert)` from `regmatches<-` tagged and positional arguments.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(x_val, m_val, value_val, invert)`.
///
/// # Errors
/// Propagates missing required argument or invalid `invert` logical condition errors.
fn parse_regmatches_assign_args(
    vm: &Vm,
    args: Vec<(Option<String>, RVal)>,
) -> FlowResult<(RVal, RVal, RVal, bool)> {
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
    Ok((x_val, m_val, value_val, invert))
}

/// Applies `regmatches<-` in place for atomic `regexpr` descriptors when `invert = FALSE`.
///
/// # Arguments
/// * `chrs` - Mutable input character vector.
/// * `m_val` - Atomic match descriptor [`RVal`].
/// * `value_val` - Replacement character vector [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates empty replacement, invalid descriptor, or out-of-bounds span errors.
fn assign_atomic_direct_regmatches(
    chrs: &mut [Option<String>],
    m_val: &RVal,
    value_val: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let dec = decode_match_descriptor(m_val, warns)?;
    let val_chrs = to_chr_vec(value_val)?;
    let mut rep_cursor = 0_usize;
    for (i, slot) in chrs.iter_mut().enumerate() {
        let st_r = dec.starts.get(i).copied().unwrap_or(RInteger::NA);
        let ln_r = dec.lengths.get(i).copied().unwrap_or(RInteger::NA);
        if let (Some(s), Some(st)) = (slot.clone(), st_r.to_finite_i32())
            && st >= 1
        {
            if val_chrs.is_empty() {
                return Err(rt_err("'value' must have positive length"));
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
    Ok(())
}

/// Applies `regmatches<-` in place when `m` is a list or `invert = TRUE`.
///
/// # Arguments
/// * `chrs` - Mutable input character vector.
/// * `m_val` - Match descriptor [`RVal`].
/// * `value_val` - Replacement list/vector [`RVal`].
/// * `invert` - Invert replacement mode.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates empty replacement, overlapping-span, or slot count mismatch errors.
fn assign_list_or_inverted_regmatches(
    chrs: &mut [Option<String>],
    m_val: &RVal,
    value_val: &RVal,
    invert: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let val_items = to_list_elems(value_val)?;
    if !chrs.is_empty() && val_items.is_empty() {
        return Err(rt_err("'value' must have positive length"));
    }

    if let RVal::List(mlb) = m_val {
        for (i, (slot, item_m)) in chrs.iter_mut().zip(mlb.elems.iter()).enumerate() {
            let dec = decode_match_descriptor(item_m, warns)?;
            if dec.starts.iter().any(|r| r.is_na()) || dec.lengths.iter().any(|r| r.is_na()) {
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
        let dec = decode_match_descriptor(m_val, warns)?;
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
    Ok(())
}
