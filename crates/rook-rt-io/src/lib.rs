// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R runtime I/O, compression, tabular `CSV`/`TSV`, and `RDS`/`RData` codecs (`rook-rt-io`).
//!
//! Provides:
//! - [`compression`]: Pure-Rust `RFC 1950`/`1951`/`1952` (`zlib`, `DEFLATE`, `gzip`), `bzip2`/`xz`, and `PKZIP`.
//! - [`csv_table`]: `RFC-4180` and R delimited tabular (`CSV`/`TSV`/whitespace) parser, inference, and writer.
//! - [`io_ports`]: Hexagonal `VfsPort`, `EnvVarPort`, `IoClockPort`, `SocketPort`, `ProcessSpawnPort`, and connections.
//! - [`rds`]: Clean-room `RDS` Format Version 2/3 (`XDR`, Binary, `ASCII`) and `RData` serializer & deserializer.

/// Pure-Rust `RFC 1950`/`1951`/`1952` (`zlib`, `DEFLATE`, `gzip`), `bzip2`/`xz`, and `PKZIP` codecs.
///
pub mod compression;

/// `RFC-4180` and R delimited tabular (`CSV`/`TSV`/whitespace) parser, type-inference engine, and writer.
///
pub mod csv_table;

/// Hexagonal `VfsPort`, `EnvVarPort`, `IoClockPort`, `SocketPort`, `ProcessSpawnPort`, and `ConnectionTable`.
///
pub mod io_ports;

/// Clean-room `RDS` Format Version 2/3 (`XDR`, Binary, `ASCII`) and `RData` serializer & deserializer.
///
pub mod rds;

pub use compression::{
    CompressionKind, adler32_sum, auto_decompress, compress_bytes, crc32_ieee, decompress_bytes,
    deflate_compress, deflate_store_uncompressed, gzip_compress, gzip_decompress,
    inflate_decompress, zip_build_single_entry, zip_extract_entry, zlib_compress, zlib_decompress,
};
pub use csv_table::{
    ColClassSpec, CsvParseOptions, CsvWriteOptions, DelimSep, FieldEscapeMode, JaggedRowPolicy,
    ParsedField, ParsedTable, ParsedTableColumn, count_fields_in_text, format_delimited_cell,
    parse_delimited_table, scan_tokens_from_text, tokenize_delimited_records, try_parse_r_double,
    try_parse_r_integer, try_parse_r_logical, unescape_c_field,
};
pub use io_ports::{
    ConnDirection, ConnOpenMode, ConnSlotState, ConnWriteDisposition, ConnectionBackend,
    ConnectionRecord, ConnectionSubclass, ConnectionSummary, ConnectionTable, EnvVarPort,
    HostIoBundle, HostServerId, HostSocketId, HostSysInfo, InMemoryClockAdapter,
    InMemoryEnvAdapter, InMemoryHostAdapter, InMemoryProcessAdapter, InMemorySocketAdapter,
    InMemoryVfsAdapter, IoClockPort, OsClockAdapter, OsEnvAdapter, OsHostAdapter, OsProcessAdapter,
    OsSocketAdapter, OsVfsAdapter, ProcessSpawnPort, ProcessSpawnRequest, ProcessSpawnResult,
    SeekOrigin, SocketPort, VfsEntryMeta, VfsPort, build_shell_command_request,
    build_shell_command_request_for_os, expand_and_resolve_path, normalize_lexical_path,
    resolve_home_dir_with_fallback, validate_sleep_duration,
};
pub use rds::{
    RDS_WIRE_NA_REAL_BITS, RDS_WRITER_VERSION_R46, RDataContents, RdsAttrs, RdsDocument, RdsEnvDef,
    RdsEnvRef, RdsFormal, RdsFormatVersion, RdsValue, RdsWireFormat, decode_rdata, decode_rds,
    encode_rdata, encode_rds,
};
