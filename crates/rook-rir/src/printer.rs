// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic textual `.rir` assembly printer (`rook-rir::printer`).
//!
//! Emits canonical human-readable `RIR` modules suitable for `rook-lit` `FileCheck` suites and
//! lossless round-tripping via [`crate::parser::parse_rir`].

use crate::ir::{
    RirBoxMeta, RirElemTy, RirFunc, RirInst, RirModule, RirOp, RirRank, RirType, ValId,
};
use core::fmt::Write as _;
use rook_core::{BlockId, RDouble, RegionId, SymbolId};
use rook_error::{RookError, RookResult};
use rook_hlrir::{HlCallee, HlScalar, HlSubsetKind};
use rook_sema::CowState;
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Formats an [`RirModule`] into canonical `.rir` textual assembly.
///
/// # Arguments
/// * `module` - [`RirModule`] to print.
/// * `interner` - [`SymbolInterner`] resolving function, kernel, and string symbols.
///
/// # Returns
/// Canonical multi-line `.rir` text.
///
/// # Errors
/// Propagates invalid arena handle or unknown [`SymbolId`] lookup errors.
pub fn print_rir(module: &RirModule, interner: &SymbolInterner) -> RookResult<String> {
    let mut printer = RirPrinter {
        module,
        interner,
        bb_nums: BTreeMap::new(),
        next_bb: 1,
        out: String::new(),
        err: None,
    };
    printer.write_module();
    if let Some(err) = printer.err {
        return Err(err);
    }
    Ok(printer.out)
}

/// Stateful `.rir` assembly emitter with sticky first-error tracking.
struct RirPrinter<'a> {
    /// Source [`RirModule`].
    module: &'a RirModule,
    /// Shared [`SymbolInterner`].
    interner: &'a SymbolInterner,
    /// Sequential 1-based display numbering for live [`BlockId`]s.
    bb_nums: BTreeMap<BlockId, u32>,
    /// Next sequential display block number (`>= 1`).
    next_bb: u32,
    /// Output buffer.
    out: String,
    /// Sticky first [`RookError`] encountered during arena or symbol resolution.
    err: Option<RookError>,
}

impl RirPrinter<'_> {
    /// Records the first [`RookError`] encountered while formatting.
    ///
    /// # Arguments
    /// * `e` - [`RookError`] to retain if none was previously recorded.
    fn record_err(&mut self, e: RookError) {
        let _ = self.err.get_or_insert(e);
    }

    /// Looks up the canonical display number for `bb_id`.
    ///
    /// # Arguments
    /// * `bb_id` - Target [`BlockId`].
    ///
    /// # Returns
    /// Sequential 1-based display number.
    fn bb_num(&self, bb_id: BlockId) -> u32 {
        self.bb_nums.get(&bb_id).copied().unwrap_or(1)
    }

    /// Emits `rir.module { ... }`.
    fn write_module(&mut self) {
        let _ = writeln!(self.out, "rir.module {{");
        for func in &self.module.funcs {
            self.write_func(func);
        }
        let _ = writeln!(self.out, "}}");
    }

    /// Emits a single `rir.func` declaration and its body region.
    ///
    /// # Arguments
    /// * `func` - [`RirFunc`] to format.
    fn write_func(&mut self, func: &RirFunc) {
        let _ = write!(self.out, "  rir.func #fn{} ", func.id.raw());
        self.write_quoted_sym(func.name);
        let _ = write!(self.out, " -> ");
        self.write_type(func.return_type);
        let _ = write!(self.out, " purity={} ", func.purity);
        self.write_region(func.body, 2);
        let _ = writeln!(self.out);
    }

    /// Emits `{ ^bbN(...): ... }` at `indent` spaces.
    ///
    /// # Arguments
    /// * `region_id` - [`RegionId`] to format.
    /// * `indent` - Indentation width of the closing `}`.
    fn write_region(&mut self, region_id: RegionId, indent: usize) {
        let blocks = match self.module.region(region_id) {
            Ok(r) => r.blocks.clone(),
            Err(e) => {
                self.record_err(e);
                return;
            }
        };
        for &bb_id in &blocks {
            let n = self.next_bb;
            self.next_bb = n.saturating_add(1);
            self.bb_nums.insert(bb_id, n);
        }
        let _ = writeln!(self.out, "{{");
        let pad_bb = " ".repeat(indent);
        let pad_inst = " ".repeat(indent.saturating_add(2));
        for bb_id in blocks {
            let bb = match self.module.block(bb_id) {
                Ok(b) => b.clone(),
                Err(e) => {
                    self.record_err(e);
                    return;
                }
            };
            let _ = write!(self.out, "{pad_bb}^bb{}(", self.bb_num(bb.id));
            for (idx, p) in bb.params.iter().enumerate() {
                if idx > 0 {
                    let _ = write!(self.out, ", ");
                }
                let _ = write!(self.out, "%v{} : ", p.val.raw());
                self.write_type(p.ty);
            }
            let _ = writeln!(self.out, "):");
            for inst_id in bb.insts {
                let inst = match self.module.inst(inst_id) {
                    Ok(i) => i.clone(),
                    Err(e) => {
                        self.record_err(e);
                        return;
                    }
                };
                let _ = write!(self.out, "{pad_inst}");
                self.write_inst(&inst, indent.saturating_add(2));
                let _ = writeln!(self.out);
            }
        }
        let _ = write!(self.out, "{pad_bb}}}");
    }

    /// Emits one instruction (`[%v : ty =] rir.<op> ...`).
    ///
    /// # Arguments
    /// * `inst` - [`RirInst`] to print.
    /// * `indent` - Indentation width for nested regions.
    fn write_inst(&mut self, inst: &RirInst, indent: usize) {
        match inst.results.as_slice() {
            [] => {}
            [(v, ty)] => {
                let _ = write!(self.out, "%v{} : ", v.raw());
                self.write_type(*ty);
                let _ = write!(self.out, " = ");
            }
            many => {
                let _ = write!(self.out, "(");
                for (idx, (v, ty)) in many.iter().enumerate() {
                    if idx > 0 {
                        let _ = write!(self.out, ", ");
                    }
                    let _ = write!(self.out, "%v{} : ", v.raw());
                    self.write_type(*ty);
                }
                let _ = write!(self.out, ") = ");
            }
        }
        self.write_op(&inst.op, indent);
    }

    /// Exhaustively formats an [`RirOp`] mnemonic, operands, attributes, and nested regions.
    ///
    /// # Arguments
    /// * `op` - [`RirOp`] payload.
    /// * `indent` - Indentation width for nested regions.
    #[allow(clippy::too_many_lines)]
    fn write_op(&mut self, op: &RirOp, indent: usize) {
        match op {
            RirOp::ConstScalar(s) => self.write_const_scalar(*s),
            RirOp::ConstIndex(n) => self.write_fmt(format_args!("rir.const_index {n}")),
            RirOp::ConstI1(b) => self.write_fmt(format_args!("rir.const_i1 {b}")),
            RirOp::ConstI32(i) => self.write_fmt(format_args!("rir.const_i32 {i}")),
            RirOp::ConstF64(d) => self.write_const_f64(*d),
            RirOp::ConstVec { elem_ty, elements } => self.write_const_vec(*elem_ty, elements),
            RirOp::SeqBoxCreate { start, end, step } => self.write_seq_create(*start, *end, *step),
            RirOp::AllocVec {
                elem_ty,
                len,
                no_na,
            } => self.write_alloc_vec(*elem_ty, *len, *no_na),
            RirOp::VecLen { input } => self.write_single_val("rir.vec_len ", *input),
            RirOp::SetNoNa { target, no_na } => self.write_set_no_na(*target, *no_na),
            RirOp::BoxSexp { input } => self.write_single_val("rir.box_sexp ", *input),
            RirOp::UnboxVec { elem_ty, input } => self.write_unbox_vec(*elem_ty, *input),
            RirOp::Retain { value } => self.write_single_val("rir.retain ", *value),
            RirOp::Release { value } => self.write_single_val("rir.release ", *value),
            RirOp::EnsureUnique { input } => self.write_single_val("rir.ensure_unique ", *input),
            RirOp::FastGuard { inputs, unshadowed } => self.write_fast_guard(inputs, *unshadowed),
            RirOp::BroadcastLen { inputs } => self.write_named_tuple("rir.broadcast_len ", inputs),
            RirOp::VecLoadUnboxed { base, index } => self.write_vec_load(*base, *index),
            RirOp::VecStoreUnboxed { base, index, value } => {
                self.write_vec_store(*base, *index, *value);
            }
            RirOp::UnboxedArith {
                op: a,
                lhs,
                rhs,
                checked_i32,
            } => {
                self.write_unboxed_arith(*a, *lhs, *rhs, *checked_i32);
            }
            RirOp::UnboxedUnary { op: u, input } => self.write_unboxed_unary(*u, *input),
            RirOp::UnboxedMath { op: m, input } => self.write_unboxed_math(*m, *input),
            RirOp::SlowElemental { kernel, inputs } => {
                self.write_sym_tuple("rir.slow_elemental ", *kernel, inputs);
            }
            RirOp::SlowReduce { kind, input, na_rm } => {
                self.write_slow_reduce(*kind, *input, *na_rm);
            }
            RirOp::MatMul { lhs, rhs } => self.write_matmul(*lhs, *rhs),
            RirOp::Transpose { input } => self.write_single_val("rir.transpose ", *input),
            RirOp::Subset {
                kind,
                base,
                indices,
            } => self.write_subset(*kind, *base, indices, None),
            RirOp::Subassign {
                kind,
                base,
                indices,
                value,
            } => {
                self.write_subset(*kind, *base, indices, Some(*value));
            }
            RirOp::EnvAlloc => self.out.push_str("rir.env.alloc"),
            RirOp::EnvLoad { env, sym } => self.write_env_load(*env, *sym),
            RirOp::EnvStore {
                env,
                sym,
                value,
                is_super,
            } => {
                self.write_env_store(*env, *sym, *value, *is_super);
            }
            RirOp::PromiseCreate { expr_hint, body } => {
                self.write_promise_create(*expr_hint, *body, indent);
            }
            RirOp::PromiseForce { promise } => {
                self.write_single_val("rir.promise.force ", *promise);
            }
            RirOp::ClosureCreate { func, captures } => self.write_closure_create(*func, captures),
            RirOp::Call { callee, args } => self.write_call(*callee, args),
            RirOp::DispatchS3 { generic, args } => {
                self.write_sym_tuple("rir.dispatch_s3 ", *generic, args);
            }
            RirOp::ScfIf {
                cond,
                then_region,
                else_region,
            } => {
                self.write_scf_if(*cond, *then_region, *else_region, indent);
            }
            RirOp::ScfFor {
                lower,
                upper,
                iter_args,
                body,
            } => {
                self.write_scf_for(*lower, *upper, iter_args, *body, indent);
            }
            RirOp::ScfWhile {
                init_args,
                cond_region,
                body_region,
            } => {
                self.write_scf_while(init_args, *cond_region, *body_region, indent);
            }
            RirOp::Return { value } => self.write_single_val("rir.return ", *value),
            RirOp::Yield { values } => self.write_named_tuple("rir.yield ", values),
            RirOp::Condition { cond, args } => self.write_condition(*cond, args),
            RirOp::Br { target, args } => self.write_br(*target, args),
            RirOp::CondBr {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
            } => {
                self.write_cond_br(*cond, *then_bb, then_args, *else_bb, else_args);
            }
        }
    }

    /// Emits `<prefix>%v<N>`.
    ///
    /// # Arguments
    /// * `prefix` - Leading mnemonic and trailing space.
    /// * `val` - Operand [`ValId`].
    fn write_single_val(&mut self, prefix: &str, val: ValId) {
        let _ = write!(self.out, "{prefix}%v{}", val.raw());
    }

    /// Emits `rir.seq_box.create %s, %e, %step`.
    ///
    /// # Arguments
    /// * `start` - Start [`ValId`].
    /// * `end` - End [`ValId`].
    /// * `step` - Step [`ValId`].
    fn write_seq_create(&mut self, start: ValId, end: ValId, step: ValId) {
        let _ = write!(
            self.out,
            "rir.seq_box.create %v{}, %v{}, %v{}",
            start.raw(),
            end.raw(),
            step.raw()
        );
    }

    /// Emits `rir.alloc_vec <elem_ty> len=%len no_na=<no_na>`.
    ///
    /// # Arguments
    /// * `elem_ty` - [`RirElemTy`].
    /// * `len` - Length [`ValId`].
    /// * `no_na` - Initial `no_na` flag.
    fn write_alloc_vec(&mut self, elem_ty: RirElemTy, len: ValId, no_na: bool) {
        let _ = write!(
            self.out,
            "rir.alloc_vec {elem_ty} len=%v{} no_na={no_na}",
            len.raw()
        );
    }

    /// Emits `rir.set_no_na %target, <no_na>`.
    ///
    /// # Arguments
    /// * `target` - Target [`ValId`].
    /// * `no_na` - `no_na` flag.
    fn write_set_no_na(&mut self, target: ValId, no_na: bool) {
        let _ = write!(self.out, "rir.set_no_na %v{}, {no_na}", target.raw());
    }

    /// Emits `rir.unbox_vec <elem_ty> %input`.
    ///
    /// # Arguments
    /// * `elem_ty` - [`RirElemTy`].
    /// * `input` - Input [`ValId`].
    fn write_unbox_vec(&mut self, elem_ty: RirElemTy, input: ValId) {
        let _ = write!(self.out, "rir.unbox_vec {elem_ty} %v{}", input.raw());
    }

    /// Emits `rir.vec_load_unboxed %base[%index]`.
    ///
    /// # Arguments
    /// * `base` - Base [`ValId`].
    /// * `index` - Index [`ValId`].
    fn write_vec_load(&mut self, base: ValId, index: ValId) {
        let _ = write!(
            self.out,
            "rir.vec_load_unboxed %v{}[%v{}]",
            base.raw(),
            index.raw()
        );
    }

    /// Emits `rir.vec_store_unboxed %base[%index] <- %value`.
    ///
    /// # Arguments
    /// * `base` - Base [`ValId`].
    /// * `index` - Index [`ValId`].
    /// * `value` - Value [`ValId`].
    fn write_vec_store(&mut self, base: ValId, index: ValId, value: ValId) {
        let _ = write!(
            self.out,
            "rir.vec_store_unboxed %v{}[%v{}] <- %v{}",
            base.raw(),
            index.raw(),
            value.raw()
        );
    }

    /// Emits `rir.unboxed_arith <op> %lhs, %rhs checked_i32=<bool>`.
    ///
    /// # Arguments
    /// * `op` - [`rook_hlrir::HlArithOp`].
    /// * `lhs` - LHS [`ValId`].
    /// * `rhs` - RHS [`ValId`].
    /// * `checked_i32` - Overflow flag.
    fn write_unboxed_arith(
        &mut self,
        op: rook_hlrir::HlArithOp,
        lhs: ValId,
        rhs: ValId,
        checked_i32: bool,
    ) {
        let _ = write!(
            self.out,
            "rir.unboxed_arith {op} %v{}, %v{} checked_i32={checked_i32}",
            lhs.raw(),
            rhs.raw()
        );
    }

    /// Emits `rir.unboxed_unary <op> %input`.
    ///
    /// # Arguments
    /// * `op` - [`rook_hlrir::HlUnaryOp`].
    /// * `input` - Input [`ValId`].
    fn write_unboxed_unary(&mut self, op: rook_hlrir::HlUnaryOp, input: ValId) {
        let _ = write!(self.out, "rir.unboxed_unary {op} %v{}", input.raw());
    }

    /// Emits `rir.unboxed_math <op> %input`.
    ///
    /// # Arguments
    /// * `op` - [`rook_hlrir::HlMathOp`].
    /// * `input` - Input [`ValId`].
    fn write_unboxed_math(&mut self, op: rook_hlrir::HlMathOp, input: ValId) {
        let _ = write!(self.out, "rir.unboxed_math {op} %v{}", input.raw());
    }

    /// Emits `rir.slow_reduce <kind> %input na_rm=<na_rm>`.
    ///
    /// # Arguments
    /// * `kind` - [`rook_hlrir::HlReduceKind`].
    /// * `input` - Input [`ValId`].
    /// * `na_rm` - `na.rm` flag.
    fn write_slow_reduce(&mut self, kind: rook_hlrir::HlReduceKind, input: ValId, na_rm: bool) {
        let _ = write!(
            self.out,
            "rir.slow_reduce {kind} %v{} na_rm={na_rm}",
            input.raw()
        );
    }

    /// Emits `rir.matmul %lhs, %rhs`.
    ///
    /// # Arguments
    /// * `lhs` - LHS [`ValId`].
    /// * `rhs` - RHS [`ValId`].
    fn write_matmul(&mut self, lhs: ValId, rhs: ValId) {
        let _ = write!(self.out, "rir.matmul %v{}, %v{}", lhs.raw(), rhs.raw());
    }

    /// Appends `core::fmt::Arguments` to `self.out`.
    ///
    /// # Arguments
    /// * `args` - Pre-formatted argument bundle.
    fn write_fmt(&mut self, args: core::fmt::Arguments<'_>) {
        let _ = self.out.write_fmt(args);
    }

    /// Emits `rir.const_scalar <scalar>`.
    ///
    /// # Arguments
    /// * `s` - [`HlScalar`].
    fn write_const_scalar(&mut self, s: HlScalar) {
        self.out.push_str("rir.const_scalar ");
        self.write_typed_scalar(s);
    }

    /// Emits `rir.const_f64 <rdouble>`.
    ///
    /// # Arguments
    /// * `d` - [`RDouble`].
    fn write_const_f64(&mut self, d: RDouble) {
        self.out.push_str("rir.const_f64 ");
        self.write_rdouble(d);
    }

    /// Emits `rir.fast_guard (%inputs...) unshadowed=<bool>`.
    ///
    /// # Arguments
    /// * `inputs` - Input [`ValId`]s.
    /// * `unshadowed` - Unshadowed base primitive flag.
    fn write_fast_guard(&mut self, inputs: &[ValId], unshadowed: bool) {
        self.out.push_str("rir.fast_guard ");
        self.write_val_tuple(inputs);
        let _ = write!(self.out, " unshadowed={unshadowed}");
    }

    /// Emits `<prefix>(%vals...)`.
    ///
    /// # Arguments
    /// * `prefix` - Leading mnemonic string.
    /// * `vals` - Tuple [`ValId`]s.
    fn write_named_tuple(&mut self, prefix: &str, vals: &[ValId]) {
        self.out.push_str(prefix);
        self.write_val_tuple(vals);
    }

    /// Emits `<prefix>"<sym>" (%vals...)`.
    ///
    /// # Arguments
    /// * `prefix` - Leading mnemonic string.
    /// * `sym` - Quoted [`SymbolId`].
    /// * `vals` - Argument [`ValId`]s.
    fn write_sym_tuple(&mut self, prefix: &str, sym: SymbolId, vals: &[ValId]) {
        self.out.push_str(prefix);
        self.write_quoted_sym(sym);
        self.out.push(' ');
        self.write_val_tuple(vals);
    }

    /// Emits `rir.subset` or `rir.subassign`.
    ///
    /// # Arguments
    /// * `kind` - [`HlSubsetKind`].
    /// * `base` - Base [`ValId`].
    /// * `indices` - Index [`ValId`]s.
    /// * `assigned` - `Some(val)` for `rir.subassign`, `None` for `rir.subset`.
    fn write_subset(
        &mut self,
        kind: HlSubsetKind,
        base: ValId,
        indices: &[ValId],
        assigned: Option<ValId>,
    ) {
        let op_str = if assigned.is_some() {
            "rir.subassign"
        } else {
            "rir.subset"
        };
        let _ = write!(self.out, "{op_str} {kind} %v{}[", base.raw());
        self.write_val_csv(indices);
        self.out.push(']');
        if let Some(v) = assigned {
            let _ = write!(self.out, " <- %v{}", v.raw());
        }
    }

    /// Emits `rir.env.load %env, "<sym>"`.
    ///
    /// # Arguments
    /// * `env` - Environment [`ValId`].
    /// * `sym` - [`SymbolId`].
    fn write_env_load(&mut self, env: ValId, sym: SymbolId) {
        let _ = write!(self.out, "rir.env.load %v{}, ", env.raw());
        self.write_quoted_sym(sym);
    }

    /// Emits `rir.env.store %env, "<sym>", %val super=<bool>`.
    ///
    /// # Arguments
    /// * `env` - Environment [`ValId`].
    /// * `sym` - [`SymbolId`].
    /// * `value` - Stored [`ValId`].
    /// * `is_super` - Super-assignment flag.
    fn write_env_store(&mut self, env: ValId, sym: SymbolId, value: ValId, is_super: bool) {
        let _ = write!(self.out, "rir.env.store %v{}, ", env.raw());
        self.write_quoted_sym(sym);
        let _ = write!(self.out, ", %v{} super={is_super}", value.raw());
    }

    /// Emits `rir.promise.create [sym="..."] { ... }`.
    ///
    /// # Arguments
    /// * `expr_hint` - Optional [`SymbolId`] hint.
    /// * `body` - Thunk [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_promise_create(&mut self, expr_hint: Option<SymbolId>, body: RegionId, indent: usize) {
        self.out.push_str("rir.promise.create ");
        if let Some(sym) = expr_hint {
            self.out.push_str("sym=");
            self.write_quoted_sym(sym);
            self.out.push(' ');
        }
        self.write_region(body, indent);
    }

    /// Emits `rir.closure.create #fnN (%captures...)`.
    ///
    /// # Arguments
    /// * `func` - [`rook_core::FuncId`].
    /// * `captures` - Captured [`ValId`]s.
    fn write_closure_create(&mut self, func: rook_core::FuncId, captures: &[ValId]) {
        let _ = write!(self.out, "rir.closure.create #fn{} ", func.raw());
        self.write_val_tuple(captures);
    }

    /// Emits `rir.scf.if`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ValId`].
    /// * `then_region` - `then` [`RegionId`].
    /// * `else_region` - `else` [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_scf_if(
        &mut self,
        cond: ValId,
        then_region: RegionId,
        else_region: RegionId,
        indent: usize,
    ) {
        let _ = write!(self.out, "rir.scf.if %v{} then ", cond.raw());
        self.write_region(then_region, indent);
        self.out.push_str(" else ");
        self.write_region(else_region, indent);
    }

    /// Emits `rir.scf.for`.
    ///
    /// # Arguments
    /// * `lower` - Lower bound [`ValId`].
    /// * `upper` - Upper bound [`ValId`].
    /// * `iter_args` - Initial loop-carried [`ValId`]s.
    /// * `body` - Body [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_scf_for(
        &mut self,
        lower: ValId,
        upper: ValId,
        iter_args: &[ValId],
        body: RegionId,
        indent: usize,
    ) {
        let _ = write!(
            self.out,
            "rir.scf.for %v{} to %v{} iter_args",
            lower.raw(),
            upper.raw()
        );
        self.write_val_tuple(iter_args);
        self.out.push(' ');
        self.write_region(body, indent);
    }

    /// Emits `rir.scf.while`.
    ///
    /// # Arguments
    /// * `init_args` - Initial [`ValId`]s.
    /// * `cond_region` - Condition [`RegionId`].
    /// * `body_region` - Body [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_scf_while(
        &mut self,
        init_args: &[ValId],
        cond_region: RegionId,
        body_region: RegionId,
        indent: usize,
    ) {
        self.out.push_str("rir.scf.while iter_args");
        self.write_val_tuple(init_args);
        self.out.push_str(" cond ");
        self.write_region(cond_region, indent);
        self.out.push_str(" do ");
        self.write_region(body_region, indent);
    }

    /// Emits `rir.condition %cond (%args...)`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ValId`].
    /// * `args` - Forwarded [`ValId`]s.
    fn write_condition(&mut self, cond: ValId, args: &[ValId]) {
        let _ = write!(self.out, "rir.condition %v{} ", cond.raw());
        self.write_val_tuple(args);
    }

    /// Emits `rir.br ^bbN(%args...)`.
    ///
    /// # Arguments
    /// * `target` - Target [`BlockId`].
    /// * `args` - Forwarded [`ValId`]s.
    fn write_br(&mut self, target: BlockId, args: &[ValId]) {
        let _ = write!(self.out, "rir.br ^bb{}", self.bb_num(target));
        self.write_val_tuple(args);
    }

    /// Emits `rir.cond_br %cond, ^bbT(%t...), ^bbF(%f...)`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ValId`].
    /// * `then_bb` - True [`BlockId`].
    /// * `then_args` - True [`ValId`]s.
    /// * `else_bb` - False [`BlockId`].
    /// * `else_args` - False [`ValId`]s.
    fn write_cond_br(
        &mut self,
        cond: ValId,
        then_bb: BlockId,
        then_args: &[ValId],
        else_bb: BlockId,
        else_args: &[ValId],
    ) {
        let _ = write!(
            self.out,
            "rir.cond_br %v{}, ^bb{}",
            cond.raw(),
            self.bb_num(then_bb)
        );
        self.write_val_tuple(then_args);
        let _ = write!(self.out, ", ^bb{}", self.bb_num(else_bb));
        self.write_val_tuple(else_args);
    }

    /// Emits `rir.const_vec <elem_ty> [...]`.
    ///
    /// # Arguments
    /// * `elem_ty` - [`RirElemTy`].
    /// * `elements` - Scalar element constants.
    fn write_const_vec(&mut self, elem_ty: RirElemTy, elements: &[HlScalar]) {
        let _ = write!(self.out, "rir.const_vec {elem_ty} [");
        for (idx, el) in elements.iter().enumerate() {
            if idx > 0 {
                self.out.push_str(", ");
            }
            self.write_typed_scalar(*el);
        }
        self.out.push(']');
    }

    /// Emits `rir.call direct(#fnN) | builtin("...") | indirect(%v) (...)`.
    ///
    /// # Arguments
    /// * `callee` - [`HlCallee`].
    /// * `args` - Argument [`ValId`]s.
    fn write_call(&mut self, callee: HlCallee, args: &[ValId]) {
        self.out.push_str("rir.call ");
        match callee {
            HlCallee::Direct(fid) => {
                let _ = write!(self.out, "direct(#fn{}) ", fid.raw());
            }
            HlCallee::Builtin(sym) => {
                self.out.push_str("builtin(");
                self.write_quoted_sym(sym);
                self.out.push_str(") ");
            }
            HlCallee::Indirect(fv) => {
                let _ = write!(self.out, "indirect(%v{}) ", fv.raw());
            }
        }
        self.write_val_tuple(args);
    }

    /// Emits an [`RirType`] descriptor spelling.
    ///
    /// # Arguments
    /// * `ty` - [`RirType`] to format.
    fn write_type(&mut self, ty: RirType) {
        match ty {
            RirType::Sexp => self.out.push_str("!rir.sexp"),
            RirType::VecBox(meta) => self.write_vec_box_type(meta),
            RirType::SeqBox => self.out.push_str("!rir.seq_box"),
            RirType::EnvRef => self.out.push_str("!rir.env_ref"),
            RirType::PromiseRef => self.out.push_str("!rir.promise_ref"),
            RirType::ClosureRef => self.out.push_str("!rir.closure_ref"),
            RirType::Index => self.out.push_str("!rir.index"),
            RirType::I1 => self.out.push_str("!rir.i1"),
            RirType::I32 => self.out.push_str("!rir.i32"),
            RirType::F64 => self.out.push_str("!rir.f64"),
        }
    }

    /// Emits `!rir.vec_box<elem, rank(...), cow, no_na=..., obj=..., attrs=...>`.
    ///
    /// # Arguments
    /// * `meta` - [`RirBoxMeta`] descriptor.
    fn write_vec_box_type(&mut self, meta: RirBoxMeta) {
        let _ = write!(self.out, "!rir.vec_box<{}, ", meta.elem_ty);
        match meta.rank {
            RirRank::Known(r) => {
                let _ = write!(self.out, "rank({})", r.raw());
            }
            RirRank::Dynamic => self.out.push_str("rank(*)"),
        }
        let cow = match meta.cow {
            CowState::UniqueOwned => "unique",
            CowState::BorrowedReadOnly => "borrowed",
            CowState::MaybeShared => "shared",
        };
        let _ = write!(
            self.out,
            ", {cow}, no_na={}, obj={}, attrs={}>",
            meta.no_na, meta.is_object, meta.has_attrs
        );
    }

    /// Emits a domain-tagged [`HlScalar`] literal.
    ///
    /// # Arguments
    /// * `s` - [`HlScalar`] constant.
    fn write_typed_scalar(&mut self, s: HlScalar) {
        match s {
            HlScalar::Null => self.out.push_str("null"),
            HlScalar::Logical(v) => {
                let _ = write!(self.out, "logical {v}");
            }
            HlScalar::Int(v) => {
                let _ = write!(self.out, "int {v}");
            }
            HlScalar::Double(v) => {
                self.out.push_str("double ");
                self.write_rdouble(v);
            }
            HlScalar::Complex(c) => {
                self.out.push_str("complex (");
                self.write_rdouble(c.re);
                self.out.push_str(", ");
                self.write_rdouble(c.im);
                self.out.push(')');
            }
            HlScalar::Str(st) => {
                self.out.push_str("str ");
                match st.symbol() {
                    Some(sym) => self.write_quoted_sym(sym),
                    None => self.out.push_str("NA_character_"),
                }
            }
            HlScalar::Raw(r) => {
                let _ = write!(self.out, "raw 0x{r}");
            }
        }
    }

    /// Emits an [`RDouble`] preserving `NA_real_` (`1954`), `NaN`, and exact IEEE-754 bits.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] value.
    fn write_rdouble(&mut self, v: RDouble) {
        if v.is_na_real() {
            self.out.push_str("NA_real_");
        } else if v.is_nan_not_na() {
            self.out.push_str("NaN");
        } else {
            let _ = write!(self.out, "bits(0x{:016x})", v.to_bits());
        }
    }

    /// Emits `(%v1, %v2, ...)`.
    ///
    /// # Arguments
    /// * `vals` - Slice of [`ValId`]s.
    fn write_val_tuple(&mut self, vals: &[ValId]) {
        self.out.push('(');
        self.write_val_csv(vals);
        self.out.push(')');
    }

    /// Emits comma-separated `%v1, %v2`.
    ///
    /// # Arguments
    /// * `vals` - Slice of [`ValId`]s.
    fn write_val_csv(&mut self, vals: &[ValId]) {
        for (i, v) in vals.iter().enumerate() {
            if i > 0 {
                self.out.push_str(", ");
            }
            let _ = write!(self.out, "%v{}", v.raw());
        }
    }

    /// Resolves `sym` and writes it as a double-quoted escaped string literal.
    ///
    /// # Arguments
    /// * `sym` - [`SymbolId`] to resolve and quote.
    fn write_quoted_sym(&mut self, sym: SymbolId) {
        let bs = char::from(0x5C);
        let dq = char::from(0x22);
        let text = match self.interner.resolve(sym) {
            Ok(s) => s,
            Err(e) => {
                self.record_err(e);
                return;
            }
        };
        self.out.push(dq);
        for ch in text.chars() {
            match u32::from(ch) {
                0x5C => {
                    self.out.push(bs);
                    self.out.push(bs);
                }
                0x22 => {
                    self.out.push(bs);
                    self.out.push(dq);
                }
                0x0A => {
                    self.out.push(bs);
                    self.out.push('n');
                }
                0x0D => {
                    self.out.push(bs);
                    self.out.push('r');
                }
                0x09 => {
                    self.out.push(bs);
                    self.out.push('t');
                }
                _ => self.out.push(ch),
            }
        }
        self.out.push(dq);
    }
}
