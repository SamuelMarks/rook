// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed epoch, slot, virtual-register, upvalue, and PIC index newtypes for `FastPlan`.

pub use rook_eval_core::fast_ir::indices::{
    BaseGuardEpoch, ClosurePurityTier, LocalSlotIdx, PicSlotIdx, RegIdx, UpvalueIdx, UpvalueSlot,
};
