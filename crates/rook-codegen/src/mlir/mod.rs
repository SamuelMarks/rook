// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed upstream MLIR dialect representation, `RIR` lowering, and optimization passes (`rook-codegen::mlir`).
//!
//! Lowers [`rook_core::Verified<RirModule>`] into upstream MLIR dialects (`linalg`, `scf`, `arith`,
//! `math`, `vector`, `memref`, `func`, `llvm`) and runs canonicalization, CSE, `linalg` elementwise
//! fusion, loop-invariant code motion (`LICM`), loop tiling, SIMD vectorization (`vector<4xf64>` /
//! `vector<8xi32>`), and balanced COW reference-count verification.

/// Structured `scf` loop lowering, elemental `linalg.generic` loop recognition, and `@rook_rt_*` call lowering.
mod lower_loops_rt;
/// `RirModule` to `MlirModule` structured lowering and scalar/vector instruction translation.
mod lower_rir;
/// MLIR optimization passes (`CSE`, `LICM`, `linalg` fusion, SIMD vectorization, refcount audit).
mod passes_printer;
/// Deterministic upstream MLIR textual assembly printer with `loc(...)` line correlations.
mod printer;

pub use lower_rir::{lower_rir_to_mlir, lower_rir_to_mlir_with_sources};
pub use passes_printer::{run_mlir_passes, verify_balanced_refcounts};
pub use printer::{print_mlir, print_mlir_correlated};

use crate::line_corr::MlirSourceLoc;
use core::fmt::{self, Write as _};
use rook_rir::{RirElemTy, RirRank, RirType};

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
