# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 17: Proleptic Gregorian Date, POSIXct, POSIXlt, difftime, Leap Centuries, and seq.Date.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. Civil calendar edge cases: pre-1970, epoch 0, 1900/2100 non-leap vs 2000 leap centuries, post-2038
d_pre <- as.Date("1969-12-31")
d_epoch <- as.Date("1970-01-01")
d_1900 <- as.integer(as.Date("1900-03-01") - as.Date("1900-02-28"))
d_2000 <- as.integer(as.Date("2000-03-01") - as.Date("2000-02-28"))
d_2100 <- as.integer(as.Date("2100-03-01") - as.Date("2100-02-28"))
d_2050 <- as.Date("2050-07-15")
print(
  as.integer(d_pre) == -1L &&
    as.integer(d_epoch) == 0L &&
    d_1900 == 1L &&
    d_2000 == 2L &&
    d_2100 == 1L &&
    identical(format(d_2050, "%Y-%m-%d"), "2050-07-15")
)
# CHECK: [1] TRUE

# 2. `POSIXct`, `POSIXlt`, `strftime`/`strptime`, `difftime`, and `seq.Date`
ct <- as.POSIXct("2026-03-15 12:30:45", tz = "UTC")
lt <- as.POSIXlt(ct, tz = "UTC")
parsed_lt <- strptime("2026-03-15 14:30:45", "%Y-%m-%d %H:%M:%S", tz = "UTC")
dt_hours <- difftime(as.POSIXct(parsed_lt), ct, units = "hours")
monthly <- seq(as.Date("2024-01-31"), by = "1 month", length.out = 3L)
print(
  lt$year + 1900L == 2026L &&
    lt$mon + 1L == 3L &&
    lt$mday == 15L &&
    as.double(dt_hours) == 2.0 &&
    length(monthly) == 3L &&
    inherits(monthly, "Date")
)
# CHECK-NEXT: [1] TRUE
