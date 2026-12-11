# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Zero-Copy TypedArray Bridge and Generational Handles.

id = DOM13-WASM-004
domain = 13
title = Generational NonZeroU32 WASM handles, zero-copy Float64Array/Int32Array views, and VFS isolation
contract = Host embeddings exchange R sessions, buffers, and values exclusively via generational 32-bit NonZeroU32 handles (rejecting zero and stale ABA handles with E0907), bind and inspect contiguous Float64Array/Int32Array linear-memory slices with zero copies and automatic SIMD128 NA prescanning, and execute recursive closures without Asyncify.

case = zero_handle_rejected | rook_wasm_session_free(0) => WasmStatusCode::InvalidHandle
case = zero_copy_f64_prescan | bindFloat64Vector("x", Float64Array([1, 2, 3, 4])) ; eval("sum(x * 2.0)") => [1] 20
case = heap_backed_tail_recursion | fib(18L) => [1] 2584
