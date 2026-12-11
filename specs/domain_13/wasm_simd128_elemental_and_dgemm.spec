# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for WebAssembly SIMD128 Elemental Loops and 4x4 DGEMM.

id = DOM13-WASM-003
domain = 13
title = WebAssembly SIMD128 v128 elemental vectorization, Relaxed-SIMD FMA, and 4x4 register-blocked DGEMM
contract = Proven no_na f64 and i32 vectors lower to 128-bit v128 (f64x2 and i32x4) SIMD loops with scalar epilogues for odd lengths, optional f64x2.relaxed_madd under +relaxed-simd, and 8-accumulator 4x4 column-major DGEMM microkernels matching native BLAS results within IEEE-754 precision.

case = simd128_odd_tail_sum | sum((as.numeric(1L:129L) * 2.0) + 1.0) => [1] 16899
case = simd128_floor_ceil_trunc | c(floor(-1.25), ceiling(-1.25), trunc(-1.25)) => [1] -2 -1 -1
case = simd128_dgemm_5x5 | sum((matrix(as.numeric(1L:25L), 5L, 5L) %*% diag(5L))) => [1] 325
