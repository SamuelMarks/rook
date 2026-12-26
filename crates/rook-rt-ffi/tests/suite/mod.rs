// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain test suite registry for `rook-rt-ffi`.

/// Virtual `AltRep` protocol, built-in deferred classes, `C23` vtables, and `RDS` v3 tests.
///
mod altrep;
/// Generational `RookHandle` arena, `C23` `rook_ffi_*` / `rook_compat_*`, and `DynLibPort` tests.
///
mod ffi;
/// Clean-room `RookFfiContext` and `Sexp`-marshaled foreign C-ABI bridge tests.
///
mod ffi_bridge_tests;
