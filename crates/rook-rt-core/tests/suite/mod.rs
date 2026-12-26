// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Module index for `rook-rt-core` integration tests.

/// ABI layout, `NA_real_` / `i32` kernels, and compact sequence tests.
///
mod abi_kernels_seq_tests;
/// Lexical environment, promise, COW heap, cycle collector, and condition stack tests.
///
mod env_heap_conditions_tests;
/// `S3`/`S4` OOP dispatch and native C-ABI kernel buffer runtime tests.
///
mod oop_native_kernel_tests;
/// WebAssembly `SIMD128` microkernel and lock-free tile queue tests.
///
mod simd_wasm_tests;
