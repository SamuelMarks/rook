# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for WebAssembly NA_real_ NaN-Canonicalization Immunity.

id = DOM13-WASM-002
domain = 13
title = IEEE-754 NA_real_ (1954) payload preservation under WebAssembly NaN canonicalization
contract = All scalar and SIMD128 floating-point operations inspect raw u64 NaN payload bits (0x7ff8_0000_0000_07a2) prior to executing hardware WASM f64/f64x2 arithmetic and normalize freshly generated quiet NaNs to canonical RDouble::NAN_BITS so Cranelift/V8 NaN canonicalization never erases NA_real_.

case = na_real_not_nan_wasm | c(is.na(NA_real_), is.nan(NA_real_)) => [1]  TRUE FALSE
case = fresh_nan_is_nan_wasm | c(is.na(0.0 / 0.0), is.nan(0.0 / 0.0)) => [1] TRUE TRUE
case = na_wins_over_qnan_lr | is.nan(NA_real_ + (0.0 / 0.0)) => [1] FALSE
case = na_wins_over_qnan_rl | is.nan((0.0 / 0.0) + NA_real_) => [1] FALSE
case = na_payload_1954_bytes | identical(writeBin(NA_real_ + 1.0, raw(), size = 8L, endian = "big")[7L:8L], as.raw(c(7L, 162L))) => [1] TRUE
