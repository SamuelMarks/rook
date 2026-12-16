# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Proleptic Gregorian Date, POSIXct, POSIXlt, and difftime.

id = DOM17-TIME-001
domain = 17
title = Date, POSIXct, POSIXlt, difftime, leap-year/century rules, strftime/strptime, and seq.Date
contract = Proleptic Gregorian civil dates handle 1970-01-01 epoch day 0, 400-year leap centuries (2000 leap, 1900/2100 non-leap), pre-1970 negative offsets, and post-2038 64-bit timestamps across Date, POSIXct, POSIXlt, and difftime arithmetic.

case = epoch_origin_zero | as.integer(as.Date("1970-01-01")) => [1] 0
case = leap_century_days | as.integer(as.Date("2000-03-01") - as.Date("2000-02-28")) => [1] 2
case = non_leap_century_days | as.integer(as.Date("2100-03-01") - as.Date("2100-02-28")) => [1] 1
case = post_2038_date_roundtrip | format(as.Date("2045-11-23"), "%Y-%m-%d") => [1] "2045-11-23"
