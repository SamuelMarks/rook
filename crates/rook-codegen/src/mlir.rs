// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed upstream MLIR dialect representation, `RIR` lowering, and optimization passes (`rook-codegen::mlir`).
//!
//! Lowers [`rook_core::Verified<RirModule>`] into upstream MLIR dialects (`linalg`, `scf`, `arith`,
//! `math`, `vector`, `memref`, `func`, `llvm`) and runs canonicalization, CSE, `linalg` elementwise
//! fusion, loop-invariant code motion (`LICM`), loop tiling, SIMD vectorization (`vector<4xf64>` /
//! `vector<8xi32>`), and balanced COW reference-count verification.

use crate::context::{CodegenContext, MlirDialect, OptLevel, codegen_err};
use crate::line_corr::{
    LineCorrelationMap, MlirSourceLoc, OutputLineCursor, record_line_correlation,
};
use core::fmt::{self, Write as _};
use rook_core::Verified;
use rook_error::{EmptySourceProvider, RookResult, SourceProvider};
use rook_hlrir::{HlArithOp, HlCallee, HlMathOp, HlReduceKind, HlScalar, HlUnaryOp};
use rook_rir::{
    RirBlock, RirElemTy, RirFunc, RirInst, RirModule, RirOp, RirRank, RirRegion, RirType, ValId,
};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

/// Scalar element type inside MLIR `memref`, `tensor`, and `vector` types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MlirElemTy {
    /// `i1` boolean / logical flag.
    I1,
    /// `i8` raw byte.
    I8,
    /// `i32` 32-bit signed integer.
    I32,
    /// `i64` 64-bit integer / symbol handle.
    I64,
    /// `f64` IEEE-754 double precision float.
    F64,
}

impl MlirElemTy {
    /// Canonical MLIR assembly spelling of this element type.
    ///
    /// # Returns
    /// Static MLIR type token (`"i1"`, `"i8"`, `"i32"`, `"i64"`, `"f64"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::I1 => "i1",
            Self::I8 => "i8",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::F64 => "f64",
        }
    }

    /// Maps an [`RirElemTy`] to its unboxed MLIR storage element type.
    ///
    /// # Arguments
    /// * `elem` - Source [`RirElemTy`].
    ///
    /// # Returns
    /// Corresponding [`MlirElemTy`].
    #[must_use]
    pub const fn from_rir_elem(elem: RirElemTy) -> Self {
        match elem {
            RirElemTy::Logical | RirElemTy::Int => Self::I32,
            RirElemTy::Double | RirElemTy::Complex => Self::F64,
            RirElemTy::Raw => Self::I8,
            RirElemTy::Character | RirElemTy::Sexp => Self::I64,
        }
    }
}

/// First-class MLIR value type used across `func`, `linalg`, `scf`, `memref`, `vector`, and `llvm` dialects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MlirType {
    /// `index` platform-width subscript/loop counter.
    Index,
    /// `i1` boolean predicate.
    I1,
    /// `i32` 32-bit signed integer.
    I32,
    /// `i64` 64-bit integer.
    I64,
    /// `f64` 64-bit IEEE-754 float.
    F64,
    /// Dynamic 1-D contiguous buffer `memref<?xElem>`.
    MemRef1D(
        /// Element type.
        MlirElemTy,
    ),
    /// Dynamic 2-D column-major matrix buffer `memref<?x?xElem>`.
    MemRef2D(
        /// Element type.
        MlirElemTy,
    ),
    /// Fixed-width SIMD vector `vector<NxElem>` (e.g. `vector<4xf64>`, `vector<8xi32>`).
    Vector {
        /// Number of SIMD lanes (`4` for `f64`, `8` for `i32`).
        lanes: u32,
        /// Element lane type.
        elem: MlirElemTy,
    },
    /// Universal 16-byte `Sexp` ABI struct `!llvm.struct<"rook.sexp", (i64, i64)>`.
    SexpStruct,
    /// Opaque runtime pointer `!llvm.ptr` (used for `EnvRef`, `PromiseRef`, `ClosureRef`, `SeqBox`).
    LlvmPtr,
}

impl MlirType {
    /// Maps an [`RirType`] into its lowered [`MlirType`].
    ///
    /// # Arguments
    /// * `ty` - Source [`RirType`].
    ///
    /// # Returns
    /// Lowered [`MlirType`].
    #[must_use]
    pub const fn from_rir_type(ty: &RirType) -> Self {
        match ty {
            RirType::Index => Self::Index,
            RirType::I1 => Self::I1,
            RirType::I32 => Self::I32,
            RirType::F64 => Self::F64,
            RirType::Sexp => Self::SexpStruct,
            RirType::SeqBox | RirType::EnvRef | RirType::PromiseRef | RirType::ClosureRef => {
                Self::LlvmPtr
            }
            RirType::VecBox(meta) => {
                let elem = MlirElemTy::from_rir_elem(meta.elem_ty);
                match meta.rank {
                    RirRank::Known(rook_core::Rank::MATRIX) => Self::MemRef2D(elem),
                    RirRank::Known(_) | RirRank::Dynamic => Self::MemRef1D(elem),
                }
            }
        }
    }

    /// Returns `true` if this MLIR type represents a reference-counted R value or buffer.
    ///
    /// # Returns
    /// `true` for `MemRef1D`, `MemRef2D`, `SexpStruct`, and `LlvmPtr`.
    #[must_use]
    pub const fn is_refcounted(&self) -> bool {
        matches!(
            self,
            Self::MemRef1D(_) | Self::MemRef2D(_) | Self::SexpStruct | Self::LlvmPtr
        )
    }
}

impl fmt::Display for MlirType {
    /// Formats the canonical upstream MLIR type spelling.
    ///
    /// # Arguments
    /// * `f` - Formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Index => f.write_str("index"),
            Self::I1 => f.write_str("i1"),
            Self::I32 => f.write_str("i32"),
            Self::I64 => f.write_str("i64"),
            Self::F64 => f.write_str("f64"),
            Self::MemRef1D(e) => write!(f, "memref<?x{}>", e.as_str()),
            Self::MemRef2D(e) => write!(f, "memref<?x?x{}>", e.as_str()),
            Self::Vector { lanes, elem } => write!(f, "vector<{lanes}x{}>", elem.as_str()),
            Self::SexpStruct => f.write_str("!llvm.struct<\"rook.sexp\", (i64, i64)>"),
            Self::LlvmPtr => f.write_str("!llvm.ptr"),
        }
    }
}

/// Strongly-typed SSA value identifier inside an [`MlirFunc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MlirVal(
    /// 1-based SSA value number (`%m1`, `%m2`, ...).
    pub u32,
);

impl fmt::Display for MlirVal {
    /// Formats `%m<id>`.
    ///
    /// # Arguments
    /// * `f` - Formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%m{}", self.0)
    }
}

/// Pure elemental kernel combinator kind inside `linalg.generic` / SIMD `vector` loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ElementalKernelOp {
    /// `arith.addf` / `arith.addi`.
    Add,
    /// `arith.subf` / `arith.subi`.
    Sub,
    /// `arith.mulf` / `arith.muli`.
    Mul,
    /// `arith.divf`.
    Div,
    /// `math.fma` (`a * b + c`).
    Fma,
    /// Fused multiply-subtract (`a * b - c`).
    Fms,
    /// Fused subtract-add (`a - b + c`).
    SubAdd,
    /// Fused scaled multiply-add (`c * a * b + d`).
    ScaledMulAdd,
    /// Fused sum of two squares (`a * a + b * b`).
    SumSq2,
    /// `math.sqrt` unary kernel.
    Sqrt,
}

impl ElementalKernelOp {
    /// Mnemonic used in MLIR comments/attributes and LLVM lowering.
    ///
    /// # Returns
    /// Static mnemonic string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Fma => "fma",
            Self::Fms => "fms",
            Self::SubAdd => "sub_add",
            Self::ScaledMulAdd => "scaled_mul_add",
            Self::SumSq2 => "sum_sq2",
            Self::Sqrt => "sqrt",
        }
    }
}

/// Strongly-typed upstream MLIR dialect operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MlirOp {
    /// `arith.constant` (`index`, `i1`, `i32`, `i64`, or bit-exact `f64`).
    ArithConstant {
        /// Literal text (`"1"`, `"true"`, `"0x7ff80000000007a2"`, `"3.500000e+00"`).
        literal: String,
    },
    /// `memref.alloc(%len) : memref<?xElem>` (with optional `linalg.fill` zero-init).
    MemRefAlloc {
        /// Dynamic length SSA operand.
        len: MlirVal,
        /// Element type.
        elem: MlirElemTy,
        /// `no_na` header invariant attached to the allocated buffer.
        no_na: bool,
    },
    /// `linalg.fill ins(%fill_val) outs(%dst)`.
    LinalgFill {
        /// Fill scalar SSA value.
        value: MlirVal,
        /// Target `memref` buffer.
        dst: MlirVal,
    },
    /// `linalg.generic` rank-1 elemental kernel over contiguous unboxed buffers.
    LinalgGeneric1D {
        /// Elemental operation kind (`add`, `sub`, `mul`, `div`, `fma`, `sqrt`).
        kernel: ElementalKernelOp,
        /// Element type (`f64` or `i32`).
        elem: MlirElemTy,
        /// Input buffer SSA operands (`1` for unary, `2` for binary, `3` for fused `fma`).
        inputs: Vec<MlirVal>,
        /// Output buffer SSA operand (`outs(%dst)`).
        output: MlirVal,
        /// Optional loop tile size (`Some(64)` under `-O3`).
        tile_size: Option<u32>,
    },
    /// SIMD vectorized elemental loop (`vector.load` -> `vector<4xf64>` / `vector<8xi32>` -> `vector.store`).
    SimdElementalLoop {
        /// Elemental operation (`add`, `sub`, `mul`, `div`, `fma`, `sqrt`).
        kernel: ElementalKernelOp,
        /// SIMD vector type (`vector<4xf64>` or `vector<8xi32>`).
        vec_ty: MlirType,
        /// Input buffer operands.
        inputs: Vec<MlirVal>,
        /// Output buffer operand.
        output: MlirVal,
        /// Optional outer cache tile size (`-O3`).
        tile_size: Option<u32>,
    },
    /// `linalg.matmul ins(%lhs, %rhs : memref<?x?xf64>, memref<?x?xf64>) outs(%dst : memref<?x?xf64>)`.
    LinalgMatmul {
        /// Left matrix operand.
        lhs: MlirVal,
        /// Right matrix operand.
        rhs: MlirVal,
    },
    /// `memref.dim %buf, %c0 : memref<...>`.
    MemRefDim {
        /// Source buffer.
        buffer: MlirVal,
    },
    /// `memref.load %buf[%idx]`.
    MemRefLoad {
        /// Source buffer.
        buffer: MlirVal,
        /// 1-based / normalized index.
        index: MlirVal,
    },
    /// `memref.store %val, %buf[%idx]`.
    MemRefStore {
        /// Stored lane value.
        value: MlirVal,
        /// Destination buffer.
        buffer: MlirVal,
        /// Target index.
        index: MlirVal,
    },
    /// `arith.*` binary operation (`addf`, `subf`, `mulf`, `divf`, `addi`, `subi`, `muli`, `cmpf`, `cmpi`).
    ArithBinary {
        /// Upstream `arith` op mnemonic (e.g. `"arith.addf"`, `"arith.addi"`).
        mnemonic: &'static str,
        /// Left SSA value.
        lhs: MlirVal,
        /// Right SSA value.
        rhs: MlirVal,
    },
    /// `arith.negf` / `math.*` unary operation (`math.sqrt`, `math.log`, `math.exp`, `math.sin`, `math.cos`, `math.absf`, ...).
    UnaryIntrinsic {
        /// Upstream `arith` or `math` op mnemonic (e.g. `"math.sqrt"`).
        mnemonic: &'static str,
        /// Input SSA value.
        input: MlirVal,
    },
    /// COW `func.call @rook_rt_retain(%val)` increment.
    Retain {
        /// Reference-counted value.
        value: MlirVal,
    },
    /// COW `func.call @rook_rt_release(%val)` balanced drop.
    Release {
        /// Reference-counted value.
        value: MlirVal,
    },
    /// COW `func.call @rook_rt_ensure_unique(%val)` copy-on-write guard.
    EnsureUnique {
        /// Target buffer value.
        input: MlirVal,
    },
    /// Runtime helper `func.call @<symbol>(%args...)`.
    RuntimeCall {
        /// Runtime C ABI symbol name (`"rook_rt_fast_guard"`, `"rook_rt_slow_elemental"`, ...).
        callee: String,
        /// Call arguments.
        args: Vec<MlirVal>,
    },
    /// `scf.if %cond -> (Ty) { ... } else { ... }`.
    ScfIf {
        /// `i1` condition value.
        cond: MlirVal,
        /// `then` nested instructions + yielded value.
        then_body: MlirBlock,
        /// `else` nested instructions + yielded value.
        else_body: MlirBlock,
    },
    /// `scf.for %iv = %lb to %ub step %c1 iter_args(%acc = %init) -> (Ty) { ... }`.
    ScfFor {
        /// Induction variable SSA handle.
        iv: MlirVal,
        /// Lower bound.
        lower: MlirVal,
        /// Upper bound.
        upper: MlirVal,
        /// Loop-carried `(param_val, init_val, ty)` bindings.
        iter_args: Vec<(MlirVal, MlirVal, MlirType)>,
        /// Loop body block ending in `ScfYield`.
        body: MlirBlock,
    },
    /// `scf.while` structured loop.
    ScfWhile {
        /// Initial loop-carried `(param_val, init_val, ty)` bindings.
        init_args: Vec<(MlirVal, MlirVal, MlirType)>,
        /// Condition block ending in `ScfCondition`.
        cond_block: MlirBlock,
        /// Body block ending in `ScfYield`.
        body_block: MlirBlock,
    },
    /// `scf.yield %vals...`.
    ScfYield {
        /// Yielded values.
        values: Vec<MlirVal>,
    },
    /// `scf.condition(%cond) %args...`.
    ScfCondition {
        /// Continuation `i1` predicate.
        cond: MlirVal,
        /// Forwarded values.
        args: Vec<MlirVal>,
    },
    /// `func.return %val : Ty`.
    FuncReturn {
        /// Returned SSA value.
        value: MlirVal,
    },
}

/// Single typed MLIR instruction inside an [`MlirBlock`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlirInst {
    /// Optional result `(val, ty)` (`None` for side-effecting stores/releases/terminators).
    pub result: Option<(MlirVal, MlirType)>,
    /// Operation payload.
    pub op: MlirOp,
    /// Optional 1-based source file, line, and column provenance (`loc("<file>":<line>:<col>)`).
    pub loc: Option<MlirSourceLoc>,
}

/// Sequence of [`MlirInst`] instructions forming a structured region block.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MlirBlock {
    /// Block instructions in dominance order.
    pub insts: Vec<MlirInst>,
}

/// Lowered MLIR function (`func.func @name(...) -> RetTy`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlirFunc {
    /// Sanitized symbol name (`"main"`, `"fn_1"`, ...).
    pub sym_name: String,
    /// Entry parameters `(val, ty)`.
    pub params: Vec<(MlirVal, MlirType)>,
    /// Function return type.
    pub ret_ty: MlirType,
    /// Entry block body.
    pub body: MlirBlock,
    /// Next fresh [`MlirVal`] counter (`>= 1`).
    pub next_val: u32,
}

/// Complete lowered MLIR module ready for optimization passes and LLVM IR translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MlirModule {
    /// Target triple metadata attribute (`llvm.target_triple`).
    pub target_triple: String,
    /// Lowered MLIR functions.
    pub funcs: Vec<MlirFunc>,
}

/// Safe SSA value allocator and RIR-to-MLIR function lowering state.
struct FuncLowerer<'a> {
    /// Shared [`SymbolInterner`].
    interner: &'a SymbolInterner,
    /// Source map / provider resolving instruction byte spans into 1-based `(file, line, col)`.
    sources: &'a dyn SourceProvider,
    /// Full [`RirModule`] for region/block/inst lookups.
    rir: &'a RirModule,
    /// Mapping from RIR [`ValId`] to lowered `(MlirVal, MlirType)`.
    val_map: BTreeMap<ValId, (MlirVal, MlirType)>,
    /// Next fresh 1-based [`MlirVal`] ID.
    next_id: u32,
}

impl FuncLowerer<'_> {
    /// Allocates a fresh [`MlirVal`].
    ///
    /// # Returns
    /// Fresh [`MlirVal`].
    const fn fresh_val(&mut self) -> MlirVal {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        MlirVal(id)
    }

    /// Binds an RIR [`ValId`] to a fresh [`MlirVal`] with lowered `rir_ty`.
    ///
    /// # Arguments
    /// * `vid` - Source RIR [`ValId`].
    /// * `rir_ty` - Source [`RirType`].
    ///
    /// # Returns
    /// `(MlirVal, MlirType)` pair.
    fn bind_rir_val(&mut self, vid: ValId, rir_ty: RirType) -> (MlirVal, MlirType) {
        let mty = MlirType::from_rir_type(&rir_ty);
        let mv = self.fresh_val();
        self.val_map.insert(vid, (mv, mty));
        (mv, mty)
    }

    /// Resolves a previously bound RIR [`ValId`] (verified in-bounds by [`rook_rir::RirVerifier`]).
    ///
    /// # Arguments
    /// * `vid` - RIR [`ValId`].
    ///
    /// # Returns
    /// Lowered `(MlirVal, MlirType)`.
    fn lookup_val(&self, vid: ValId) -> (MlirVal, MlirType) {
        self.val_map
            .get(&vid)
            .copied()
            .unwrap_or((MlirVal(1), MlirType::SexpStruct))
    }

    /// Lowers an [`RirRegion`] into a single structured [`MlirBlock`].
    ///
    /// # Arguments
    /// * `reg_id` - Source [`rook_core::RegionId`].
    /// * `prebound_entry_params` - Optional pre-allocated [`MlirVal`]s for entry block parameters.
    ///
    /// # Returns
    /// Lowered [`MlirBlock`].
    fn lower_region(
        &mut self,
        reg_id: rook_core::RegionId,
        prebound_entry_params: Option<&[(MlirVal, MlirType)]>,
    ) -> MlirBlock {
        let mut out = MlirBlock::default();
        let blocks: Vec<rook_core::BlockId> = self
            .rir
            .regions
            .get(reg_id.zero_index())
            .map_or_default(|r: &RirRegion| r.blocks.clone());
        for (b_idx, bb_id) in blocks.into_iter().enumerate() {
            let (params, inst_ids) = self
                .rir
                .blocks
                .get(bb_id.zero_index())
                .map_or_default(|b: &RirBlock| (b.params.clone(), b.insts.clone()));
            if b_idx == 0
                && let Some(pre) = prebound_entry_params
            {
                for (p, &mapped) in params.iter().zip(pre.iter()) {
                    self.val_map.insert(p.val, mapped);
                }
            } else {
                for p in &params {
                    let _ = self.bind_rir_val(p.val, p.ty);
                }
            }
            for inst in inst_ids
                .into_iter()
                .filter_map(|iid| self.rir.insts.get(iid.zero_index()).cloned())
            {
                self.lower_inst(&inst, &mut out);
            }
        }
        out
    }

    /// Lowers a single [`RirInst`] and appends corresponding [`MlirInst`]s to `out`.
    ///
    /// # Arguments
    /// * `inst` - Source [`RirInst`].
    /// * `out` - Destination [`MlirBlock`].
    #[allow(clippy::too_many_lines)]
    fn lower_inst(&mut self, inst: &RirInst, out: &mut MlirBlock) {
        let start_len = out.insts.len();
        let loc = MlirSourceLoc::from_span(inst.span, self.sources);
        let res_pair = inst
            .results
            .first()
            .map(|&(v, ty)| self.bind_rir_val(v, ty));
        match &inst.op {
            RirOp::ConstIndex(n) => push_op(
                out,
                res_pair,
                MlirOp::ArithConstant {
                    literal: n.to_string(),
                },
            ),
            RirOp::ConstI1(b) => push_op(
                out,
                res_pair,
                MlirOp::ArithConstant {
                    literal: b.to_string(),
                },
            ),
            RirOp::ConstI32(ri) => push_op(
                out,
                res_pair,
                MlirOp::ArithConstant {
                    literal: ri.raw_abi().to_string(),
                },
            ),
            RirOp::ConstF64(rd) => push_op(
                out,
                res_pair,
                MlirOp::ArithConstant {
                    literal: format!("0x{:016x}", rd.to_bits()),
                },
            ),
            RirOp::ConstScalar(sc) => {
                let lit = format_hl_scalar_const(sc, self.interner);
                push_op(
                    out,
                    res_pair,
                    MlirOp::RuntimeCall {
                        callee: format!("rook_rt_const_{lit}"),
                        args: Vec::new(),
                    },
                );
            }
            RirOp::ConstVec { elem_ty, elements } => {
                let len_v = self.fresh_val();
                out.insts.push(MlirInst {
                    result: Some((len_v, MlirType::Index)),
                    op: MlirOp::ArithConstant {
                        literal: elements.len().to_string(),
                    },
                    loc: None,
                });
                push_op(
                    out,
                    res_pair,
                    MlirOp::MemRefAlloc {
                        len: len_v,
                        elem: MlirElemTy::from_rir_elem(*elem_ty),
                        no_na: true,
                    },
                );
            }
            RirOp::AllocVec {
                elem_ty,
                len,
                no_na,
            } => {
                let (lv, _) = self.lookup_val(*len);
                let melem = MlirElemTy::from_rir_elem(*elem_ty);
                push_op(
                    out,
                    res_pair,
                    MlirOp::MemRefAlloc {
                        len: lv,
                        elem: melem,
                        no_na: *no_na,
                    },
                );
                let zero_v = self.fresh_val();
                let (z_ty, z_lit) = match melem {
                    MlirElemTy::F64 => (MlirType::F64, "0.000000e+00"),
                    MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I32 => (MlirType::I32, "0"),
                    MlirElemTy::I64 => (MlirType::I64, "0"),
                };
                out.insts.push(MlirInst {
                    result: Some((zero_v, z_ty)),
                    op: MlirOp::ArithConstant {
                        literal: z_lit.to_owned(),
                    },
                    loc: None,
                });
                let dst_v = res_pair.map_or(zero_v, |(dv, _)| dv);
                out.insts.push(MlirInst {
                    result: None,
                    op: MlirOp::LinalgFill {
                        value: zero_v,
                        dst: dst_v,
                    },
                    loc: None,
                });
            }
            RirOp::VecLen { input } => {
                let (iv, ity) = self.lookup_val(*input);
                if matches!(ity, MlirType::MemRef1D(_) | MlirType::MemRef2D(_)) {
                    push_op(out, res_pair, MlirOp::MemRefDim { buffer: iv });
                } else {
                    push_op(
                        out,
                        res_pair,
                        MlirOp::RuntimeCall {
                            callee: "rook_rt_vec_len".to_owned(),
                            args: vec![iv],
                        },
                    );
                }
            }
            RirOp::Retain { value } => {
                let (v, _) = self.lookup_val(*value);
                push_op(out, None, MlirOp::Retain { value: v });
            }
            RirOp::Release { value } => {
                let (v, _) = self.lookup_val(*value);
                push_op(out, None, MlirOp::Release { value: v });
            }
            RirOp::EnsureUnique { input } => {
                let (v, _) = self.lookup_val(*input);
                push_op(out, res_pair, MlirOp::EnsureUnique { input: v });
            }
            RirOp::VecLoadUnboxed { base, index } => {
                let (bv, _) = self.lookup_val(*base);
                let (iv, _) = self.lookup_val(*index);
                push_op(
                    out,
                    res_pair,
                    MlirOp::MemRefLoad {
                        buffer: bv,
                        index: iv,
                    },
                );
            }
            RirOp::VecStoreUnboxed { base, index, value } => {
                let (bv, _) = self.lookup_val(*base);
                let (iv, _) = self.lookup_val(*index);
                let (vv, _) = self.lookup_val(*value);
                push_op(
                    out,
                    None,
                    MlirOp::MemRefStore {
                        value: vv,
                        buffer: bv,
                        index: iv,
                    },
                );
            }
            RirOp::UnboxedArith {
                op,
                lhs,
                rhs,
                checked_i32,
            } => {
                let (lv, lty) = self.lookup_val(*lhs);
                let (rv, _) = self.lookup_val(*rhs);
                if *checked_i32 {
                    push_op(
                        out,
                        res_pair,
                        MlirOp::RuntimeCall {
                            callee: format!("rook_rt_i32_{}", op.as_str()),
                            args: vec![lv, rv],
                        },
                    );
                } else {
                    let mnem = arith_op_mnemonic(*op, lty == MlirType::F64);
                    push_op(
                        out,
                        res_pair,
                        MlirOp::ArithBinary {
                            mnemonic: mnem,
                            lhs: lv,
                            rhs: rv,
                        },
                    );
                }
            }
            RirOp::UnboxedUnary { op, input } => {
                let (iv, ity) = self.lookup_val(*input);
                let mnem = match (op, ity == MlirType::F64) {
                    (HlUnaryOp::Neg, true) => "arith.negf",
                    (HlUnaryOp::Neg, false) => "rook.negi",
                    (HlUnaryOp::Plus, _) => "rook.pos",
                    (HlUnaryOp::Not, _) => "rook.not",
                };
                push_op(
                    out,
                    res_pair,
                    MlirOp::UnaryIntrinsic {
                        mnemonic: mnem,
                        input: iv,
                    },
                );
            }
            RirOp::UnboxedMath { op, input } => {
                let (iv, _) = self.lookup_val(*input);
                push_op(
                    out,
                    res_pair,
                    MlirOp::UnaryIntrinsic {
                        mnemonic: math_op_mnemonic(*op),
                        input: iv,
                    },
                );
            }
            RirOp::MatMul { lhs, rhs } => {
                let (lv, lty) = self.lookup_val(*lhs);
                let (rv, rty) = self.lookup_val(*rhs);
                if matches!(
                    lty,
                    MlirType::MemRef1D(MlirElemTy::F64) | MlirType::MemRef2D(MlirElemTy::F64)
                ) && matches!(
                    rty,
                    MlirType::MemRef1D(MlirElemTy::F64) | MlirType::MemRef2D(MlirElemTy::F64)
                ) {
                    push_op(out, res_pair, MlirOp::LinalgMatmul { lhs: lv, rhs: rv });
                } else {
                    push_op(
                        out,
                        res_pair,
                        MlirOp::RuntimeCall {
                            callee: "rook_rt_matmul_sexp".to_owned(),
                            args: vec![lv, rv],
                        },
                    );
                }
            }
            RirOp::ScfIf {
                cond,
                then_region,
                else_region,
            } => {
                let (cv, _) = self.lookup_val(*cond);
                let then_b = self.lower_region(*then_region, None);
                let else_b = self.lower_region(*else_region, None);
                push_op(
                    out,
                    res_pair,
                    MlirOp::ScfIf {
                        cond: cv,
                        then_body: then_b,
                        else_body: else_b,
                    },
                );
            }
            RirOp::ScfFor {
                lower,
                upper,
                iter_args,
                body,
            } => self.lower_scf_for(
                *lower,
                *upper,
                iter_args,
                *body,
                res_pair,
                &inst.results,
                out,
            ),
            RirOp::ScfWhile {
                init_args,
                cond_region,
                body_region,
            } => self.lower_scf_while(init_args, *cond_region, *body_region, res_pair, out),
            RirOp::Yield { values } => {
                let mvals = self.lookup_many(values);
                push_op(out, None, MlirOp::ScfYield { values: mvals });
            }
            RirOp::Condition { cond, args } => {
                let (cv, _) = self.lookup_val(*cond);
                let mvals = self.lookup_many(args);
                push_op(
                    out,
                    None,
                    MlirOp::ScfCondition {
                        cond: cv,
                        args: mvals,
                    },
                );
            }
            RirOp::Return { value } => {
                let (rv, _) = self.lookup_val(*value);
                push_op(out, None, MlirOp::FuncReturn { value: rv });
            }
            other @ (RirOp::SeqBoxCreate { .. }
            | RirOp::SetNoNa { .. }
            | RirOp::BoxSexp { .. }
            | RirOp::UnboxVec { .. }
            | RirOp::FastGuard { .. }
            | RirOp::BroadcastLen { .. }
            | RirOp::SlowElemental { .. }
            | RirOp::SlowReduce { .. }
            | RirOp::Transpose { .. }
            | RirOp::Subset { .. }
            | RirOp::Subassign { .. }
            | RirOp::EnvAlloc
            | RirOp::EnvLoad { .. }
            | RirOp::EnvStore { .. }
            | RirOp::PromiseCreate { .. }
            | RirOp::PromiseForce { .. }
            | RirOp::ClosureCreate { .. }
            | RirOp::Call { .. }
            | RirOp::DispatchS3 { .. }
            | RirOp::Br { .. }
            | RirOp::CondBr { .. }) => self.lower_runtime_op(other, res_pair, out),
        }
        if loc.is_some() {
            for emitted in out.insts.iter_mut().skip(start_len) {
                emitted.loc.clone_from(&loc);
            }
        }
    }

    /// Lowers `RirOp::ScfFor`, lifting canonical fast-path elemental loops directly into
    /// `linalg.generic` when eligible, or `scf.for` otherwise.
    ///
    /// # Arguments
    /// * `lower` - Lower bound [`ValId`].
    /// * `upper` - Upper bound [`ValId`].
    /// * `iter_args` - Initial loop-carried [`ValId`]s.
    /// * `body` - Body [`rook_core::RegionId`].
    /// * `res_pair` - Optional primary result `(MlirVal, MlirType)`.
    /// * `all_results` - Full `(ValId, RirType)` result list of the `ScfFor` instruction.
    /// * `out` - Destination [`MlirBlock`].
    #[allow(clippy::too_many_arguments)]
    fn lower_scf_for(
        &mut self,
        lower: ValId,
        upper: ValId,
        iter_args: &[ValId],
        body: rook_core::RegionId,
        res_pair: Option<(MlirVal, MlirType)>,
        all_results: &[(ValId, RirType)],
        out: &mut MlirBlock,
    ) {
        let (lb, _) = self.lookup_val(lower);
        let (ub, _) = self.lookup_val(upper);
        let iv = self.fresh_val();
        let mut entry_params = vec![(iv, MlirType::Index)];
        let mut mlir_iters = Vec::with_capacity(iter_args.len());
        for &init_v in iter_args {
            let (m_init, m_ty) = self.lookup_val(init_v);
            let p_val = self.fresh_val();
            entry_params.push((p_val, m_ty));
            mlir_iters.push((p_val, m_init, m_ty));
        }
        for (&(rv, _), &(pv, _, mty)) in all_results.iter().zip(mlir_iters.iter()).skip(1) {
            self.val_map.insert(rv, (pv, mty));
        }
        let body_block = self.lower_region(body, Some(&entry_params));
        if let Some((kernel, elem, inputs, init_buf)) =
            recognize_elemental_for_loop(iv, &mlir_iters, &body_block)
        {
            out.insts.push(MlirInst {
                result: res_pair,
                op: MlirOp::LinalgGeneric1D {
                    kernel,
                    elem,
                    inputs,
                    output: init_buf,
                    tile_size: None,
                },
                loc: None,
            });
            return;
        }
        push_op(
            out,
            res_pair,
            MlirOp::ScfFor {
                iv,
                lower: lb,
                upper: ub,
                iter_args: mlir_iters,
                body: body_block,
            },
        );
    }

    /// Lowers `RirOp::ScfWhile` into `MlirOp::ScfWhile`.
    ///
    /// # Arguments
    /// * `init_args` - Initial loop-carried [`ValId`]s.
    /// * `cond_region` - Condition [`rook_core::RegionId`].
    /// * `body_region` - Body [`rook_core::RegionId`].
    /// * `res_pair` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_scf_while(
        &mut self,
        init_args: &[ValId],
        cond_region: rook_core::RegionId,
        body_region: rook_core::RegionId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let mut mlir_inits = Vec::with_capacity(init_args.len());
        let mut cond_params = Vec::with_capacity(init_args.len());
        for &iv in init_args {
            let (m_init, m_ty) = self.lookup_val(iv);
            let pv = self.fresh_val();
            cond_params.push((pv, m_ty));
            mlir_inits.push((pv, m_init, m_ty));
        }
        let cond_block = self.lower_region(cond_region, Some(&cond_params));
        let body_block = self.lower_region(body_region, Some(&cond_params));
        push_op(
            out,
            res_pair,
            MlirOp::ScfWhile {
                init_args: mlir_inits,
                cond_block,
                body_block,
            },
        );
    }

    /// Lowers runtime-delegated `RirOp` variants (`FastGuard`, `SlowElemental`, `SlowReduce`,
    /// `Subset`, `Subassign`, `Env*`, `Promise*`, `ClosureCreate`, `Call`, `DispatchS3`, etc.)
    /// into `func.call @rook_rt_*` operations.
    ///
    /// # Arguments
    /// * `op` - Source [`RirOp`].
    /// * `res_pair` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_runtime_op(
        &mut self,
        op: &RirOp,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let operands = self.lookup_many(&op.direct_operands());
        let callee = match op {
            RirOp::FastGuard { unshadowed, .. } => {
                format!("rook_rt_fast_guard_u{}", u8::from(*unshadowed))
            }
            RirOp::BroadcastLen { .. } => "rook_rt_broadcast_len".to_owned(),
            RirOp::SetNoNa { no_na, .. } => format!("rook_rt_set_no_na_{}", u8::from(*no_na)),
            RirOp::BoxSexp { .. } => "rook_rt_box_sexp".to_owned(),
            RirOp::UnboxVec { elem_ty, .. } => format!("rook_rt_unbox_{}", elem_ty.as_str()),
            RirOp::SeqBoxCreate { .. } => "rook_rt_seq_create".to_owned(),
            RirOp::SlowElemental { kernel, .. } => {
                let kname = self.interner.resolve(*kernel).unwrap_or("slow_op");
                format!("rook_rt_slow_{}", sanitize_ident(kname))
            }
            RirOp::SlowReduce { kind, na_rm, .. } => {
                format!(
                    "rook_rt_reduce_{}_narm{}",
                    reduce_name(*kind),
                    u8::from(*na_rm)
                )
            }
            RirOp::Transpose { .. } => "rook_rt_transpose".to_owned(),
            RirOp::Subset { .. } => "rook_rt_subset".to_owned(),
            RirOp::Subassign { .. } => "rook_rt_subassign".to_owned(),
            RirOp::EnvAlloc => "rook_rt_env_alloc".to_owned(),
            RirOp::EnvLoad { sym, .. } => {
                let s = self.interner.resolve(*sym).unwrap_or("sym");
                format!("rook_rt_env_load_{}", sanitize_ident(s))
            }
            RirOp::EnvStore { sym, is_super, .. } => {
                let s = self.interner.resolve(*sym).unwrap_or("sym");
                format!(
                    "rook_rt_env_store_{}_s{}",
                    sanitize_ident(s),
                    u8::from(*is_super)
                )
            }
            RirOp::PromiseCreate { body, .. } => {
                let _ = self.lower_region(*body, None);
                "rook_rt_promise_create".to_owned()
            }
            RirOp::PromiseForce { .. } => "rook_rt_promise_force".to_owned(),
            RirOp::ClosureCreate { func, .. } => format!("rook_rt_closure_fn{}", func.raw()),
            RirOp::Call { callee, .. } => match callee {
                HlCallee::Direct(fid) => self.resolve_direct_callee(*fid),
                HlCallee::Builtin(sym) => {
                    let s = self.interner.resolve(*sym).unwrap_or("call");
                    format!("rook_rt_call_{}", sanitize_ident(s))
                }
                HlCallee::Indirect(vid) => {
                    let _ = self.lookup_val(*vid);
                    "rook_rt_call_indirect".to_owned()
                }
            },
            RirOp::DispatchS3 { generic, .. } => {
                let g = self.interner.resolve(*generic).unwrap_or("s3");
                format!("rook_rt_dispatch_s3_{}", sanitize_ident(g))
            }
            RirOp::ConstScalar(_)
            | RirOp::ConstIndex(_)
            | RirOp::ConstI1(_)
            | RirOp::ConstI32(_)
            | RirOp::ConstF64(_)
            | RirOp::ConstVec { .. }
            | RirOp::AllocVec { .. }
            | RirOp::VecLen { .. }
            | RirOp::Retain { .. }
            | RirOp::Release { .. }
            | RirOp::EnsureUnique { .. }
            | RirOp::VecLoadUnboxed { .. }
            | RirOp::VecStoreUnboxed { .. }
            | RirOp::UnboxedArith { .. }
            | RirOp::UnboxedUnary { .. }
            | RirOp::UnboxedMath { .. }
            | RirOp::MatMul { .. }
            | RirOp::ScfIf { .. }
            | RirOp::ScfFor { .. }
            | RirOp::ScfWhile { .. }
            | RirOp::Return { .. }
            | RirOp::Yield { .. }
            | RirOp::Condition { .. }
            | RirOp::Br { .. }
            | RirOp::CondBr { .. } => "rook_rt_cfg_step".to_owned(),
        };
        let effective_res = if op.is_zero_result_side_effect() {
            None
        } else {
            res_pair
        };
        push_op(
            out,
            effective_res,
            MlirOp::RuntimeCall {
                callee,
                args: operands,
            },
        );
    }

    /// Formats the lowered callee symbol for a direct [`FuncId`] call.
    ///
    /// # Arguments
    /// * `fid` - Target [`FuncId`].
    ///
    /// # Returns
    /// `"rook_fn_<sym>"` when `fid` resolves in `self.rir.funcs`, otherwise `"fn_<id>"`.
    fn resolve_direct_callee(&self, fid: rook_core::FuncId) -> String {
        let raw = self
            .rir
            .funcs
            .get(fid.zero_index())
            .and_then(|f| self.interner.resolve(f.name).ok())
            .unwrap_or("fn_anon");
        format!("rook_fn_{}", sanitize_ident(raw))
    }

    /// Resolves a slice of RIR [`ValId`]s into lowered [`MlirVal`]s.
    ///
    /// # Arguments
    /// * `ids` - Slice of RIR [`ValId`]s.
    ///
    /// # Returns
    /// Ordered `Vec<MlirVal>`.
    fn lookup_many(&self, ids: &[ValId]) -> Vec<MlirVal> {
        ids.iter().map(|&id| self.lookup_val(id).0).collect()
    }
}

/// Appends an [`MlirInst`] to `out`.
///
/// # Arguments
/// * `out` - Destination [`MlirBlock`].
/// * `result` - Optional `(MlirVal, MlirType)`.
/// * `op` - [`MlirOp`].
fn push_op(out: &mut MlirBlock, result: Option<(MlirVal, MlirType)>, op: MlirOp) {
    out.insts.push(MlirInst {
        result,
        op,
        loc: None,
    });
}

/// Recognizes a pure unboxed fast-path elemental `scf.for` body (`memref.load`s + `arith`/`math` + `memref.store` + `scf.yield`)
/// so it lowers directly to `linalg.generic` over 1-D `memref<?xf64>` / `memref<?xi32>`.
///
/// # Arguments
/// * `iv` - Induction variable [`MlirVal`].
/// * `iter_args` - Loop `iter_args` `(param, init_buf, ty)`.
/// * `body` - Lowered loop body [`MlirBlock`].
///
/// # Returns
/// `Some((kernel, elem_ty, input_buffers, init_output_buf))` when matched.
fn recognize_elemental_for_loop(
    iv: MlirVal,
    iter_args: &[(MlirVal, MlirVal, MlirType)],
    body: &MlirBlock,
) -> Option<(ElementalKernelOp, MlirElemTy, Vec<MlirVal>, MlirVal)> {
    let &[(out_param, init_buf, MlirType::MemRef1D(elem))] = iter_args else {
        return None;
    };
    if !matches!(elem, MlirElemTy::F64 | MlirElemTy::I32) {
        return None;
    }
    let mut loaded_from: BTreeMap<MlirVal, MlirVal> = BTreeMap::new();
    let mut computed: Option<(MlirVal, ElementalKernelOp, Vec<MlirVal>)> = None;
    let mut stored_ok = false;

    for inst in &body.insts {
        match &inst.op {
            MlirOp::MemRefLoad { buffer, index } => {
                if *index != iv || *buffer == out_param {
                    return None;
                }
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                loaded_from.insert(res_v, *buffer);
            }
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                let b_lhs = *loaded_from.get(lhs)?;
                let b_rhs = *loaded_from.get(rhs)?;
                let k = match *mnemonic {
                    "arith.addf" | "arith.addi" => ElementalKernelOp::Add,
                    "arith.subf" | "arith.subi" => ElementalKernelOp::Sub,
                    "arith.mulf" | "arith.muli" => ElementalKernelOp::Mul,
                    "arith.divf" => ElementalKernelOp::Div,
                    _ => return None,
                };
                computed = Some((res_v, k, vec![b_lhs, b_rhs]));
            }
            MlirOp::UnaryIntrinsic {
                mnemonic: "math.sqrt",
                input,
            } => {
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                let b_in = *loaded_from.get(input)?;
                computed = Some((res_v, ElementalKernelOp::Sqrt, vec![b_in]));
            }
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => {
                if *buffer != out_param || *index != iv {
                    return None;
                }
                stored_ok = computed.as_ref().is_some_and(|(cv, _, _)| *cv == *value);
            }
            MlirOp::ScfYield { values } => {
                if values != &[out_param] {
                    return None;
                }
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfIf { .. }
            | MlirOp::ScfFor { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => return None,
        }
    }
    let (_, kernel, inputs) = computed?;
    stored_ok.then_some((kernel, elem, inputs, init_buf))
}

/// Lowers a verified [`RirModule`] into an upstream [`MlirModule`].
///
/// # Arguments
/// * `ctx` - Validated [`CodegenContext`] checking required dialects.
/// * `rir` - Typestate-verified [`RirModule`].
/// * `interner` - Shared [`SymbolInterner`].
///
/// # Returns
/// Unoptimized [`MlirModule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects are missing or an RIR function is malformed.
pub fn lower_rir_to_mlir(
    ctx: &CodegenContext,
    rir: &Verified<RirModule>,
    interner: &SymbolInterner,
) -> RookResult<MlirModule> {
    lower_rir_to_mlir_with_sources(ctx, rir, interner, &EmptySourceProvider)
}

/// Lowers a verified [`RirModule`] into an upstream [`MlirModule`] while resolving 1-based
/// `loc("<file>":<line>:<col>)` source coordinates from `sources`.
///
/// # Arguments
/// * `ctx` - Validated [`CodegenContext`] checking required dialects.
/// * `rir` - Typestate-verified [`RirModule`].
/// * `interner` - Shared [`SymbolInterner`].
/// * `sources` - [`SourceProvider`] mapping instruction byte [`rook_core::Span`]s to `(file, line, col)`.
///
/// # Returns
/// Unoptimized [`MlirModule`] with populated [`MlirInst::loc`] provenance.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects are missing or an RIR function is malformed.
pub fn lower_rir_to_mlir_with_sources(
    ctx: &CodegenContext,
    rir: &Verified<RirModule>,
    interner: &SymbolInterner,
    sources: &dyn SourceProvider,
) -> RookResult<MlirModule> {
    for d in [
        MlirDialect::Func,
        MlirDialect::Arith,
        MlirDialect::Math,
        MlirDialect::Scf,
        MlirDialect::MemRef,
        MlirDialect::Linalg,
    ] {
        ctx.require_dialect(d)?;
    }
    let module = rir.inner();
    let funcs = module
        .funcs
        .iter()
        .map(|f| lower_rir_func(module, f, interner, sources))
        .collect();
    Ok(MlirModule {
        target_triple: ctx.target.triple.clone(),
        funcs,
    })
}

/// Lowers a single verified [`RirFunc`] into an [`MlirFunc`].
///
/// # Arguments
/// * `module` - Enclosing [`RirModule`].
/// * `func` - Source [`RirFunc`].
/// * `interner` - [`SymbolInterner`].
/// * `sources` - [`SourceProvider`] for resolving instruction source coordinates.
///
/// # Returns
/// Lowered [`MlirFunc`].
fn lower_rir_func(
    module: &RirModule,
    func: &RirFunc,
    interner: &SymbolInterner,
    sources: &dyn SourceProvider,
) -> MlirFunc {
    let mut lowerer = FuncLowerer {
        interner,
        sources,
        rir: module,
        val_map: BTreeMap::new(),
        next_id: 1,
    };
    let entry_params_rir = module
        .regions
        .get(func.body.zero_index())
        .and_then(|r| r.blocks.first().copied())
        .and_then(|bb_id| module.blocks.get(bb_id.zero_index()))
        .map_or_default(|bb| bb.params.clone());

    let mut params = Vec::with_capacity(entry_params_rir.len());
    for p in &entry_params_rir {
        params.push(lowerer.bind_rir_val(p.val, p.ty));
    }
    let body = lowerer.lower_region(func.body, Some(&params));
    let raw_name = sanitize_ident(interner.resolve(func.name).unwrap_or("fn_anon"));

    MlirFunc {
        sym_name: raw_name,
        params,
        ret_ty: MlirType::from_rir_type(&func.return_type),
        body,
        next_val: lowerer.next_id,
    }
}

/// Runs the `rook-codegen` MLIR optimization pass pipeline:
/// 1. Canonicalization & dead-instruction cleanup (`>= -O1`),
/// 2. Common subexpression elimination (`CSE`, `>= -O1`),
/// 3. `linalg.generic` elementwise producer-consumer fusion (`mul` + `add` -> `fma`, `>= -O2`),
/// 4. Loop-invariant code motion (`LICM`) & loop tiling (`tile_size = 64` at `-O3`),
/// 5. SIMD super-vectorization (`vector<4xf64>` / `vector<8xi32>` at `>= -O2`),
/// 6. Balanced COW reference-count drop audit.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target SIMD widths and optimization level.
/// * `module` - Input [`MlirModule`].
///
/// # Returns
/// Optimized [`MlirModule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects (`vector`, `llvm`) are missing
/// or if unbalanced COW reference-count drops are detected.
pub fn run_mlir_passes(ctx: &CodegenContext, module: &MlirModule) -> RookResult<MlirModule> {
    if ctx.opt_level.enables_vectorization() {
        ctx.require_dialect(MlirDialect::Vector)?;
    }
    ctx.require_dialect(MlirDialect::Llvm)?;

    let mut out = module.clone();
    for func in &mut out.funcs {
        verify_balanced_refcounts(&func.body)?;
        if ctx.opt_level >= OptLevel::O1 {
            cse_block(&mut func.body);
            licm_block(&mut func.body);
        }
        if ctx.opt_level >= OptLevel::O2 {
            fuse_linalg_elementwise(&mut func.body);
            let tile = ctx.opt_level.enables_tiling().then_some(64);
            vectorize_block(
                &mut func.body,
                ctx.target.f64_simd_lanes,
                ctx.target.i32_simd_lanes,
                tile,
            );
        }
    }
    Ok(out)
}

/// Verifies that every explicit `MlirOp::Retain` in a block has a matching `MlirOp::Release`
/// (zero-leak balanced reference-count drops).
///
/// # Arguments
/// * `block` - [`MlirBlock`] to audit recursively.
///
/// # Returns
/// `Ok(())` when every retained SSA handle is balanced by a release.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if any `retain` lacks a balancing `release` or vice versa.
pub fn verify_balanced_refcounts(block: &MlirBlock) -> RookResult<()> {
    let mut counts: BTreeMap<MlirVal, i32> = BTreeMap::new();
    for inst in &block.insts {
        match &inst.op {
            MlirOp::Retain { value } => {
                let entry = counts.entry(*value).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            MlirOp::Release { value } => {
                let entry = counts.entry(*value).or_insert(0);
                *entry = entry.saturating_sub(1);
            }
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                verify_balanced_refcounts(then_body)?;
                verify_balanced_refcounts(else_body)?;
            }
            MlirOp::ScfFor { body, .. } => verify_balanced_refcounts(body)?,
            MlirOp::ScfWhile {
                cond_block,
                body_block,
                ..
            } => {
                verify_balanced_refcounts(cond_block)?;
                verify_balanced_refcounts(body_block)?;
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
    for (val, balance) in counts {
        if balance != 0 {
            return Err(codegen_err(&format!(
                "unbalanced COW reference count on {val}: net retain-release delta = {balance}"
            )));
        }
    }
    Ok(())
}

/// Eliminates duplicate `arith.constant` definitions within `block` (`CSE` + canonicalization).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn cse_block(block: &mut MlirBlock) {
    let mut const_table: BTreeMap<(MlirType, String), MlirVal> = BTreeMap::new();
    let mut subst: BTreeMap<MlirVal, MlirVal> = BTreeMap::new();
    let mut kept = Vec::with_capacity(block.insts.len());

    for mut inst in core::mem::take(&mut block.insts) {
        rewrite_inst_operands(&mut inst.op, &subst);
        if let (Some((v, ty)), MlirOp::ArithConstant { literal }) = (&inst.result, &inst.op) {
            let key = (*ty, literal.clone());
            if let Some(&canon) = const_table.get(&key) {
                subst.insert(*v, canon);
                continue;
            }
            const_table.insert(key, *v);
        }
        kept.push(inst);
    }
    block.insts = kept;
}

/// Hoists loop-invariant `arith.constant` ops out of `scf.for` bodies (`LICM`).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn licm_block(block: &mut MlirBlock) {
    let mut out = Vec::with_capacity(block.insts.len());
    for mut inst in core::mem::take(&mut block.insts) {
        if let MlirOp::ScfFor { ref mut body, .. } = inst.op {
            licm_block(body);
            let mut hoisted = Vec::new();
            let mut body_kept = Vec::with_capacity(body.insts.len());
            for b_inst in core::mem::take(&mut body.insts) {
                if matches!(b_inst.op, MlirOp::ArithConstant { .. }) {
                    hoisted.push(b_inst);
                } else {
                    body_kept.push(b_inst);
                }
            }
            body.insts = body_kept;
            out.extend(hoisted);
        } else if let MlirOp::ScfIf {
            ref mut then_body,
            ref mut else_body,
            ..
        } = inst.op
        {
            licm_block(then_body);
            licm_block(else_body);
        }
        out.push(inst);
    }
    block.insts = out;
}

/// Fuses producer `LinalgGeneric1D(Mul, [a, b])` feeding consumer `LinalgGeneric1D(Add, [prod, c])`
/// into a single zero-intermediate `LinalgGeneric1D(Fma, [a, b, c])`.
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn fuse_linalg_elementwise(block: &mut MlirBlock) {
    let mut mul_producers: BTreeMap<MlirVal, (MlirElemTy, MlirVal, MlirVal)> = BTreeMap::new();
    let mut sub_producers: BTreeMap<MlirVal, (MlirElemTy, MlirVal, MlirVal)> = BTreeMap::new();
    let mut fused_dead: BTreeSet<MlirVal> = BTreeSet::new();

    for inst in &mut block.insts {
        match &mut inst.op {
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                fuse_linalg_elementwise(then_body);
                fuse_linalg_elementwise(else_body);
            }
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                ..
            } => {
                if *kernel == ElementalKernelOp::Mul
                    && let &[lhs, rhs] = inputs.as_slice()
                    && let Some((res_v, _)) = inst.result
                {
                    mul_producers.insert(res_v, (*elem, lhs, rhs));
                } else if *kernel == ElementalKernelOp::Sub
                    && let &[lhs, rhs] = inputs.as_slice()
                    && let Some((res_v, _)) = inst.result
                {
                    if *elem == MlirElemTy::F64
                        && let Some(&(_, a_buf, b_buf)) = mul_producers.get(&lhs)
                    {
                        *kernel = ElementalKernelOp::Fms;
                        *inputs = vec![a_buf, b_buf, rhs];
                        fused_dead.insert(lhs);
                    } else {
                        sub_producers.insert(res_v, (*elem, lhs, rhs));
                    }
                } else if *kernel == ElementalKernelOp::Add
                    && *elem == MlirElemTy::F64
                    && let &[p0, p1] = inputs.as_slice()
                {
                    if let (Some(&(_, a0, a1)), Some(&(_, b0, b1))) =
                        (mul_producers.get(&p0), mul_producers.get(&p1))
                        && a0 == a1
                        && b0 == b1
                    {
                        *kernel = ElementalKernelOp::SumSq2;
                        *inputs = vec![a0, b0];
                        fused_dead.insert(p0);
                        fused_dead.insert(p1);
                    } else if let Some(&(_, a_buf, b_buf)) = mul_producers.get(&p0) {
                        if let Some(&(_, c_buf, x_buf)) = mul_producers.get(&a_buf) {
                            *kernel = ElementalKernelOp::ScaledMulAdd;
                            *inputs = vec![c_buf, x_buf, b_buf, p1];
                            fused_dead.insert(p0);
                            fused_dead.insert(a_buf);
                        } else {
                            *kernel = ElementalKernelOp::Fma;
                            *inputs = vec![a_buf, b_buf, p1];
                            fused_dead.insert(p0);
                        }
                    } else if let Some(&(_, a_buf, b_buf)) = sub_producers.get(&p0) {
                        *kernel = ElementalKernelOp::SubAdd;
                        *inputs = vec![a_buf, b_buf, p1];
                        fused_dead.insert(p0);
                    }
                }
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfFor { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
    if !fused_dead.is_empty() {
        prune_fused_dead_insts(block, &mut fused_dead);
    }
}

/// Removes single-use fused producer instructions from `block` while retaining any producer
/// whose [`MlirVal`] result is still referenced by a surviving instruction.
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
/// * `fused_dead` - Candidate fused producer [`MlirVal`] set.
fn prune_fused_dead_insts(block: &mut MlirBlock, fused_dead: &mut BTreeSet<MlirVal>) {
    for inst in block.insts.iter_mut().rev() {
        if !inst.result.is_some_and(|(v, _)| fused_dead.contains(&v)) {
            visit_inst_operands_mut(&mut inst.op, &mut |v| {
                fused_dead.remove(v);
            });
        }
    }
    block
        .insts
        .retain(|inst| !inst.result.is_some_and(|(v, _)| fused_dead.contains(&v)));
}

/// Converts `LinalgGeneric1D` ops over `f64` and `i32` into SIMD `SimdElementalLoop` ops
/// (`vector<4xf64>` / `vector<8xi32>`).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
/// * `f64_lanes` - SIMD lane width for `f64` (`4`).
/// * `i32_lanes` - SIMD lane width for `i32` (`8`).
/// * `tile_size` - Optional `-O3` cache tile size.
fn vectorize_block(block: &mut MlirBlock, f64_lanes: u32, i32_lanes: u32, tile_size: Option<u32>) {
    for inst in &mut block.insts {
        match &mut inst.op {
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => {
                let lanes = match elem {
                    MlirElemTy::F64 => f64_lanes,
                    MlirElemTy::I32 => i32_lanes,
                    MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I64 => continue,
                };
                inst.op = MlirOp::SimdElementalLoop {
                    kernel: *kernel,
                    vec_ty: MlirType::Vector { lanes, elem: *elem },
                    inputs: core::mem::take(inputs),
                    output: *output,
                    tile_size,
                };
            }
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                vectorize_block(then_body, f64_lanes, i32_lanes, tile_size);
                vectorize_block(else_body, f64_lanes, i32_lanes, tile_size);
            }
            MlirOp::ScfFor { body, .. } => {
                vectorize_block(body, f64_lanes, i32_lanes, tile_size);
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
}

/// Visits every [`MlirVal`] operand inside `op` (recursing into nested region blocks).
///
/// # Arguments
/// * `op` - Mutable [`MlirOp`].
/// * `visit` - Visitor callback invoked on each [`MlirVal`] operand slot.
fn visit_inst_operands_mut(op: &mut MlirOp, visit: &mut dyn FnMut(&mut MlirVal)) {
    match op {
        MlirOp::ArithConstant { .. } => {}
        MlirOp::MemRefAlloc { len: v, .. }
        | MlirOp::MemRefDim { buffer: v }
        | MlirOp::UnaryIntrinsic { input: v, .. }
        | MlirOp::Retain { value: v }
        | MlirOp::Release { value: v }
        | MlirOp::EnsureUnique { input: v }
        | MlirOp::FuncReturn { value: v } => visit(v),
        MlirOp::LinalgFill { value: a, dst: b }
        | MlirOp::LinalgMatmul { lhs: a, rhs: b }
        | MlirOp::MemRefLoad {
            buffer: a,
            index: b,
        }
        | MlirOp::ArithBinary { lhs: a, rhs: b, .. } => {
            visit(a);
            visit(b);
        }
        MlirOp::MemRefStore {
            value,
            buffer,
            index,
        } => {
            visit(value);
            visit(buffer);
            visit(index);
        }
        MlirOp::LinalgGeneric1D { inputs, output, .. }
        | MlirOp::SimdElementalLoop { inputs, output, .. } => {
            for iv in inputs {
                visit(iv);
            }
            visit(output);
        }
        MlirOp::RuntimeCall { args, .. } | MlirOp::ScfYield { values: args } => {
            for av in args {
                visit(av);
            }
        }
        MlirOp::ScfCondition { cond, args } => {
            visit(cond);
            for av in args {
                visit(av);
            }
        }
        MlirOp::ScfIf {
            cond,
            then_body,
            else_body,
        } => {
            visit(cond);
            for i in &mut then_body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
            for i in &mut else_body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
        MlirOp::ScfFor {
            lower,
            upper,
            iter_args,
            body,
            ..
        } => {
            visit(lower);
            visit(upper);
            for (_, init_v, _) in iter_args {
                visit(init_v);
            }
            for i in &mut body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
        MlirOp::ScfWhile {
            init_args,
            cond_block,
            body_block,
        } => {
            for (_, init_v, _) in init_args {
                visit(init_v);
            }
            for i in &mut cond_block.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
            for i in &mut body_block.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
    }
}

/// Rewrites direct [`MlirVal`] operands inside `op` using `subst`.
///
/// # Arguments
/// * `op` - Mutable [`MlirOp`].
/// * `subst` - Canonical replacement map.
fn rewrite_inst_operands(op: &mut MlirOp, subst: &BTreeMap<MlirVal, MlirVal>) {
    visit_inst_operands_mut(op, &mut |v| {
        if let Some(&nv) = subst.get(v) {
            *v = nv;
        }
    });
}

/// Emits deterministic upstream MLIR textual assembly for `module`.
///
/// # Arguments
/// * `module` - [`MlirModule`] to print.
///
/// # Returns
/// Formatted `.mlir` assembly string.
#[must_use]
pub fn print_mlir(module: &MlirModule) -> String {
    print_mlir_correlated(module).0
}

/// Emits deterministic upstream MLIR textual assembly for `module` alongside exact
/// `source_line -> mlir_line_range` correlations.
///
/// # Arguments
/// * `module` - [`MlirModule`] to print.
///
/// # Returns
/// Pair `(mlir_text, line_correlations)` with `loc("<file>":<line>:<col>)` suffixes on located instructions.
#[must_use]
pub fn print_mlir_correlated(module: &MlirModule) -> (String, LineCorrelationMap) {
    let mut out = String::new();
    let mut corr = LineCorrelationMap::new();
    let mut cursor = OutputLineCursor::new();
    let _ = writeln!(
        out,
        "module attributes {{llvm.target_triple = \"{}\"}} {{",
        module.target_triple
    );
    for func in &module.funcs {
        let params_str = func
            .params
            .iter()
            .map(|(v, ty)| format!("{v}: {ty}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            out,
            "  func.func @{}({}) -> {} {{",
            func.sym_name, params_str, func.ret_ty
        );
        print_mlir_block(&func.body, 4, &mut out, &mut corr, &mut cursor);
        let _ = writeln!(out, "  }}");
    }
    let _ = writeln!(out, "}}");
    (out, corr)
}

/// Prints an [`MlirBlock`] at `indent` spaces while recording 1-based source-to-MLIR line spans.
///
/// # Arguments
/// * `block` - [`MlirBlock`] to render.
/// * `indent` - Leading space count.
/// * `out` - Destination buffer.
/// * `corr` - Mutable [`LineCorrelationMap`] accumulator.
/// * `cursor` - Incremental [`OutputLineCursor`] tracking emitted `'\n'` line numbers.
#[allow(clippy::too_many_lines)]
fn print_mlir_block(
    block: &MlirBlock,
    indent: usize,
    out: &mut String,
    corr: &mut LineCorrelationMap,
    cursor: &mut OutputLineCursor,
) {
    let pad = " ".repeat(indent);
    for inst in &block.insts {
        let start_line = cursor.next_line_1based(out);
        let loc_sfx = inst
            .loc
            .as_ref()
            .map_or_else(String::new, MlirSourceLoc::format_mlir_suffix);
        let src_line = inst.loc.as_ref().map_or(0, |l| l.line.raw());
        let lhs = inst
            .result
            .map_or_else(String::new, |(v, _)| format!("{v} = "));
        let res_ty = inst.result.map(|(_, ty)| ty);
        match &inst.op {
            MlirOp::ArithConstant { literal } => {
                let ty = res_ty.unwrap_or(MlirType::Index);
                let _ = writeln!(out, "{pad}{lhs}arith.constant {literal} : {ty}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::MemRefAlloc { len, elem, no_na } => {
                let _ = writeln!(
                    out,
                    "{pad}{lhs}memref.alloc({len}) {{rook.no_na = {no_na}}} : memref<?x{}>{loc_sfx}",
                    elem.as_str()
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::LinalgFill { value, dst } => {
                let _ = writeln!(out, "{pad}linalg.fill ins({value}) outs({dst}){loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                tile_size,
            } => {
                let ins_s = inputs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let tile_attr = tile_size.map_or_else(String::new, |t| format!(" {{tile = {t}}}"));
                let _ = writeln!(
                    out,
                    "{pad}{lhs}linalg.generic {{kernel = \"{}\"}}{tile_attr} ins({ins_s}) outs({output}) : memref<?x{}>{loc_sfx}",
                    kernel.as_str(),
                    elem.as_str()
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::SimdElementalLoop {
                kernel,
                vec_ty,
                inputs,
                output,
                tile_size,
            } => {
                let ins_s = inputs
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let tile_s = tile_size.map_or_else(String::new, |t| format!(", tile = {t}"));
                let vec_op = match kernel {
                    ElementalKernelOp::Fma
                    | ElementalKernelOp::Fms
                    | ElementalKernelOp::ScaledMulAdd
                    | ElementalKernelOp::SumSq2 => "vector.fma",
                    ElementalKernelOp::Sqrt => "math.sqrt",
                    ElementalKernelOp::Add
                    | ElementalKernelOp::Sub
                    | ElementalKernelOp::SubAdd
                    | ElementalKernelOp::Mul
                    | ElementalKernelOp::Div => "vector.arith",
                };
                let _ = writeln!(
                    out,
                    "{pad}{lhs}scf.for.simd {{kernel = \"{}\"{tile_s}}} ins({ins_s}) outs({output}) {{ vector.load : {vec_ty}; {vec_op} : {vec_ty}; vector.store : {vec_ty} }}{loc_sfx}",
                    kernel.as_str()
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::LinalgMatmul { lhs: a, rhs: b } => {
                let ty = res_ty.unwrap_or(MlirType::MemRef2D(MlirElemTy::F64));
                let _ = writeln!(
                    out,
                    "{pad}{lhs}linalg.matmul ins({a}, {b} : memref<?x?xf64>, memref<?x?xf64>) -> {ty}{loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::MemRefDim { buffer } => {
                let _ = writeln!(out, "{pad}{lhs}memref.dim {buffer}, %c0 : index{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::MemRefLoad { buffer, index } => {
                let ty = res_ty.unwrap_or(MlirType::F64);
                let _ = writeln!(
                    out,
                    "{pad}{lhs}memref.load {buffer}[{index}] : {ty}{loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => {
                let _ = writeln!(out, "{pad}memref.store {value}, {buffer}[{index}]{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::ArithBinary {
                mnemonic,
                lhs: a,
                rhs: b,
            } => {
                let ty = res_ty.unwrap_or(MlirType::F64);
                let _ = writeln!(out, "{pad}{lhs}{mnemonic} {a}, {b} : {ty}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::UnaryIntrinsic { mnemonic, input } => {
                let ty = res_ty.unwrap_or(MlirType::F64);
                let _ = writeln!(out, "{pad}{lhs}{mnemonic} {input} : {ty}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::Retain { value } => {
                let _ = writeln!(
                    out,
                    "{pad}func.call @rook_rt_retain({value}) : () -> (){loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::Release { value } => {
                let _ = writeln!(
                    out,
                    "{pad}func.call @rook_rt_release({value}) : () -> (){loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::EnsureUnique { input } => {
                let ty = res_ty.unwrap_or(MlirType::SexpStruct);
                let _ = writeln!(
                    out,
                    "{pad}{lhs}func.call @rook_rt_ensure_unique({input}) : ({ty}) -> {ty}{loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::RuntimeCall { callee, args } => {
                let args_s = args
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let ty_s = res_ty.map_or_else(|| "()".to_owned(), |t| t.to_string());
                let _ = writeln!(
                    out,
                    "{pad}{lhs}func.call @{callee}({args_s}) -> {ty_s}{loc_sfx}"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::ScfIf {
                cond,
                then_body,
                else_body,
            } => {
                let ty_s = res_ty.map_or_else(String::new, |t| format!(" -> ({t})"));
                let _ = writeln!(out, "{pad}{lhs}scf.if {cond}{ty_s} {{");
                record_line_correlation(corr, src_line, start_line, start_line);
                print_mlir_block(then_body, indent.saturating_add(2), out, corr, cursor);
                let _ = writeln!(out, "{pad}}} else {{");
                print_mlir_block(else_body, indent.saturating_add(2), out, corr, cursor);
                let close_line = cursor.next_line_1based(out);
                let _ = writeln!(out, "{pad}}}{loc_sfx}");
                record_line_correlation(
                    corr,
                    src_line,
                    close_line,
                    cursor.last_written_line_1based(out, close_line),
                );
            }
            MlirOp::ScfFor {
                iv,
                lower,
                upper,
                iter_args,
                body,
            } => {
                let ia_s = iter_args
                    .iter()
                    .map(|(p, init, t)| format!("{p} = {init} : {t}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(
                    out,
                    "{pad}{lhs}scf.for {iv} = {lower} to {upper} iter_args({ia_s}) {{"
                );
                record_line_correlation(corr, src_line, start_line, start_line);
                print_mlir_block(body, indent.saturating_add(2), out, corr, cursor);
                let close_line = cursor.next_line_1based(out);
                let _ = writeln!(out, "{pad}}}{loc_sfx}");
                record_line_correlation(
                    corr,
                    src_line,
                    close_line,
                    cursor.last_written_line_1based(out, close_line),
                );
            }
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => {
                let ia_s = init_args
                    .iter()
                    .map(|(p, init, t)| format!("{p} = {init} : {t}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "{pad}{lhs}scf.while ({ia_s}) {{");
                record_line_correlation(corr, src_line, start_line, start_line);
                print_mlir_block(cond_block, indent.saturating_add(2), out, corr, cursor);
                let _ = writeln!(out, "{pad}}} do {{");
                print_mlir_block(body_block, indent.saturating_add(2), out, corr, cursor);
                let close_line = cursor.next_line_1based(out);
                let _ = writeln!(out, "{pad}}}{loc_sfx}");
                record_line_correlation(
                    corr,
                    src_line,
                    close_line,
                    cursor.last_written_line_1based(out, close_line),
                );
            }
            MlirOp::ScfYield { values } => {
                let vs = values
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "{pad}scf.yield {vs}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::ScfCondition { cond, args } => {
                let vs = args
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let _ = writeln!(out, "{pad}scf.condition({cond}) {vs}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
            MlirOp::FuncReturn { value } => {
                let _ = writeln!(out, "{pad}func.return {value}{loc_sfx}");
                record_line_correlation(corr, src_line, start_line, start_line);
            }
        }
    }
}

/// Maps an [`HlArithOp`] to its upstream `arith` dialect mnemonic.
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `is_float` - `true` for `f64` lanes, `false` for integer/logical lanes.
///
/// # Returns
/// Static MLIR mnemonic.
const fn arith_op_mnemonic(op: HlArithOp, is_float: bool) -> &'static str {
    match (op, is_float) {
        (HlArithOp::Add, true) => "arith.addf",
        (HlArithOp::Add, false) => "arith.addi",
        (HlArithOp::Sub, true) => "arith.subf",
        (HlArithOp::Sub, false) => "arith.subi",
        (HlArithOp::Mul, true) => "arith.mulf",
        (HlArithOp::Mul, false) => "arith.muli",
        (HlArithOp::Div, true) => "arith.divf",
        (HlArithOp::Div | HlArithOp::IntDiv, false) => "arith.divsi",
        (HlArithOp::Pow, _) => "math.powf",
        (HlArithOp::IntDiv, true) => "rook.idivf",
        (HlArithOp::Modulo, true) => "arith.remf",
        (HlArithOp::Modulo, false) => "arith.remsi",
        (
            HlArithOp::Eq
            | HlArithOp::Ne
            | HlArithOp::Lt
            | HlArithOp::Le
            | HlArithOp::Gt
            | HlArithOp::Ge,
            true,
        ) => "arith.cmpf",
        (
            HlArithOp::Eq
            | HlArithOp::Ne
            | HlArithOp::Lt
            | HlArithOp::Le
            | HlArithOp::Gt
            | HlArithOp::Ge,
            false,
        ) => "arith.cmpi",
        (HlArithOp::And, _) => "arith.andi",
        (HlArithOp::Or, _) => "arith.ori",
    }
}

/// Maps an [`HlMathOp`] to its upstream `math` dialect mnemonic.
///
/// # Arguments
/// * `op` - [`HlMathOp`].
///
/// # Returns
/// Static `math.*` mnemonic.
const fn math_op_mnemonic(op: HlMathOp) -> &'static str {
    match op {
        HlMathOp::Sqrt => "math.sqrt",
        HlMathOp::Log => "math.log",
        HlMathOp::Exp => "math.exp",
        HlMathOp::Sin => "math.sin",
        HlMathOp::Cos => "math.cos",
        HlMathOp::Abs => "math.absf",
        HlMathOp::Floor => "math.floor",
        HlMathOp::Ceiling => "math.ceil",
        HlMathOp::Trunc => "math.trunc",
    }
}

/// Returns the short reduction suffix for [`HlReduceKind`].
///
/// # Arguments
/// * `kind` - [`HlReduceKind`].
///
/// # Returns
/// Static reduction name.
const fn reduce_name(kind: HlReduceKind) -> &'static str {
    match kind {
        HlReduceKind::Sum => "sum",
        HlReduceKind::Prod => "prod",
        HlReduceKind::Min => "min",
        HlReduceKind::Max => "max",
        HlReduceKind::Any => "any",
        HlReduceKind::All => "all",
    }
}

/// Formats a compact alphanumeric tag for [`HlScalar`] constants.
///
/// # Arguments
/// * `sc` - [`HlScalar`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Sanitized scalar tag.
fn format_hl_scalar_const(sc: &HlScalar, interner: &SymbolInterner) -> String {
    match sc {
        HlScalar::Null => "null".to_owned(),
        HlScalar::Logical(l) => format!("log_{l:?}").to_lowercase(),
        HlScalar::Int(i) => format!("i32_{}", u32::from_ne_bytes(i.raw_abi().to_ne_bytes())),
        HlScalar::Double(d) => format!("f64_{:016x}", d.to_bits()),
        HlScalar::Complex(_) => "cplx".to_owned(),
        HlScalar::Raw(r) => format!("raw_{:02x}", r.byte()),
        HlScalar::Str(rook_core::InternedStr::Na) => "str_na".to_owned(),
        HlScalar::Str(rook_core::InternedStr::Present(sym)) => {
            let s = interner.resolve(*sym).unwrap_or("s");
            format!("str_{}", sanitize_ident(s))
        }
    }
}

/// Sanitizes an arbitrary R symbol into a valid MLIR/LLVM identifier `[A-Za-z0-9_]+`.
///
/// # Arguments
/// * `raw` - Raw symbol name.
///
/// # Returns
/// Sanitized ASCII identifier.
#[must_use]
pub fn sanitize_ident(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().max(1));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            let _ = write!(out, "_x{:02x}", u32::from(ch));
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}
