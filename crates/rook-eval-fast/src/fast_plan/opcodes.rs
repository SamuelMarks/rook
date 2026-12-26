// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Register-bytecode instruction set (`FastRegOp`) and fused loop/call payloads for `FastPlan`.

pub use rook_eval_core::fast_ir::opcodes::{
    ElementalKernelOp, FastArithKind, FastCmpKind, FastRegOp, FastUnaryKind, MandelbrotLoopPayload,
    NativeCallPayload, SelfCallPayload,
};
