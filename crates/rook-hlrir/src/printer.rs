// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic textual `.hlrir` printer (`rook-hlrir::printer`).
//!
//! Emits canonical human-readable `HLRIR` modules suitable for `rook-lit` `FileCheck` suites and
//! lossless round-tripping via [`crate::parser::parse_hlrir`].

use crate::ir::{HlCallee, HlFunc, HlInst, HlModule, HlOp, HlScalar, HlType, ValId};
use core::fmt::Write as _;
use rook_core::{BlockId, RDouble, RegionId, SymbolId};
use rook_error::{RookError, RookResult};
use rook_sema::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeState};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Formats an [`HlModule`] into canonical `.hlrir` textual assembly.
///
/// # Arguments
/// * `module` - [`HlModule`] to print.
/// * `interner` - [`SymbolInterner`] resolving function, class, and string symbols.
///
/// # Returns
/// Canonical multi-line `.hlrir` text.
///
/// # Errors
/// Propagates invalid arena handle or unknown [`SymbolId`] lookup errors.
pub fn print_hlrir(module: &HlModule, interner: &SymbolInterner) -> RookResult<String> {
    let mut printer = HlPrinter {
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

/// Stateful `.hlrir` assembly emitter with sticky first-error tracking.
struct HlPrinter<'a> {
    /// Source [`HlModule`].
    module: &'a HlModule,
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

impl HlPrinter<'_> {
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

    /// Emits `hlrir.module { ... }`.
    fn write_module(&mut self) {
        let _ = writeln!(self.out, "hlrir.module {{");
        for func in &self.module.funcs {
            self.write_func(func);
        }
        let _ = writeln!(self.out, "}}");
    }

    /// Emits a single `hlrir.func` declaration and its body region.
    ///
    /// # Arguments
    /// * `func` - [`HlFunc`] to format.
    fn write_func(&mut self, func: &HlFunc) {
        let _ = write!(self.out, "  hlrir.func #fn{} ", func.id.raw());
        self.write_quoted_sym(func.name);
        let _ = write!(self.out, " -> ");
        self.write_type(&func.return_type);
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
                self.write_type(&p.ty);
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

    /// Emits one instruction (`[%v : ty =] hlrir.<op> ...`).
    ///
    /// # Arguments
    /// * `inst` - [`HlInst`] to print.
    /// * `indent` - Current indentation level for nested regions.
    fn write_inst(&mut self, inst: &HlInst, indent: usize) {
        match inst.results.as_slice() {
            [] => {}
            [(v, ty)] => {
                let _ = write!(self.out, "%v{} : ", v.raw());
                self.write_type(ty);
                let _ = write!(self.out, " = ");
            }
            many => {
                let _ = write!(self.out, "(");
                for (idx, (v, ty)) in many.iter().enumerate() {
                    if idx > 0 {
                        let _ = write!(self.out, ", ");
                    }
                    let _ = write!(self.out, "%v{} : ", v.raw());
                    self.write_type(ty);
                }
                let _ = write!(self.out, ") = ");
            }
        }
        self.write_op(&inst.op, indent);
    }

    /// Emits an [`HlOp`] mnemonic, operands, attributes, and nested regions.
    ///
    /// # Arguments
    /// * `op` - [`HlOp`] payload.
    /// * `indent` - Indentation width for nested regions.
    fn write_op(&mut self, op: &HlOp, indent: usize) {
        match op {
            HlOp::ConstScalar(s) => {
                self.out.push_str("hlrir.const_scalar ");
                self.write_typed_scalar(*s);
            }
            HlOp::ConstVec {
                elem_type,
                elements,
            } => self.write_const_vec(*elem_type, elements),
            HlOp::Elemental {
                inputs,
                in_place_input,
                body,
            } => self.write_elemental(inputs, *in_place_input, *body, indent),
            HlOp::PromiseCreate { expr_hint, body } => {
                self.write_promise_create(*expr_hint, *body, indent);
            }
            HlOp::Call { callee, args } => self.write_call(*callee, args),
            HlOp::DispatchS3 { generic, args } => self.write_dispatch_s3(*generic, args),
            HlOp::EnvLoad { env, sym } => {
                let _ = write!(self.out, "hlrir.env.load %v{}, ", env.raw());
                self.write_quoted_sym(*sym);
            }
            HlOp::EnvStore {
                env,
                sym,
                value,
                is_super,
            } => self.write_env_store(*env, *sym, *value, *is_super),
            HlOp::ScfIf {
                cond,
                then_region,
                else_region,
            } => self.write_scf_if(*cond, *then_region, *else_region, indent),
            HlOp::ScfFor {
                lower,
                upper,
                iter_args,
                body,
            } => self.write_scf_for(*lower, *upper, iter_args, *body, indent),
            HlOp::ScfWhile {
                init_args,
                cond_region,
                body_region,
            } => self.write_scf_while(init_args, *cond_region, *body_region, indent),
            HlOp::CondBr {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
            } => self.write_cond_br(*cond, (*then_bb, then_args), (*else_bb, else_args)),
            HlOp::CompactSeq { .. }
            | HlOp::ElemAt { .. }
            | HlOp::Arith { .. }
            | HlOp::Unary { .. }
            | HlOp::Math { .. }
            | HlOp::Reduce { .. }
            | HlOp::MatMul { .. }
            | HlOp::Transpose { .. }
            | HlOp::Subset { .. }
            | HlOp::Subassign { .. }
            | HlOp::PromiseForce { .. }
            | HlOp::ClosureCreate { .. }
            | HlOp::EnvAlloc
            | HlOp::Return { .. }
            | HlOp::Yield { .. }
            | HlOp::Condition { .. }
            | HlOp::Br { .. } => self.write_infallible_op(op),
        }
    }

    /// Formats [`HlOp`] variants that require neither symbol resolution nor region recursion.
    ///
    /// # Arguments
    /// * `op` - Simple [`HlOp`] variant.
    fn write_infallible_op(&mut self, op: &HlOp) {
        if let HlOp::CompactSeq { start, end } = op {
            self.write_pair_op("hlrir.compact_seq", *start, *end);
        } else if let HlOp::ElemAt { base, index } = op {
            let _ = write!(
                self.out,
                "hlrir.elem_at %v{}[%v{}]",
                base.raw(),
                index.raw()
            );
        } else if let HlOp::Arith { op: aop, lhs, rhs } = op {
            let _ = write!(
                self.out,
                "hlrir.arith {aop} %v{}, %v{}",
                lhs.raw(),
                rhs.raw()
            );
        } else if let HlOp::Unary { op: uop, input } = op {
            let _ = write!(self.out, "hlrir.unary {uop} %v{}", input.raw());
        } else if let HlOp::Math { op: mop, input } = op {
            let _ = write!(self.out, "hlrir.math {mop} %v{}", input.raw());
        } else if let HlOp::Reduce { kind, input, na_rm } = op {
            let _ = write!(
                self.out,
                "hlrir.reduce {kind} %v{} na_rm={na_rm}",
                input.raw()
            );
        } else if let HlOp::MatMul { lhs, rhs } = op {
            self.write_pair_op("hlrir.matmul", *lhs, *rhs);
        } else if let HlOp::Transpose { input } = op {
            let _ = write!(self.out, "hlrir.transpose %v{}", input.raw());
        } else if let HlOp::Subset {
            kind,
            base,
            indices,
        } = op
        {
            self.write_subset(*kind, *base, indices, None);
        } else if let HlOp::Subassign {
            kind,
            base,
            indices,
            value,
            in_place,
        } = op
        {
            self.write_subset(*kind, *base, indices, Some((*value, *in_place)));
        } else if let HlOp::PromiseForce { promise } = op {
            let _ = write!(self.out, "hlrir.promise.force %v{}", promise.raw());
        } else if let HlOp::ClosureCreate { func, captures } = op {
            let _ = write!(self.out, "hlrir.closure.create #fn{} ", func.raw());
            self.write_val_tuple(captures);
        } else if let HlOp::Return { value } = op {
            let _ = write!(self.out, "hlrir.return %v{}", value.raw());
        } else if let HlOp::Yield { values } = op {
            self.write_tuple_op("hlrir.yield ", values);
        } else if let HlOp::Condition { cond, args } = op {
            let _ = write!(self.out, "hlrir.condition %v{} ", cond.raw());
            self.write_val_tuple(args);
        } else if let HlOp::Br { target, args } = op {
            let _ = write!(self.out, "hlrir.br ^bb{}", self.bb_num(*target));
            self.write_val_tuple(args);
        } else {
            self.out.push_str("hlrir.env.alloc");
        }
    }

    /// Emits `<mnemonic> %vA, %vB`.
    ///
    /// # Arguments
    /// * `mnemonic` - Opcode prefix.
    /// * `lhs` - First [`ValId`].
    /// * `rhs` - Second [`ValId`].
    fn write_pair_op(&mut self, mnemonic: &str, lhs: ValId, rhs: ValId) {
        let _ = write!(self.out, "{mnemonic} %v{}, %v{}", lhs.raw(), rhs.raw());
    }

    /// Emits `<prefix>(%v1, ...)`.
    ///
    /// # Arguments
    /// * `prefix` - Opcode prefix.
    /// * `vals` - Operand [`ValId`] slice.
    fn write_tuple_op(&mut self, prefix: &str, vals: &[ValId]) {
        self.out.push_str(prefix);
        self.write_val_tuple(vals);
    }

    /// Emits `hlrir.dispatch_s3 "generic" (...)`.
    ///
    /// # Arguments
    /// * `generic` - Generic [`SymbolId`].
    /// * `args` - Receiver and argument [`ValId`]s.
    fn write_dispatch_s3(&mut self, generic: SymbolId, args: &[ValId]) {
        self.out.push_str("hlrir.dispatch_s3 ");
        self.write_quoted_sym(generic);
        self.out.push(' ');
        self.write_val_tuple(args);
    }

    /// Emits `hlrir.const_vec <elem_type> [...]`.
    ///
    /// # Arguments
    /// * `elem_type` - Homogeneous element [`RDataType`].
    /// * `elements` - Scalar element slice.
    fn write_const_vec(&mut self, elem_type: RDataType, elements: &[HlScalar]) {
        let _ = write!(self.out, "hlrir.const_vec {elem_type} [");
        for (i, el) in elements.iter().enumerate() {
            if i > 0 {
                let _ = write!(self.out, ", ");
            }
            self.write_typed_scalar(*el);
        }
        let _ = write!(self.out, "]");
    }

    /// Emits `hlrir.elemental (...) [in_place=K] { ... }`.
    ///
    /// # Arguments
    /// * `inputs` - Input [`ValId`]s.
    /// * `in_place_input` - Optional reusable input index.
    /// * `body` - Elemental [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_elemental(
        &mut self,
        inputs: &[ValId],
        in_place_input: Option<usize>,
        body: RegionId,
        indent: usize,
    ) {
        let _ = write!(self.out, "hlrir.elemental ");
        self.write_val_tuple(inputs);
        if let Some(ip) = in_place_input {
            let _ = write!(self.out, " in_place={ip}");
        }
        let _ = write!(self.out, " ");
        self.write_region(body, indent);
    }

    /// Emits `hlrir.subset` or `hlrir.subassign`.
    ///
    /// # Arguments
    /// * `kind` - [`crate::ir::HlSubsetKind`].
    /// * `base` - Container [`ValId`].
    /// * `indices` - Index [`ValId`]s.
    /// * `subassign` - `None` for `subset`, or `Some((value, in_place))` for `subassign`.
    fn write_subset(
        &mut self,
        kind: crate::ir::HlSubsetKind,
        base: ValId,
        indices: &[ValId],
        subassign: Option<(ValId, bool)>,
    ) {
        let mnemonic = if subassign.is_some() {
            "hlrir.subassign"
        } else {
            "hlrir.subset"
        };
        let _ = write!(self.out, "{mnemonic} {kind} %v{}[", base.raw());
        self.write_val_csv(indices);
        let _ = write!(self.out, "]");
        if let Some((value, in_place)) = subassign {
            let _ = write!(self.out, " <- %v{} in_place={in_place}", value.raw());
        }
    }

    /// Emits `hlrir.promise.create [sym="..."] { ... }`.
    ///
    /// # Arguments
    /// * `expr_hint` - Optional symbol hint.
    /// * `body` - Promise [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_promise_create(&mut self, expr_hint: Option<SymbolId>, body: RegionId, indent: usize) {
        let _ = write!(self.out, "hlrir.promise.create ");
        if let Some(sym) = expr_hint {
            let _ = write!(self.out, "sym=");
            self.write_quoted_sym(sym);
            let _ = write!(self.out, " ");
        }
        self.write_region(body, indent);
    }

    /// Emits `hlrir.call <callee> (...)`.
    ///
    /// # Arguments
    /// * `callee` - [`HlCallee`].
    /// * `args` - Call argument [`ValId`]s.
    fn write_call(&mut self, callee: HlCallee, args: &[ValId]) {
        let _ = write!(self.out, "hlrir.call ");
        match callee {
            HlCallee::Direct(fid) => {
                let _ = write!(self.out, "direct(#fn{}) ", fid.raw());
            }
            HlCallee::Builtin(sym) => {
                let _ = write!(self.out, "builtin(");
                self.write_quoted_sym(sym);
                let _ = write!(self.out, ") ");
            }
            HlCallee::Indirect(fv) => {
                let _ = write!(self.out, "indirect(%v{}) ", fv.raw());
            }
        }
        self.write_val_tuple(args);
    }

    /// Emits `hlrir.env.store %env, "sym", %val super=<bool>`.
    ///
    /// # Arguments
    /// * `env` - Environment [`ValId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `value` - Stored [`ValId`].
    /// * `is_super` - Super-assignment flag.
    fn write_env_store(&mut self, env: ValId, sym: SymbolId, value: ValId, is_super: bool) {
        let _ = write!(self.out, "hlrir.env.store %v{}, ", env.raw());
        self.write_quoted_sym(sym);
        let _ = write!(self.out, ", %v{} super={is_super}", value.raw());
    }

    /// Emits `hlrir.scf.if %cond then { ... } else { ... }`.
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
        let _ = write!(self.out, "hlrir.scf.if %v{} then ", cond.raw());
        self.write_region(then_region, indent);
        let _ = write!(self.out, " else ");
        self.write_region(else_region, indent);
    }

    /// Emits `hlrir.scf.for %lo to %hi iter_args(...) { ... }`.
    ///
    /// # Arguments
    /// * `lower` - Lower bound [`ValId`].
    /// * `upper` - Upper bound [`ValId`].
    /// * `iter_args` - Initial `iter_args` [`ValId`]s.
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
            "hlrir.scf.for %v{} to %v{} iter_args",
            lower.raw(),
            upper.raw()
        );
        self.write_val_tuple(iter_args);
        let _ = write!(self.out, " ");
        self.write_region(body, indent);
    }

    /// Emits `hlrir.scf.while iter_args(...) cond { ... } do { ... }`.
    ///
    /// # Arguments
    /// * `init_args` - Initial `iter_args`.
    /// * `cond_region` - Header [`RegionId`].
    /// * `body_region` - Body [`RegionId`].
    /// * `indent` - Indentation width.
    fn write_scf_while(
        &mut self,
        init_args: &[ValId],
        cond_region: RegionId,
        body_region: RegionId,
        indent: usize,
    ) {
        let _ = write!(self.out, "hlrir.scf.while iter_args");
        self.write_val_tuple(init_args);
        let _ = write!(self.out, " cond ");
        self.write_region(cond_region, indent);
        let _ = write!(self.out, " do ");
        self.write_region(body_region, indent);
    }

    /// Emits `hlrir.cond_br %cond, ^bbT(...), ^bbE(...)`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ValId`].
    /// * `then_arm` - `(then_bb, then_args)`.
    /// * `else_arm` - `(else_bb, else_args)`.
    fn write_cond_br(
        &mut self,
        cond: ValId,
        then_arm: (BlockId, &[ValId]),
        else_arm: (BlockId, &[ValId]),
    ) {
        let _ = write!(
            self.out,
            "hlrir.cond_br %v{}, ^bb{}",
            cond.raw(),
            self.bb_num(then_arm.0)
        );
        self.write_val_tuple(then_arm.1);
        let _ = write!(self.out, ", ^bb{}", self.bb_num(else_arm.0));
        self.write_val_tuple(else_arm.1);
    }

    /// Emits an [`HlType`] (`!hlrir.index`, `!hlrir.env`, `!hlrir.promise<...>`, `!hlrir.tensor<...>`).
    ///
    /// # Arguments
    /// * `ty` - [`HlType`] to format.
    fn write_type(&mut self, ty: &HlType) {
        match ty {
            HlType::Index => {
                let _ = write!(self.out, "!hlrir.index");
            }
            HlType::Env => {
                let _ = write!(self.out, "!hlrir.env");
            }
            HlType::Promise(lat) => {
                let _ = write!(self.out, "!hlrir.promise<");
                self.write_lattice(lat);
                let _ = write!(self.out, ">");
            }
            HlType::Tensor(lat) => {
                let _ = write!(self.out, "!hlrir.tensor<");
                self.write_lattice(lat);
                let _ = write!(self.out, ">");
            }
        }
    }

    /// Emits the 5-axis [`RTypeLattice`] payload inside `<...>`.
    ///
    /// # Arguments
    /// * `lat` - [`RTypeLattice`] to format.
    fn write_lattice(&mut self, lat: &RTypeLattice) {
        let dt = match lat.data_type {
            RDataType::Bottom => "bottom",
            RDataType::Null => "null",
            RDataType::Logical => "logical",
            RDataType::Int => "int",
            RDataType::Double => "double",
            RDataType::Complex => "complex",
            RDataType::Character => "character",
            RDataType::Raw => "raw",
            RDataType::List => "list",
            RDataType::Closure => "closure",
            RDataType::AnySexp => "any",
        };
        let _ = write!(self.out, "{dt}, ");
        match &lat.shape {
            ShapeState::Scalar => {
                let _ = write!(self.out, "scalar");
            }
            ShapeState::KnownLen(ext) => {
                let _ = write!(self.out, "len({})", ext.raw());
            }
            ShapeState::KnownDims(dims) => {
                let _ = write!(self.out, "dims(");
                for (i, d) in dims.as_slice().iter().enumerate() {
                    if i > 0 {
                        let _ = write!(self.out, "x");
                    }
                    let _ = write!(self.out, "{}", d.raw());
                }
                let _ = write!(self.out, ")");
            }
            ShapeState::DynamicRank(rk) => {
                let _ = write!(self.out, "rank({})", rk.raw());
            }
            ShapeState::UnknownShape => {
                let _ = write!(self.out, "unknown");
            }
        }
        let na = match lat.na {
            NaState::GuaranteedNoNa => "no_na",
            NaState::MayContainNa => "may_na",
            NaState::AlwaysNa => "always_na",
        };
        let _ = write!(self.out, ", {na}, ");
        match lat.object {
            ObjectState::GuaranteedUnclassed => {
                let _ = write!(self.out, "unclassed");
            }
            ObjectState::KnownClass(sym) => {
                let _ = write!(self.out, "class(");
                self.write_quoted_sym(sym);
                let _ = write!(self.out, ")");
            }
            ObjectState::MayBeObject => {
                let _ = write!(self.out, "may_obj");
            }
        }
        let cow = match lat.cow {
            CowState::UniqueOwned => "unique",
            CowState::BorrowedReadOnly => "borrowed",
            CowState::MaybeShared => "shared",
        };
        let _ = write!(self.out, ", {cow}");
    }

    /// Emits a domain-tagged [`HlScalar`] literal (`null`, `logical TRUE`, `int 42L`, `double bits(...)`, etc.).
    ///
    /// # Arguments
    /// * `s` - [`HlScalar`] constant.
    fn write_typed_scalar(&mut self, s: HlScalar) {
        match s {
            HlScalar::Null => {
                let _ = write!(self.out, "null");
            }
            HlScalar::Logical(v) => {
                let _ = write!(self.out, "logical {v}");
            }
            HlScalar::Int(v) => {
                let _ = write!(self.out, "int {v}");
            }
            HlScalar::Double(v) => {
                let _ = write!(self.out, "double ");
                self.write_rdouble(v);
            }
            HlScalar::Complex(c) => {
                let _ = write!(self.out, "complex (");
                self.write_rdouble(c.re);
                let _ = write!(self.out, ", ");
                self.write_rdouble(c.im);
                let _ = write!(self.out, ")");
            }
            HlScalar::Str(st) => {
                let _ = write!(self.out, "str ");
                match st.symbol() {
                    Some(sym) => self.write_quoted_sym(sym),
                    None => {
                        let _ = write!(self.out, "NA_character_");
                    }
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
            let _ = write!(self.out, "NA_real_");
        } else if v.is_nan_not_na() {
            let _ = write!(self.out, "NaN");
        } else {
            let _ = write!(self.out, "bits(0x{:016x})", v.to_bits());
        }
    }

    /// Emits `(%v1, %v2, ...)`.
    ///
    /// # Arguments
    /// * `vals` - Slice of [`ValId`]s.
    fn write_val_tuple(&mut self, vals: &[ValId]) {
        let _ = write!(self.out, "(");
        self.write_val_csv(vals);
        let _ = write!(self.out, ")");
    }

    /// Emits comma-separated `%v1, %v2`.
    ///
    /// # Arguments
    /// * `vals` - Slice of [`ValId`]s.
    fn write_val_csv(&mut self, vals: &[ValId]) {
        for (i, v) in vals.iter().enumerate() {
            if i > 0 {
                let _ = write!(self.out, ", ");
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
