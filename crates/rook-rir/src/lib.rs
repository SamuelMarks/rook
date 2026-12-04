// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Mid/Low-Level R IR (`rook-rir`) — LLVM Flang `FIR` equivalent for R 4.x.
//!
//! Bridges value-typed [`rook_hlrir`] (`Verified<HlModule>`) to [`rook-codegen`](https://github.com/rook-lang/rook)
//! and `rook-rt` explicit memory descriptors:
//! - **Descriptor & Memory IR ([`ir`])**: Models `!rir.sexp`, `!rir.vec_box<ElemTy, Rank>`,
//!   `!rir.seq_box`, `!rir.env_ref`, `!rir.promise_ref`, `!rir.closure_ref`, and unboxed
//!   machine lanes (`!rir.index`, `!rir.i1`, `!rir.i32`, `!rir.f64`).
//! - **Typestate Verifier ([`verify`])**: [`RirVerifier`] consuming
//!   [`rook_core::Unverified<RirModule>`] and producing [`rook_core::Verified<RirModule>`].
//! - **Textual Assembly ([`printer`], [`parser`])**: Deterministic `.rir` assembly printer
//!   and round-trip parser for `rook-lit` `FileCheck` suites.
//! - **Bufferization & Multi-Version Loop Lowering ([`bufferize`])**: Lowers `hlrir.elemental`,
//!   `hlrir.reduce`, and `hlrir.subassign` into explicit `!rir.vec_box` descriptors with
//!   speculative loop-header fast-path guards (`!is_object && same_or_scalar_len && no_na && unshadowed`)
//!   and `NA_real_`/`NA_integer_`/recycling/`S3` slow-path fallbacks.
//! - **COW Reference-Count Optimization ([`cow_opt`])**: Elides redundant `rir.retain` /
//!   `rir.release` pairs on loop-invariant borrows and single-use unique buffers.

/// `HLRIR`-to-`RIR` bufferization and speculative fast/slow loop versioning.
pub mod bufferize;
/// COW `rir.retain` / `rir.release` / `rir.ensure_unique` optimization pass.
pub mod cow_opt;
/// Explicit descriptor types, instructions, and arena SSA structures for `RIR`.
pub mod ir;
/// Round-trip `.rir` textual assembly parser.
pub mod parser;
/// Deterministic `.rir` textual assembly printer.
pub mod printer;
/// Typestate SSA dominance, descriptor, and region verifier for `RIR`.
pub mod verify;

pub use bufferize::bufferize_hlrir;
pub use cow_opt::{elide_redundant_rc, hoist_invariant_vec_len_and_bounds, optimize_rir};
pub use ir::{
    RIR_STAGE, RirBlock, RirBlockParam, RirBoxMeta, RirElemTy, RirFunc, RirInst, RirModule, RirOp,
    RirRank, RirRegion, RirType, ValId, rir_err,
};
pub use parser::parse_rir;
pub use printer::print_rir;
pub use verify::{RirVerifier, verify_rir};
