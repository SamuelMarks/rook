// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! High-Level R IR (`rook-hlrir`) — Flang `HLFIR` equivalent for R 4.x.
//!
//! Bridges `rook-sema` (`Resolved<SemaModule>`) and low-level bufferized `rook-rir`:
//! - **Arena SSA Core ([`ir`])**: Strongly-typed [`HlModule`], [`HlFunc`], [`HlRegion`],
//!   [`HlBlock`], [`HlInst`], [`HlType`], and [`HlOp`].
//! - **Typestate Verifier ([`verify`])**: [`HlVerifier`] consuming [`rook_core::Unverified<HlModule>`]
//!   and producing [`rook_core::Verified<HlModule>`].
//! - **Textual Assembly ([`printer`], [`parser`])**: Deterministic `.hlrir` printer and round-trip
//!   parser supporting standalone `rook-lit` `FileCheck` suites.
//! - **Semantic Lowering ([`lower`])**: Whole-vector `rook-sema` → `rook-hlrir` lowering.
//! - **High-Level Optimization Passes ([`passes`])**: Elemental loop fusion, promise inlining &
//!   elision, functional-to-in-place COW elision, and constant/shape/`GuaranteedNoNa` propagation.

/// Strongly-typed arena SSA nodes, value types, and `HLRIR` operations.
pub mod ir;
/// `rook-sema` (`Resolved<SemaModule>`) → `Verified<HlModule>` lowering.
pub mod lower;
/// Round-trip `.hlrir` textual assembly parser.
pub mod parser;
/// High-level optimization passes (elemental fusion, promise elision, COW elision, constant/shape folding).
pub mod passes;
/// Deterministic `.hlrir` textual assembly printer.
pub mod printer;
/// Typestate SSA dominance, block-arity, and region-termination verifier.
pub mod verify;

pub use ir::{
    HLRIR_STAGE, HlArithOp, HlBlock, HlBlockParam, HlCallee, HlFunc, HlInst, HlMathOp, HlModule,
    HlOp, HlReduceKind, HlRegion, HlScalar, HlSubsetKind, HlType, HlUnaryOp, ValId, hlrir_err,
};
pub use lower::lower_sema_module;
pub use parser::parse_hlrir;
pub use passes::{
    elide_cow_copies, fold_constants_and_propagate_facts, fuse_elementals,
    inline_and_elide_promises, optimize_hlrir, promote_scalar_loop_accumulators,
    scalarize_small_vectors, scalarize_small_vectors_in_module,
};
pub use printer::print_hlrir;
pub use verify::{HlVerifier, verify_hlrir};
