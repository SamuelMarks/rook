// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain test suite registry for `rook-rt-text`.

/// Character encoding, `iconv` transcoding, locale state, and `UCA` collation tests.
///
mod encoding_collation_tests;
/// LSD radix sorting/ordering, dense integer LUTs, and open-addressed hash-table tests.
///
mod radix_hash_tests;
/// Multi-engine (`fixed`, `POSIX-ERE`, `PCRE`) regex, backtracking NFA, and LRU cache tests.
///
mod regex_engine_tests;
/// Base R primitives (`typeof`, `c`, `list`, `unlist`, attributes, `paste`, `sprintf`, `dput`).
///
mod rt_oop_primitives;
/// Display-width, `chartr`, `strwrap`, `abbreviate`, Myers edit distance, and `sprintf` tests.
///
mod string_ops_tests;
