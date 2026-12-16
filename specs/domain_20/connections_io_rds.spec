# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Connections, Delimited/Binary I/O, and RDS v3 Serialization.

id = DOM20-IO-001
domain = 20
title = Connections, read.csv/write.csv, readBin/writeBin NA_real_ payload 1954, source(), and RDS v3 round-trip
contract = Connection handles support file, textConnection, rawConnection, and gzfile streams; readBin/writeBin preserve IEEE-754 NA_real_ payload 1954 across endians; and serialize/unserialize preserve closures, environments, S4 instances, and AltRep vectors in RDS v3 format.

case = raw_bin_na_1954 | { b <- writeBin(c(1.5, NA_real_), raw(), endian = "big"); r <- readBin(b, "double", n = 2L, endian = "big"); r[1L] == 1.5 && is.na(r[2L]) && !is.nan(r[2L]) } => [1] TRUE
case = rds_v3_closure_roundtrip | { f <- local({ k <- 5L; function(x) x + k }); g <- unserialize(serialize(f, NULL)); g(37L) } => [1] 42
case = text_connection_lines | { tc <- textConnection("alpha\nbeta"); on.exit(close(tc)); identical(readLines(tc), c("alpha", "beta")) } => [1] TRUE
