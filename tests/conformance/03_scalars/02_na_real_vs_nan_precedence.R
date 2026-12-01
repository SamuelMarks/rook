# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.2: Cross-platform NA_real_ vs NaN deterministic normalization across aarch64 and x86_64.
# RUN: %rook run %s

# --- scalar_commutativity_na_wins_over_nan ---
qnan <- 0.0 / 0.0
ops_lr <- c(NA_real_ + qnan, NA_real_ - qnan, NA_real_ * qnan, NA_real_ / qnan, NA_real_ ^ qnan)
ops_rl <- c(qnan + NA_real_, qnan - NA_real_, qnan * NA_real_, qnan / NA_real_)
print(is.na(ops_lr))
print(is.nan(ops_lr))
print(is.na(ops_rl))
print(is.nan(ops_rl))
# CHECK: [1] TRUE TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE FALSE
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE

# --- vectorized_elementwise_na_vs_nan_lanes ---
lhs <- c(NA_real_, 0.0 / 0.0, NA_real_, 1.0, 0.0 / 0.0)
rhs <- c(0.0 / 0.0, NA_real_, NA_real_, 0.0 / 0.0, 2.0)
s <- lhs + rhs
p <- lhs * rhs
print(is.na(s))
print(is.nan(s))
print(is.na(p))
print(is.nan(p))
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1] FALSE FALSE FALSE  TRUE  TRUE
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1] FALSE FALSE FALSE  TRUE  TRUE

# --- payload_1954_preserved_after_mixed_nan_ops ---
r1 <- (0.0 / 0.0) + NA_real_
r2 <- NA_real_ + (0.0 / 0.0)
b1 <- writeBin(r1, raw(), size = 8L, endian = "big")
b2 <- writeBin(r2, raw(), size = 8L, endian = "big")
print(identical(b1[5L:8L], as.raw(c(0L, 0L, 7L, 162L))))
print(identical(b2[5L:8L], as.raw(c(0L, 0L, 7L, 162L))))
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
