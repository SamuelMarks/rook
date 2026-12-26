// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Compact string-pool, varint, and `CompiledClosurePlan` codec for `ROOKAOT\x02` (`.rookb`) bundles.

/// Bounds-checked `ROOKAOT\x02` `RVal` and `CompiledClosurePlan` binary deserializer.
///
mod decoder;

/// Exhaustive 58-variant `FastRegOp` binary serializer for `V2Encoder`.
///
mod encode_ops;

/// Single-pass `ROOKAOT\x02` string-pool and `CompiledClosurePlan` binary serializer.
///
mod encoder;

use crate::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, FastArithKind, FastCmpKind, FastMath1Op, FastUnaryKind,
    I32ArithKind, RegIdx, classify_closure_purity, compile_closure_plan, is_guarded_base_primitive,
    try_upgrade_self_plan_with_kernels,
};
use rook_error::{RookError, RookResult};
use rook_eval_core::value::{ClosureVal, FormalSpec, LangCall, RAttrs, RVal};
use rook_eval_core::vm::Vm;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Boxed fallback `(Option<String>, RVal)` call argument slice.
pub(super) type RawArgSlice = Box<[(Option<String>, RVal)]>;

/// Base closure identity offset assigned to top-level closures pre-compiled at bundle build time.
const PRECOMPILED_CLOSURE_ID_BASE: u32 = 0x4000_0001;

/// Constructs [`RookError::AotBundleCorrupt`] from a human-readable `reason`.
///
/// # Arguments
/// * `reason` - Explanation of the bundle format violation.
///
/// # Returns
/// [`RookError::AotBundleCorrupt`].
pub(super) fn corrupt(reason: impl Into<String>) -> RookError {
    RookError::AotBundleCorrupt {
        reason: reason.into(),
    }
}

/// Pre-compiles unshadowed top-level `name <- function(...) ...` definitions in `stmts`.
///
/// # Arguments
/// * `stmts` - Mutable top-level statement slice lowered from R source.
pub fn precompile_bundle_closures(stmts: &mut [RVal]) {
    let empty_kernels = BTreeMap::new();
    let mut next_id = PRECOMPILED_CLOSURE_ID_BASE;
    let mut base_shadowed = false;
    for stmt in stmts.iter_mut() {
        let Some((lhs_name, cl_rc)) =
            try_precompile_top_closure_stmt(stmt, &mut next_id, &mut base_shadowed, &empty_kernels)
        else {
            continue;
        };
        *stmt = RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![(None, RVal::Symbol(lhs_name)), (None, RVal::Closure(cl_rc))],
        );
    }
}

/// Pre-compiles one top-level `lhs <- function(...) body` statement if unshadowed.
///
/// # Arguments
/// * `stmt` - Candidate top-level statement.
/// * `next_id` - Mutable monotonic closure identifier counter.
/// * `base_shadowed` - Mutable latch set when a guarded `base` primitive is shadowed.
/// * `empty_kernels` - Empty registered native kernel map.
///
/// # Returns
/// `Some((lhs_name, Rc<ClosureVal>))` when `stmt` defines a pre-compilable top-level closure.
fn try_precompile_top_closure_stmt(
    stmt: &RVal,
    next_id: &mut u32,
    base_shadowed: &mut bool,
    empty_kernels: &BTreeMap<String, (rook_rt_core::KernelId, u16)>,
) -> Option<(String, Rc<ClosureVal>)> {
    let RVal::Call(lc) = stmt else {
        return None;
    };
    let RVal::Symbol(head_sym) = &lc.head else {
        return None;
    };
    if head_sym != "<-" && head_sym != "<<-" {
        return None;
    }
    let Some((None, RVal::Symbol(lhs_name))) = lc.args.first() else {
        return None;
    };
    if is_guarded_base_primitive(lhs_name) {
        *base_shadowed = true;
        return None;
    }
    if *base_shadowed || head_sym != "<-" {
        return None;
    }
    let Some((None, RVal::Call(fn_call))) = lc.args.get(1) else {
        return None;
    };
    if fn_call.head != RVal::Symbol("function".to_owned()) {
        return None;
    }
    let params = extract_formal_specs(fn_call);
    let body = fn_call.args.get(1).map_or(RVal::Null, |(_, b)| b.clone());
    let purity_tier = classify_closure_purity(&params, &body);
    let fast_plan = if purity_tier == ClosurePurityTier::EligibleFastPlan {
        compile_closure_plan(&params, &body, BaseGuardEpoch::INITIAL)
    } else {
        None
    };
    let mut cl_rc = Rc::new(ClosureVal {
        id: *next_id,
        params,
        body,
        env_id: Vm::GLOBAL_ENV,
        purity_tier,
        fast_plan,
        attrs: RAttrs::default(),
    });
    *next_id = next_id.saturating_add(1);
    try_upgrade_self_plan_with_kernels(
        &mut cl_rc,
        lhs_name,
        BaseGuardEpoch::INITIAL,
        empty_kernels,
    );
    Some((lhs_name.clone(), cl_rc))
}

/// Extracts [`FormalSpec`] items from a lowered `function(pairlist, body)` [`LangCall`].
///
/// # Arguments
/// * `fn_call` - Lowered `function` call expression.
///
/// # Returns
/// Ordered formal parameter specifications.
fn extract_formal_specs(fn_call: &LangCall) -> Vec<FormalSpec> {
    let mut params = Vec::new();
    if let Some((_, RVal::List(lb))) = fn_call.args.first() {
        for (idx, def_expr) in lb.elems.iter().enumerate() {
            let pname = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(idx))
                .and_then(Option::as_deref)
                .unwrap_or("")
                .to_owned();
            let is_dots = pname == "...";
            let default_expr = if matches!(def_expr, RVal::MissingArg) {
                None
            } else {
                Some(def_expr.clone())
            };
            params.push(FormalSpec {
                name: pname,
                default_expr,
                is_dots,
            });
        }
    }
    params
}

/// Appends unsigned 64-bit integer `val` encoded as `ULEB128` onto `out`.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `val` - Unsigned 64-bit value.
pub fn push_uleb128(out: &mut Vec<u8>, mut val: u64) {
    loop {
        let low = u8::try_from(val & 0x7F).unwrap_or(0);
        val >>= 7;
        if val == 0 {
            out.push(low);
            break;
        }
        out.push(low | 0x80);
    }
}

/// Appends signed 64-bit integer `val` encoded via `ZigZag` + `ULEB128` onto `out`.
///
/// # Arguments
/// * `out` - Destination byte buffer.
/// * `val` - Signed 64-bit value.
pub fn push_zigzag_i64(out: &mut Vec<u8>, val: i64) {
    let zz = val.wrapping_shl(1) ^ (val >> 63);
    push_uleb128(out, u64::from_ne_bytes(zz.to_ne_bytes()));
}

/// Encodes top-level `statements` into a compact `ROOKAOT\x02` payload (`string_table || body`).
///
/// # Arguments
/// * `statements` - Ordered top-level [`RVal`] statements.
///
/// # Returns
/// Unframed `ROOKAOT\x02` payload bytes.
#[must_use]
pub fn encode_v2_payload(statements: &[RVal]) -> Vec<u8> {
    let mut enc = V2Encoder::default();
    enc.write_usize(statements.len());
    for stmt in statements {
        enc.write_rval(stmt);
    }
    enc.finish()
}

/// Decodes a `ROOKAOT\x02` payload buffer back into top-level [`RVal`] statements.
///
/// # Arguments
/// * `payload` - Checksum-verified `ROOKAOT\x02` payload slice.
///
/// # Returns
/// Decoded `Vec<RVal>` statements.
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on varint overflow, invalid string indices, or bad tags.
pub fn decode_v2_payload(payload: &[u8]) -> RookResult<Vec<RVal>> {
    let mut reader = V2Reader {
        buf: payload,
        pos: 0,
        strings: Vec::new(),
    };
    let str_count = reader.read_bounded_len()?;
    let mut strings = Vec::with_capacity(str_count.min(4096));
    for _ in 0..str_count {
        let slen = reader.read_bounded_len()?;
        let raw = reader.read_slice(slen)?;
        let text = std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|_| corrupt("invalid UTF-8 entry in ROOKAOT v2 string table"))?;
        strings.push(text);
    }
    reader.strings = strings;
    let stmt_count = reader.read_bounded_len()?;
    let mut out = Vec::with_capacity(stmt_count.min(4096));
    for _ in 0..stmt_count {
        out.push(reader.read_rval()?);
    }
    if reader.pos != payload.len() {
        return Err(corrupt(
            "unexpected trailing bytes after ROOKAOT v2 payload",
        ));
    }
    Ok(out)
}

/// Single-pass `ROOKAOT\x02` payload encoder interning strings on demand.
#[derive(Default)]
pub(super) struct V2Encoder {
    /// Ordered unique UTF-8 strings collected during serialization.
    pub(super) strings: Vec<String>,
    /// Lookup table mapping string text to its zero-based string-pool index.
    pub(super) index_map: BTreeMap<String, u32>,
    /// Encoded statement body stream (following the header string table).
    pub(super) body: Vec<u8>,
}

impl V2Encoder {
    /// Finalizes `string_table || body` into a contiguous payload `Vec<u8>`.
    ///
    /// # Returns
    /// Serialized `ROOKAOT\x02` payload bytes.
    pub(super) fn finish(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.body.len().saturating_add(64));
        push_uleb128(
            &mut out,
            u64::try_from(self.strings.len()).unwrap_or(u64::MAX),
        );
        for s in &self.strings {
            push_uleb128(&mut out, u64::try_from(s.len()).unwrap_or(u64::MAX));
            out.extend_from_slice(s.as_bytes());
        }
        out.extend_from_slice(&self.body);
        out
    }

    /// Interns `text` in `self.strings` and returns its zero-based `u32` pool index.
    ///
    /// # Arguments
    /// * `text` - UTF-8 string slice.
    ///
    /// # Returns
    /// Zero-based string-table index.
    pub(super) fn intern(&mut self, text: &str) -> u32 {
        if let Some(&id) = self.index_map.get(text) {
            return id;
        }
        let id = u32::try_from(self.strings.len()).unwrap_or(u32::MAX);
        self.strings.push(text.to_owned());
        self.index_map.insert(text.to_owned(), id);
        id
    }

    /// Writes a single byte `b` to `self.body`.
    ///
    /// # Arguments
    /// * `b` - Raw byte.
    pub(super) fn write_u8(&mut self, b: u8) {
        self.body.push(b);
    }

    /// Writes a boolean byte (`0` or `1`).
    ///
    /// # Arguments
    /// * `flag` - Boolean value.
    pub(super) fn write_bool(&mut self, flag: bool) {
        self.write_u8(u8::from(flag));
    }

    /// Writes an unsigned 64-bit integer as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 64-bit value.
    pub(super) fn write_u64_var(&mut self, val: u64) {
        push_uleb128(&mut self.body, val);
    }

    /// Writes a `usize` count or index as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned size value.
    pub(super) fn write_usize(&mut self, val: usize) {
        self.write_u64_var(u64::try_from(val).unwrap_or(u64::MAX));
    }

    /// Writes a `u32` value as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 32-bit value.
    pub(super) fn write_u32_var(&mut self, val: u32) {
        self.write_u64_var(u64::from(val));
    }

    /// Writes a `u16` value as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 16-bit value.
    pub(super) fn write_u16_var(&mut self, val: u16) {
        self.write_u64_var(u64::from(val));
    }

    /// Writes a signed `i64` via `ZigZag` + `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Signed 64-bit value.
    pub(super) fn write_i64_var(&mut self, val: i64) {
        push_zigzag_i64(&mut self.body, val);
    }

    /// Writes a signed `i32` via `ZigZag` + `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Signed 32-bit value.
    pub(super) fn write_i32_var(&mut self, val: i32) {
        self.write_i64_var(i64::from(val));
    }

    /// Writes fixed 8-byte little-endian `u64` IEEE-754 bits.
    ///
    /// # Arguments
    /// * `bits` - Raw 64-bit float pattern.
    pub(super) fn write_f64_bits(&mut self, bits: u64) {
        self.body.extend_from_slice(&bits.to_le_bytes());
    }

    /// Interns `s` and writes its `ULEB128` string-pool index.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string slice.
    pub(super) fn write_str(&mut self, s: &str) {
        let id = self.intern(s);
        self.write_u32_var(id);
    }

    /// Writes `0` for `None` or `intern(s) + 1` as a single `ULEB128` varint for `Some(s)`.
    ///
    /// # Arguments
    /// * `opt` - Optional UTF-8 string slice.
    pub(super) fn write_opt_str(&mut self, opt: Option<&str>) {
        match opt {
            None => self.write_u64_var(0),
            Some(s) => {
                let id = self.intern(s);
                self.write_u64_var(u64::from(id).saturating_add(1));
            }
        }
    }

    /// Writes an optional [`RegIdx`] (`0` for `None`, `raw + 1` for `Some`).
    ///
    /// # Arguments
    /// * `opt` - Optional destination register.
    pub(super) fn write_opt_reg(&mut self, opt: Option<RegIdx>) {
        match opt {
            None => self.write_u64_var(0),
            Some(r) => self.write_u64_var(u64::from(r.raw()).saturating_add(1)),
        }
    }
}

/// Bounds-checked `ROOKAOT\x02` payload cursor with pre-decoded string table.
pub(super) struct V2Reader<'a> {
    /// Raw payload bytes.
    pub(super) buf: &'a [u8],
    /// Current read cursor offset.
    pub(super) pos: usize,
    /// Decoded module string pool.
    pub(super) strings: Vec<String>,
}

impl<'a> V2Reader<'a> {
    /// Consumes `n` contiguous bytes from `self.buf`.
    ///
    /// # Arguments
    /// * `n` - Byte count to read.
    ///
    /// # Returns
    /// Subslice of length `n`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF.
    pub(super) fn read_slice(&mut self, n: usize) -> RookResult<&'a [u8]> {
        if n > self.buf.len().saturating_sub(self.pos) {
            return Err(corrupt("unexpected EOF in ROOKAOT v2 payload"));
        }
        let end = self.pos.saturating_add(n);
        let slice = self.buf.get(self.pos..end).unwrap_or_default();
        self.pos = end;
        Ok(slice)
    }

    /// Reads one `u8` byte.
    ///
    /// # Returns
    /// Next byte.
    ///
    /// # Errors
    /// Propagates EOF error.
    pub(super) fn read_u8(&mut self) -> RookResult<u8> {
        let s = self.read_slice(1)?;
        Ok(s.first().copied().unwrap_or(0))
    }

    /// Reads a validated boolean byte (`0` or `1`).
    ///
    /// # Returns
    /// Decoded `bool`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or byte `> 1`.
    pub(super) fn read_bool(&mut self) -> RookResult<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(corrupt(format!("invalid v2 boolean byte {other}"))),
        }
    }

    /// Reads a `ULEB128`-encoded unsigned 64-bit integer (bounded to 10 bytes / 64 bits).
    ///
    /// # Returns
    /// Decoded `u64`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or >64-bit varint overflow.
    pub(super) fn read_uleb128(&mut self) -> RookResult<u64> {
        let mut acc: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let byte = self.read_u8()?;
            if shift == 63 && byte > 1 {
                return Err(corrupt("ULEB128 integer overflow"));
            }
            let low = u64::from(byte & 0x7F);
            acc |= low << shift;
            if (byte & 0x80) == 0 {
                return Ok(acc);
            }
            shift = shift.saturating_add(7);
        }
    }

    /// Reads a `ZigZag`-encoded signed 64-bit integer.
    ///
    /// # Returns
    /// Decoded `i64`.
    ///
    /// # Errors
    /// Propagates varint errors.
    pub(super) fn read_i64_var(&mut self) -> RookResult<i64> {
        let u = self.read_uleb128()?;
        let half = i64::from_ne_bytes((u >> 1).to_ne_bytes());
        let mask = 0_i64.wrapping_sub(i64::from((u & 1) != 0));
        Ok(half ^ mask)
    }

    /// Reads a `ZigZag`-encoded signed 32-bit integer.
    ///
    /// # Returns
    /// Decoded `i32`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or value outside `i32::MIN..=i32::MAX`.
    pub(super) fn read_i32_var(&mut self) -> RookResult<i32> {
        let v = self.read_i64_var()?;
        i32::try_from(v).map_err(|_| corrupt("i32 varint out of range"))
    }

    /// Reads a `ULEB128` scalar `usize`.
    ///
    /// # Returns
    /// Decoded `usize` (saturating to `usize::MAX` on 32-bit targets).
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or >64-bit varint overflow.
    pub(super) fn read_usize_scalar(&mut self) -> RookResult<usize> {
        let u = self.read_uleb128()?;
        Ok(usize::try_from(u).unwrap_or(usize::MAX))
    }

    /// Reads a `ULEB128` collection count.
    ///
    /// # Returns
    /// Element or byte count.
    ///
    /// # Errors
    /// Propagates EOF or >64-bit varint overflow errors.
    pub(super) fn read_bounded_len(&mut self) -> RookResult<usize> {
        self.read_usize_scalar()
    }

    /// Reads a `ULEB128` `u32`.
    ///
    /// # Returns
    /// Decoded `u32`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or `u32` overflow.
    pub(super) fn read_u32_var(&mut self) -> RookResult<u32> {
        let u = self.read_uleb128()?;
        u32::try_from(u).map_err(|_| corrupt("u32 varint out of range"))
    }

    /// Reads a `ULEB128` `u16`.
    ///
    /// # Returns
    /// Decoded `u16`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or `u16` overflow.
    pub(super) fn read_u16_var(&mut self) -> RookResult<u16> {
        let u = self.read_uleb128()?;
        u16::try_from(u).map_err(|_| corrupt("u16 varint out of range"))
    }

    /// Reads fixed 8-byte little-endian IEEE-754 `u64` bits.
    ///
    /// # Returns
    /// Raw 64-bit float pattern.
    ///
    /// # Errors
    /// Propagates EOF error.
    pub(super) fn read_f64_bits(&mut self) -> RookResult<u64> {
        let s = self.read_slice(8)?;
        Ok(u64::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
            s.get(2).copied().unwrap_or(0),
            s.get(3).copied().unwrap_or(0),
            s.get(4).copied().unwrap_or(0),
            s.get(5).copied().unwrap_or(0),
            s.get(6).copied().unwrap_or(0),
            s.get(7).copied().unwrap_or(0),
        ]))
    }

    /// Resolves a `ULEB128` string-table index into an owned `String`.
    ///
    /// # Returns
    /// Cloned `String` from `self.strings`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or out-of-bounds string index.
    pub(super) fn read_str(&mut self) -> RookResult<String> {
        let idx = self.read_usize_scalar()?;
        self.strings
            .get(idx)
            .cloned()
            .ok_or_else(|| corrupt("string-table index out of bounds"))
    }

    /// Reads an optional string (`0` => `None`, `idx + 1` => `Some(strings[idx])`).
    ///
    /// # Returns
    /// `Ok(Option<String>)`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or out-of-bounds string index.
    pub(super) fn read_opt_str(&mut self) -> RookResult<Option<String>> {
        let raw = self.read_usize_scalar()?;
        if raw == 0 {
            return Ok(None);
        }
        self.strings
            .get(raw.saturating_sub(1))
            .cloned()
            .map(Some)
            .ok_or_else(|| corrupt("optional string-table index out of bounds"))
    }
}

/// Encodes [`FastArithKind`] into `0..=6`.
///
/// # Arguments
/// * `k` - Arithmetic kind.
///
/// # Returns
/// Tag byte.
pub(super) const fn encode_arith_kind(k: FastArithKind) -> u8 {
    match k {
        FastArithKind::Add => 0,
        FastArithKind::Sub => 1,
        FastArithKind::Mul => 2,
        FastArithKind::Div => 3,
        FastArithKind::Pow => 4,
        FastArithKind::Mod => 5,
        FastArithKind::IntDiv => 6,
    }
}

/// Decodes `0..=6` into [`FastArithKind`].
///
/// # Arguments
/// * `b` - Tag byte.
///
/// # Returns
/// Validated [`FastArithKind`].
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on unknown tag.
pub(super) fn decode_arith_kind(b: u8) -> RookResult<FastArithKind> {
    match b {
        0 => Ok(FastArithKind::Add),
        1 => Ok(FastArithKind::Sub),
        2 => Ok(FastArithKind::Mul),
        3 => Ok(FastArithKind::Div),
        4 => Ok(FastArithKind::Pow),
        5 => Ok(FastArithKind::Mod),
        6 => Ok(FastArithKind::IntDiv),
        other => Err(corrupt(format!("invalid FastArithKind tag {other}"))),
    }
}

/// Encodes [`FastCmpKind`] into `0..=5`.
///
/// # Arguments
/// * `k` - Comparison kind.
///
/// # Returns
/// Tag byte.
pub(super) const fn encode_cmp_kind(k: FastCmpKind) -> u8 {
    match k {
        FastCmpKind::Eq => 0,
        FastCmpKind::Ne => 1,
        FastCmpKind::Lt => 2,
        FastCmpKind::Le => 3,
        FastCmpKind::Gt => 4,
        FastCmpKind::Ge => 5,
    }
}

/// Decodes `0..=5` into [`FastCmpKind`].
///
/// # Arguments
/// * `b` - Tag byte.
///
/// # Returns
/// Validated [`FastCmpKind`].
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on unknown tag.
pub(super) fn decode_cmp_kind(b: u8) -> RookResult<FastCmpKind> {
    match b {
        0 => Ok(FastCmpKind::Eq),
        1 => Ok(FastCmpKind::Ne),
        2 => Ok(FastCmpKind::Lt),
        3 => Ok(FastCmpKind::Le),
        4 => Ok(FastCmpKind::Gt),
        5 => Ok(FastCmpKind::Ge),
        other => Err(corrupt(format!("invalid FastCmpKind tag {other}"))),
    }
}

/// Encodes [`FastUnaryKind`] into `0..=2`.
///
/// # Arguments
/// * `k` - Unary operator kind.
///
/// # Returns
/// Tag byte.
pub(super) const fn encode_unary_kind(k: FastUnaryKind) -> u8 {
    match k {
        FastUnaryKind::Plus => 0,
        FastUnaryKind::Neg => 1,
        FastUnaryKind::Not => 2,
    }
}

/// Decodes `0..=2` into [`FastUnaryKind`].
///
/// # Arguments
/// * `b` - Tag byte.
///
/// # Returns
/// Validated [`FastUnaryKind`].
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on unknown tag.
pub(super) fn decode_unary_kind(b: u8) -> RookResult<FastUnaryKind> {
    match b {
        0 => Ok(FastUnaryKind::Plus),
        1 => Ok(FastUnaryKind::Neg),
        2 => Ok(FastUnaryKind::Not),
        other => Err(corrupt(format!("invalid FastUnaryKind tag {other}"))),
    }
}

/// Encodes [`FastMath1Op`] into `0..=8`.
///
/// # Arguments
/// * `op` - Math intrinsic opcode.
///
/// # Returns
/// Tag byte.
pub(super) const fn encode_math1_op(op: FastMath1Op) -> u8 {
    match op {
        FastMath1Op::Sqrt => 0,
        FastMath1Op::Abs => 1,
        FastMath1Op::Sin => 2,
        FastMath1Op::Cos => 3,
        FastMath1Op::Exp => 4,
        FastMath1Op::Log => 5,
        FastMath1Op::Floor => 6,
        FastMath1Op::Ceiling => 7,
        FastMath1Op::Trunc => 8,
    }
}

/// Decodes `0..=8` into [`FastMath1Op`].
///
/// # Arguments
/// * `b` - Tag byte.
///
/// # Returns
/// Validated [`FastMath1Op`].
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on unknown tag.
pub(super) fn decode_math1_op(b: u8) -> RookResult<FastMath1Op> {
    match b {
        0 => Ok(FastMath1Op::Sqrt),
        1 => Ok(FastMath1Op::Abs),
        2 => Ok(FastMath1Op::Sin),
        3 => Ok(FastMath1Op::Cos),
        4 => Ok(FastMath1Op::Exp),
        5 => Ok(FastMath1Op::Log),
        6 => Ok(FastMath1Op::Floor),
        7 => Ok(FastMath1Op::Ceiling),
        8 => Ok(FastMath1Op::Trunc),
        other => Err(corrupt(format!("invalid FastMath1Op tag {other}"))),
    }
}

/// Encodes [`I32ArithKind`] into `0..=2`.
///
/// # Arguments
/// * `k` - Integer arithmetic operator kind.
///
/// # Returns
/// Tag byte.
pub(super) const fn encode_i32_arith(k: I32ArithKind) -> u8 {
    match k {
        I32ArithKind::Add => 0,
        I32ArithKind::Sub => 1,
        I32ArithKind::Mul => 2,
    }
}

/// Decodes `0..=2` into [`I32ArithKind`].
///
/// # Arguments
/// * `b` - Tag byte.
///
/// # Returns
/// Validated [`I32ArithKind`].
///
/// # Errors
/// Returns [`RookError::AotBundleCorrupt`] on unknown tag.
pub(super) fn decode_i32_arith(b: u8) -> RookResult<I32ArithKind> {
    match b {
        0 => Ok(I32ArithKind::Add),
        1 => Ok(I32ArithKind::Sub),
        2 => Ok(I32ArithKind::Mul),
        other => Err(corrupt(format!("invalid I32ArithKind tag {other}"))),
    }
}
