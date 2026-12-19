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

/// Strongly-typed R 4.6 encoding, temporal, and statistical probability domain wrappers.
pub mod domains;
/// Strongly-typed compiler identifiers, array ranks, and dimension extents.
pub mod ids;
/// Strongly-typed clean-room R scalar domains and checked operations.
pub mod scalars;
/// Pipeline typestate phantom wrappers and COW reference-counting state machine.
pub mod typestate;

pub use domains::{
    EncodingTag, EpochDays, EpochSeconds, ProbScale, Probability, RLanguageVersion, TailSide,
    TimeUnit, TimeZoneId,
};
pub use ids::{
    ActiveBindingId, AltRepClassId, AltRepInstanceId, ArgId, BindingId, BlockId, BreakpointId,
    BytePos, ColumnNumber, ConnectionId, DimExtent, DisplayListNodeId, EnvId, ExportTableId,
    ExprId, FfiHandleId, FfiPinScopeId, FileId, FinalizerId, FuncId, GraphicsDeviceId, InstId,
    LineCol, LineNumber, MAX_ARRAY_RANK, NamespaceId, PackageId, ParamId, PatId, PointerWidth,
    ProfileSampleId, PromiseId, Rank, RegionId, ScopeId, Span, SpanLabel, SrcRefId, SsaValId,
    StmtId, SymbolId, WeakRefId,
};
pub use scalars::{
    CANONICAL_NAN_BITS, FmaLoweringPolicy, IntegerOverflow, InternedStr, NA_REAL_BITS, RComplex,
    RDouble, RInteger, RLogical, RRaw, fast_contract_fma_f64,
};
pub use typestate::{
    ClosedConn, NamespaceUnit, ReadWriteConn, ReadableConn, RefState, ReleaseOutcome, Resolved,
    ResolvedAst, SealedNamespace, StageTagged, TypedConn, Unresolved, UnresolvedAst,
    UnsealedNamespace, Unverified, UnverifiedIr, Verified, VerifiedIr, WritableConn,
};
