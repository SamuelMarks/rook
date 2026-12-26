// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage test suite for `rook-rt-ffi::altrep`, `RDS` v3 `AltRepState`, and `C23` `AltRep` ABI.

/// `Sortedness`, `CompactArithSeqAltRep`, `ConstantRepAltRep`, `DeferredCoerceAltRep`, and `ReadOnlySliceViewAltRep`.
///
mod builtin_altrep_classes;
/// `ForeignCAltRepBacking`, `AltRepVector`, `AltRepRegistry`, `RDS` v3 streams, and `C23` `rook_ffi_*altrep*`.
///
mod foreign_c_altrep_rds;
/// Mock `C23` callbacks, `CustomKindBacking`, and `AltRepFfiMockPort` test fixtures.
///
pub(super) mod mock_ports_fixtures;
