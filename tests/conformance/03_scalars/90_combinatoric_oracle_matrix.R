# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03 Combinatoric Scalar Lattice Matrix
# RUN: %rook run %s

print(suppressWarnings(c(is.na(NA_real_ + NA_real_), is.nan(NA_real_ + NA_real_), is.finite(NA_real_ + NA_real_))))
# CHECK: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - NA_real_), is.nan(NA_real_ - NA_real_), is.finite(NA_real_ - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * NA_real_), is.nan(NA_real_ * NA_real_), is.finite(NA_real_ * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / NA_real_), is.nan(NA_real_ / NA_real_), is.finite(NA_real_ / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ NA_real_), is.nan(NA_real_ ^ NA_real_), is.finite(NA_real_ ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + (0.0/0.0)), is.nan(NA_real_ + (0.0/0.0)), is.finite(NA_real_ + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - (0.0/0.0)), is.nan(NA_real_ - (0.0/0.0)), is.finite(NA_real_ - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * (0.0/0.0)), is.nan(NA_real_ * (0.0/0.0)), is.finite(NA_real_ * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / (0.0/0.0)), is.nan(NA_real_ / (0.0/0.0)), is.finite(NA_real_ / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ (0.0/0.0)), is.nan(NA_real_ ^ (0.0/0.0)), is.finite(NA_real_ ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + Inf), is.nan(NA_real_ + Inf), is.finite(NA_real_ + Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - Inf), is.nan(NA_real_ - Inf), is.finite(NA_real_ - Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * Inf), is.nan(NA_real_ * Inf), is.finite(NA_real_ * Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / Inf), is.nan(NA_real_ / Inf), is.finite(NA_real_ / Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ Inf), is.nan(NA_real_ ^ Inf), is.finite(NA_real_ ^ Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + -Inf), is.nan(NA_real_ + -Inf), is.finite(NA_real_ + -Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - -Inf), is.nan(NA_real_ - -Inf), is.finite(NA_real_ - -Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * -Inf), is.nan(NA_real_ * -Inf), is.finite(NA_real_ * -Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / -Inf), is.nan(NA_real_ / -Inf), is.finite(NA_real_ / -Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ -Inf), is.nan(NA_real_ ^ -Inf), is.finite(NA_real_ ^ -Inf))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + -2.5), is.nan(NA_real_ + -2.5), is.finite(NA_real_ + -2.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - -2.5), is.nan(NA_real_ - -2.5), is.finite(NA_real_ - -2.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * -2.5), is.nan(NA_real_ * -2.5), is.finite(NA_real_ * -2.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / -2.5), is.nan(NA_real_ / -2.5), is.finite(NA_real_ / -2.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ -2.5), is.nan(NA_real_ ^ -2.5), is.finite(NA_real_ ^ -2.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + -1.0), is.nan(NA_real_ + -1.0), is.finite(NA_real_ + -1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - -1.0), is.nan(NA_real_ - -1.0), is.finite(NA_real_ - -1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * -1.0), is.nan(NA_real_ * -1.0), is.finite(NA_real_ * -1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / -1.0), is.nan(NA_real_ / -1.0), is.finite(NA_real_ / -1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ -1.0), is.nan(NA_real_ ^ -1.0), is.finite(NA_real_ ^ -1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + 0.0), is.nan(NA_real_ + 0.0), is.finite(NA_real_ + 0.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - 0.0), is.nan(NA_real_ - 0.0), is.finite(NA_real_ - 0.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * 0.0), is.nan(NA_real_ * 0.0), is.finite(NA_real_ * 0.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / 0.0), is.nan(NA_real_ / 0.0), is.finite(NA_real_ / 0.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ 0.0), is.nan(NA_real_ ^ 0.0), is.finite(NA_real_ ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((NA_real_ == 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + 0.5), is.nan(NA_real_ + 0.5), is.finite(NA_real_ + 0.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - 0.5), is.nan(NA_real_ - 0.5), is.finite(NA_real_ - 0.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * 0.5), is.nan(NA_real_ * 0.5), is.finite(NA_real_ * 0.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / 0.5), is.nan(NA_real_ / 0.5), is.finite(NA_real_ / 0.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ 0.5), is.nan(NA_real_ ^ 0.5), is.finite(NA_real_ ^ 0.5))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + 1.0), is.nan(NA_real_ + 1.0), is.finite(NA_real_ + 1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - 1.0), is.nan(NA_real_ - 1.0), is.finite(NA_real_ - 1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * 1.0), is.nan(NA_real_ * 1.0), is.finite(NA_real_ * 1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / 1.0), is.nan(NA_real_ / 1.0), is.finite(NA_real_ / 1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ 1.0), is.nan(NA_real_ ^ 1.0), is.finite(NA_real_ ^ 1.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + 2.0), is.nan(NA_real_ + 2.0), is.finite(NA_real_ + 2.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - 2.0), is.nan(NA_real_ - 2.0), is.finite(NA_real_ - 2.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * 2.0), is.nan(NA_real_ * 2.0), is.finite(NA_real_ * 2.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / 2.0), is.nan(NA_real_ / 2.0), is.finite(NA_real_ / 2.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ 2.0), is.nan(NA_real_ ^ 2.0), is.finite(NA_real_ ^ 2.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(NA_real_ + 10.0), is.nan(NA_real_ + 10.0), is.finite(NA_real_ + 10.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ - 10.0), is.nan(NA_real_ - 10.0), is.finite(NA_real_ - 10.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ * 10.0), is.nan(NA_real_ * 10.0), is.finite(NA_real_ * 10.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ / 10.0), is.nan(NA_real_ / 10.0), is.finite(NA_real_ / 10.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(NA_real_ ^ 10.0), is.nan(NA_real_ ^ 10.0), is.finite(NA_real_ ^ 10.0))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((NA_real_ == 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ != 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ < 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ <= 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ > 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_real_ >= 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + NA_real_), is.nan((0.0/0.0) + NA_real_), is.finite((0.0/0.0) + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - NA_real_), is.nan((0.0/0.0) - NA_real_), is.finite((0.0/0.0) - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * NA_real_), is.nan((0.0/0.0) * NA_real_), is.finite((0.0/0.0) * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / NA_real_), is.nan((0.0/0.0) / NA_real_), is.finite((0.0/0.0) / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ NA_real_), is.nan((0.0/0.0) ^ NA_real_), is.finite((0.0/0.0) ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(((0.0/0.0) == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + (0.0/0.0)), is.nan((0.0/0.0) + (0.0/0.0)), is.finite((0.0/0.0) + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - (0.0/0.0)), is.nan((0.0/0.0) - (0.0/0.0)), is.finite((0.0/0.0) - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * (0.0/0.0)), is.nan((0.0/0.0) * (0.0/0.0)), is.finite((0.0/0.0) * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / (0.0/0.0)), is.nan((0.0/0.0) / (0.0/0.0)), is.finite((0.0/0.0) / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ (0.0/0.0)), is.nan((0.0/0.0) ^ (0.0/0.0)), is.finite((0.0/0.0) ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + Inf), is.nan((0.0/0.0) + Inf), is.finite((0.0/0.0) + Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - Inf), is.nan((0.0/0.0) - Inf), is.finite((0.0/0.0) - Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * Inf), is.nan((0.0/0.0) * Inf), is.finite((0.0/0.0) * Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / Inf), is.nan((0.0/0.0) / Inf), is.finite((0.0/0.0) / Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ Inf), is.nan((0.0/0.0) ^ Inf), is.finite((0.0/0.0) ^ Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + -Inf), is.nan((0.0/0.0) + -Inf), is.finite((0.0/0.0) + -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - -Inf), is.nan((0.0/0.0) - -Inf), is.finite((0.0/0.0) - -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * -Inf), is.nan((0.0/0.0) * -Inf), is.finite((0.0/0.0) * -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / -Inf), is.nan((0.0/0.0) / -Inf), is.finite((0.0/0.0) / -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ -Inf), is.nan((0.0/0.0) ^ -Inf), is.finite((0.0/0.0) ^ -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= -Inf)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + -2.5), is.nan((0.0/0.0) + -2.5), is.finite((0.0/0.0) + -2.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - -2.5), is.nan((0.0/0.0) - -2.5), is.finite((0.0/0.0) - -2.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * -2.5), is.nan((0.0/0.0) * -2.5), is.finite((0.0/0.0) * -2.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / -2.5), is.nan((0.0/0.0) / -2.5), is.finite((0.0/0.0) / -2.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ -2.5), is.nan((0.0/0.0) ^ -2.5), is.finite((0.0/0.0) ^ -2.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= -2.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + -1.0), is.nan((0.0/0.0) + -1.0), is.finite((0.0/0.0) + -1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - -1.0), is.nan((0.0/0.0) - -1.0), is.finite((0.0/0.0) - -1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * -1.0), is.nan((0.0/0.0) * -1.0), is.finite((0.0/0.0) * -1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / -1.0), is.nan((0.0/0.0) / -1.0), is.finite((0.0/0.0) / -1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ -1.0), is.nan((0.0/0.0) ^ -1.0), is.finite((0.0/0.0) ^ -1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= -1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + 0.0), is.nan((0.0/0.0) + 0.0), is.finite((0.0/0.0) + 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - 0.0), is.nan((0.0/0.0) - 0.0), is.finite((0.0/0.0) - 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * 0.0), is.nan((0.0/0.0) * 0.0), is.finite((0.0/0.0) * 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / 0.0), is.nan((0.0/0.0) / 0.0), is.finite((0.0/0.0) / 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ 0.0), is.nan((0.0/0.0) ^ 0.0), is.finite((0.0/0.0) ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(((0.0/0.0) == 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= 0.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + 0.5), is.nan((0.0/0.0) + 0.5), is.finite((0.0/0.0) + 0.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - 0.5), is.nan((0.0/0.0) - 0.5), is.finite((0.0/0.0) - 0.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * 0.5), is.nan((0.0/0.0) * 0.5), is.finite((0.0/0.0) * 0.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / 0.5), is.nan((0.0/0.0) / 0.5), is.finite((0.0/0.0) / 0.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ 0.5), is.nan((0.0/0.0) ^ 0.5), is.finite((0.0/0.0) ^ 0.5))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= 0.5)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + 1.0), is.nan((0.0/0.0) + 1.0), is.finite((0.0/0.0) + 1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - 1.0), is.nan((0.0/0.0) - 1.0), is.finite((0.0/0.0) - 1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * 1.0), is.nan((0.0/0.0) * 1.0), is.finite((0.0/0.0) * 1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / 1.0), is.nan((0.0/0.0) / 1.0), is.finite((0.0/0.0) / 1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ 1.0), is.nan((0.0/0.0) ^ 1.0), is.finite((0.0/0.0) ^ 1.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= 1.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + 2.0), is.nan((0.0/0.0) + 2.0), is.finite((0.0/0.0) + 2.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - 2.0), is.nan((0.0/0.0) - 2.0), is.finite((0.0/0.0) - 2.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * 2.0), is.nan((0.0/0.0) * 2.0), is.finite((0.0/0.0) * 2.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / 2.0), is.nan((0.0/0.0) / 2.0), is.finite((0.0/0.0) / 2.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ 2.0), is.nan((0.0/0.0) ^ 2.0), is.finite((0.0/0.0) ^ 2.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= 2.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na((0.0/0.0) + 10.0), is.nan((0.0/0.0) + 10.0), is.finite((0.0/0.0) + 10.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) - 10.0), is.nan((0.0/0.0) - 10.0), is.finite((0.0/0.0) - 10.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) * 10.0), is.nan((0.0/0.0) * 10.0), is.finite((0.0/0.0) * 10.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) / 10.0), is.nan((0.0/0.0) / 10.0), is.finite((0.0/0.0) / 10.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na((0.0/0.0) ^ 10.0), is.nan((0.0/0.0) ^ 10.0), is.finite((0.0/0.0) ^ 10.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(((0.0/0.0) == 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) != 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) < 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) <= 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) > 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(((0.0/0.0) >= 10.0)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(Inf + NA_real_), is.nan(Inf + NA_real_), is.finite(Inf + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - NA_real_), is.nan(Inf - NA_real_), is.finite(Inf - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * NA_real_), is.nan(Inf * NA_real_), is.finite(Inf * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / NA_real_), is.nan(Inf / NA_real_), is.finite(Inf / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ NA_real_), is.nan(Inf ^ NA_real_), is.finite(Inf ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((Inf == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(Inf + (0.0/0.0)), is.nan(Inf + (0.0/0.0)), is.finite(Inf + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf - (0.0/0.0)), is.nan(Inf - (0.0/0.0)), is.finite(Inf - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf * (0.0/0.0)), is.nan(Inf * (0.0/0.0)), is.finite(Inf * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf / (0.0/0.0)), is.nan(Inf / (0.0/0.0)), is.finite(Inf / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf ^ (0.0/0.0)), is.nan(Inf ^ (0.0/0.0)), is.finite(Inf ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((Inf == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((Inf >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(Inf + Inf), is.nan(Inf + Inf), is.finite(Inf + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - Inf), is.nan(Inf - Inf), is.finite(Inf - Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf * Inf), is.nan(Inf * Inf), is.finite(Inf * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / Inf), is.nan(Inf / Inf), is.finite(Inf / Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf ^ Inf), is.nan(Inf ^ Inf), is.finite(Inf ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((Inf == Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf != Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf < Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf >= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + -Inf), is.nan(Inf + -Inf), is.finite(Inf + -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf - -Inf), is.nan(Inf - -Inf), is.finite(Inf - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * -Inf), is.nan(Inf * -Inf), is.finite(Inf * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / -Inf), is.nan(Inf / -Inf), is.finite(Inf / -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf ^ -Inf), is.nan(Inf ^ -Inf), is.finite(Inf ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((Inf == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + -2.5), is.nan(Inf + -2.5), is.finite(Inf + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - -2.5), is.nan(Inf - -2.5), is.finite(Inf - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * -2.5), is.nan(Inf * -2.5), is.finite(Inf * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / -2.5), is.nan(Inf / -2.5), is.finite(Inf / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ -2.5), is.nan(Inf ^ -2.5), is.finite(Inf ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((Inf == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + -1.0), is.nan(Inf + -1.0), is.finite(Inf + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - -1.0), is.nan(Inf - -1.0), is.finite(Inf - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * -1.0), is.nan(Inf * -1.0), is.finite(Inf * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / -1.0), is.nan(Inf / -1.0), is.finite(Inf / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ -1.0), is.nan(Inf ^ -1.0), is.finite(Inf ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((Inf == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + 0.0), is.nan(Inf + 0.0), is.finite(Inf + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - 0.0), is.nan(Inf - 0.0), is.finite(Inf - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * 0.0), is.nan(Inf * 0.0), is.finite(Inf * 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(Inf / 0.0), is.nan(Inf / 0.0), is.finite(Inf / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ 0.0), is.nan(Inf ^ 0.0), is.finite(Inf ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((Inf == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + 0.5), is.nan(Inf + 0.5), is.finite(Inf + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - 0.5), is.nan(Inf - 0.5), is.finite(Inf - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * 0.5), is.nan(Inf * 0.5), is.finite(Inf * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / 0.5), is.nan(Inf / 0.5), is.finite(Inf / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ 0.5), is.nan(Inf ^ 0.5), is.finite(Inf ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((Inf == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + 1.0), is.nan(Inf + 1.0), is.finite(Inf + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - 1.0), is.nan(Inf - 1.0), is.finite(Inf - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * 1.0), is.nan(Inf * 1.0), is.finite(Inf * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / 1.0), is.nan(Inf / 1.0), is.finite(Inf / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ 1.0), is.nan(Inf ^ 1.0), is.finite(Inf ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((Inf == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + 2.0), is.nan(Inf + 2.0), is.finite(Inf + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - 2.0), is.nan(Inf - 2.0), is.finite(Inf - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * 2.0), is.nan(Inf * 2.0), is.finite(Inf * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / 2.0), is.nan(Inf / 2.0), is.finite(Inf / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ 2.0), is.nan(Inf ^ 2.0), is.finite(Inf ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((Inf == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(Inf + 10.0), is.nan(Inf + 10.0), is.finite(Inf + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf - 10.0), is.nan(Inf - 10.0), is.finite(Inf - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf * 10.0), is.nan(Inf * 10.0), is.finite(Inf * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf / 10.0), is.nan(Inf / 10.0), is.finite(Inf / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(Inf ^ 10.0), is.nan(Inf ^ 10.0), is.finite(Inf ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((Inf == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf < 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf <= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((Inf > 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((Inf >= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-Inf + NA_real_), is.nan(-Inf + NA_real_), is.finite(-Inf + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - NA_real_), is.nan(-Inf - NA_real_), is.finite(-Inf - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * NA_real_), is.nan(-Inf * NA_real_), is.finite(-Inf * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / NA_real_), is.nan(-Inf / NA_real_), is.finite(-Inf / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ NA_real_), is.nan(-Inf ^ NA_real_), is.finite(-Inf ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((-Inf == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-Inf + (0.0/0.0)), is.nan(-Inf + (0.0/0.0)), is.finite(-Inf + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf - (0.0/0.0)), is.nan(-Inf - (0.0/0.0)), is.finite(-Inf - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf * (0.0/0.0)), is.nan(-Inf * (0.0/0.0)), is.finite(-Inf * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf / (0.0/0.0)), is.nan(-Inf / (0.0/0.0)), is.finite(-Inf / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf ^ (0.0/0.0)), is.nan(-Inf ^ (0.0/0.0)), is.finite(-Inf ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((-Inf == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-Inf >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-Inf + Inf), is.nan(-Inf + Inf), is.finite(-Inf + Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf - Inf), is.nan(-Inf - Inf), is.finite(-Inf - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * Inf), is.nan(-Inf * Inf), is.finite(-Inf * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / Inf), is.nan(-Inf / Inf), is.finite(-Inf / Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf ^ Inf), is.nan(-Inf ^ Inf), is.finite(-Inf ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-Inf == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + -Inf), is.nan(-Inf + -Inf), is.finite(-Inf + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - -Inf), is.nan(-Inf - -Inf), is.finite(-Inf - -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf * -Inf), is.nan(-Inf * -Inf), is.finite(-Inf * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / -Inf), is.nan(-Inf / -Inf), is.finite(-Inf / -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf ^ -Inf), is.nan(-Inf ^ -Inf), is.finite(-Inf ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-Inf == -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf != -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf <= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-Inf + -2.5), is.nan(-Inf + -2.5), is.finite(-Inf + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - -2.5), is.nan(-Inf - -2.5), is.finite(-Inf - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * -2.5), is.nan(-Inf * -2.5), is.finite(-Inf * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / -2.5), is.nan(-Inf / -2.5), is.finite(-Inf / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ -2.5), is.nan(-Inf ^ -2.5), is.finite(-Inf ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-Inf == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + -1.0), is.nan(-Inf + -1.0), is.finite(-Inf + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - -1.0), is.nan(-Inf - -1.0), is.finite(-Inf - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * -1.0), is.nan(-Inf * -1.0), is.finite(-Inf * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / -1.0), is.nan(-Inf / -1.0), is.finite(-Inf / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ -1.0), is.nan(-Inf ^ -1.0), is.finite(-Inf ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-Inf == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + 0.0), is.nan(-Inf + 0.0), is.finite(-Inf + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - 0.0), is.nan(-Inf - 0.0), is.finite(-Inf - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * 0.0), is.nan(-Inf * 0.0), is.finite(-Inf * 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-Inf / 0.0), is.nan(-Inf / 0.0), is.finite(-Inf / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ 0.0), is.nan(-Inf ^ 0.0), is.finite(-Inf ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-Inf == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + 0.5), is.nan(-Inf + 0.5), is.finite(-Inf + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - 0.5), is.nan(-Inf - 0.5), is.finite(-Inf - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * 0.5), is.nan(-Inf * 0.5), is.finite(-Inf * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / 0.5), is.nan(-Inf / 0.5), is.finite(-Inf / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ 0.5), is.nan(-Inf ^ 0.5), is.finite(-Inf ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-Inf == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + 1.0), is.nan(-Inf + 1.0), is.finite(-Inf + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - 1.0), is.nan(-Inf - 1.0), is.finite(-Inf - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * 1.0), is.nan(-Inf * 1.0), is.finite(-Inf * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / 1.0), is.nan(-Inf / 1.0), is.finite(-Inf / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ 1.0), is.nan(-Inf ^ 1.0), is.finite(-Inf ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-Inf == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + 2.0), is.nan(-Inf + 2.0), is.finite(-Inf + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - 2.0), is.nan(-Inf - 2.0), is.finite(-Inf - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * 2.0), is.nan(-Inf * 2.0), is.finite(-Inf * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / 2.0), is.nan(-Inf / 2.0), is.finite(-Inf / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ 2.0), is.nan(-Inf ^ 2.0), is.finite(-Inf ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-Inf == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-Inf + 10.0), is.nan(-Inf + 10.0), is.finite(-Inf + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf - 10.0), is.nan(-Inf - 10.0), is.finite(-Inf - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf * 10.0), is.nan(-Inf * 10.0), is.finite(-Inf * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf / 10.0), is.nan(-Inf / 10.0), is.finite(-Inf / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-Inf ^ 10.0), is.nan(-Inf ^ 10.0), is.finite(-Inf ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-Inf == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-Inf > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-Inf >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + NA_real_), is.nan(-2.5 + NA_real_), is.finite(-2.5 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 - NA_real_), is.nan(-2.5 - NA_real_), is.finite(-2.5 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 * NA_real_), is.nan(-2.5 * NA_real_), is.finite(-2.5 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 / NA_real_), is.nan(-2.5 / NA_real_), is.finite(-2.5 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 ^ NA_real_), is.nan(-2.5 ^ NA_real_), is.finite(-2.5 ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((-2.5 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-2.5 + (0.0/0.0)), is.nan(-2.5 + (0.0/0.0)), is.finite(-2.5 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-2.5 - (0.0/0.0)), is.nan(-2.5 - (0.0/0.0)), is.finite(-2.5 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-2.5 * (0.0/0.0)), is.nan(-2.5 * (0.0/0.0)), is.finite(-2.5 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-2.5 / (0.0/0.0)), is.nan(-2.5 / (0.0/0.0)), is.finite(-2.5 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-2.5 ^ (0.0/0.0)), is.nan(-2.5 ^ (0.0/0.0)), is.finite(-2.5 ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((-2.5 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2.5 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-2.5 + Inf), is.nan(-2.5 + Inf), is.finite(-2.5 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 - Inf), is.nan(-2.5 - Inf), is.finite(-2.5 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 * Inf), is.nan(-2.5 * Inf), is.finite(-2.5 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 / Inf), is.nan(-2.5 / Inf), is.finite(-2.5 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ Inf), is.nan(-2.5 ^ Inf), is.finite(-2.5 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((-2.5 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + -Inf), is.nan(-2.5 + -Inf), is.finite(-2.5 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 - -Inf), is.nan(-2.5 - -Inf), is.finite(-2.5 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 * -Inf), is.nan(-2.5 * -Inf), is.finite(-2.5 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 / -Inf), is.nan(-2.5 / -Inf), is.finite(-2.5 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ -Inf), is.nan(-2.5 ^ -Inf), is.finite(-2.5 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-2.5 + -2.5), is.nan(-2.5 + -2.5), is.finite(-2.5 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - -2.5), is.nan(-2.5 - -2.5), is.finite(-2.5 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * -2.5), is.nan(-2.5 * -2.5), is.finite(-2.5 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / -2.5), is.nan(-2.5 / -2.5), is.finite(-2.5 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ -2.5), is.nan(-2.5 ^ -2.5), is.finite(-2.5 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 != -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 <= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-2.5 + -1.0), is.nan(-2.5 + -1.0), is.finite(-2.5 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - -1.0), is.nan(-2.5 - -1.0), is.finite(-2.5 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * -1.0), is.nan(-2.5 * -1.0), is.finite(-2.5 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / -1.0), is.nan(-2.5 / -1.0), is.finite(-2.5 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ -1.0), is.nan(-2.5 ^ -1.0), is.finite(-2.5 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + 0.0), is.nan(-2.5 + 0.0), is.finite(-2.5 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - 0.0), is.nan(-2.5 - 0.0), is.finite(-2.5 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * 0.0), is.nan(-2.5 * 0.0), is.finite(-2.5 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / 0.0), is.nan(-2.5 / 0.0), is.finite(-2.5 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-2.5 ^ 0.0), is.nan(-2.5 ^ 0.0), is.finite(-2.5 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + 0.5), is.nan(-2.5 + 0.5), is.finite(-2.5 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - 0.5), is.nan(-2.5 - 0.5), is.finite(-2.5 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * 0.5), is.nan(-2.5 * 0.5), is.finite(-2.5 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / 0.5), is.nan(-2.5 / 0.5), is.finite(-2.5 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ 0.5), is.nan(-2.5 ^ 0.5), is.finite(-2.5 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + 1.0), is.nan(-2.5 + 1.0), is.finite(-2.5 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - 1.0), is.nan(-2.5 - 1.0), is.finite(-2.5 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * 1.0), is.nan(-2.5 * 1.0), is.finite(-2.5 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / 1.0), is.nan(-2.5 / 1.0), is.finite(-2.5 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ 1.0), is.nan(-2.5 ^ 1.0), is.finite(-2.5 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + 2.0), is.nan(-2.5 + 2.0), is.finite(-2.5 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - 2.0), is.nan(-2.5 - 2.0), is.finite(-2.5 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * 2.0), is.nan(-2.5 * 2.0), is.finite(-2.5 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / 2.0), is.nan(-2.5 / 2.0), is.finite(-2.5 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ 2.0), is.nan(-2.5 ^ 2.0), is.finite(-2.5 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-2.5 + 10.0), is.nan(-2.5 + 10.0), is.finite(-2.5 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 - 10.0), is.nan(-2.5 - 10.0), is.finite(-2.5 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 * 10.0), is.nan(-2.5 * 10.0), is.finite(-2.5 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 / 10.0), is.nan(-2.5 / 10.0), is.finite(-2.5 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-2.5 ^ 10.0), is.nan(-2.5 ^ 10.0), is.finite(-2.5 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-2.5 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2.5 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2.5 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + NA_real_), is.nan(-1.0 + NA_real_), is.finite(-1.0 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 - NA_real_), is.nan(-1.0 - NA_real_), is.finite(-1.0 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 * NA_real_), is.nan(-1.0 * NA_real_), is.finite(-1.0 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 / NA_real_), is.nan(-1.0 / NA_real_), is.finite(-1.0 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 ^ NA_real_), is.nan(-1.0 ^ NA_real_), is.finite(-1.0 ^ NA_real_))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-1.0 + (0.0/0.0)), is.nan(-1.0 + (0.0/0.0)), is.finite(-1.0 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-1.0 - (0.0/0.0)), is.nan(-1.0 - (0.0/0.0)), is.finite(-1.0 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-1.0 * (0.0/0.0)), is.nan(-1.0 * (0.0/0.0)), is.finite(-1.0 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-1.0 / (0.0/0.0)), is.nan(-1.0 / (0.0/0.0)), is.finite(-1.0 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(-1.0 ^ (0.0/0.0)), is.nan(-1.0 ^ (0.0/0.0)), is.finite(-1.0 ^ (0.0/0.0)))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1.0 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(-1.0 + Inf), is.nan(-1.0 + Inf), is.finite(-1.0 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 - Inf), is.nan(-1.0 - Inf), is.finite(-1.0 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 * Inf), is.nan(-1.0 * Inf), is.finite(-1.0 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 / Inf), is.nan(-1.0 / Inf), is.finite(-1.0 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ Inf), is.nan(-1.0 ^ Inf), is.finite(-1.0 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + -Inf), is.nan(-1.0 + -Inf), is.finite(-1.0 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 - -Inf), is.nan(-1.0 - -Inf), is.finite(-1.0 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 * -Inf), is.nan(-1.0 * -Inf), is.finite(-1.0 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 / -Inf), is.nan(-1.0 / -Inf), is.finite(-1.0 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ -Inf), is.nan(-1.0 ^ -Inf), is.finite(-1.0 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-1.0 + -2.5), is.nan(-1.0 + -2.5), is.finite(-1.0 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - -2.5), is.nan(-1.0 - -2.5), is.finite(-1.0 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * -2.5), is.nan(-1.0 * -2.5), is.finite(-1.0 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / -2.5), is.nan(-1.0 / -2.5), is.finite(-1.0 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ -2.5), is.nan(-1.0 ^ -2.5), is.finite(-1.0 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-1.0 + -1.0), is.nan(-1.0 + -1.0), is.finite(-1.0 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - -1.0), is.nan(-1.0 - -1.0), is.finite(-1.0 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * -1.0), is.nan(-1.0 * -1.0), is.finite(-1.0 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / -1.0), is.nan(-1.0 / -1.0), is.finite(-1.0 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ -1.0), is.nan(-1.0 ^ -1.0), is.finite(-1.0 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 != -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 <= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(-1.0 + 0.0), is.nan(-1.0 + 0.0), is.finite(-1.0 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - 0.0), is.nan(-1.0 - 0.0), is.finite(-1.0 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * 0.0), is.nan(-1.0 * 0.0), is.finite(-1.0 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / 0.0), is.nan(-1.0 / 0.0), is.finite(-1.0 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(-1.0 ^ 0.0), is.nan(-1.0 ^ 0.0), is.finite(-1.0 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + 0.5), is.nan(-1.0 + 0.5), is.finite(-1.0 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - 0.5), is.nan(-1.0 - 0.5), is.finite(-1.0 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * 0.5), is.nan(-1.0 * 0.5), is.finite(-1.0 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / 0.5), is.nan(-1.0 / 0.5), is.finite(-1.0 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ 0.5), is.nan(-1.0 ^ 0.5), is.finite(-1.0 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + 1.0), is.nan(-1.0 + 1.0), is.finite(-1.0 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - 1.0), is.nan(-1.0 - 1.0), is.finite(-1.0 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * 1.0), is.nan(-1.0 * 1.0), is.finite(-1.0 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / 1.0), is.nan(-1.0 / 1.0), is.finite(-1.0 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ 1.0), is.nan(-1.0 ^ 1.0), is.finite(-1.0 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + 2.0), is.nan(-1.0 + 2.0), is.finite(-1.0 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - 2.0), is.nan(-1.0 - 2.0), is.finite(-1.0 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * 2.0), is.nan(-1.0 * 2.0), is.finite(-1.0 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / 2.0), is.nan(-1.0 / 2.0), is.finite(-1.0 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ 2.0), is.nan(-1.0 ^ 2.0), is.finite(-1.0 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(-1.0 + 10.0), is.nan(-1.0 + 10.0), is.finite(-1.0 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 - 10.0), is.nan(-1.0 - 10.0), is.finite(-1.0 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 * 10.0), is.nan(-1.0 * 10.0), is.finite(-1.0 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 / 10.0), is.nan(-1.0 / 10.0), is.finite(-1.0 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(-1.0 ^ 10.0), is.nan(-1.0 ^ 10.0), is.finite(-1.0 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((-1.0 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1.0 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1.0 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.0 + NA_real_), is.nan(0.0 + NA_real_), is.finite(0.0 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 - NA_real_), is.nan(0.0 - NA_real_), is.finite(0.0 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 * NA_real_), is.nan(0.0 * NA_real_), is.finite(0.0 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 / NA_real_), is.nan(0.0 / NA_real_), is.finite(0.0 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 ^ NA_real_), is.nan(0.0 ^ NA_real_), is.finite(0.0 ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((0.0 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(0.0 + (0.0/0.0)), is.nan(0.0 + (0.0/0.0)), is.finite(0.0 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 - (0.0/0.0)), is.nan(0.0 - (0.0/0.0)), is.finite(0.0 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 * (0.0/0.0)), is.nan(0.0 * (0.0/0.0)), is.finite(0.0 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 / (0.0/0.0)), is.nan(0.0 / (0.0/0.0)), is.finite(0.0 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 ^ (0.0/0.0)), is.nan(0.0 ^ (0.0/0.0)), is.finite(0.0 ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((0.0 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.0 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(0.0 + Inf), is.nan(0.0 + Inf), is.finite(0.0 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 - Inf), is.nan(0.0 - Inf), is.finite(0.0 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 * Inf), is.nan(0.0 * Inf), is.finite(0.0 * Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 / Inf), is.nan(0.0 / Inf), is.finite(0.0 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ Inf), is.nan(0.0 ^ Inf), is.finite(0.0 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.0 + -Inf), is.nan(0.0 + -Inf), is.finite(0.0 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 - -Inf), is.nan(0.0 - -Inf), is.finite(0.0 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.0 * -Inf), is.nan(0.0 * -Inf), is.finite(0.0 * -Inf))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 / -Inf), is.nan(0.0 / -Inf), is.finite(0.0 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ -Inf), is.nan(0.0 ^ -Inf), is.finite(0.0 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((0.0 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.0 + -2.5), is.nan(0.0 + -2.5), is.finite(0.0 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - -2.5), is.nan(0.0 - -2.5), is.finite(0.0 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * -2.5), is.nan(0.0 * -2.5), is.finite(0.0 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / -2.5), is.nan(0.0 / -2.5), is.finite(0.0 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ -2.5), is.nan(0.0 ^ -2.5), is.finite(0.0 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((0.0 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.0 + -1.0), is.nan(0.0 + -1.0), is.finite(0.0 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - -1.0), is.nan(0.0 - -1.0), is.finite(0.0 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * -1.0), is.nan(0.0 * -1.0), is.finite(0.0 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / -1.0), is.nan(0.0 / -1.0), is.finite(0.0 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ -1.0), is.nan(0.0 ^ -1.0), is.finite(0.0 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((0.0 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.0 + 0.0), is.nan(0.0 + 0.0), is.finite(0.0 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - 0.0), is.nan(0.0 - 0.0), is.finite(0.0 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * 0.0), is.nan(0.0 * 0.0), is.finite(0.0 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / 0.0), is.nan(0.0 / 0.0), is.finite(0.0 / 0.0))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.0 ^ 0.0), is.nan(0.0 ^ 0.0), is.finite(0.0 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 != 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 <= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.0 + 0.5), is.nan(0.0 + 0.5), is.finite(0.0 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - 0.5), is.nan(0.0 - 0.5), is.finite(0.0 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * 0.5), is.nan(0.0 * 0.5), is.finite(0.0 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / 0.5), is.nan(0.0 / 0.5), is.finite(0.0 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ 0.5), is.nan(0.0 ^ 0.5), is.finite(0.0 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 <= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.0 + 1.0), is.nan(0.0 + 1.0), is.finite(0.0 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - 1.0), is.nan(0.0 - 1.0), is.finite(0.0 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * 1.0), is.nan(0.0 * 1.0), is.finite(0.0 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / 1.0), is.nan(0.0 / 1.0), is.finite(0.0 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ 1.0), is.nan(0.0 ^ 1.0), is.finite(0.0 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.0 + 2.0), is.nan(0.0 + 2.0), is.finite(0.0 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - 2.0), is.nan(0.0 - 2.0), is.finite(0.0 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * 2.0), is.nan(0.0 * 2.0), is.finite(0.0 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / 2.0), is.nan(0.0 / 2.0), is.finite(0.0 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ 2.0), is.nan(0.0 ^ 2.0), is.finite(0.0 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.0 + 10.0), is.nan(0.0 + 10.0), is.finite(0.0 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 - 10.0), is.nan(0.0 - 10.0), is.finite(0.0 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 * 10.0), is.nan(0.0 * 10.0), is.finite(0.0 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 / 10.0), is.nan(0.0 / 10.0), is.finite(0.0 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.0 ^ 10.0), is.nan(0.0 ^ 10.0), is.finite(0.0 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.0 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.0 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.0 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.5 + NA_real_), is.nan(0.5 + NA_real_), is.finite(0.5 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 - NA_real_), is.nan(0.5 - NA_real_), is.finite(0.5 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 * NA_real_), is.nan(0.5 * NA_real_), is.finite(0.5 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 / NA_real_), is.nan(0.5 / NA_real_), is.finite(0.5 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 ^ NA_real_), is.nan(0.5 ^ NA_real_), is.finite(0.5 ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((0.5 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(0.5 + (0.0/0.0)), is.nan(0.5 + (0.0/0.0)), is.finite(0.5 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.5 - (0.0/0.0)), is.nan(0.5 - (0.0/0.0)), is.finite(0.5 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.5 * (0.0/0.0)), is.nan(0.5 * (0.0/0.0)), is.finite(0.5 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.5 / (0.0/0.0)), is.nan(0.5 / (0.0/0.0)), is.finite(0.5 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(0.5 ^ (0.0/0.0)), is.nan(0.5 ^ (0.0/0.0)), is.finite(0.5 ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((0.5 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0.5 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(0.5 + Inf), is.nan(0.5 + Inf), is.finite(0.5 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 - Inf), is.nan(0.5 - Inf), is.finite(0.5 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 * Inf), is.nan(0.5 * Inf), is.finite(0.5 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 / Inf), is.nan(0.5 / Inf), is.finite(0.5 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ Inf), is.nan(0.5 ^ Inf), is.finite(0.5 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.5 + -Inf), is.nan(0.5 + -Inf), is.finite(0.5 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 - -Inf), is.nan(0.5 - -Inf), is.finite(0.5 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 * -Inf), is.nan(0.5 * -Inf), is.finite(0.5 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 / -Inf), is.nan(0.5 / -Inf), is.finite(0.5 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ -Inf), is.nan(0.5 ^ -Inf), is.finite(0.5 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((0.5 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.5 + -2.5), is.nan(0.5 + -2.5), is.finite(0.5 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - -2.5), is.nan(0.5 - -2.5), is.finite(0.5 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * -2.5), is.nan(0.5 * -2.5), is.finite(0.5 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / -2.5), is.nan(0.5 / -2.5), is.finite(0.5 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ -2.5), is.nan(0.5 ^ -2.5), is.finite(0.5 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.5 + -1.0), is.nan(0.5 + -1.0), is.finite(0.5 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - -1.0), is.nan(0.5 - -1.0), is.finite(0.5 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * -1.0), is.nan(0.5 * -1.0), is.finite(0.5 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / -1.0), is.nan(0.5 / -1.0), is.finite(0.5 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ -1.0), is.nan(0.5 ^ -1.0), is.finite(0.5 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.5 + 0.0), is.nan(0.5 + 0.0), is.finite(0.5 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - 0.0), is.nan(0.5 - 0.0), is.finite(0.5 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * 0.0), is.nan(0.5 * 0.0), is.finite(0.5 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / 0.0), is.nan(0.5 / 0.0), is.finite(0.5 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(0.5 ^ 0.0), is.nan(0.5 ^ 0.0), is.finite(0.5 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 <= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 > 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.5 + 0.5), is.nan(0.5 + 0.5), is.finite(0.5 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - 0.5), is.nan(0.5 - 0.5), is.finite(0.5 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * 0.5), is.nan(0.5 * 0.5), is.finite(0.5 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / 0.5), is.nan(0.5 / 0.5), is.finite(0.5 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ 0.5), is.nan(0.5 ^ 0.5), is.finite(0.5 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 != 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 < 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 <= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 > 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 >= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(0.5 + 1.0), is.nan(0.5 + 1.0), is.finite(0.5 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - 1.0), is.nan(0.5 - 1.0), is.finite(0.5 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * 1.0), is.nan(0.5 * 1.0), is.finite(0.5 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / 1.0), is.nan(0.5 / 1.0), is.finite(0.5 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ 1.0), is.nan(0.5 ^ 1.0), is.finite(0.5 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 >= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.5 + 2.0), is.nan(0.5 + 2.0), is.finite(0.5 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - 2.0), is.nan(0.5 - 2.0), is.finite(0.5 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * 2.0), is.nan(0.5 * 2.0), is.finite(0.5 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / 2.0), is.nan(0.5 / 2.0), is.finite(0.5 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ 2.0), is.nan(0.5 ^ 2.0), is.finite(0.5 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(0.5 + 10.0), is.nan(0.5 + 10.0), is.finite(0.5 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 - 10.0), is.nan(0.5 - 10.0), is.finite(0.5 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 * 10.0), is.nan(0.5 * 10.0), is.finite(0.5 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 / 10.0), is.nan(0.5 / 10.0), is.finite(0.5 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(0.5 ^ 10.0), is.nan(0.5 ^ 10.0), is.finite(0.5 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((0.5 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0.5 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0.5 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(1.0 + NA_real_), is.nan(1.0 + NA_real_), is.finite(1.0 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 - NA_real_), is.nan(1.0 - NA_real_), is.finite(1.0 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 * NA_real_), is.nan(1.0 * NA_real_), is.finite(1.0 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 / NA_real_), is.nan(1.0 / NA_real_), is.finite(1.0 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 ^ NA_real_), is.nan(1.0 ^ NA_real_), is.finite(1.0 ^ NA_real_))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(1.0 + (0.0/0.0)), is.nan(1.0 + (0.0/0.0)), is.finite(1.0 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(1.0 - (0.0/0.0)), is.nan(1.0 - (0.0/0.0)), is.finite(1.0 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(1.0 * (0.0/0.0)), is.nan(1.0 * (0.0/0.0)), is.finite(1.0 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(1.0 / (0.0/0.0)), is.nan(1.0 / (0.0/0.0)), is.finite(1.0 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(1.0 ^ (0.0/0.0)), is.nan(1.0 ^ (0.0/0.0)), is.finite(1.0 ^ (0.0/0.0)))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1.0 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(1.0 + Inf), is.nan(1.0 + Inf), is.finite(1.0 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 - Inf), is.nan(1.0 - Inf), is.finite(1.0 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 * Inf), is.nan(1.0 * Inf), is.finite(1.0 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 / Inf), is.nan(1.0 / Inf), is.finite(1.0 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ Inf), is.nan(1.0 ^ Inf), is.finite(1.0 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(1.0 + -Inf), is.nan(1.0 + -Inf), is.finite(1.0 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 - -Inf), is.nan(1.0 - -Inf), is.finite(1.0 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 * -Inf), is.nan(1.0 * -Inf), is.finite(1.0 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 / -Inf), is.nan(1.0 / -Inf), is.finite(1.0 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ -Inf), is.nan(1.0 ^ -Inf), is.finite(1.0 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + -2.5), is.nan(1.0 + -2.5), is.finite(1.0 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - -2.5), is.nan(1.0 - -2.5), is.finite(1.0 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * -2.5), is.nan(1.0 * -2.5), is.finite(1.0 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / -2.5), is.nan(1.0 / -2.5), is.finite(1.0 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ -2.5), is.nan(1.0 ^ -2.5), is.finite(1.0 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + -1.0), is.nan(1.0 + -1.0), is.finite(1.0 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - -1.0), is.nan(1.0 - -1.0), is.finite(1.0 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * -1.0), is.nan(1.0 * -1.0), is.finite(1.0 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / -1.0), is.nan(1.0 / -1.0), is.finite(1.0 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ -1.0), is.nan(1.0 ^ -1.0), is.finite(1.0 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + 0.0), is.nan(1.0 + 0.0), is.finite(1.0 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - 0.0), is.nan(1.0 - 0.0), is.finite(1.0 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * 0.0), is.nan(1.0 * 0.0), is.finite(1.0 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / 0.0), is.nan(1.0 / 0.0), is.finite(1.0 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(1.0 ^ 0.0), is.nan(1.0 ^ 0.0), is.finite(1.0 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 > 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + 0.5), is.nan(1.0 + 0.5), is.finite(1.0 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - 0.5), is.nan(1.0 - 0.5), is.finite(1.0 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * 0.5), is.nan(1.0 * 0.5), is.finite(1.0 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / 0.5), is.nan(1.0 / 0.5), is.finite(1.0 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ 0.5), is.nan(1.0 ^ 0.5), is.finite(1.0 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 > 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 >= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + 1.0), is.nan(1.0 + 1.0), is.finite(1.0 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - 1.0), is.nan(1.0 - 1.0), is.finite(1.0 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * 1.0), is.nan(1.0 * 1.0), is.finite(1.0 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / 1.0), is.nan(1.0 / 1.0), is.finite(1.0 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ 1.0), is.nan(1.0 ^ 1.0), is.finite(1.0 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 != 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 < 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 <= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 > 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 >= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(1.0 + 2.0), is.nan(1.0 + 2.0), is.finite(1.0 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - 2.0), is.nan(1.0 - 2.0), is.finite(1.0 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * 2.0), is.nan(1.0 * 2.0), is.finite(1.0 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / 2.0), is.nan(1.0 / 2.0), is.finite(1.0 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ 2.0), is.nan(1.0 ^ 2.0), is.finite(1.0 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 >= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(1.0 + 10.0), is.nan(1.0 + 10.0), is.finite(1.0 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 - 10.0), is.nan(1.0 - 10.0), is.finite(1.0 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 * 10.0), is.nan(1.0 * 10.0), is.finite(1.0 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 / 10.0), is.nan(1.0 / 10.0), is.finite(1.0 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(1.0 ^ 10.0), is.nan(1.0 ^ 10.0), is.finite(1.0 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((1.0 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1.0 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1.0 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(2.0 + NA_real_), is.nan(2.0 + NA_real_), is.finite(2.0 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 - NA_real_), is.nan(2.0 - NA_real_), is.finite(2.0 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 * NA_real_), is.nan(2.0 * NA_real_), is.finite(2.0 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 / NA_real_), is.nan(2.0 / NA_real_), is.finite(2.0 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 ^ NA_real_), is.nan(2.0 ^ NA_real_), is.finite(2.0 ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((2.0 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(2.0 + (0.0/0.0)), is.nan(2.0 + (0.0/0.0)), is.finite(2.0 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(2.0 - (0.0/0.0)), is.nan(2.0 - (0.0/0.0)), is.finite(2.0 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(2.0 * (0.0/0.0)), is.nan(2.0 * (0.0/0.0)), is.finite(2.0 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(2.0 / (0.0/0.0)), is.nan(2.0 / (0.0/0.0)), is.finite(2.0 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(2.0 ^ (0.0/0.0)), is.nan(2.0 ^ (0.0/0.0)), is.finite(2.0 ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((2.0 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2.0 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(2.0 + Inf), is.nan(2.0 + Inf), is.finite(2.0 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 - Inf), is.nan(2.0 - Inf), is.finite(2.0 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 * Inf), is.nan(2.0 * Inf), is.finite(2.0 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 / Inf), is.nan(2.0 / Inf), is.finite(2.0 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ Inf), is.nan(2.0 ^ Inf), is.finite(2.0 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((2.0 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(2.0 + -Inf), is.nan(2.0 + -Inf), is.finite(2.0 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 - -Inf), is.nan(2.0 - -Inf), is.finite(2.0 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 * -Inf), is.nan(2.0 * -Inf), is.finite(2.0 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 / -Inf), is.nan(2.0 / -Inf), is.finite(2.0 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ -Inf), is.nan(2.0 ^ -Inf), is.finite(2.0 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + -2.5), is.nan(2.0 + -2.5), is.finite(2.0 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - -2.5), is.nan(2.0 - -2.5), is.finite(2.0 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * -2.5), is.nan(2.0 * -2.5), is.finite(2.0 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / -2.5), is.nan(2.0 / -2.5), is.finite(2.0 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ -2.5), is.nan(2.0 ^ -2.5), is.finite(2.0 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + -1.0), is.nan(2.0 + -1.0), is.finite(2.0 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - -1.0), is.nan(2.0 - -1.0), is.finite(2.0 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * -1.0), is.nan(2.0 * -1.0), is.finite(2.0 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / -1.0), is.nan(2.0 / -1.0), is.finite(2.0 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ -1.0), is.nan(2.0 ^ -1.0), is.finite(2.0 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + 0.0), is.nan(2.0 + 0.0), is.finite(2.0 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - 0.0), is.nan(2.0 - 0.0), is.finite(2.0 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * 0.0), is.nan(2.0 * 0.0), is.finite(2.0 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / 0.0), is.nan(2.0 / 0.0), is.finite(2.0 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(2.0 ^ 0.0), is.nan(2.0 ^ 0.0), is.finite(2.0 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + 0.5), is.nan(2.0 + 0.5), is.finite(2.0 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - 0.5), is.nan(2.0 - 0.5), is.finite(2.0 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * 0.5), is.nan(2.0 * 0.5), is.finite(2.0 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / 0.5), is.nan(2.0 / 0.5), is.finite(2.0 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ 0.5), is.nan(2.0 ^ 0.5), is.finite(2.0 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + 1.0), is.nan(2.0 + 1.0), is.finite(2.0 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - 1.0), is.nan(2.0 - 1.0), is.finite(2.0 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * 1.0), is.nan(2.0 * 1.0), is.finite(2.0 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / 1.0), is.nan(2.0 / 1.0), is.finite(2.0 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ 1.0), is.nan(2.0 ^ 1.0), is.finite(2.0 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 > 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 >= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + 2.0), is.nan(2.0 + 2.0), is.finite(2.0 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - 2.0), is.nan(2.0 - 2.0), is.finite(2.0 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * 2.0), is.nan(2.0 * 2.0), is.finite(2.0 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / 2.0), is.nan(2.0 / 2.0), is.finite(2.0 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ 2.0), is.nan(2.0 ^ 2.0), is.finite(2.0 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 != 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 < 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 <= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 > 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 >= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(2.0 + 10.0), is.nan(2.0 + 10.0), is.finite(2.0 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 - 10.0), is.nan(2.0 - 10.0), is.finite(2.0 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 * 10.0), is.nan(2.0 * 10.0), is.finite(2.0 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 / 10.0), is.nan(2.0 / 10.0), is.finite(2.0 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(2.0 ^ 10.0), is.nan(2.0 ^ 10.0), is.finite(2.0 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((2.0 == 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 != 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 < 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((2.0 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2.0 >= 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(10.0 + NA_real_), is.nan(10.0 + NA_real_), is.finite(10.0 + NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 - NA_real_), is.nan(10.0 - NA_real_), is.finite(10.0 - NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 * NA_real_), is.nan(10.0 * NA_real_), is.finite(10.0 * NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 / NA_real_), is.nan(10.0 / NA_real_), is.finite(10.0 / NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 ^ NA_real_), is.nan(10.0 ^ NA_real_), is.finite(10.0 ^ NA_real_))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
print(suppressWarnings((10.0 == NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 != NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 < NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 <= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 > NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 >= NA_real_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(10.0 + (0.0/0.0)), is.nan(10.0 + (0.0/0.0)), is.finite(10.0 + (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(10.0 - (0.0/0.0)), is.nan(10.0 - (0.0/0.0)), is.finite(10.0 - (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(10.0 * (0.0/0.0)), is.nan(10.0 * (0.0/0.0)), is.finite(10.0 * (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(10.0 / (0.0/0.0)), is.nan(10.0 / (0.0/0.0)), is.finite(10.0 / (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings(c(is.na(10.0 ^ (0.0/0.0)), is.nan(10.0 ^ (0.0/0.0)), is.finite(10.0 ^ (0.0/0.0)))))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE
print(suppressWarnings((10.0 == (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 != (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 < (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 <= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 > (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings((10.0 >= (0.0/0.0))))
# CHECK-NEXT: [1] NA
print(suppressWarnings(c(is.na(10.0 + Inf), is.nan(10.0 + Inf), is.finite(10.0 + Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 - Inf), is.nan(10.0 - Inf), is.finite(10.0 - Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 * Inf), is.nan(10.0 * Inf), is.finite(10.0 * Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 / Inf), is.nan(10.0 / Inf), is.finite(10.0 / Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ Inf), is.nan(10.0 ^ Inf), is.finite(10.0 ^ Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings((10.0 == Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 <= Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 > Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 >= Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings(c(is.na(10.0 + -Inf), is.nan(10.0 + -Inf), is.finite(10.0 + -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 - -Inf), is.nan(10.0 - -Inf), is.finite(10.0 - -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 * -Inf), is.nan(10.0 * -Inf), is.finite(10.0 * -Inf))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 / -Inf), is.nan(10.0 / -Inf), is.finite(10.0 / -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ -Inf), is.nan(10.0 ^ -Inf), is.finite(10.0 ^ -Inf))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= -Inf)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= -Inf)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + -2.5), is.nan(10.0 + -2.5), is.finite(10.0 + -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - -2.5), is.nan(10.0 - -2.5), is.finite(10.0 - -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * -2.5), is.nan(10.0 * -2.5), is.finite(10.0 * -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / -2.5), is.nan(10.0 / -2.5), is.finite(10.0 / -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ -2.5), is.nan(10.0 ^ -2.5), is.finite(10.0 ^ -2.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= -2.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= -2.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + -1.0), is.nan(10.0 + -1.0), is.finite(10.0 + -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - -1.0), is.nan(10.0 - -1.0), is.finite(10.0 - -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * -1.0), is.nan(10.0 * -1.0), is.finite(10.0 * -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / -1.0), is.nan(10.0 / -1.0), is.finite(10.0 / -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ -1.0), is.nan(10.0 ^ -1.0), is.finite(10.0 ^ -1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= -1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= -1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + 0.0), is.nan(10.0 + 0.0), is.finite(10.0 + 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - 0.0), is.nan(10.0 - 0.0), is.finite(10.0 - 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * 0.0), is.nan(10.0 * 0.0), is.finite(10.0 * 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / 0.0), is.nan(10.0 / 0.0), is.finite(10.0 / 0.0))))
# CHECK-NEXT: [1] FALSE FALSE FALSE
print(suppressWarnings(c(is.na(10.0 ^ 0.0), is.nan(10.0 ^ 0.0), is.finite(10.0 ^ 0.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= 0.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= 0.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + 0.5), is.nan(10.0 + 0.5), is.finite(10.0 + 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - 0.5), is.nan(10.0 - 0.5), is.finite(10.0 - 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * 0.5), is.nan(10.0 * 0.5), is.finite(10.0 * 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / 0.5), is.nan(10.0 / 0.5), is.finite(10.0 / 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ 0.5), is.nan(10.0 ^ 0.5), is.finite(10.0 ^ 0.5))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= 0.5)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= 0.5)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + 1.0), is.nan(10.0 + 1.0), is.finite(10.0 + 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - 1.0), is.nan(10.0 - 1.0), is.finite(10.0 - 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * 1.0), is.nan(10.0 * 1.0), is.finite(10.0 * 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / 1.0), is.nan(10.0 / 1.0), is.finite(10.0 / 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ 1.0), is.nan(10.0 ^ 1.0), is.finite(10.0 ^ 1.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= 1.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= 1.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + 2.0), is.nan(10.0 + 2.0), is.finite(10.0 + 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - 2.0), is.nan(10.0 - 2.0), is.finite(10.0 - 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * 2.0), is.nan(10.0 * 2.0), is.finite(10.0 * 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / 2.0), is.nan(10.0 / 2.0), is.finite(10.0 / 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ 2.0), is.nan(10.0 ^ 2.0), is.finite(10.0 ^ 2.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 != 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 < 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= 2.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 > 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 >= 2.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c(is.na(10.0 + 10.0), is.nan(10.0 + 10.0), is.finite(10.0 + 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 - 10.0), is.nan(10.0 - 10.0), is.finite(10.0 - 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 * 10.0), is.nan(10.0 * 10.0), is.finite(10.0 * 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 / 10.0), is.nan(10.0 / 10.0), is.finite(10.0 / 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings(c(is.na(10.0 ^ 10.0), is.nan(10.0 ^ 10.0), is.finite(10.0 ^ 10.0))))
# CHECK-NEXT: [1] FALSE FALSE  TRUE
print(suppressWarnings((10.0 == 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 != 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 < 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 <= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((10.0 > 10.0)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((10.0 >= 10.0)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((NA_integer_ + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ + 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ - 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %/% 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ %% 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((NA_integer_ == 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L + -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L - -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% -2147483647L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((-2147483647L %% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L == -2147483647L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-2147483647L + -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L - -7L)))
# CHECK-NEXT: [1] -2147483640
print(suppressWarnings((-2147483647L * -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% -7L)))
# CHECK-NEXT: [1] 306783378
print(suppressWarnings((-2147483647L %% -7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-2147483647L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L - -1L)))
# CHECK-NEXT: [1] -2147483646
print(suppressWarnings((-2147483647L * -1L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((-2147483647L %/% -1L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((-2147483647L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + 0L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((-2147483647L - 0L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((-2147483647L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + 1L)))
# CHECK-NEXT: [1] -2147483646
print(suppressWarnings((-2147483647L - 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L * 1L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((-2147483647L %/% 1L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((-2147483647L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + 7L)))
# CHECK-NEXT: [1] -2147483640
print(suppressWarnings((-2147483647L - 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L * 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% 7L)))
# CHECK-NEXT: [1] -306783379
print(suppressWarnings((-2147483647L %% 7L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((-2147483647L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + 46340L)))
# CHECK-NEXT: [1] -2147437307
print(suppressWarnings((-2147483647L - 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L * 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% 46340L)))
# CHECK-NEXT: [1] -46342
print(suppressWarnings((-2147483647L %% 46340L)))
# CHECK-NEXT: [1] 4633
print(suppressWarnings((-2147483647L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-2147483647L + 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L - 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-2147483647L %/% 2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-2147483647L %% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-2147483647L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L + -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L - -2147483647L)))
# CHECK-NEXT: [1] 2147483640
print(suppressWarnings((-7L * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L %/% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L %% -2147483647L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-7L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + -7L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings((-7L - -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L * -7L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings((-7L %/% -7L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((-7L %% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L == -7L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-7L + -1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings((-7L - -1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((-7L * -1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((-7L %/% -1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((-7L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + 0L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-7L - 0L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-7L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + 1L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((-7L - 1L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings((-7L * 1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-7L %/% 1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-7L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L - 7L)))
# CHECK-NEXT: [1] -14
print(suppressWarnings((-7L * 7L)))
# CHECK-NEXT: [1] -49
print(suppressWarnings((-7L %/% 7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-7L %% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-7L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + 46340L)))
# CHECK-NEXT: [1] 46333
print(suppressWarnings((-7L - 46340L)))
# CHECK-NEXT: [1] -46347
print(suppressWarnings((-7L * 46340L)))
# CHECK-NEXT: [1] -324380
print(suppressWarnings((-7L %/% 46340L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-7L %% 46340L)))
# CHECK-NEXT: [1] 46333
print(suppressWarnings((-7L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-7L + 2147483647L)))
# CHECK-NEXT: [1] 2147483640
print(suppressWarnings((-7L - 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-7L %/% 2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-7L %% 2147483647L)))
# CHECK-NEXT: [1] 2147483640
print(suppressWarnings((-7L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L + -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L - -2147483647L)))
# CHECK-NEXT: [1] 2147483646
print(suppressWarnings((-1L * -2147483647L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((-1L %/% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L %% -2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + -7L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings((-1L - -7L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((-1L * -7L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((-1L %/% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L %% -7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + -1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings((-1L - -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L * -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((-1L %/% -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((-1L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L == -1L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((-1L + 0L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L - 0L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L - 1L)))
# CHECK-NEXT: [1] -2
print(suppressWarnings((-1L * 1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L %/% 1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((-1L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + 7L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((-1L - 7L)))
# CHECK-NEXT: [1] -8
print(suppressWarnings((-1L * 7L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((-1L %/% 7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L %% 7L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((-1L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + 46340L)))
# CHECK-NEXT: [1] 46339
print(suppressWarnings((-1L - 46340L)))
# CHECK-NEXT: [1] -46341
print(suppressWarnings((-1L * 46340L)))
# CHECK-NEXT: [1] -46340
print(suppressWarnings((-1L %/% 46340L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L %% 46340L)))
# CHECK-NEXT: [1] 46339
print(suppressWarnings((-1L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((-1L + 2147483647L)))
# CHECK-NEXT: [1] 2147483646
print(suppressWarnings((-1L - 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((-1L * 2147483647L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((-1L %/% 2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((-1L %% 2147483647L)))
# CHECK-NEXT: [1] 2147483646
print(suppressWarnings((-1L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L + -2147483647L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((0L - -2147483647L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((0L * -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + -7L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((0L - -7L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((0L * -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((0L - -1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((0L * -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L - 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((0L == 0L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((0L + 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((0L - 1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((0L * 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + 7L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((0L - 7L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((0L * 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + 46340L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((0L - 46340L)))
# CHECK-NEXT: [1] -46340
print(suppressWarnings((0L * 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((0L + 2147483647L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((0L - 2147483647L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((0L * 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %/% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L %% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((0L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L + -2147483647L)))
# CHECK-NEXT: [1] -2147483646
print(suppressWarnings((1L - -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L * -2147483647L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((1L %/% -2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((1L %% -2147483647L)))
# CHECK-NEXT: [1] -2147483646
print(suppressWarnings((1L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + -7L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((1L - -7L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings((1L * -7L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((1L %/% -7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((1L %% -7L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((1L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L - -1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings((1L * -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((1L %/% -1L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((1L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + 0L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L - 0L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + 1L)))
# CHECK-NEXT: [1] 2
print(suppressWarnings((1L - 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L * 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L %/% 1L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L == 1L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((1L + 7L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings((1L - 7L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((1L * 7L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((1L %/% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L %% 7L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + 46340L)))
# CHECK-NEXT: [1] 46341
print(suppressWarnings((1L - 46340L)))
# CHECK-NEXT: [1] -46339
print(suppressWarnings((1L * 46340L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((1L %/% 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L %% 46340L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((1L + 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((1L - 2147483647L)))
# CHECK-NEXT: [1] -2147483646
print(suppressWarnings((1L * 2147483647L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((1L %/% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((1L %% 2147483647L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((1L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L + -2147483647L)))
# CHECK-NEXT: [1] -2147483640
print(suppressWarnings((7L - -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L %/% -2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((7L %% -2147483647L)))
# CHECK-NEXT: [1] -2147483640
print(suppressWarnings((7L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L - -7L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings((7L * -7L)))
# CHECK-NEXT: [1] -49
print(suppressWarnings((7L %/% -7L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((7L %% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + -1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((7L - -1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings((7L * -1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((7L %/% -1L)))
# CHECK-NEXT: [1] -7
print(suppressWarnings((7L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + 0L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L - 0L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + 1L)))
# CHECK-NEXT: [1] 8
print(suppressWarnings((7L - 1L)))
# CHECK-NEXT: [1] 6
print(suppressWarnings((7L * 1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L %/% 1L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + 7L)))
# CHECK-NEXT: [1] 14
print(suppressWarnings((7L - 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L * 7L)))
# CHECK-NEXT: [1] 49
print(suppressWarnings((7L %/% 7L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((7L %% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L == 7L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((7L + 46340L)))
# CHECK-NEXT: [1] 46347
print(suppressWarnings((7L - 46340L)))
# CHECK-NEXT: [1] -46333
print(suppressWarnings((7L * 46340L)))
# CHECK-NEXT: [1] 324380
print(suppressWarnings((7L %/% 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L %% 46340L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((7L + 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L - 2147483647L)))
# CHECK-NEXT: [1] -2147483640
print(suppressWarnings((7L * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((7L %/% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((7L %% 2147483647L)))
# CHECK-NEXT: [1] 7
print(suppressWarnings((7L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L + -2147483647L)))
# CHECK-NEXT: [1] -2147437307
print(suppressWarnings((46340L - -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L %/% -2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((46340L %% -2147483647L)))
# CHECK-NEXT: [1] -2147437307
print(suppressWarnings((46340L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + -7L)))
# CHECK-NEXT: [1] 46333
print(suppressWarnings((46340L - -7L)))
# CHECK-NEXT: [1] 46347
print(suppressWarnings((46340L * -7L)))
# CHECK-NEXT: [1] -324380
print(suppressWarnings((46340L %/% -7L)))
# CHECK-NEXT: [1] -6620
print(suppressWarnings((46340L %% -7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + -1L)))
# CHECK-NEXT: [1] 46339
print(suppressWarnings((46340L - -1L)))
# CHECK-NEXT: [1] 46341
print(suppressWarnings((46340L * -1L)))
# CHECK-NEXT: [1] -46340
print(suppressWarnings((46340L %/% -1L)))
# CHECK-NEXT: [1] -46340
print(suppressWarnings((46340L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + 0L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((46340L - 0L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((46340L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + 1L)))
# CHECK-NEXT: [1] 46341
print(suppressWarnings((46340L - 1L)))
# CHECK-NEXT: [1] 46339
print(suppressWarnings((46340L * 1L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((46340L %/% 1L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((46340L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + 7L)))
# CHECK-NEXT: [1] 46347
print(suppressWarnings((46340L - 7L)))
# CHECK-NEXT: [1] 46333
print(suppressWarnings((46340L * 7L)))
# CHECK-NEXT: [1] 324380
print(suppressWarnings((46340L %/% 7L)))
# CHECK-NEXT: [1] 6620
print(suppressWarnings((46340L %% 7L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((46340L + 46340L)))
# CHECK-NEXT: [1] 92680
print(suppressWarnings((46340L - 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L * 46340L)))
# CHECK-NEXT: [1] 2147395600
print(suppressWarnings((46340L %/% 46340L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((46340L %% 46340L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L == 46340L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings((46340L + 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L - 2147483647L)))
# CHECK-NEXT: [1] -2147437307
print(suppressWarnings((46340L * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((46340L %/% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((46340L %% 2147483647L)))
# CHECK-NEXT: [1] 46340
print(suppressWarnings((46340L == 2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L - NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L * NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %% NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L == NA_integer_)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L + -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L - -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L * -2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% -2147483647L)))
# CHECK-NEXT: [1] -1
print(suppressWarnings((2147483647L %% -2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L == -2147483647L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + -7L)))
# CHECK-NEXT: [1] 2147483640
print(suppressWarnings((2147483647L - -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L * -7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% -7L)))
# CHECK-NEXT: [1] -306783379
print(suppressWarnings((2147483647L %% -7L)))
# CHECK-NEXT: [1] -6
print(suppressWarnings((2147483647L == -7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + -1L)))
# CHECK-NEXT: [1] 2147483646
print(suppressWarnings((2147483647L - -1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L * -1L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((2147483647L %/% -1L)))
# CHECK-NEXT: [1] -2147483647
print(suppressWarnings((2147483647L %% -1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L == -1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + 0L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((2147483647L - 0L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((2147483647L * 0L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L %/% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %% 0L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L == 0L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + 1L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L - 1L)))
# CHECK-NEXT: [1] 2147483646
print(suppressWarnings((2147483647L * 1L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((2147483647L %/% 1L)))
# CHECK-NEXT: [1] 2147483647
print(suppressWarnings((2147483647L %% 1L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L == 1L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L - 7L)))
# CHECK-NEXT: [1] 2147483640
print(suppressWarnings((2147483647L * 7L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% 7L)))
# CHECK-NEXT: [1] 306783378
print(suppressWarnings((2147483647L %% 7L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((2147483647L == 7L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L - 46340L)))
# CHECK-NEXT: [1] 2147437307
print(suppressWarnings((2147483647L * 46340L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% 46340L)))
# CHECK-NEXT: [1] 46341
print(suppressWarnings((2147483647L %% 46340L)))
# CHECK-NEXT: [1] 41707
print(suppressWarnings((2147483647L == 46340L)))
# CHECK-NEXT: [1] FALSE
print(suppressWarnings((2147483647L + 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L - 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L * 2147483647L)))
# CHECK-NEXT: [1] NA
print(suppressWarnings((2147483647L %/% 2147483647L)))
# CHECK-NEXT: [1] 1
print(suppressWarnings((2147483647L %% 2147483647L)))
# CHECK-NEXT: [1] 0
print(suppressWarnings((2147483647L == 2147483647L)))
# CHECK-NEXT: [1] TRUE
print(suppressWarnings(c((FALSE & FALSE) | FALSE, xor(FALSE, FALSE & FALSE))))
# CHECK-NEXT: [1] FALSE FALSE
print(suppressWarnings(c((FALSE & FALSE) | TRUE, xor(FALSE, FALSE & TRUE))))
# CHECK-NEXT: [1]  TRUE FALSE
print(suppressWarnings(c((FALSE & FALSE) | NA, xor(FALSE, FALSE & NA))))
# CHECK-NEXT: [1]    NA FALSE
print(suppressWarnings(c((FALSE & TRUE) | FALSE, xor(FALSE, TRUE & FALSE))))
# CHECK-NEXT: [1] FALSE FALSE
print(suppressWarnings(c((FALSE & TRUE) | TRUE, xor(FALSE, TRUE & TRUE))))
# CHECK-NEXT: [1] TRUE TRUE
print(suppressWarnings(c((FALSE & TRUE) | NA, xor(FALSE, TRUE & NA))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((FALSE & NA) | FALSE, xor(FALSE, NA & FALSE))))
# CHECK-NEXT: [1] FALSE FALSE
print(suppressWarnings(c((FALSE & NA) | TRUE, xor(FALSE, NA & TRUE))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((FALSE & NA) | NA, xor(FALSE, NA & NA))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((TRUE & FALSE) | FALSE, xor(TRUE, FALSE & FALSE))))
# CHECK-NEXT: [1] FALSE  TRUE
print(suppressWarnings(c((TRUE & FALSE) | TRUE, xor(TRUE, FALSE & TRUE))))
# CHECK-NEXT: [1] TRUE TRUE
print(suppressWarnings(c((TRUE & FALSE) | NA, xor(TRUE, FALSE & NA))))
# CHECK-NEXT: [1]   NA TRUE
print(suppressWarnings(c((TRUE & TRUE) | FALSE, xor(TRUE, TRUE & FALSE))))
# CHECK-NEXT: [1] TRUE TRUE
print(suppressWarnings(c((TRUE & TRUE) | TRUE, xor(TRUE, TRUE & TRUE))))
# CHECK-NEXT: [1]  TRUE FALSE
print(suppressWarnings(c((TRUE & TRUE) | NA, xor(TRUE, TRUE & NA))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((TRUE & NA) | FALSE, xor(TRUE, NA & FALSE))))
# CHECK-NEXT: [1]   NA TRUE
print(suppressWarnings(c((TRUE & NA) | TRUE, xor(TRUE, NA & TRUE))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((TRUE & NA) | NA, xor(TRUE, NA & NA))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((NA & FALSE) | FALSE, xor(NA, FALSE & FALSE))))
# CHECK-NEXT: [1] FALSE    NA
print(suppressWarnings(c((NA & FALSE) | TRUE, xor(NA, FALSE & TRUE))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((NA & FALSE) | NA, xor(NA, FALSE & NA))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((NA & TRUE) | FALSE, xor(NA, TRUE & FALSE))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((NA & TRUE) | TRUE, xor(NA, TRUE & TRUE))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((NA & TRUE) | NA, xor(NA, TRUE & NA))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((NA & NA) | FALSE, xor(NA, NA & FALSE))))
# CHECK-NEXT: [1] NA NA
print(suppressWarnings(c((NA & NA) | TRUE, xor(NA, NA & TRUE))))
# CHECK-NEXT: [1] TRUE   NA
print(suppressWarnings(c((NA & NA) | NA, xor(NA, NA & NA))))
# CHECK-NEXT: [1] NA NA
