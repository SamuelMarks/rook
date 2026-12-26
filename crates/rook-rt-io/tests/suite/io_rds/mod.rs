// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Partitioned `rook-rt-io` tests for compression, I/O ports, connections, `CSV`, and `RDS`/`RData`.

/// Pure-Rust `DEFLATE`/`INFLATE`, `gzip`, `zlib`, `bzip2`/`xz`, and `PKZIP` codec tests.
///
mod compression_tests;

/// `RFC-4180` and R delimited `CSV`/`TSV` tokenization, type-inference, and cell writer tests.
///
mod csv_table_tests;

/// `InMemoryHostAdapter`, freestanding `WASM` `E0908` guards, and generational `ConnectionTable` tests.
///
mod in_memory_ports_tests;

/// `OsHostAdapter` filesystem/socket/process and `ConnectionTable` backend hydration/flush tests.
///
mod os_host_ports_tests;

/// Clean-room `RDS` Format Version 2/3 (`XDR`, Binary, `ASCII`) and `RData` graph codec tests.
///
mod rds_v2_v3_tests;
