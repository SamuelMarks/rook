// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Compact string-pool, varint, and `CompiledClosurePlan` codec for `ROOKAOT\x02` (`.rookb`) bundles.

use crate::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, ElementalKernelOp,
    F64RegIdx, FastArithKind, FastCmpKind, FastMath1Op, FastRegOp, FastUnaryKind, I32ArithKind,
    I32RegIdx, I32SelfOp, LocalSlotIdx, MandelbrotLoopPayload, NativeCallPayload, PicSlotIdx,
    RegIdx, SelfCallPayload, SmallVecSlotIdx, UnboxedI32SelfProgram, UnboxedSlotSync, UpvalueIdx,
    UpvalueSlot, is_guarded_base_primitive, try_upgrade_self_plan_with_kernels,
};
use crate::oop::PicTable;
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use crate::vm::{EnvGenId, Vm};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{CompactSeqDesc, KernelId, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Boxed fallback `(Option<String>, RVal)` call argument slice.
type RawArgSlice = Box<[(Option<String>, RVal)]>;

/// Base closure identity offset assigned to top-level closures pre-compiled at bundle creation time.
const PRECOMPILED_CLOSURE_ID_BASE: u32 = 0x4000_0001;

/// Constructs [`RookError::AotBundleCorrupt`] from a human-readable `reason`.
///
/// # Arguments
/// * `reason` - Explanation of the bundle format violation.
///
/// # Returns
/// [`RookError::AotBundleCorrupt`].
fn corrupt(reason: impl Into<String>) -> RookError {
    RookError::AotBundleCorrupt {
        reason: reason.into(),
    }
}

/// Pre-compiles unshadowed top-level `name <- function(...) ...` definitions in `stmts` into
/// [`RVal::Closure`] values with attached [`CompiledClosurePlan`]s ahead of serialization.
///
/// # Arguments
/// * `stmts` - Mutable top-level statement slice lowered from R source.
pub fn precompile_bundle_closures(stmts: &mut [RVal]) {
    let empty_kernels = BTreeMap::new();
    let mut next_id = PRECOMPILED_CLOSURE_ID_BASE;
    let mut base_shadowed = false;
    for stmt in stmts.iter_mut() {
        let (lhs_name, cl_rc) = {
            let RVal::Call(lc) = stmt else {
                continue;
            };
            let RVal::Symbol(head_sym) = &lc.head else {
                continue;
            };
            if head_sym != "<-" && head_sym != "<<-" {
                continue;
            }
            let Some((None, RVal::Symbol(lhs_name))) = lc.args.first() else {
                continue;
            };
            if is_guarded_base_primitive(lhs_name) {
                base_shadowed = true;
                continue;
            }
            if base_shadowed || head_sym != "<-" {
                continue;
            }
            let Some((None, RVal::Call(fn_call))) = lc.args.get(1) else {
                continue;
            };
            if fn_call.head != RVal::Symbol("function".to_owned()) {
                continue;
            }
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
            let body = fn_call.args.get(1).map_or(RVal::Null, |(_, b)| b.clone());
            let mut cl_rc = Rc::new(ClosureVal::new(
                next_id,
                params,
                body,
                Vm::GLOBAL_ENV,
                BaseGuardEpoch::INITIAL,
            ));
            next_id = next_id.saturating_add(1);
            try_upgrade_self_plan_with_kernels(
                &mut cl_rc,
                lhs_name,
                BaseGuardEpoch::INITIAL,
                &empty_kernels,
            );
            (lhs_name.clone(), cl_rc)
        };
        *stmt = RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![(None, RVal::Symbol(lhs_name)), (None, RVal::Closure(cl_rc))],
        );
    }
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

/// Appends signed 64-bit integer `val` encoded via `ZigZag` + `ULEB128` (`SLEB128` equivalent) onto `out`.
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
/// Returns [`RookError::AotBundleCorrupt`] on varint overflow, invalid string indices, bad tags,
/// invalid UTF-8, truncation, or trailing unconsumed bytes.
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
struct V2Encoder {
    /// Ordered unique UTF-8 strings collected during serialization.
    strings: Vec<String>,
    /// Lookup table mapping string text to its zero-based string-pool index.
    index_map: BTreeMap<String, u32>,
    /// Encoded statement body stream (following the header string table).
    body: Vec<u8>,
}

impl V2Encoder {
    /// Finalizes `string_table || body` into a contiguous payload `Vec<u8>`.
    ///
    /// # Returns
    /// Serialized `ROOKAOT\x02` payload bytes.
    fn finish(self) -> Vec<u8> {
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
    fn intern(&mut self, text: &str) -> u32 {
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
    fn write_u8(&mut self, b: u8) {
        self.body.push(b);
    }

    /// Writes a boolean byte (`0` or `1`).
    ///
    /// # Arguments
    /// * `flag` - Boolean value.
    fn write_bool(&mut self, flag: bool) {
        self.write_u8(u8::from(flag));
    }

    /// Writes an unsigned 64-bit integer as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 64-bit value.
    fn write_u64_var(&mut self, val: u64) {
        push_uleb128(&mut self.body, val);
    }

    /// Writes a `usize` count or index as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned size value.
    fn write_usize(&mut self, val: usize) {
        self.write_u64_var(u64::try_from(val).unwrap_or(u64::MAX));
    }

    /// Writes a `u32` value as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 32-bit value.
    fn write_u32_var(&mut self, val: u32) {
        self.write_u64_var(u64::from(val));
    }

    /// Writes a `u16` value as `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Unsigned 16-bit value.
    fn write_u16_var(&mut self, val: u16) {
        self.write_u64_var(u64::from(val));
    }

    /// Writes a signed `i64` via `ZigZag` + `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Signed 64-bit value.
    fn write_i64_var(&mut self, val: i64) {
        push_zigzag_i64(&mut self.body, val);
    }

    /// Writes a signed `i32` via `ZigZag` + `ULEB128`.
    ///
    /// # Arguments
    /// * `val` - Signed 32-bit value.
    fn write_i32_var(&mut self, val: i32) {
        self.write_i64_var(i64::from(val));
    }

    /// Writes fixed 8-byte little-endian `u64` IEEE-754 bits.
    ///
    /// # Arguments
    /// * `bits` - Raw 64-bit float pattern.
    fn write_f64_bits(&mut self, bits: u64) {
        self.body.extend_from_slice(&bits.to_le_bytes());
    }

    /// Interns `s` and writes its `ULEB128` string-pool index.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string slice.
    fn write_str(&mut self, s: &str) {
        let id = self.intern(s);
        self.write_u32_var(id);
    }

    /// Writes `0` for `None` or `intern(s) + 1` as a single `ULEB128` varint for `Some(s)`.
    ///
    /// # Arguments
    /// * `opt` - Optional UTF-8 string slice.
    fn write_opt_str(&mut self, opt: Option<&str>) {
        match opt {
            None => self.write_u64_var(0),
            Some(s) => {
                let id = u64::from(self.intern(s)).saturating_add(1);
                self.write_u64_var(id);
            }
        }
    }

    /// Writes an optional [`RegIdx`] (`0` for `None`, `raw + 1` for `Some`).
    ///
    /// # Arguments
    /// * `opt` - Optional destination register.
    fn write_opt_reg(&mut self, opt: Option<RegIdx>) {
        match opt {
            None => self.write_u64_var(0),
            Some(r) => self.write_u64_var(u64::from(r.raw()).saturating_add(1)),
        }
    }

    /// Writes an [`RAttrs`] bundle using compact bitflags (`bit0=names, bit1=dim, bit2=dimnames, bit3=class, bit4=custom`).
    ///
    /// # Arguments
    /// * `attrs` - Object attributes to serialize.
    fn write_attrs(&mut self, attrs: &RAttrs) {
        if attrs.is_completely_empty() {
            self.write_u8(0);
            return;
        }
        let mut mask: u8 = 0;
        if attrs.names.is_some() {
            mask |= 1;
        }
        if attrs.dim.is_some() {
            mask |= 2;
        }
        if attrs.dimnames.is_some() {
            mask |= 4;
        }
        if attrs.class.is_some() {
            mask |= 8;
        }
        if !attrs.custom.is_empty() {
            mask |= 16;
        }
        self.write_u8(mask);
        if let Some(nms) = &attrs.names {
            self.write_usize(nms.len());
            for nm in nms {
                self.write_opt_str(nm.as_deref());
            }
        }
        if let Some(dims) = &attrs.dim {
            self.write_usize(dims.len());
            for &d in dims {
                self.write_usize(d);
            }
        }
        if let Some(dn_list) = &attrs.dimnames {
            self.write_usize(dn_list.len());
            for ax in dn_list {
                match ax {
                    None => self.write_bool(false),
                    Some(ax_nms) => {
                        self.write_bool(true);
                        self.write_usize(ax_nms.len());
                        for nm in ax_nms {
                            self.write_opt_str(nm.as_deref());
                        }
                    }
                }
            }
        }
        if let Some(cls) = &attrs.class {
            self.write_usize(cls.len());
            for c in cls {
                self.write_str(c);
            }
        }
        if !attrs.custom.is_empty() {
            self.write_usize(attrs.custom.len());
            for (k, v) in &attrs.custom {
                self.write_str(k);
                self.write_rval(v);
            }
        }
    }

    /// Writes an [`AtomicStorage`] vector payload.
    ///
    /// # Arguments
    /// * `storage` - Atomic vector buffer.
    fn write_atomic(&mut self, storage: &AtomicStorage) {
        match storage {
            AtomicStorage::Raw(v) => {
                self.write_u8(0);
                self.write_usize(v.len());
                self.body.extend_from_slice(v);
            }
            AtomicStorage::Logical(v) => {
                self.write_u8(1);
                self.write_usize(v.len());
                for l in v {
                    self.write_u8(match l {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => 2,
                    });
                }
            }
            AtomicStorage::Integer(v) => {
                self.write_u8(2);
                self.write_usize(v.len());
                for i in v {
                    if i.is_na() {
                        self.write_bool(true);
                    } else {
                        self.write_bool(false);
                        self.write_i32_var(i.raw_abi());
                    }
                }
            }
            AtomicStorage::Double(v) => {
                self.write_u8(3);
                self.write_usize(v.len());
                for d in v {
                    self.write_f64_bits(d.to_bits());
                }
            }
            AtomicStorage::Complex(v) => {
                self.write_u8(4);
                self.write_usize(v.len());
                for z in v {
                    self.write_f64_bits(z.re.to_bits());
                    self.write_f64_bits(z.im.to_bits());
                }
            }
            AtomicStorage::Character(v) => {
                self.write_u8(5);
                self.write_usize(v.len());
                for s in v {
                    self.write_opt_str(s.as_deref());
                }
            }
        }
    }

    /// Writes any [`RVal`] (including pre-compiled [`CompiledClosurePlan`]s inside [`RVal::Closure`]).
    ///
    /// # Arguments
    /// * `val` - Runtime value or homoiconic AST expression.
    fn write_rval(&mut self, val: &RVal) {
        match val {
            RVal::Null | RVal::ExternalPtr(_) | RVal::WeakRef(_) => self.write_u8(0),
            RVal::MissingArg => self.write_u8(1),
            RVal::Symbol(s) => {
                self.write_u8(2);
                self.write_str(s);
            }
            RVal::Atomic(vb) => {
                self.write_u8(3);
                self.write_atomic(&vb.storage);
                self.write_attrs(&vb.attrs);
            }
            RVal::CompactSeq(seq, mode, attrs) => {
                self.write_u8(4);
                self.write_i64_var(seq.start);
                self.write_i64_var(seq.step);
                self.write_u64_var(seq.len);
                self.write_u8(match mode {
                    CompactSeqMode::Integer => 0,
                    CompactSeqMode::Double => 1,
                });
                self.write_attrs(attrs);
            }
            RVal::List(lb) => {
                self.write_u8(5);
                self.write_usize(lb.elems.len());
                for elem in &lb.elems {
                    self.write_rval(elem);
                }
                self.write_bool(lb.is_pairlist);
                self.write_bool(lb.is_expr_vec);
                self.write_attrs(&lb.attrs);
            }
            RVal::Call(lc) => {
                self.write_u8(6);
                self.write_rval(&lc.head);
                self.write_usize(lc.args.len());
                for (tag, arg) in &lc.args {
                    self.write_opt_str(tag.as_deref());
                    self.write_rval(arg);
                }
                self.write_attrs(&lc.attrs);
            }
            RVal::Closure(cl) => {
                self.write_u8(7);
                self.write_u32_var(cl.id);
                self.write_usize(cl.params.len());
                for p in &cl.params {
                    self.write_str(&p.name);
                    match &p.default_expr {
                        None => self.write_bool(false),
                        Some(def) => {
                            self.write_bool(true);
                            self.write_rval(def);
                        }
                    }
                    self.write_bool(p.is_dots);
                }
                self.write_rval(&cl.body);
                self.write_u32_var(cl.env_id);
                self.write_u8(match cl.purity_tier {
                    ClosurePurityTier::EligibleFastPlan => 0,
                    ClosurePurityTier::DynamicFallbackOnly => 1,
                });
                match &cl.fast_plan {
                    None => self.write_bool(false),
                    Some(plan) => {
                        self.write_bool(true);
                        self.write_compiled_plan(plan);
                    }
                }
            }
            RVal::Builtin(name) => {
                self.write_u8(8);
                self.write_str(name);
            }
            RVal::Env(eid) => {
                self.write_u8(9);
                self.write_u32_var(*eid);
            }
            RVal::S4(s4) => {
                self.write_u8(10);
                self.write_str(&s4.class_name);
                self.write_usize(s4.slots.len());
                for (k, v) in &s4.slots {
                    self.write_str(k);
                    self.write_rval(v);
                }
            }
            RVal::AltRep(ab) => {
                if let Ok(mat) = crate::coerce::materialize_altrep_to_atomic(ab) {
                    self.write_rval(&mat);
                } else {
                    self.write_u8(0);
                }
            }
        }
    }

    /// Writes a `(Option<String>, RVal)` raw fallback argument list.
    ///
    /// # Arguments
    /// * `raw_args` - Slice of `(optional_tag, expr)` pairs.
    fn write_raw_args(&mut self, raw_args: &[(Option<String>, RVal)]) {
        self.write_usize(raw_args.len());
        for (tag, expr) in raw_args {
            self.write_opt_str(tag.as_deref());
            self.write_rval(expr);
        }
    }

    /// Writes a [`SelfCallPayload`].
    ///
    /// # Arguments
    /// * `payload` - Self-call metadata.
    fn write_self_call_payload(&mut self, payload: &SelfCallPayload) {
        self.write_u16_var(payload.sym_idx);
        self.write_usize(payload.arg_regs.len());
        for r in &payload.arg_regs {
            self.write_u16_var(r.raw());
        }
        self.write_raw_args(&payload.raw_args);
    }

    /// Serializes a complete [`CompiledClosurePlan`] into `self.body`.
    ///
    /// # Arguments
    /// * `plan` - Pre-compiled closure register plan.
    fn write_compiled_plan(&mut self, plan: &CompiledClosurePlan) {
        self.write_u64_var(plan.compiled_epoch.raw());
        self.write_u32_var(plan.enclosing_env.slot);
        self.write_u32_var(plan.enclosing_env.generation);
        self.write_opt_str(plan.self_name.as_deref());
        self.write_usize(plan.slot_names.len());
        for s in &plan.slot_names {
            self.write_str(s);
        }
        self.write_usize(plan.upvalues.len());
        for u in &plan.upvalues {
            self.write_u32_var(u.env_gen.slot);
            self.write_u32_var(u.env_gen.generation);
            self.write_u16_var(u.sym_idx);
        }
        self.write_usize(plan.guarded_syms.len());
        for g in &plan.guarded_syms {
            self.write_str(g);
        }
        self.write_usize(plan.pics.len());
        self.write_usize(plan.param_count);
        self.write_usize(plan.reg_count);
        self.write_usize(plan.f64_reg_count);
        self.write_usize(plan.i32_reg_count);
        self.write_usize(plan.bool_reg_count);
        self.write_usize(plan.small_vec_count);

        self.write_usize(plan.entry_f64_formals.len());
        for &(slot, freg, breg) in &plan.entry_f64_formals {
            self.write_u16_var(slot.raw());
            self.write_u16_var(freg.raw());
            self.write_u16_var(breg.raw());
        }

        self.write_usize(plan.slot_unboxed_sync.len());
        for &(slot, sync) in &plan.slot_unboxed_sync {
            self.write_u16_var(slot.raw());
            match sync {
                UnboxedSlotSync::F64(r) => {
                    self.write_u8(0);
                    self.write_u16_var(r.raw());
                }
                UnboxedSlotSync::I32(r) => {
                    self.write_u8(1);
                    self.write_u16_var(r.raw());
                }
                UnboxedSlotSync::SmallVec(sv) => {
                    self.write_u8(2);
                    self.write_u16_var(sv.raw());
                }
            }
        }

        match &plan.unboxed_self_prog {
            None => self.write_bool(false),
            Some(prog) => {
                self.write_bool(true);
                self.write_u16_var(prog.param_count);
                self.write_u16_var(prog.frame_regs);
                self.write_usize(prog.ops.len());
                for op in &prog.ops {
                    self.write_i32_self_op(op);
                }
            }
        }

        self.write_usize(plan.consts.len());
        for c in &plan.consts {
            self.write_rval(c);
        }
        self.write_usize(plan.symbols.len());
        for sym in &plan.symbols {
            self.write_str(sym);
        }
        self.write_usize(plan.ops.len());
        for op in &plan.ops {
            self.write_fast_op(op);
        }
    }

    /// Serializes one [`I32SelfOp`] instruction.
    ///
    /// # Arguments
    /// * `op` - Unboxed `i32` self-recursion opcode.
    fn write_i32_self_op(&mut self, op: &I32SelfOp) {
        match op {
            I32SelfOp::Const { dst, val } => {
                self.write_u8(0);
                self.write_u16_var(dst.raw());
                self.write_i32_var(*val);
            }
            I32SelfOp::Move { dst, src } => {
                self.write_u8(1);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            I32SelfOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_u8(2);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_i32_arith(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
            }
            I32SelfOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                self.write_u8(3);
                self.write_u8(encode_cmp_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
                self.write_u32_var(*target_pc);
            }
            I32SelfOp::Jump { target_pc } => {
                self.write_u8(4);
                self.write_u32_var(*target_pc);
            }
            I32SelfOp::SelfCall { dst, args } => {
                self.write_u8(5);
                self.write_u16_var(dst.raw());
                self.write_usize(args.len());
                for a in args {
                    self.write_u16_var(a.raw());
                }
            }
            I32SelfOp::TailSelfCall { args } => {
                self.write_u8(6);
                self.write_usize(args.len());
                for a in args {
                    self.write_u16_var(a.raw());
                }
            }
            I32SelfOp::Return { src } => {
                self.write_u8(7);
                self.write_u16_var(src.raw());
            }
        }
    }

    /// Serializes one [`FastRegOp`] instruction across all 55 variants.
    ///
    /// # Arguments
    /// * `op` - Register bytecode instruction.
    #[allow(clippy::too_many_lines)]
    fn write_fast_op(&mut self, op: &FastRegOp) {
        match op {
            FastRegOp::LoadConst {
                dst,
                const_idx,
                visible,
            } => {
                self.write_u8(0);
                self.write_u16_var(dst.raw());
                self.write_u16_var(*const_idx);
                self.write_bool(*visible);
            }
            FastRegOp::MoveReg { dst, src, visible } => {
                self.write_u8(1);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
                self.write_bool(*visible);
            }
            FastRegOp::LoadLocal { dst, slot } => {
                self.write_u8(2);
                self.write_u16_var(dst.raw());
                self.write_u16_var(slot.raw());
            }
            FastRegOp::TakeLocal { dst, slot } => {
                self.write_u8(3);
                self.write_u16_var(dst.raw());
                self.write_u16_var(slot.raw());
            }
            FastRegOp::LoadFree { dst, sym_idx } => {
                self.write_u8(4);
                self.write_u16_var(dst.raw());
                self.write_u16_var(*sym_idx);
            }
            FastRegOp::StoreLocal { slot, src, dst } => {
                self.write_u8(5);
                self.write_u16_var(slot.raw());
                self.write_u16_var(src.raw());
                self.write_opt_reg(*dst);
            }
            FastRegOp::Unary { dst, kind, src } => {
                self.write_u8(6);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_unary_kind(*kind));
                self.write_u16_var(src.raw());
            }
            FastRegOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_u8(7);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_arith_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
            }
            FastRegOp::Elemental {
                dst,
                kernel,
                a,
                b,
                c,
            } => {
                self.write_u8(8);
                self.write_u16_var(dst.raw());
                match *kernel {
                    ElementalKernelOp::Fma => self.write_u8(0),
                    ElementalKernelOp::Fms => self.write_u8(1),
                    ElementalKernelOp::SubAdd => self.write_u8(2),
                    ElementalKernelOp::ScaledMulAdd { scale_bits } => {
                        self.write_u8(3);
                        self.write_f64_bits(scale_bits);
                    }
                    ElementalKernelOp::SumSq2 => self.write_u8(4),
                }
                self.write_u16_var(a.raw());
                self.write_u16_var(b.raw());
                self.write_u16_var(c.raw());
            }
            FastRegOp::Cmp {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_u8(9);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_cmp_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
            }
            FastRegOp::VecLogic {
                dst,
                is_or,
                lhs,
                rhs,
            } => {
                self.write_u8(10);
                self.write_u16_var(dst.raw());
                self.write_bool(*is_or);
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
            }
            FastRegOp::Colon { dst, start, end } => {
                self.write_u8(11);
                self.write_u16_var(dst.raw());
                self.write_u16_var(start.raw());
                self.write_u16_var(end.raw());
            }
            FastRegOp::Subset1D {
                dst,
                is_double_bracket,
                base,
                index,
            } => {
                self.write_u8(12);
                self.write_u16_var(dst.raw());
                self.write_bool(*is_double_bracket);
                self.write_u16_var(base.raw());
                self.write_u16_var(index.raw());
            }
            FastRegOp::SubassignLocal1D {
                slot,
                is_double_bracket,
                index,
                value,
                dst,
            } => {
                self.write_u8(13);
                self.write_u16_var(slot.raw());
                self.write_bool(*is_double_bracket);
                self.write_u16_var(index.raw());
                self.write_u16_var(value.raw());
                self.write_opt_reg(*dst);
            }
            FastRegOp::Dollar {
                dst,
                base,
                field_sym_idx,
            } => {
                self.write_u8(14);
                self.write_u16_var(dst.raw());
                self.write_u16_var(base.raw());
                self.write_u16_var(*field_sym_idx);
            }
            FastRegOp::Jump { target_pc } => {
                self.write_u8(15);
                self.write_u32_var(*target_pc);
            }
            FastRegOp::JumpIfFalse { cond, target_pc } => {
                self.write_u8(16);
                self.write_u16_var(cond.raw());
                self.write_u32_var(*target_pc);
            }
            FastRegOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc,
            } => {
                self.write_u8(17);
                self.write_u8(encode_cmp_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
                self.write_u32_var(*target_pc);
            }
            FastRegOp::ShortCircuitJump {
                lhs,
                is_or,
                dst,
                done_pc,
            } => {
                self.write_u8(18);
                self.write_u16_var(lhs.raw());
                self.write_bool(*is_or);
                self.write_u16_var(dst.raw());
                self.write_u32_var(*done_pc);
            }
            FastRegOp::ShortCircuitCombine {
                lhs,
                rhs,
                is_or,
                dst,
            } => {
                self.write_u8(19);
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
                self.write_bool(*is_or);
                self.write_u16_var(dst.raw());
            }
            FastRegOp::ForRangeInit {
                seq_src,
                var_slot,
                exit_pc,
            } => {
                self.write_u8(20);
                self.write_u16_var(seq_src.raw());
                self.write_u16_var(var_slot.raw());
                self.write_u32_var(*exit_pc);
            }
            FastRegOp::ForRangeStep {
                var_slot,
                write_var,
                body_pc,
                exit_pc,
            } => {
                self.write_u8(21);
                self.write_u16_var(var_slot.raw());
                self.write_bool(*write_var);
                self.write_u32_var(*body_pc);
                self.write_u32_var(*exit_pc);
            }
            FastRegOp::ForRangePop { target_depth } => {
                self.write_u8(22);
                self.write_u16_var(*target_depth);
            }
            FastRegOp::CallBuiltin { dst, sym_idx, args } => {
                self.write_u8(23);
                self.write_u16_var(dst.raw());
                self.write_u16_var(*sym_idx);
                self.write_usize(args.len());
                for (tag, r) in args {
                    self.write_opt_str(tag.as_deref());
                    self.write_u16_var(r.raw());
                }
            }
            FastRegOp::CallDynamic {
                dst,
                local_callee,
                sym_idx,
                raw_args,
            } => {
                self.write_u8(24);
                self.write_u16_var(dst.raw());
                match local_callee {
                    None => self.write_u64_var(0),
                    Some(s) => self.write_u64_var(u64::from(s.raw()).saturating_add(1)),
                }
                self.write_u16_var(*sym_idx);
                self.write_raw_args(raw_args);
            }
            FastRegOp::SelfCall { dst, payload } => {
                self.write_u8(25);
                self.write_u16_var(dst.raw());
                self.write_self_call_payload(payload);
            }
            FastRegOp::TailSelfCall { payload } => {
                self.write_u8(26);
                self.write_self_call_payload(payload);
            }
            FastRegOp::CallNativeKernel { dst, payload } => {
                self.write_u8(27);
                self.write_u16_var(dst.raw());
                self.write_u32_var(payload.kernel_id.raw());
                self.write_u16_var(payload.sym_idx);
                self.write_usize(payload.arg_regs.len());
                for r in &payload.arg_regs {
                    self.write_u16_var(r.raw());
                }
                self.write_raw_args(&payload.raw_args);
            }
            FastRegOp::MandelbrotRecurrenceLoop { payload } => {
                self.write_u8(28);
                self.write_u16_var(payload.max_iter_reg.raw());
                self.write_u16_var(payload.iv_slot.raw());
                self.write_u16_var(payload.zr_slot.raw());
                self.write_u16_var(payload.zi_slot.raw());
                self.write_u16_var(payload.cr_slot.raw());
                self.write_u16_var(payload.ci_slot.raw());
                self.write_f64_bits(payload.scale_bits);
                self.write_u32_var(payload.fallback_pc);
            }
            FastRegOp::CountLeF64 {
                dst,
                vec_reg,
                lim_reg,
                masked_non_nan,
            } => {
                self.write_u8(29);
                self.write_u16_var(dst.raw());
                self.write_u16_var(vec_reg.raw());
                self.write_u16_var(lim_reg.raw());
                self.write_bool(*masked_non_nan);
            }
            FastRegOp::Return { src } => {
                self.write_u8(30);
                self.write_u16_var(src.raw());
            }
            FastRegOp::LoadConstF64 { dst, bits } => {
                self.write_u8(31);
                self.write_u16_var(dst.raw());
                self.write_f64_bits(*bits);
            }
            FastRegOp::LoadConstI32 { dst, raw } => {
                self.write_u8(32);
                self.write_u16_var(dst.raw());
                if *raw == i32::MIN {
                    self.write_bool(true);
                } else {
                    self.write_bool(false);
                    self.write_i32_var(*raw);
                }
            }
            FastRegOp::MoveF64 { dst, src } => {
                self.write_u8(33);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::MoveI32 { dst, src } => {
                self.write_u8(34);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::F64UnaryNeg { dst, src } => {
                self.write_u8(35);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::F64Arith {
                dst,
                kind,
                lhs,
                rhs,
            } => {
                self.write_u8(36);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_arith_kind(*kind));
                self.write_u16_var(lhs.raw());
                self.write_u16_var(rhs.raw());
            }
            FastRegOp::F64Fma { dst, a, b, c } => {
                self.write_u8(37);
                self.write_u16_var(dst.raw());
                self.write_u16_var(a.raw());
                self.write_u16_var(b.raw());
                self.write_u16_var(c.raw());
            }
            FastRegOp::F64Math1 { dst, op, src } => {
                self.write_u8(38);
                self.write_u16_var(dst.raw());
                self.write_u8(encode_math1_op(*op));
                self.write_u16_var(src.raw());
            }
            FastRegOp::F64SumSq3Eps {
                dst,
                a,
                b,
                c,
                eps_bits,
            } => {
                self.write_u8(39);
                self.write_u16_var(dst.raw());
                self.write_u16_var(a.raw());
                self.write_u16_var(b.raw());
                self.write_u16_var(c.raw());
                self.write_f64_bits(*eps_bits);
            }
            FastRegOp::F64InvR3 { dst, src } => {
                self.write_u8(40);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::I32AddImm { dst, src, imm } => {
                self.write_u8(41);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
                self.write_i32_var(*imm);
            }
            FastRegOp::ForIntRangeInit { iv, start, end } => {
                self.write_u8(42);
                self.write_u16_var(iv.raw());
                self.write_u16_var(start.raw());
                self.write_u16_var(end.raw());
            }
            FastRegOp::ForIntRangeStep { body_pc, exit_pc } => {
                self.write_u8(43);
                self.write_u32_var(*body_pc);
                self.write_u32_var(*exit_pc);
            }
            FastRegOp::BoxF64 { dst, src } => {
                self.write_u8(44);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::BoxI32 { dst, src } => {
                self.write_u8(45);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
            }
            FastRegOp::BoxSmallF64Vec { dst, slot, sv } => {
                self.write_u8(46);
                self.write_u16_var(dst.raw());
                self.write_u16_var(slot.raw());
                self.write_u16_var(sv.raw());
            }
            FastRegOp::UnboxF64Guard { dst, src, deopt_pc } => {
                self.write_u8(47);
                self.write_u16_var(dst.raw());
                self.write_u16_var(src.raw());
                self.write_u32_var(*deopt_pc);
            }
            FastRegOp::ResetZeroSmallF64Vec { sv, len } => {
                self.write_u8(48);
                self.write_u16_var(sv.raw());
                self.write_u8(*len);
            }
            FastRegOp::ConstructSmallF64Vec {
                slot,
                sv,
                elems,
                dst,
            } => {
                self.write_u8(49);
                self.write_u16_var(slot.raw());
                self.write_u16_var(sv.raw());
                self.write_usize(elems.len());
                for e in elems {
                    self.write_u16_var(e.raw());
                }
                self.write_opt_reg(*dst);
            }
            FastRegOp::VecGetF64ByI32 {
                dst,
                base_slot,
                sv,
                idx,
            } => {
                self.write_u8(50);
                self.write_u16_var(dst.raw());
                self.write_u16_var(base_slot.raw());
                self.write_u16_var(sv.raw());
                self.write_u16_var(idx.raw());
            }
            FastRegOp::VecSubPairF64 {
                dst,
                base_slot,
                sv,
                idx_a,
                idx_b,
            } => {
                self.write_u8(51);
                self.write_u16_var(dst.raw());
                self.write_u16_var(base_slot.raw());
                self.write_u16_var(sv.raw());
                self.write_u16_var(idx_a.raw());
                self.write_u16_var(idx_b.raw());
            }
            FastRegOp::VecSetF64ByI32InPlace {
                slot,
                sv,
                idx,
                val,
                dst,
            } => {
                self.write_u8(52);
                self.write_u16_var(slot.raw());
                self.write_u16_var(sv.raw());
                self.write_u16_var(idx.raw());
                self.write_u16_var(val.raw());
                self.write_opt_reg(*dst);
            }
            FastRegOp::VecAddScaledProdInPlace {
                slot,
                sv,
                idx,
                m_slot,
                m_sv,
                m_idx,
                a,
                b,
                negate,
            } => {
                self.write_u8(53);
                self.write_u16_var(slot.raw());
                self.write_u16_var(sv.raw());
                self.write_u16_var(idx.raw());
                self.write_u16_var(m_slot.raw());
                self.write_u16_var(m_sv.raw());
                self.write_u16_var(m_idx.raw());
                self.write_u16_var(a.raw());
                self.write_u16_var(b.raw());
                self.write_bool(*negate);
            }
            FastRegOp::SmallF64AxpyLocal {
                dst_slot,
                dst_sv,
                x_slot,
                x_sv,
                alpha,
                y_slot,
                y_sv,
                negate_term,
                guard_bool,
                dst,
            } => {
                self.write_u8(54);
                self.write_u16_var(dst_slot.raw());
                self.write_u16_var(dst_sv.raw());
                self.write_u16_var(x_slot.raw());
                self.write_u16_var(x_sv.raw());
                self.write_u16_var(alpha.raw());
                self.write_u16_var(y_slot.raw());
                self.write_u16_var(y_sv.raw());
                self.write_bool(*negate_term);
                match guard_bool {
                    None => self.write_bool(false),
                    Some((breg, deopt_pc)) => {
                        self.write_bool(true);
                        self.write_u16_var(breg.raw());
                        self.write_u32_var(*deopt_pc);
                    }
                }
                self.write_opt_reg(*dst);
            }
            FastRegOp::LoadUpvalue { dst, upval } => {
                self.write_u8(55);
                self.write_u16_var(dst.raw());
                self.write_u16_var(upval.raw());
            }
            FastRegOp::StoreUpvalue { upval, src, dst } => {
                self.write_u8(56);
                self.write_u16_var(upval.raw());
                self.write_u16_var(src.raw());
                self.write_opt_reg(*dst);
            }
            FastRegOp::CallGeneric {
                dst,
                pic,
                sym_idx,
                raw_args,
            } => {
                self.write_u8(57);
                self.write_u16_var(dst.raw());
                self.write_u16_var(pic.raw());
                self.write_u16_var(*sym_idx);
                self.write_raw_args(raw_args);
            }
        }
    }
}

/// Bounds-checked `ROOKAOT\x02` payload cursor with pre-decoded string table.
struct V2Reader<'a> {
    /// Raw payload bytes.
    buf: &'a [u8],
    /// Current read cursor offset.
    pos: usize,
    /// Decoded module string pool.
    strings: Vec<String>,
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
    fn read_slice(&mut self, n: usize) -> RookResult<&'a [u8]> {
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
    fn read_u8(&mut self) -> RookResult<u8> {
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
    fn read_bool(&mut self) -> RookResult<bool> {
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
    fn read_uleb128(&mut self) -> RookResult<u64> {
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
    fn read_i64_var(&mut self) -> RookResult<i64> {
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
    fn read_i32_var(&mut self) -> RookResult<i32> {
        let v = self.read_i64_var()?;
        i32::try_from(v).map_err(|_| corrupt("i32 varint out of range"))
    }

    /// Reads a `ULEB128` scalar `usize` (e.g. register frame size or dimension extent).
    ///
    /// # Returns
    /// Decoded `usize` (saturating to `usize::MAX` on 32-bit targets).
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or >64-bit varint overflow.
    fn read_usize_scalar(&mut self) -> RookResult<usize> {
        let u = self.read_uleb128()?;
        Ok(usize::try_from(u).unwrap_or(usize::MAX))
    }

    /// Reads a `ULEB128` collection count (callers cap `Vec::with_capacity` to `<= 64`).
    ///
    /// # Returns
    /// Element or byte count.
    ///
    /// # Errors
    /// Propagates EOF or >64-bit varint overflow errors.
    fn read_bounded_len(&mut self) -> RookResult<usize> {
        self.read_usize_scalar()
    }

    /// Reads a `ULEB128` `u32`.
    ///
    /// # Returns
    /// Decoded `u32`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or `u32` overflow.
    fn read_u32_var(&mut self) -> RookResult<u32> {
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
    fn read_u16_var(&mut self) -> RookResult<u16> {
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
    fn read_f64_bits(&mut self) -> RookResult<u64> {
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
    fn read_str(&mut self) -> RookResult<String> {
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
    fn read_opt_str(&mut self) -> RookResult<Option<String>> {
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

    /// Reads an optional [`RegIdx`] (`0` => `None`, `r + 1` => `Some(RegIdx(r))`).
    ///
    /// # Returns
    /// Decoded `Option<RegIdx>`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or `u16` overflow.
    fn read_opt_reg(&mut self) -> RookResult<Option<RegIdx>> {
        let raw = self.read_uleb128()?;
        if raw == 0 {
            return Ok(None);
        }
        let r = u16::try_from(raw.saturating_sub(1)).map_err(|_| corrupt("opt RegIdx overflow"))?;
        Ok(Some(RegIdx::from_raw(r)))
    }

    /// Reads a [`RegIdx`].
    ///
    /// # Returns
    /// Decoded [`RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_reg(&mut self) -> RookResult<RegIdx> {
        self.read_u16_var().map(RegIdx::from_raw)
    }

    /// Reads a [`LocalSlotIdx`].
    ///
    /// # Returns
    /// Decoded [`LocalSlotIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_slot(&mut self) -> RookResult<LocalSlotIdx> {
        self.read_u16_var().map(LocalSlotIdx::from_raw)
    }

    /// Reads an [`F64RegIdx`].
    ///
    /// # Returns
    /// Decoded [`F64RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_f64_reg(&mut self) -> RookResult<F64RegIdx> {
        self.read_u16_var().map(F64RegIdx::from_raw)
    }

    /// Reads an [`I32RegIdx`].
    ///
    /// # Returns
    /// Decoded [`I32RegIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_i32_reg(&mut self) -> RookResult<I32RegIdx> {
        self.read_u16_var().map(I32RegIdx::from_raw)
    }

    /// Reads a [`SmallVecSlotIdx`].
    ///
    /// # Returns
    /// Decoded [`SmallVecSlotIdx`].
    ///
    /// # Errors
    /// Propagates `u16` varint errors.
    fn read_sv_reg(&mut self) -> RookResult<SmallVecSlotIdx> {
        self.read_u16_var().map(SmallVecSlotIdx::from_raw)
    }

    /// Reads an [`RAttrs`] bitmask bundle.
    ///
    /// # Returns
    /// Decoded [`RAttrs`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on unknown attribute bitflags or truncation.
    fn read_attrs(&mut self) -> RookResult<RAttrs> {
        let mask = self.read_u8()?;
        if mask == 0 {
            return Ok(RAttrs::default());
        }
        if (mask & !0x1F) != 0 {
            return Err(corrupt(format!("invalid v2 RAttrs bitmask {mask:#x}")));
        }
        let names = if (mask & 1) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_opt_str()?);
            }
            Some(v)
        } else {
            None
        };
        let dim = if (mask & 2) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_usize_scalar()?);
            }
            Some(v)
        } else {
            None
        };
        let dimnames = if (mask & 4) != 0 {
            let n_ax = self.read_bounded_len()?;
            let mut axes = Vec::with_capacity(n_ax.min(256));
            for _ in 0..n_ax {
                if self.read_bool()? {
                    let m = self.read_bounded_len()?;
                    let mut ax_v = Vec::with_capacity(m.min(256));
                    for _ in 0..m {
                        ax_v.push(self.read_opt_str()?);
                    }
                    axes.push(Some(ax_v));
                } else {
                    axes.push(None);
                }
            }
            Some(axes)
        } else {
            None
        };
        let class = if (mask & 8) != 0 {
            let n = self.read_bounded_len()?;
            let mut v = Vec::with_capacity(n.min(256));
            for _ in 0..n {
                v.push(self.read_str()?);
            }
            Some(v)
        } else {
            None
        };
        let mut custom = BTreeMap::new();
        if (mask & 16) != 0 {
            let n_custom = self.read_bounded_len()?;
            for _ in 0..n_custom {
                let k = self.read_str()?;
                let v = self.read_rval()?;
                custom.insert(k, v);
            }
        }
        Ok(RAttrs {
            names,
            dim,
            dimnames,
            class,
            custom,
        })
    }

    /// Reads an [`AtomicStorage`] vector payload.
    ///
    /// # Returns
    /// Decoded [`AtomicStorage`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on bad tags or truncation.
    fn read_atomic(&mut self) -> RookResult<AtomicStorage> {
        match self.read_u8()? {
            0 => {
                let n = self.read_bounded_len()?;
                Ok(AtomicStorage::Raw(self.read_slice(n)?.to_vec()))
            }
            1 => {
                let n = self.read_bounded_len()?;
                let bytes = self.read_slice(n)?;
                let mut v = Vec::with_capacity(n.min(256));
                for &tag in bytes {
                    let l = match tag {
                        0 => RLogical::False,
                        1 => RLogical::True,
                        2 => RLogical::Na,
                        other => return Err(corrupt(format!("invalid v2 RLogical tag {other}"))),
                    };
                    v.push(l);
                }
                Ok(AtomicStorage::Logical(v))
            }
            2 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    if self.read_bool()? {
                        v.push(RInteger::NA);
                    } else {
                        v.push(RInteger::from_raw_abi(self.read_i32_var()?));
                    }
                }
                Ok(AtomicStorage::Integer(v))
            }
            3 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    v.push(RDouble::from_raw_bits(self.read_f64_bits()?));
                }
                Ok(AtomicStorage::Double(v))
            }
            4 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let re = RDouble::from_raw_bits(self.read_f64_bits()?);
                    let im = RDouble::from_raw_bits(self.read_f64_bits()?);
                    v.push(RComplex::new(re, im));
                }
                Ok(AtomicStorage::Complex(v))
            }
            5 => {
                let n = self.read_bounded_len()?;
                let mut v = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    v.push(self.read_opt_str()?);
                }
                Ok(AtomicStorage::Character(v))
            }
            other => Err(corrupt(format!("invalid v2 AtomicStorage tag {other}"))),
        }
    }

    /// Reads any [`RVal`] recursively without invoking runtime `FastPlanCompiler` compilation.
    ///
    /// # Returns
    /// Decoded [`RVal`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on bad tags or truncation.
    #[allow(clippy::too_many_lines)]
    fn read_rval(&mut self) -> RookResult<RVal> {
        match self.read_u8()? {
            0 => Ok(RVal::Null),
            1 => Ok(RVal::MissingArg),
            2 => Ok(RVal::Symbol(self.read_str()?)),
            3 => {
                let storage = self.read_atomic()?;
                let attrs = self.read_attrs()?;
                let no_na = match &storage {
                    AtomicStorage::Double(ds) => ds.iter().all(|d| !d.is_na_real()),
                    AtomicStorage::Raw(_) => true,
                    AtomicStorage::Logical(_)
                    | AtomicStorage::Integer(_)
                    | AtomicStorage::Complex(_)
                    | AtomicStorage::Character(_) => false,
                };
                Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    storage, attrs, no_na,
                ))))
            }
            4 => {
                let start = self.read_i64_var()?;
                let step = self.read_i64_var()?;
                let len = self.read_uleb128()?;
                let mode = match self.read_u8()? {
                    0 => CompactSeqMode::Integer,
                    1 => CompactSeqMode::Double,
                    other => return Err(corrupt(format!("invalid v2 CompactSeqMode tag {other}"))),
                };
                let attrs = self.read_attrs()?;
                Ok(RVal::CompactSeq(
                    CompactSeqDesc {
                        start,
                        step,
                        len,
                        refcount: RefCountWord::UNIQUE,
                    },
                    mode,
                    Rc::new(attrs),
                ))
            }
            5 => {
                let n = self.read_bounded_len()?;
                let mut elems = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    elems.push(self.read_rval()?);
                }
                let is_pairlist = self.read_bool()?;
                let is_expr_vec = self.read_bool()?;
                let attrs = self.read_attrs()?;
                Ok(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist,
                    is_expr_vec,
                    attrs,
                })))
            }
            6 => {
                let head = self.read_rval()?;
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push((self.read_opt_str()?, self.read_rval()?));
                }
                let attrs = self.read_attrs()?;
                Ok(RVal::Call(Rc::new(LangCall { head, args, attrs })))
            }
            7 => {
                let id = self.read_u32_var()?;
                let n = self.read_bounded_len()?;
                let mut params = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    let name = self.read_str()?;
                    let default_expr = if self.read_bool()? {
                        Some(self.read_rval()?)
                    } else {
                        None
                    };
                    let is_dots = self.read_bool()?;
                    params.push(FormalSpec {
                        name,
                        default_expr,
                        is_dots,
                    });
                }
                let body = self.read_rval()?;
                let env_id = self.read_u32_var()?;
                let purity_tier = match self.read_u8()? {
                    0 => ClosurePurityTier::EligibleFastPlan,
                    1 => ClosurePurityTier::DynamicFallbackOnly,
                    other => return Err(corrupt(format!("invalid ClosurePurityTier tag {other}"))),
                };
                let fast_plan = if self.read_bool()? {
                    Some(Rc::new(self.read_compiled_plan()?))
                } else {
                    None
                };
                Ok(RVal::Closure(Rc::new(ClosureVal {
                    id,
                    params,
                    body,
                    env_id,
                    purity_tier,
                    fast_plan,
                    attrs: RAttrs::default(),
                })))
            }
            8 => Ok(RVal::Builtin(self.read_str()?)),
            9 => Ok(RVal::Env(self.read_u32_var()?)),
            10 => {
                let class_name = self.read_str()?;
                let n = self.read_bounded_len()?;
                let mut slots = BTreeMap::new();
                for _ in 0..n {
                    slots.insert(self.read_str()?, self.read_rval()?);
                }
                Ok(RVal::S4(Rc::new(S4Box { class_name, slots })))
            }
            other => Err(corrupt(format!("invalid v2 RVal tag {other}"))),
        }
    }

    /// Reads a boxed fallback `(Option<String>, RVal)` slice.
    ///
    /// # Returns
    /// Boxed argument list.
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_raw_args(&mut self) -> RookResult<RawArgSlice> {
        let n = self.read_bounded_len()?;
        let mut out = Vec::with_capacity(n.min(256));
        for _ in 0..n {
            out.push((self.read_opt_str()?, self.read_rval()?));
        }
        Ok(out.into_boxed_slice())
    }

    /// Reads a [`SelfCallPayload`].
    ///
    /// # Returns
    /// Decoded [`SelfCallPayload`].
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_self_call_payload(&mut self) -> RookResult<SelfCallPayload> {
        let sym_idx = self.read_u16_var()?;
        let n_regs = self.read_bounded_len()?;
        let mut arg_regs = Vec::with_capacity(n_regs.min(256));
        for _ in 0..n_regs {
            arg_regs.push(self.read_reg()?);
        }
        let raw_args = self.read_raw_args()?;
        Ok(SelfCallPayload {
            sym_idx,
            arg_regs: arg_regs.into_boxed_slice(),
            raw_args,
        })
    }

    /// Reads a serialized [`CompiledClosurePlan`].
    ///
    /// # Returns
    /// Decoded [`CompiledClosurePlan`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on bad opcode tags or truncation.
    #[allow(clippy::too_many_lines)]
    fn read_compiled_plan(&mut self) -> RookResult<CompiledClosurePlan> {
        let compiled_epoch = BaseGuardEpoch::from_raw(self.read_uleb128()?);
        let enc_slot = self.read_u32_var()?;
        let enc_gen = self.read_u32_var()?;
        let enclosing_env = EnvGenId::new(enc_slot, enc_gen);
        let self_name = self.read_opt_str()?;
        let n_slots = self.read_bounded_len()?;
        let mut slot_names = Vec::with_capacity(n_slots.min(256));
        for _ in 0..n_slots {
            slot_names.push(self.read_str()?);
        }
        let n_upvals = self.read_bounded_len()?;
        let mut upvalues = Vec::with_capacity(n_upvals.min(256));
        for _ in 0..n_upvals {
            let uslot = self.read_u32_var()?;
            let ugen = self.read_u32_var()?;
            let sym_idx = self.read_u16_var()?;
            upvalues.push(UpvalueSlot {
                env_gen: EnvGenId::new(uslot, ugen),
                sym_idx,
            });
        }
        let n_guarded = self.read_bounded_len()?;
        let mut guarded_syms = Vec::with_capacity(n_guarded.min(256));
        for _ in 0..n_guarded {
            guarded_syms.push(self.read_str()?);
        }
        let n_pics = self.read_bounded_len()?;
        let pics = PicTable::with_count(n_pics.min(4096));
        let param_count = self.read_usize_scalar()?;
        let reg_count = self.read_usize_scalar()?;
        let f64_reg_count = self.read_usize_scalar()?;
        let i32_reg_count = self.read_usize_scalar()?;
        let bool_reg_count = self.read_usize_scalar()?;
        let small_vec_count = self.read_usize_scalar()?;

        let n_entry = self.read_bounded_len()?;
        let mut entry_f64_formals = Vec::with_capacity(n_entry.min(256));
        for _ in 0..n_entry {
            entry_f64_formals.push((
                self.read_slot()?,
                self.read_f64_reg()?,
                BoolRegIdx::from_raw(self.read_u16_var()?),
            ));
        }

        let n_sync = self.read_bounded_len()?;
        let mut slot_unboxed_sync = Vec::with_capacity(n_sync.min(256));
        for _ in 0..n_sync {
            let slot = self.read_slot()?;
            let sync = match self.read_u8()? {
                0 => UnboxedSlotSync::F64(self.read_f64_reg()?),
                1 => UnboxedSlotSync::I32(self.read_i32_reg()?),
                2 => UnboxedSlotSync::SmallVec(self.read_sv_reg()?),
                other => return Err(corrupt(format!("invalid UnboxedSlotSync tag {other}"))),
            };
            slot_unboxed_sync.push((slot, sync));
        }

        let unboxed_self_prog = if self.read_bool()? {
            let p_cnt = self.read_u16_var()?;
            let frame_regs = self.read_u16_var()?;
            let n_iops = self.read_bounded_len()?;
            let mut iops = Vec::with_capacity(n_iops.min(256));
            for _ in 0..n_iops {
                iops.push(self.read_i32_self_op()?);
            }
            Some(UnboxedI32SelfProgram {
                param_count: p_cnt,
                frame_regs,
                ops: iops,
            })
        } else {
            None
        };

        let n_consts = self.read_bounded_len()?;
        let mut consts = Vec::with_capacity(n_consts.min(256));
        for _ in 0..n_consts {
            consts.push(self.read_rval()?);
        }
        let n_syms = self.read_bounded_len()?;
        let mut symbols = Vec::with_capacity(n_syms.min(256));
        for _ in 0..n_syms {
            symbols.push(self.read_str()?);
        }
        let n_ops = self.read_bounded_len()?;
        let mut ops = Vec::with_capacity(n_ops.min(256));
        for _ in 0..n_ops {
            ops.push(self.read_fast_op()?);
        }

        Ok(CompiledClosurePlan {
            compiled_epoch,
            enclosing_env,
            self_name,
            slot_names,
            upvalues,
            guarded_syms,
            pics,
            param_count,
            reg_count,
            f64_reg_count,
            i32_reg_count,
            bool_reg_count,
            small_vec_count,
            entry_f64_formals,
            slot_unboxed_sync,
            unboxed_self_prog,
            consts,
            symbols,
            ops,
        })
    }

    /// Reads one [`I32SelfOp`] instruction.
    ///
    /// # Returns
    /// Decoded [`I32SelfOp`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on unknown opcode tag or truncation.
    fn read_i32_self_op(&mut self) -> RookResult<I32SelfOp> {
        match self.read_u8()? {
            0 => Ok(I32SelfOp::Const {
                dst: self.read_i32_reg()?,
                val: self.read_i32_var()?,
            }),
            1 => Ok(I32SelfOp::Move {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
            }),
            2 => Ok(I32SelfOp::BinArith {
                dst: self.read_i32_reg()?,
                kind: decode_i32_arith(self.read_u8()?)?,
                lhs: self.read_i32_reg()?,
                rhs: self.read_i32_reg()?,
            }),
            3 => Ok(I32SelfOp::JumpIfNotCmp {
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_i32_reg()?,
                rhs: self.read_i32_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            4 => Ok(I32SelfOp::Jump {
                target_pc: self.read_u32_var()?,
            }),
            5 => {
                let dst = self.read_i32_reg()?;
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push(self.read_i32_reg()?);
                }
                Ok(I32SelfOp::SelfCall { dst, args })
            }
            6 => {
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push(self.read_i32_reg()?);
                }
                Ok(I32SelfOp::TailSelfCall { args })
            }
            7 => Ok(I32SelfOp::Return {
                src: self.read_i32_reg()?,
            }),
            other => Err(corrupt(format!("invalid I32SelfOp tag {other}"))),
        }
    }

    /// Reads one [`FastRegOp`] instruction across all 55 variants.
    ///
    /// # Returns
    /// Decoded [`FastRegOp`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on unknown opcode tag or truncation.
    #[allow(clippy::too_many_lines)]
    fn read_fast_op(&mut self) -> RookResult<FastRegOp> {
        match self.read_u8()? {
            0 => Ok(FastRegOp::LoadConst {
                dst: self.read_reg()?,
                const_idx: self.read_u16_var()?,
                visible: self.read_bool()?,
            }),
            1 => Ok(FastRegOp::MoveReg {
                dst: self.read_reg()?,
                src: self.read_reg()?,
                visible: self.read_bool()?,
            }),
            2 => Ok(FastRegOp::LoadLocal {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
            }),
            3 => Ok(FastRegOp::TakeLocal {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
            }),
            4 => Ok(FastRegOp::LoadFree {
                dst: self.read_reg()?,
                sym_idx: self.read_u16_var()?,
            }),
            5 => Ok(FastRegOp::StoreLocal {
                slot: self.read_slot()?,
                src: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            6 => Ok(FastRegOp::Unary {
                dst: self.read_reg()?,
                kind: decode_unary_kind(self.read_u8()?)?,
                src: self.read_reg()?,
            }),
            7 => Ok(FastRegOp::BinArith {
                dst: self.read_reg()?,
                kind: decode_arith_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            8 => {
                let dst = self.read_reg()?;
                let kernel = match self.read_u8()? {
                    0 => ElementalKernelOp::Fma,
                    1 => ElementalKernelOp::Fms,
                    2 => ElementalKernelOp::SubAdd,
                    3 => ElementalKernelOp::ScaledMulAdd {
                        scale_bits: self.read_f64_bits()?,
                    },
                    4 => ElementalKernelOp::SumSq2,
                    other => return Err(corrupt(format!("invalid ElementalKernelOp tag {other}"))),
                };
                Ok(FastRegOp::Elemental {
                    dst,
                    kernel,
                    a: self.read_reg()?,
                    b: self.read_reg()?,
                    c: self.read_reg()?,
                })
            }
            9 => Ok(FastRegOp::Cmp {
                dst: self.read_reg()?,
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            10 => Ok(FastRegOp::VecLogic {
                dst: self.read_reg()?,
                is_or: self.read_bool()?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
            }),
            11 => Ok(FastRegOp::Colon {
                dst: self.read_reg()?,
                start: self.read_reg()?,
                end: self.read_reg()?,
            }),
            12 => Ok(FastRegOp::Subset1D {
                dst: self.read_reg()?,
                is_double_bracket: self.read_bool()?,
                base: self.read_reg()?,
                index: self.read_reg()?,
            }),
            13 => Ok(FastRegOp::SubassignLocal1D {
                slot: self.read_slot()?,
                is_double_bracket: self.read_bool()?,
                index: self.read_reg()?,
                value: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            14 => Ok(FastRegOp::Dollar {
                dst: self.read_reg()?,
                base: self.read_reg()?,
                field_sym_idx: self.read_u16_var()?,
            }),
            15 => Ok(FastRegOp::Jump {
                target_pc: self.read_u32_var()?,
            }),
            16 => Ok(FastRegOp::JumpIfFalse {
                cond: self.read_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            17 => Ok(FastRegOp::JumpIfNotCmp {
                kind: decode_cmp_kind(self.read_u8()?)?,
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
                target_pc: self.read_u32_var()?,
            }),
            18 => Ok(FastRegOp::ShortCircuitJump {
                lhs: self.read_reg()?,
                is_or: self.read_bool()?,
                dst: self.read_reg()?,
                done_pc: self.read_u32_var()?,
            }),
            19 => Ok(FastRegOp::ShortCircuitCombine {
                lhs: self.read_reg()?,
                rhs: self.read_reg()?,
                is_or: self.read_bool()?,
                dst: self.read_reg()?,
            }),
            20 => Ok(FastRegOp::ForRangeInit {
                seq_src: self.read_reg()?,
                var_slot: self.read_slot()?,
                exit_pc: self.read_u32_var()?,
            }),
            21 => Ok(FastRegOp::ForRangeStep {
                var_slot: self.read_slot()?,
                write_var: self.read_bool()?,
                body_pc: self.read_u32_var()?,
                exit_pc: self.read_u32_var()?,
            }),
            22 => Ok(FastRegOp::ForRangePop {
                target_depth: self.read_u16_var()?,
            }),
            23 => {
                let dst = self.read_reg()?;
                let sym_idx = self.read_u16_var()?;
                let n = self.read_bounded_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    args.push((self.read_opt_str()?, self.read_reg()?));
                }
                Ok(FastRegOp::CallBuiltin {
                    dst,
                    sym_idx,
                    args: args.into_boxed_slice(),
                })
            }
            24 => {
                let dst = self.read_reg()?;
                let raw_lc = self.read_uleb128()?;
                let local_callee = if raw_lc == 0 {
                    None
                } else {
                    let s = u16::try_from(raw_lc.saturating_sub(1))
                        .map_err(|_| corrupt("local_callee overflow"))?;
                    Some(LocalSlotIdx::from_raw(s))
                };
                let sym_idx = self.read_u16_var()?;
                let raw_args = self.read_raw_args()?;
                Ok(FastRegOp::CallDynamic {
                    dst,
                    local_callee,
                    sym_idx,
                    raw_args,
                })
            }
            25 => Ok(FastRegOp::SelfCall {
                dst: self.read_reg()?,
                payload: Box::new(self.read_self_call_payload()?),
            }),
            26 => Ok(FastRegOp::TailSelfCall {
                payload: Box::new(self.read_self_call_payload()?),
            }),
            27 => {
                let dst = self.read_reg()?;
                let kernel_id = KernelId::from_raw(self.read_u32_var()?);
                let sym_idx = self.read_u16_var()?;
                let n = self.read_bounded_len()?;
                let mut arg_regs = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    arg_regs.push(self.read_reg()?);
                }
                let raw_args = self.read_raw_args()?;
                Ok(FastRegOp::CallNativeKernel {
                    dst,
                    payload: Box::new(NativeCallPayload {
                        kernel_id,
                        sym_idx,
                        arg_regs: arg_regs.into_boxed_slice(),
                        raw_args,
                    }),
                })
            }
            28 => Ok(FastRegOp::MandelbrotRecurrenceLoop {
                payload: Box::new(MandelbrotLoopPayload {
                    max_iter_reg: self.read_reg()?,
                    iv_slot: self.read_slot()?,
                    zr_slot: self.read_slot()?,
                    zi_slot: self.read_slot()?,
                    cr_slot: self.read_slot()?,
                    ci_slot: self.read_slot()?,
                    scale_bits: self.read_f64_bits()?,
                    fallback_pc: self.read_u32_var()?,
                }),
            }),
            29 => Ok(FastRegOp::CountLeF64 {
                dst: self.read_reg()?,
                vec_reg: self.read_reg()?,
                lim_reg: self.read_reg()?,
                masked_non_nan: self.read_bool()?,
            }),
            30 => Ok(FastRegOp::Return {
                src: self.read_reg()?,
            }),
            31 => Ok(FastRegOp::LoadConstF64 {
                dst: self.read_f64_reg()?,
                bits: self.read_f64_bits()?,
            }),
            32 => {
                let dst = self.read_i32_reg()?;
                let raw = if self.read_bool()? {
                    i32::MIN
                } else {
                    self.read_i32_var()?
                };
                Ok(FastRegOp::LoadConstI32 { dst, raw })
            }
            33 => Ok(FastRegOp::MoveF64 {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            34 => Ok(FastRegOp::MoveI32 {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
            }),
            35 => Ok(FastRegOp::F64UnaryNeg {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            36 => Ok(FastRegOp::F64Arith {
                dst: self.read_f64_reg()?,
                kind: decode_arith_kind(self.read_u8()?)?,
                lhs: self.read_f64_reg()?,
                rhs: self.read_f64_reg()?,
            }),
            37 => Ok(FastRegOp::F64Fma {
                dst: self.read_f64_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                c: self.read_f64_reg()?,
            }),
            38 => Ok(FastRegOp::F64Math1 {
                dst: self.read_f64_reg()?,
                op: decode_math1_op(self.read_u8()?)?,
                src: self.read_f64_reg()?,
            }),
            39 => Ok(FastRegOp::F64SumSq3Eps {
                dst: self.read_f64_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                c: self.read_f64_reg()?,
                eps_bits: self.read_f64_bits()?,
            }),
            40 => Ok(FastRegOp::F64InvR3 {
                dst: self.read_f64_reg()?,
                src: self.read_f64_reg()?,
            }),
            41 => Ok(FastRegOp::I32AddImm {
                dst: self.read_i32_reg()?,
                src: self.read_i32_reg()?,
                imm: self.read_i32_var()?,
            }),
            42 => Ok(FastRegOp::ForIntRangeInit {
                iv: self.read_i32_reg()?,
                start: self.read_i32_reg()?,
                end: self.read_i32_reg()?,
            }),
            43 => Ok(FastRegOp::ForIntRangeStep {
                body_pc: self.read_u32_var()?,
                exit_pc: self.read_u32_var()?,
            }),
            44 => Ok(FastRegOp::BoxF64 {
                dst: self.read_reg()?,
                src: self.read_f64_reg()?,
            }),
            45 => Ok(FastRegOp::BoxI32 {
                dst: self.read_reg()?,
                src: self.read_i32_reg()?,
            }),
            46 => Ok(FastRegOp::BoxSmallF64Vec {
                dst: self.read_reg()?,
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
            }),
            47 => Ok(FastRegOp::UnboxF64Guard {
                dst: self.read_f64_reg()?,
                src: self.read_reg()?,
                deopt_pc: self.read_u32_var()?,
            }),
            48 => Ok(FastRegOp::ResetZeroSmallF64Vec {
                sv: self.read_sv_reg()?,
                len: self.read_u8()?,
            }),
            49 => {
                let slot = self.read_slot()?;
                let sv = self.read_sv_reg()?;
                let n = self.read_bounded_len()?;
                let mut elems = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    elems.push(self.read_f64_reg()?);
                }
                let dst = self.read_opt_reg()?;
                Ok(FastRegOp::ConstructSmallF64Vec {
                    slot,
                    sv,
                    elems: elems.into_boxed_slice(),
                    dst,
                })
            }
            50 => Ok(FastRegOp::VecGetF64ByI32 {
                dst: self.read_f64_reg()?,
                base_slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
            }),
            51 => Ok(FastRegOp::VecSubPairF64 {
                dst: self.read_f64_reg()?,
                base_slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx_a: self.read_i32_reg()?,
                idx_b: self.read_i32_reg()?,
            }),
            52 => Ok(FastRegOp::VecSetF64ByI32InPlace {
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
                val: self.read_f64_reg()?,
                dst: self.read_opt_reg()?,
            }),
            53 => Ok(FastRegOp::VecAddScaledProdInPlace {
                slot: self.read_slot()?,
                sv: self.read_sv_reg()?,
                idx: self.read_i32_reg()?,
                m_slot: self.read_slot()?,
                m_sv: self.read_sv_reg()?,
                m_idx: self.read_i32_reg()?,
                a: self.read_f64_reg()?,
                b: self.read_f64_reg()?,
                negate: self.read_bool()?,
            }),
            54 => {
                let dst_slot = self.read_slot()?;
                let dst_sv = self.read_sv_reg()?;
                let x_slot = self.read_slot()?;
                let x_sv = self.read_sv_reg()?;
                let alpha = self.read_f64_reg()?;
                let y_slot = self.read_slot()?;
                let y_sv = self.read_sv_reg()?;
                let negate_term = self.read_bool()?;
                let guard_bool = if self.read_bool()? {
                    Some((
                        BoolRegIdx::from_raw(self.read_u16_var()?),
                        self.read_u32_var()?,
                    ))
                } else {
                    None
                };
                let dst = self.read_opt_reg()?;
                Ok(FastRegOp::SmallF64AxpyLocal {
                    dst_slot,
                    dst_sv,
                    x_slot,
                    x_sv,
                    alpha,
                    y_slot,
                    y_sv,
                    negate_term,
                    guard_bool,
                    dst,
                })
            }
            55 => Ok(FastRegOp::LoadUpvalue {
                dst: self.read_reg()?,
                upval: UpvalueIdx::from_raw(self.read_u16_var()?),
            }),
            56 => Ok(FastRegOp::StoreUpvalue {
                upval: UpvalueIdx::from_raw(self.read_u16_var()?),
                src: self.read_reg()?,
                dst: self.read_opt_reg()?,
            }),
            57 => Ok(FastRegOp::CallGeneric {
                dst: self.read_reg()?,
                pic: PicSlotIdx::from_raw(self.read_u16_var()?),
                sym_idx: self.read_u16_var()?,
                raw_args: self.read_raw_args()?,
            }),
            other => Err(corrupt(format!("invalid FastRegOp tag {other}"))),
        }
    }
}

/// Encodes [`FastArithKind`] into `0..=6`.
///
/// # Arguments
/// * `k` - Arithmetic kind.
///
/// # Returns
/// Tag byte.
const fn encode_arith_kind(k: FastArithKind) -> u8 {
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
fn decode_arith_kind(b: u8) -> RookResult<FastArithKind> {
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
const fn encode_cmp_kind(k: FastCmpKind) -> u8 {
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
fn decode_cmp_kind(b: u8) -> RookResult<FastCmpKind> {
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
const fn encode_unary_kind(k: FastUnaryKind) -> u8 {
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
fn decode_unary_kind(b: u8) -> RookResult<FastUnaryKind> {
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
const fn encode_math1_op(op: FastMath1Op) -> u8 {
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
fn decode_math1_op(b: u8) -> RookResult<FastMath1Op> {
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
const fn encode_i32_arith(k: I32ArithKind) -> u8 {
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
fn decode_i32_arith(b: u8) -> RookResult<I32ArithKind> {
    match b {
        0 => Ok(I32ArithKind::Add),
        1 => Ok(I32ArithKind::Sub),
        2 => Ok(I32ArithKind::Mul),
        other => Err(corrupt(format!("invalid I32ArithKind tag {other}"))),
    }
}
