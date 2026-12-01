# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.5: Complex NA_complex_ component propagation and principal branch cuts.
# RUN: %rook run %s

# --- na_complex_component_propagation ---
z_na_re <- complex(real = NA_real_, imaginary = 2.0)
z_na_im <- complex(real = 3.0, imaginary = NA_real_)
z_ok <- complex(real = 3.0, imaginary = 4.0)
print(c(is.na(NA_complex_), is.na(z_na_re), is.na(z_na_im), is.na(z_ok)))
print(c(is.na(z_na_re + z_ok), is.na(z_ok * z_na_im), is.na(z_ok / NA_complex_)))
# CHECK: [1]  TRUE  TRUE  TRUE FALSE
# CHECK-NEXT: [1] TRUE TRUE TRUE

# --- complex_algebra_and_accessors ---
z1 <- 3 + 4i
z2 <- 1 - 2i
print(c(Re(z1), Im(z1), Mod(z1), Conj(z1) == (3 - 4i)))
print(c((z1 + z2) == (4 + 2i), (z1 - z2) == (2 + 6i), (z1 * z2) == (11 - 2i), (z1 / z1) == (1 + 0i)))
# CHECK-NEXT: [1] 3 4 5 1
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE

# --- branch_cuts_sqrt_and_log_complex_vs_real ---
sr_cplx <- sqrt(-1 + 0i)
sr_real <- suppressWarnings(sqrt(-1.0))
print(c(round(Re(sr_cplx), 12L), round(Im(sr_cplx), 12L), is.nan(sr_real)))
lg_cplx <- log(-1 + 0i)
print(c(round(Re(lg_cplx), 12L), round(Im(lg_cplx), 6L)))
# CHECK-NEXT: [1] 0 1 1
# CHECK-NEXT: [1] 0.000000 3.141593
