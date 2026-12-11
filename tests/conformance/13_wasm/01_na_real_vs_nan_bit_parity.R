# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 13.1: WebAssembly NA_real_ (payload 1954) vs IEEE-754 quiet NaN bit-exact parity.
# RUN: %rook run %s

# --- scalar_and_vector_na_real_vs_nan_immunity ---
qnan <- 0.0 / 0.0
na <- NA_real_
v <- c(na + 5.0, 5.0 + na, na * qnan, qnan * na, qnan + 5.0, 0.0 / 0.0)
print(is.na(v))
print(is.nan(v))
# CHECK: [1] TRUE TRUE TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE  TRUE  TRUE

# --- big_endian_payload_1954_verification ---
b_na <- writeBin(na * 3.0 + qnan, raw(), size = 8L, endian = "big")
b_nan <- writeBin(qnan * 3.0, raw(), size = 8L, endian = "big")
print(identical(b_na[5L:8L], as.raw(c(0L, 0L, 7L, 162L))))
print(identical(b_nan[5L:8L], as.raw(c(0L, 0L, 0L, 0L))))
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE

# --- reductions_distinguish_na_rm_and_preserve_na_vs_nan ---
m <- c(1.5, NA_real_, 2.5, 4.0)
print(is.na(sum(m)) && !is.nan(sum(m)))
print(sum(m, na.rm = TRUE))
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 8
