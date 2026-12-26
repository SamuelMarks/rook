// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! IEEE-754 and endian-swapping `readBin()` and `writeBin()` binary stream codecs.

use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{
    to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_raw_vec,
};
use rook_eval_core::core_types::{ScopedConn, opt_bool_arg, opt_str_arg};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::RDS_WIRE_NA_REAL_BITS;

/// Sentinel IEEE-754 single-precision (`f32`) quiet `NaN` word used for 4-byte `NA_real_` in `writeBin`/`readBin`.
const F32_WIRE_NA_BITS: u32 = 0x7fc0_07a2;

/// Byte-order selector for `readBin` and `writeBin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndianMode {
    /// Little-endian byte order (`"little"`, host default on `x86_64`/`aarch64`/`wasm32`).
    Little,
    /// Big-endian network byte order (`"big"` or `"swap"` on little-endian hosts).
    Big,
}

impl EndianMode {
    /// Parses an R `endian = c("little", "big", "swap")` parameter.
    ///
    /// # Arguments
    /// * `s` - Endian label string.
    ///
    /// # Returns
    /// Validated [`EndianMode`].
    ///
    /// # Errors
    /// Returns [`rook_eval_core::value::EvalFlow::Error`] on unrecognized endian string.
    pub fn from_r_str(s: &str) -> FlowResult<Self> {
        match s.trim() {
            "little" => Ok(Self::Little),
            "big" | "swap" => Ok(Self::Big),
            other => Err(rt_err(format!("unknown 'endian' value '{other}'")).into()),
        }
    }
}

/// Converts an IEEE-754 binary64 `f64` into exact round-to-nearest-even binary32 `f32` bits without `as` casts.
///
/// Handles signed zeros, infinities, `NaN` payloads, normal numbers, mantissa carry into infinity,
/// subnormals, tie-to-even rounding, and subnormal-to-normal carry in pure integer bit arithmetic.
///
/// # Arguments
/// * `val` - Input IEEE-754 double-precision float.
///
/// # Returns
/// Exact IEEE-754 single-precision 32-bit representation (`f32::from_bits(bits)`).
#[must_use]
pub fn f64_to_f32_bits(val: f64) -> u32 {
    let bits = val.to_bits();
    let sign = u32::try_from(bits >> 63).unwrap_or(0) << 31;
    let exp64 = i32::try_from((bits >> 52) & 0x7FF).unwrap_or(0);
    let mant64 = bits & 0x000F_FFFF_FFFF_FFFF;

    if exp64 == 0x7FF {
        if mant64 == 0 {
            return sign | 0x7F80_0000;
        }
        let payload = u32::try_from(mant64 >> 29).unwrap_or(0);
        return sign | 0x7FC0_0000 | (payload & 0x003F_FFFF);
    }
    if exp64 == 0 {
        return sign;
    }

    let exp32 = exp64.saturating_sub(896);
    if exp32 >= 0xFF {
        return sign | 0x7F80_0000;
    }

    let sig53 = mant64 | (1_u64 << 52);
    if exp32 >= 1 {
        let trunc24 = sig53 >> 29;
        let rem29 = sig53 & ((1_u64 << 29) - 1);
        let half = 1_u64 << 28;
        let round_up = rem29 > half || (rem29 == half && (trunc24 & 1) != 0);
        let rounded = trunc24.saturating_add(u64::from(round_up));
        let exp_word = u32::try_from(exp32).unwrap_or(0) << 23;
        let mant_delta = u32::try_from(rounded.saturating_sub(1_u64 << 23)).unwrap_or(0);
        return sign | exp_word.saturating_add(mant_delta);
    }

    let shift = 30_i32.saturating_sub(exp32);
    if shift >= 54 {
        return sign;
    }
    let sh = u32::try_from(shift).unwrap_or(54);
    let trunc = if sh == 53 { 0 } else { sig53 >> sh };
    let rem_mask = (1_u64 << sh).saturating_sub(1);
    let rem = sig53 & rem_mask;
    let half = 1_u64 << sh.saturating_sub(1);
    let round_up = rem > half || (rem == half && (trunc & 1) != 0);
    let rounded = trunc.saturating_add(u64::from(round_up));
    sign | u32::try_from(rounded).unwrap_or(0)
}

/// Evaluates `writeBin(object, con, size = NA_integer_, endian = .Platform$endian, useBytes = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `raw` vector when `con` is a raw vector, else `invisible(NULL)`.
///
/// # Errors
/// Propagates invalid `size`, `endian`, coercion, or connection write errors.
pub fn eval_write_bin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
    let default_raw = RVal::raw_vec(Vec::new());
    let con_arg = Vm::arg_by_tag_or_pos(args, "con", 1).unwrap_or(&default_raw);
    let mut warns = Vec::new();
    let size_opt: Option<usize> = Vm::arg_by_tag_or_pos(args, "size", 2)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .and_then(|s| usize::try_from(s).ok());
    let endian_str = opt_str_arg(args, "endian", 3, "little")?;
    let endian = EndianMode::from_r_str(&endian_str)?;

    let bytes = encode_binary_payload(obj, size_opt, endian, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;

    if con_arg.typeof_str() == "raw" {
        return Ok(EvalOutput::vis(RVal::raw_vec(bytes)));
    }
    let scoped: ScopedConn = vm.acquire_scoped_conn(con_arg, "wb")?;
    let res = vm
        .connections
        .require_writable(scoped.id)
        .and_then(|wc| vm.connections.write_bytes(wc, &bytes, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `readBin(con, what, n = 1L, size = NA_integer_, signed = TRUE, endian = .Platform$endian)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Decoded atomic vector [`FlowResult`].
///
/// # Errors
/// Propagates invalid `what`/`size`/`endian` or connection read errors.
pub fn eval_read_bin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let con_arg = Vm::arg_by_tag_or_pos(args, "con", 0).unwrap_or(&RVal::Null);
    let what_arg = Vm::arg_by_tag_or_pos(args, "what", 1).unwrap_or(&RVal::Null);
    let what_kind = resolve_what_type_name(what_arg)?;
    let n = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "n", 2), env_id)?
        .unwrap_or(1);
    let mut warns = Vec::new();
    let size_opt: Option<usize> = Vm::arg_by_tag_or_pos(args, "size", 3)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .and_then(|s| usize::try_from(s).ok());
    let signed = opt_bool_arg(vm, args, "signed", 4, true)?;
    let endian_str = opt_str_arg(args, "endian", 5, "little")?;
    let endian = EndianMode::from_r_str(&endian_str)?;
    let decode_cfg = BinaryDecodeCfg {
        what_kind,
        n,
        size_opt,
        signed,
        endian,
    };

    if con_arg.typeof_str() == "raw" {
        let raw = to_raw_vec(con_arg, &mut warns).unwrap_or_default();
        let (decoded, _) = decode_binary_payload(&raw, decode_cfg)?;
        return Ok(EvalOutput::vis(decoded));
    }

    let scoped = vm.acquire_scoped_conn(con_arg, "rb")?;
    let res = (|| -> FlowResult<RVal> {
        let rc = vm.connections.require_readable(scoped.id)?;
        let rec_cursor_before = vm
            .connections
            .get_allocated(scoped.id)
            .map_or(0, |r| r.cursor);
        let remaining = vm.connections.read_bytes(rc, None, &mut vm.io_host)?;
        let (decoded, consumed) = decode_binary_payload(&remaining, decode_cfg)?;
        let _ = vm.connections.get_allocated_mut(scoped.id).map(|rec| {
            if !rec.buffer.is_empty() {
                rec.cursor = rec_cursor_before
                    .saturating_add(consumed)
                    .min(rec.buffer.len());
            }
        });
        Ok(decoded)
    })();
    vm.release_scoped_conn(scoped);
    Ok(EvalOutput::vis(res?))
}

/// Encodes an atomic [`RVal`] into raw binary bytes for `writeBin`.
///
/// # Arguments
/// * `obj` - Atomic value to encode.
/// * `size_opt` - Optional explicit element byte width (`1`, `2`, `4`, or `8`).
/// * `endian` - [`EndianMode`].
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Encoded byte vector.
///
/// # Errors
/// Returns runtime error on unsupported `size` or non-atomic `obj`.
fn encode_binary_payload(
    obj: &RVal,
    size_opt: Option<usize>,
    endian: EndianMode,
    warns: &mut Vec<&'static str>,
) -> FlowResult<Vec<u8>> {
    let big = endian == EndianMode::Big;
    match obj.typeof_str() {
        "raw" => Ok(to_raw_vec(obj, warns).unwrap_or_default()),
        "character" => {
            let mut out = Vec::new();
            for opt in to_chr_vec(obj).unwrap_or_default() {
                out.extend_from_slice(opt.as_deref().unwrap_or("NA").as_bytes());
                out.push(0);
            }
            Ok(out)
        }
        "logical" => {
            let sz = size_opt.unwrap_or(4);
            let mut out = Vec::new();
            for lv in to_lgl_vec(obj).unwrap_or_default() {
                let code: i32 = match lv {
                    RLogical::False => 0,
                    RLogical::True => 1,
                    RLogical::Na => i32::MIN,
                };
                push_int_bytes(&mut out, code, sz, big)?;
            }
            Ok(out)
        }
        "integer" => {
            let sz = size_opt.unwrap_or(4);
            let mut out = Vec::new();
            for iv in to_int_vec(obj, warns)? {
                let code = iv.to_finite_i32().unwrap_or(i32::MIN);
                push_int_bytes(&mut out, code, sz, big)?;
            }
            Ok(out)
        }
        "complex" => {
            let mut out = Vec::new();
            for cv in to_cplx_vec(obj, warns).unwrap_or_default() {
                push_f64_word_bytes(&mut out, cv.re, big);
                push_f64_word_bytes(&mut out, cv.im, big);
            }
            Ok(out)
        }
        "double" => {
            let sz = size_opt.unwrap_or(8);
            let mut out = Vec::new();
            for dv in to_dbl_vec(obj, warns)? {
                push_double_bytes(&mut out, dv, sz, big)?;
            }
            Ok(out)
        }
        other => Err(rt_err(format!("cannot writeBin object of type '{other}'")).into()),
    }
}

/// Appends one integer `val` of byte width `size` (`1`, `2`, or `4`) into `out`.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `val` - 32-bit signed integer (`i32::MIN` for `NA_integer_`).
/// * `size` - Element byte width (`1`, `2`, or `4`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// `Ok(())` after appending the encoded integer bytes.
///
/// # Errors
/// Returns runtime error if `size` is not `1`, `2`, or `4`.
fn push_int_bytes(out: &mut Vec<u8>, val: i32, size: usize, big: bool) -> FlowResult<()> {
    match size {
        1 => {
            let [b0, ..] = val.to_le_bytes();
            out.push(b0);
            Ok(())
        }
        2 => {
            let [b0, b1, ..] = val.to_le_bytes();
            let v16 = i16::from_le_bytes([b0, b1]);
            let b = if big {
                v16.to_be_bytes()
            } else {
                v16.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        4 => {
            let b = if big {
                val.to_be_bytes()
            } else {
                val.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        other => Err(rt_err(format!("size {other} is unknown on this machine")).into()),
    }
}

/// Appends one [`RDouble`] of byte width `size` (`4` or `8`) into `out`, preserving `NA_real_`.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `d` - [`RDouble`] scalar.
/// * `size` - Element byte width (`4` or `8`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// `Ok(())` after appending the IEEE-754 floating-point bytes.
///
/// # Errors
/// Returns runtime error if `size` is not `4` or `8`.
fn push_double_bytes(out: &mut Vec<u8>, d: RDouble, size: usize, big: bool) -> FlowResult<()> {
    match size {
        4 => {
            let bits32 = if d.is_na_real() {
                F32_WIRE_NA_BITS
            } else if d.is_nan_not_na() {
                f32::NAN.to_bits()
            } else {
                f64_to_f32_bits(d.to_f64())
            };
            let b = if big {
                bits32.to_be_bytes()
            } else {
                bits32.to_le_bytes()
            };
            out.extend_from_slice(&b);
            Ok(())
        }
        8 => {
            push_f64_word_bytes(out, d, big);
            Ok(())
        }
        other => Err(rt_err(format!("size {other} is unknown for double in writeBin")).into()),
    }
}

/// Appends one 8-byte IEEE-754 [`RDouble`] word into `out` preserving the `0x7ff0_0000_0000_07a2` `NA_real_` payload.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `d` - [`RDouble`] scalar.
/// * `big` - `true` for big-endian, `false` for little-endian.
fn push_f64_word_bytes(out: &mut Vec<u8>, d: RDouble, big: bool) {
    let bits64 = if d.is_na_real() {
        RDS_WIRE_NA_REAL_BITS
    } else {
        d.to_bits()
    };
    let b = if big {
        bits64.to_be_bytes()
    } else {
        bits64.to_le_bytes()
    };
    out.extend_from_slice(&b);
}

/// Resolves the `what` argument of `readBin` (character name or prototype vector) to a canonical type token.
///
/// # Arguments
/// * `what` - `what` [`RVal`].
///
/// # Returns
/// Static canonical R storage mode string.
///
/// # Errors
/// Returns runtime error on unrecognized `what` string.
fn resolve_what_type_name(what: &RVal) -> FlowResult<&'static str> {
    if what.typeof_str() == "character" {
        let chrs = to_chr_vec(what).unwrap_or_default();
        if let Some(Some(label)) = chrs.first() {
            return match label.as_str() {
                "numeric" | "double" => Ok("double"),
                "integer" | "int" => Ok("integer"),
                "logical" => Ok("logical"),
                "raw" => Ok("raw"),
                "complex" => Ok("complex"),
                "character" => Ok("character"),
                other => {
                    Err(rt_err(format!("unrecognized 'what' mode '{other}' in readBin")).into())
                }
            };
        }
    }
    match what.typeof_str() {
        "double" => Ok("double"),
        "integer" => Ok("integer"),
        "logical" => Ok("logical"),
        "raw" => Ok("raw"),
        "complex" => Ok("complex"),
        "character" => Ok("character"),
        other => Err(rt_err(format!("cannot readBin into type '{other}'")).into()),
    }
}

/// Configuration bundle for [`decode_binary_payload`].
#[derive(Clone, Copy)]
struct BinaryDecodeCfg {
    /// Target canonical type (`"raw"`, `"logical"`, `"integer"`, `"double"`, `"complex"`, `"character"`).
    what_kind: &'static str,
    /// Maximum element count `n`.
    n: usize,
    /// Optional explicit element byte width (`1`, `2`, `4`, or `8`).
    size_opt: Option<usize>,
    /// Signed vs unsigned decoding for `1`- and `2`-byte integers.
    signed: bool,
    /// Target [`EndianMode`].
    endian: EndianMode,
}

/// Decodes up to `cfg.n` elements of `cfg.what_kind` from `bytes` for `readBin`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
/// * `cfg` - [`BinaryDecodeCfg`] decoding parameters.
///
/// # Returns
/// Pair `(decoded_rval, consumed_byte_count)`.
///
/// # Errors
/// Returns runtime error if `cfg.size_opt` is invalid for `cfg.what_kind`.
fn decode_binary_payload(bytes: &[u8], cfg: BinaryDecodeCfg) -> FlowResult<(RVal, usize)> {
    let big = cfg.endian == EndianMode::Big;
    match cfg.what_kind {
        "raw" => {
            let take = bytes.len().min(cfg.n);
            Ok((
                RVal::raw_vec(bytes.get(..take).unwrap_or(&[]).to_vec()),
                take,
            ))
        }
        "character" => Ok(decode_nul_strings(bytes, cfg.n)),
        "logical" => decode_int_family(bytes, cfg, true),
        "integer" => decode_int_family(bytes, cfg, false),
        "complex" => {
            let avail = (bytes.len().checked_div(16).unwrap_or(0)).min(cfg.n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let base = i.saturating_mul(16);
                let re_b = bytes.get(base..base.saturating_add(8)).unwrap_or(&[]);
                let im_b = bytes
                    .get(base.saturating_add(8)..base.saturating_add(16))
                    .unwrap_or(&[]);
                out.push(RComplex::new(
                    read_double_chunk(re_b, 8, big),
                    read_double_chunk(im_b, 8, big),
                ));
            }
            Ok((RVal::cplx_vec(out), avail.saturating_mul(16)))
        }
        _ => {
            let sz = cfg.size_opt.unwrap_or(8);
            if !matches!(sz, 4 | 8) {
                return Err(rt_err(format!("size {sz} is unknown for double in readBin")).into());
            }
            let avail = (bytes.len().checked_div(sz).unwrap_or(0)).min(cfg.n);
            let mut out = Vec::with_capacity(avail);
            for i in 0..avail {
                let chunk = bytes
                    .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                    .unwrap_or(&[]);
                out.push(read_double_chunk(chunk, sz, big));
            }
            Ok((RVal::dbl_vec(out), avail.saturating_mul(sz)))
        }
    }
}

/// Decodes up to `n` NUL-terminated UTF-8 strings from `bytes`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
/// * `n` - Maximum string count.
///
/// # Returns
/// `(character_rval, consumed_byte_count)`.
fn decode_nul_strings(bytes: &[u8], n: usize) -> (RVal, usize) {
    let mut cur: usize = 0;
    let mut out = Vec::new();
    while cur < bytes.len() && out.len() < n {
        let rem = bytes.get(cur..).unwrap_or(&[]);
        let (slice, step) = rem
            .iter()
            .position(|&b| b == 0)
            .map_or((rem, rem.len()), |nul| {
                (rem.get(..nul).unwrap_or(&[]), nul.saturating_add(1))
            });
        out.push(Some(String::from_utf8_lossy(slice).into_owned()));
        cur = cur.saturating_add(step);
    }
    (RVal::chr_vec(out), cur)
}

/// Decodes `1`-, `2`-, or `4`-byte `logical` or `integer` chunks from `bytes`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
/// * `cfg` - [`BinaryDecodeCfg`].
/// * `as_logical` - `true` for `logical`, `false` for `integer`.
///
/// # Returns
/// `(decoded_rval, consumed_byte_count)`.
///
/// # Errors
/// Returns runtime error if element size is not `1`, `2`, or `4`.
fn decode_int_family(
    bytes: &[u8],
    cfg: BinaryDecodeCfg,
    as_logical: bool,
) -> FlowResult<(RVal, usize)> {
    let sz = cfg.size_opt.unwrap_or(4);
    if !matches!(sz, 1 | 2 | 4) {
        let label = if as_logical { "logical" } else { "integer" };
        return Err(rt_err(format!("size {sz} is unknown for {label} in readBin")).into());
    }
    let big = cfg.endian == EndianMode::Big;
    let avail = (bytes.len().checked_div(sz).unwrap_or(0)).min(cfg.n);
    if as_logical {
        let mut out = Vec::with_capacity(avail);
        for i in 0..avail {
            let chunk = bytes
                .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                .unwrap_or(&[]);
            let lv = match read_int_chunk(chunk, sz, true, big) {
                0 => RLogical::False,
                i32::MIN => RLogical::Na,
                _ => RLogical::True,
            };
            out.push(lv);
        }
        Ok((RVal::lgl_vec(out), avail.saturating_mul(sz)))
    } else {
        let mut out = Vec::with_capacity(avail);
        for i in 0..avail {
            let chunk = bytes
                .get(i.saturating_mul(sz)..i.saturating_add(1).saturating_mul(sz))
                .unwrap_or(&[]);
            let iv = read_int_chunk(chunk, sz, cfg.signed, big);
            out.push(RInteger::from_finite_i32(iv).unwrap_or(RInteger::NA));
        }
        Ok((RVal::int_vec(out), avail.saturating_mul(sz)))
    }
}

/// Decodes one `1`-, `2`-, or `4`-byte integer chunk into `i32`.
///
/// # Arguments
/// * `chunk` - Slice of length `size`.
/// * `size` - Byte width (`1`, `2`, or `4`).
/// * `signed` - Signed vs unsigned interpretation for `1` and `2` bytes.
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// Decoded `i32`.
fn read_int_chunk(chunk: &[u8], size: usize, signed: bool, big: bool) -> i32 {
    match size {
        1 => {
            let b = chunk.first().copied().unwrap_or(0);
            if signed {
                i32::from(i8::from_ne_bytes([b]))
            } else {
                i32::from(b)
            }
        }
        2 => {
            let arr = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
            ];
            if signed {
                i32::from(if big {
                    i16::from_be_bytes(arr)
                } else {
                    i16::from_le_bytes(arr)
                })
            } else {
                i32::from(if big {
                    u16::from_be_bytes(arr)
                } else {
                    u16::from_le_bytes(arr)
                })
            }
        }
        _ => {
            let arr = [
                chunk.first().copied().unwrap_or(0),
                chunk.get(1).copied().unwrap_or(0),
                chunk.get(2).copied().unwrap_or(0),
                chunk.get(3).copied().unwrap_or(0),
            ];
            if big {
                i32::from_be_bytes(arr)
            } else {
                i32::from_le_bytes(arr)
            }
        }
    }
}

/// Decodes one `4`- or `8`-byte IEEE-754 chunk into [`RDouble`], preserving `0x7ff0_0000_0000_07a2` <-> [`RDouble::NA`].
///
/// # Arguments
/// * `chunk` - Slice of length `4` or `8`.
/// * `size` - Byte width (`4` or `8`).
/// * `big` - `true` for big-endian, `false` for little-endian.
///
/// # Returns
/// Decoded [`RDouble`].
fn read_double_chunk(chunk: &[u8], size: usize, big: bool) -> RDouble {
    if size == 4 {
        let arr = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
            chunk.get(3).copied().unwrap_or(0),
        ];
        let bits = if big {
            u32::from_be_bytes(arr)
        } else {
            u32::from_le_bytes(arr)
        };
        if bits == F32_WIRE_NA_BITS {
            return RDouble::NA;
        }
        let f = f32::from_bits(bits);
        if f.is_nan() {
            return RDouble::NAN;
        }
        RDouble::from_f64(f64::from(f))
    } else {
        let arr = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
            chunk.get(3).copied().unwrap_or(0),
            chunk.get(4).copied().unwrap_or(0),
            chunk.get(5).copied().unwrap_or(0),
            chunk.get(6).copied().unwrap_or(0),
            chunk.get(7).copied().unwrap_or(0),
        ];
        let bits = if big {
            u64::from_be_bytes(arr)
        } else {
            u64::from_le_bytes(arr)
        };
        if (bits & 0x7ff0_0000_0000_0000) == 0x7ff0_0000_0000_0000 && (bits & 0xffff_ffff) == 0x07a2
        {
            RDouble::NA
        } else {
            RDouble::from_raw_bits(bits)
        }
    }
}
