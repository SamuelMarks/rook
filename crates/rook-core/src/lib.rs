// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core strongly-typed domain primitives for the `rook` compiler and runtime (`rook-core`).
//!
//! Provides:
//! - Strongly-typed 1-based arena/entity identifiers and validated tensor rank/extents ([`ids`]).
//! - Clean-room R scalar value types (`RLogical`, `RInteger`, `RDouble` with payload `1954`
//!   `NA_real_` vs `NaN`, `RComplex`, `RRaw`, `InternedStr`) ([`scalars`]).
//! - Compiler pipeline typestate markers (`Unresolved`/`Resolved`, `Unverified`/`Verified`) and
//!   Copy-On-Modify reference-count ownership state machine (`RefState`) ([`typestate`]).

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Strongly-typed compiler identifiers, array ranks, and dimension extents.
pub mod ids;
/// Strongly-typed clean-room R scalar domains and checked operations.
pub mod scalars;
/// Pipeline typestate phantom wrappers and COW reference-counting state machine.
pub mod typestate;

pub use ids::{
    ArgId, BindingId, BlockId, BytePos, ColumnNumber, DimExtent, EnvId, ExprId, FileId, FuncId,
    InstId, LineCol, LineNumber, MAX_ARRAY_RANK, ParamId, PatId, PointerWidth, PromiseId, Rank,
    RegionId, ScopeId, Span, SpanLabel, SsaValId, StmtId, SymbolId,
};
pub use scalars::{
    CANONICAL_NAN_BITS, FmaLoweringPolicy, IntegerOverflow, InternedStr, NA_REAL_BITS, RComplex,
    RDouble, RInteger, RLogical, RRaw, fast_contract_fma_f64,
};
pub use typestate::{
    RefState, ReleaseOutcome, Resolved, ResolvedAst, StageTagged, Unresolved, UnresolvedAst,
    Unverified, UnverifiedIr, Verified, VerifiedIr,
};
