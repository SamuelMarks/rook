// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit tests for Phase 6 `rook-rt` modules (`compression`, `io_ports`, `csv_table`, `rds`).
//!
//! Exercises every function, line, region, and branch across pure-Rust `DEFLATE`/`INFLATE`, `gzip`,
//! `zlib`, `bzip2`/`xz`, `PKZIP`, hexagonal `InMemoryHostAdapter` & `OsHostAdapter`, generational
//! `ConnectionTable`, `CSV`/`TSV` tokenization & type inference, and `RDS` v2/v3 + `RData` codecs.
#![allow(clippy::too_many_lines)]

use core::num::NonZeroU32;
use rook_core::{ConnectionId, EncodingTag, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    ColClassSpec, CompactSeqDesc, CompressionKind, ConnDirection, ConnOpenMode,
    ConnWriteDisposition, ConnectionBackend, ConnectionSubclass, ConnectionTable, CsvParseOptions,
    CsvWriteOptions, DelimSep, EnvVarPort, FieldEscapeMode, HostIoBundle, HostServerId,
    InMemoryClockAdapter, InMemoryEnvAdapter, InMemoryHostAdapter, InMemoryVfsAdapter, IoClockPort,
    JaggedRowPolicy, OsHostAdapter, ParsedTableColumn, ProcessSpawnPort, ProcessSpawnRequest,
    ProcessSpawnResult, RDS_WIRE_NA_REAL_BITS, RdsAttrs, RdsDocument, RdsEnvDef, RdsEnvRef,
    RdsFormal, RdsFormatVersion, RdsValue, RdsWireFormat, RefCountWord, SeekOrigin, SocketPort,
    VfsPort, adler32_sum, auto_decompress, build_shell_command_request,
    build_shell_command_request_for_os, compress_bytes, count_fields_in_text, crc32_ieee,
    decode_rdata, decode_rds, decompress_bytes, deflate_compress, deflate_store_uncompressed,
    encode_rdata, encode_rds, expand_and_resolve_path, format_delimited_cell, gzip_compress,
    gzip_decompress, inflate_decompress, normalize_lexical_path, parse_delimited_table,
    resolve_home_dir_with_fallback, scan_tokens_from_text, tokenize_delimited_records,
    try_parse_r_double, try_parse_r_integer, try_parse_r_logical, unescape_c_field,
    validate_sleep_duration, zip_build_single_entry, zip_extract_entry, zlib_compress,
    zlib_decompress,
};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;

/// Helper appending LSB-first bits into a test buffer for crafting synthetic dynamic-Huffman `DEFLATE` streams.
struct TestBitPacker {
    /// Output bytes.
    bytes: Vec<u8>,
    /// Bit accumulator.
    acc: u64,
    /// Valid bit count.
    bits: u8,
}

impl TestBitPacker {
    /// Creates an empty [`TestBitPacker`].
    ///
    /// # Returns
    /// Fresh [`TestBitPacker`].
    const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            acc: 0,
            bits: 0,
        }
    }

    /// Appends `count` LSB-first bits from `val`.
    ///
    /// # Arguments
    /// * `val` - Integer bit pattern.
    /// * `count` - Number of bits.
    fn push_lsb(&mut self, val: u32, count: u8) {
        self.acc |= u64::from(val) << self.bits;
        self.bits = self.bits.saturating_add(count);
        while self.bits >= 8 {
            let b = u8::try_from(self.acc & 0xFF).unwrap_or(0);
            self.bytes.push(b);
            self.acc >>= 8;
            self.bits = self.bits.saturating_sub(8);
        }
    }

    /// Flushes remaining partial byte and returns the buffer.
    ///
    /// # Returns
    /// Packed byte vector.
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let b = u8::try_from(self.acc & 0xFF).unwrap_or(0);
            self.bytes.push(b);
        }
        self.bytes
    }
}

/// Tests `DEFLATE`, `INFLATE` (stored, fixed, dynamic, and corrupt blocks), `gzip`, `zlib`,
/// framed `bzip2`/`xz`, `auto_decompress`, and `PKZIP` archive creation & extraction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected codec assertion errors.
#[test]
fn compression_codecs_deflate_gzip_zlib_bzip2_xz_and_pkzip_cover_all_branches() -> RookResult<()> {
    ensure(
        CompressionKind::from_r_type("none", false)? == CompressionKind::None
            && CompressionKind::from_r_type("gzip", false)? == CompressionKind::Gzip
            && CompressionKind::from_r_type("gzip", true)? == CompressionKind::Zlib
            && CompressionKind::from_r_type("zlib", false)? == CompressionKind::Zlib
            && CompressionKind::from_r_type("bzip2", true)? == CompressionKind::Bzip2
            && CompressionKind::from_r_type("xz", true)? == CompressionKind::Xz
            && CompressionKind::from_r_type("lz4", false).is_err(),
        "CompressionKind::from_r_type mismatch",
    )?;

    ensure(
        crc32_ieee(b"123456789") == 0xCBF4_3926 && adler32_sum(b"Wikipedia") == 0x11E6_0398,
        "CRC-32 / Adler-32 reference vectors failed",
    )?;

    // Exercise LZ77 matches across short, medium, and maximum 258-byte runs + high bytes >= 144.
    let mut payload = Vec::with_capacity(70_000);
    for i in 0..300_u16 {
        payload.push(u8::try_from(i & 0xFF).unwrap_or(0));
    }
    payload.extend_from_slice(&[b'A'; 600]);
    payload.extend_from_slice(&[0xFE; 40]);
    for k in 0..66_000_usize {
        payload.push(u8::try_from(k.checked_rem(251).unwrap_or(0)).unwrap_or(0));
    }

    let deflated = deflate_compress(&payload);
    let (inflated, _) = inflate_decompress(&deflated)?;
    ensure(
        inflated == payload,
        "DEFLATE/INFLATE fixed-Huffman round-trip failed",
    )?;

    // Exercise LZ77 hash chain exceeding 24 collision steps and window distance > 32,768 bytes.
    let mut chain_buf = Vec::with_capacity(34_000);
    chain_buf.extend_from_slice(b"XYZ0");
    chain_buf.resize(33_010, b'Q');
    chain_buf.extend_from_slice(b"XYZ1");
    for idx in 0..30_u8 {
        chain_buf.extend_from_slice(&[b'A', b'B', b'C', b'0'.saturating_add(idx)]);
    }
    let chain_def = deflate_compress(&chain_buf);
    ensure(
        inflate_decompress(&chain_def)?.0 == chain_buf,
        "LZ77 hash-chain depth and >32KiB window check failed",
    )?;

    // Stored (`BTYPE=00`) empty and multi-block (> 65535 bytes) streams.
    let stored_empty = deflate_store_uncompressed(&[]);
    ensure(
        inflate_decompress(&stored_empty)?.0.is_empty(),
        "empty stored block failed",
    )?;
    let stored_multi = deflate_store_uncompressed(&payload);
    ensure(
        inflate_decompress(&stored_multi)?.0 == payload,
        "multi-block stored DEFLATE failed",
    )?;

    // Craft a valid dynamic-Huffman (`BTYPE=10`) stream exercising code-length symbols 0..15, 16, 17, 18.
    let mut bp = TestBitPacker::new();
    bp.push_lsb(1, 1); // BFINAL = 1
    bp.push_lsb(2, 2); // BTYPE = 10 (dynamic)
    bp.push_lsb(0, 5); // HLIT = 257 (0..=256)
    bp.push_lsb(0, 5); // HDIST = 1
    bp.push_lsb(15, 4); // HCLEN = 19 (all 19 code-length slots)
    // CODE_LEN_ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15].
    // Assign length 2 to symbols {16, 17, 18, 1}: canonical codes 00->1, 01->16, 10->17, 11->18.
    let cl_order = [
        16_usize, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    for sym in cl_order {
        let len = u32::from(matches!(sym, 1 | 16 | 17 | 18)).saturating_mul(2);
        bp.push_lsb(len, 3);
    }
    // Emit literal 'A' (65) with len=1, EOB (256) with len=1, dist 0 with len=1:
    // First 65 zeros: 18 (11 + 54 = 65 -> extra 54 = 0b0110110). MSB code 11 -> LSB bits 11.
    bp.push_lsb(0b11, 2);
    bp.push_lsb(54, 7);
    // Symbol 65 ('A'): code-length 1 (code 00 -> LSB 00), then repeat 16? Let's test 17 & 16 too!
    bp.push_lsb(0b00, 2); // sym 65 has length 1
    // Remaining literals 66..=255 = 190 zeros: 18 (138: extra 127) + 18 (49: extra 38) + 17 (3: extra 0).
    bp.push_lsb(0b11, 2);
    bp.push_lsb(127, 7);
    bp.push_lsb(0b11, 2);
    bp.push_lsb(38, 7);
    bp.push_lsb(0b10, 2); // sym 17 (MSB 10 -> LSB 01! Wait: MSB 10 reversed is 01!)
    // Wait: let's check MSB->LSB reversal for 2-bit codes:
    // Canonical sorted by (len=2, sym): sym 1 -> 00 (rev 00), sym 16 -> 01 (rev 10), sym 17 -> 10 (rev 01), sym 18 -> 11 (rev 11).
    let mut bp2 = TestBitPacker::new();
    bp2.push_lsb(1, 1);
    bp2.push_lsb(2, 2);
    bp2.push_lsb(0, 5); // HLIT = 257
    bp2.push_lsb(3, 5); // HDIST = 4 (total = 261)
    bp2.push_lsb(15, 4); // HCLEN = 19
    for sym in cl_order {
        let len = u32::from(matches!(sym, 1 | 16 | 17 | 18)).saturating_mul(2);
        bp2.push_lsb(len, 3);
    }
    // 65 zeros via sym 18 (rev 11, extra 54)
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(54, 7);
    // sym 65 = len 1 via sym 1 (rev 00)
    bp2.push_lsb(0b00, 2);
    // 190 zeros: 138 (sym 18, extra 127) + 49 (sym 18, extra 38) + 3 (sym 17 rev 01, extra 0)
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(127, 7);
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(38, 7);
    bp2.push_lsb(0b01, 2);
    bp2.push_lsb(0, 3);
    // sym 256 (EOB) = len 1 via sym 1 (rev 00)
    bp2.push_lsb(0b00, 2);
    // 4 distance lengths = repeat prev (len 1) 4 times? No, 4*len=1 over-subscribes! Use len=2?
    // Or 1 dist of len 1 + 3 zeros via sym 17:
    bp2.push_lsb(0b00, 2); // dist 0 = len 1
    bp2.push_lsb(0b01, 2); // sym 17 -> 3 zeros for dist 1..=3!
    bp2.push_lsb(0, 3);
    // Now lit table has {65: code 0, 256: code 1}! Emit 'A', 'A', EOB:
    bp2.push_lsb(0, 1);
    bp2.push_lsb(0, 1);
    bp2.push_lsb(1, 1);
    let dyn_stream = bp2.finish();
    let (dyn_out, _) = inflate_decompress(&dyn_stream)?;
    ensure(dyn_out == b"AA", "dynamic-Huffman BTYPE=10 decode failed")?;
    for cut in 0..dyn_stream.len() {
        ensure(
            inflate_decompress(dyn_stream.get(..cut).unwrap_or(&[])).is_err(),
            "truncated dynamic-Huffman prefix must return Err",
        )?;
    }

    // Truncated fixed-Huffman stream containing extra length & distance bits (`len = 12, dist = 24`):
    let fixed_match_def = deflate_compress(b"ABCDEFGHIJKLXXXXXXXXXXXXABCDEFGHIJKL");
    for cut in 0..fixed_match_def.len() {
        ensure(
            inflate_decompress(fixed_match_def.get(..cut).unwrap_or(&[])).is_err(),
            "truncated fixed-Huffman match prefix must return Err",
        )?;
    }

    // Under-subscribed Huffman tree (`code 1` unmapped across all 15 bit lengths) -> unmatched codeword:
    let mut bp_unmatched = TestBitPacker::new();
    bp_unmatched.push_lsb(1, 1);
    bp_unmatched.push_lsb(2, 2);
    bp_unmatched.push_lsb(0, 5);
    bp_unmatched.push_lsb(0, 5);
    bp_unmatched.push_lsb(0, 4); // HCLEN = 4
    bp_unmatched.push_lsb(1, 3); // only 1 symbol has length 1 (code 0); code 1 is unmapped!
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0x7FFF, 15); // 15 ones -> unmatched codeword!
    ensure(
        inflate_decompress(&bp_unmatched.finish()).is_err(),
        "unmatched Huffman codeword must error",
    )?;

    //Valid literal Huffman tree + over-subscribed distance Huffman tree (`from_lengths(dist_slice)?` Err),
    // PLUS over-subscribed literal Huffman tree (`from_lengths(lit_slice)?` Err at line 695),
    // truncated `btype` after non-final block (`read_bits(2)?` Err at line 717),
    // truncated `hlit` at start of dynamic block (`read_bits(5)?` Err at line 639),
    // truncated `l_extra` (`read_bits(l_extra)?` Err at line 756), and
    // truncated `d_extra` (`read_bits(d_extra)?` Err at line 764)!
    let mut bp_bad_lit_tree = TestBitPacker::new();
    bp_bad_lit_tree.push_lsb(1, 1);
    bp_bad_lit_tree.push_lsb(2, 2);
    bp_bad_lit_tree.push_lsb(0, 5); // HLIT = 257
    bp_bad_lit_tree.push_lsb(0, 5); // HDIST = 1 (total = 258)
    bp_bad_lit_tree.push_lsb(15, 4); // HCLEN = 19
    for sym in cl_order {
        let len = u32::from(matches!(sym, 1 | 18)).saturating_mul(1);
        bp_bad_lit_tree.push_lsb(len, 3);
    }
    // 3 literals given length 1 (code 0), then 255 zeros (138 + 117 via code 1) -> oversubscribed lit_slice!
    bp_bad_lit_tree.push_lsb(0, 1);
    bp_bad_lit_tree.push_lsb(0, 1);
    bp_bad_lit_tree.push_lsb(0, 1);
    bp_bad_lit_tree.push_lsb(1, 1);
    bp_bad_lit_tree.push_lsb(127, 7);
    bp_bad_lit_tree.push_lsb(1, 1);
    bp_bad_lit_tree.push_lsb(106, 7);
    ensure(
        inflate_decompress(&bp_bad_lit_tree.finish()).is_err(),
        "over-subscribed literal Huffman tree must error",
    )?;

    // Block 1: non-final fixed Huffman with 5x sym 255 (9 bits each = 45) + EOB (7) = 1+2+45+7 = 55 bits,
    // plus 1 bit (`bfinal=1` of Block 2) = 56 bits (7 exact bytes) -> `btype = br.read_bits(2)?` EOF!
    let mut bp_trunc_btype = TestBitPacker::new();
    bp_trunc_btype.push_lsb(0, 1);
    bp_trunc_btype.push_lsb(1, 2);
    for _ in 0..5 {
        bp_trunc_btype.push_lsb(0x1FF, 9);
    }
    bp_trunc_btype.push_lsb(0, 7);
    bp_trunc_btype.push_lsb(1, 1);
    ensure(
        inflate_decompress(&bp_trunc_btype.finish()).is_err(),
        "truncated btype on second DEFLATE block must error",
    )?;

    // Block 1: non-final fixed Huffman with 3x sym 255 (27) + EOB (7) = 37 bits,
    // plus Block 2 `bfinal=1` (1) + `btype=2` (2) = 40 bits (5 exact bytes) -> `hlit = br.read_bits(5)?` EOF!
    let mut bp_trunc_hlit = TestBitPacker::new();
    bp_trunc_hlit.push_lsb(0, 1);
    bp_trunc_hlit.push_lsb(1, 2);
    for _ in 0..3 {
        bp_trunc_hlit.push_lsb(0x1FF, 9);
    }
    bp_trunc_hlit.push_lsb(0, 7);
    bp_trunc_hlit.push_lsb(1, 1);
    bp_trunc_hlit.push_lsb(2, 2);
    ensure(
        inflate_decompress(&bp_trunc_hlit.finish()).is_err(),
        "truncated HLIT at start of dynamic DEFLATE block must error",
    )?;

    // Fixed Huffman block: 1 + 2 + 6*9 (sym 255) + 7 (sym 265 = 0x48, l_extra = 1) = 64 bits (8 exact bytes) -> `read_bits(l_extra)?` EOF!
    let mut bp_trunc_lextra = TestBitPacker::new();
    bp_trunc_lextra.push_lsb(1, 1);
    bp_trunc_lextra.push_lsb(1, 2);
    for _ in 0..6 {
        bp_trunc_lextra.push_lsb(0x1FF, 9);
    }
    bp_trunc_lextra.push_lsb(0x48, 7);
    ensure(
        inflate_decompress(&bp_trunc_lextra.finish()).is_err(),
        "truncated l_extra in fixed DEFLATE block must error",
    )?;

    // Fixed Huffman block: 1 + 2 + 8 (lit 0 = 0x0C) + 7 (sym 265 = 0x48) + 1 (l_extra = 0) + 5 (dist sym 4 = 0x04, d_extra = 1) = 24 bits (3 exact bytes) -> `read_bits(d_extra)?` EOF!
    let mut bp_trunc_dist_bits = TestBitPacker::new();
    bp_trunc_dist_bits.push_lsb(1, 1);
    bp_trunc_dist_bits.push_lsb(1, 2);
    bp_trunc_dist_bits.push_lsb(0x0C, 8);
    bp_trunc_dist_bits.push_lsb(0x48, 7);
    bp_trunc_dist_bits.push_lsb(0, 1);
    bp_trunc_dist_bits.push_lsb(0x04, 5);
    ensure(
        inflate_decompress(&bp_trunc_dist_bits.finish()).is_err(),
        "truncated d_extra in fixed DEFLATE block must error",
    )?;

    // Valid literal Huffman tree + over-subscribed distance Huffman tree (`from_lengths(dist_slice)?` Err):
    let mut bp_bad_dist_tree = TestBitPacker::new();
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(2, 2);
    bp_bad_dist_tree.push_lsb(0, 5); // HLIT = 257
    bp_bad_dist_tree.push_lsb(2, 5); // HDIST = 3 (total = 260)
    bp_bad_dist_tree.push_lsb(15, 4); // HCLEN = 19
    for sym in cl_order {
        let len = u32::from(matches!(sym, 1 | 18)).saturating_mul(1);
        bp_bad_dist_tree.push_lsb(len, 3);
    }
    // Canonical (len=1): sym 1 -> code 0, sym 18 -> code 1!
    // 256 zeros: 138 (sym 18, extra 127) + 118 (sym 18, extra 107).
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(127, 7);
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(107, 7);
    // sym 256 (EOB) = len 1 (sym 1 -> code 0): valid lit tree!
    bp_bad_dist_tree.push_lsb(0, 1);
    // 3 distance symbols all given len 1 -> over-subscribed dist_slice!
    bp_bad_dist_tree.push_lsb(0, 1);
    bp_bad_dist_tree.push_lsb(0, 1);
    bp_bad_dist_tree.push_lsb(0, 1);
    ensure(
        inflate_decompress(&bp_bad_dist_tree.finish()).is_err(),
        "over-subscribed distance Huffman tree must error",
    )?;

    // Truncated repeat-17 and repeat-18 extra-bit streams:
    let mut bp_trunc17 = TestBitPacker::new();
    bp_trunc17.push_lsb(1, 1);
    bp_trunc17.push_lsb(2, 2);
    bp_trunc17.push_lsb(0, 5);
    bp_trunc17.push_lsb(0, 5);
    bp_trunc17.push_lsb(0, 4); // [16, 17, 18, 0]
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(1, 3); // sym 17 has len 1 (code 0)
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(0, 1); // invoke sym 17 at bit 30 -> only 2 bits left in 4-byte buffer (< 3 required)!
    ensure(
        inflate_decompress(&bp_trunc17.finish()).is_err(),
        "truncated sym 17 extra bits must error",
    )?;
    let mut bp_trunc16 = TestBitPacker::new();
    bp_trunc16.push_lsb(1, 1);
    bp_trunc16.push_lsb(2, 2);
    bp_trunc16.push_lsb(0, 5);
    bp_trunc16.push_lsb(0, 5);
    bp_trunc16.push_lsb(0, 4); // [16, 17, 18, 0] -> 1+2+5+5+4+12 = 29 bits
    bp_trunc16.push_lsb(1, 3); // sym 16 -> code 0
    bp_trunc16.push_lsb(0, 3);
    bp_trunc16.push_lsb(0, 3);
    bp_trunc16.push_lsb(1, 3); // sym 0 -> code 1 (Wait: sorted by sym: 0 -> code 0, 16 -> code 1!)
    bp_trunc16.push_lsb(0, 1); // bit 30: sym 0
    bp_trunc16.push_lsb(1, 1); // bit 31: sym 16 -> only 1 bit left in 4-byte buffer (< 2 extra bits required)!
    ensure(
        inflate_decompress(&bp_trunc16.finish()).is_err(),
        "truncated sym 16 extra bits must error",
    )?;

    // Exercise valid repeat code 16, code-length run overflow (`all_lens.len() > total`),
    // over-subscribed Huffman tree (`left < 0`), invalid code 16 at start, and fixed-Huffman
    // invalid length symbol (>285), invalid distance symbol (>29), and distance > out.len()!
    let mut bp_rep16_ok = TestBitPacker::new();
    bp_rep16_ok.push_lsb(1, 1);
    bp_rep16_ok.push_lsb(2, 2);
    bp_rep16_ok.push_lsb(0, 5); // HLIT = 257
    bp_rep16_ok.push_lsb(0, 5); // HDIST = 1 (total = 258)
    bp_rep16_ok.push_lsb(15, 4); // HCLEN = 19
    for sym in cl_order {
        let len = u32::from(matches!(sym, 0 | 2 | 16 | 18)).saturating_mul(2);
        bp_rep16_ok.push_lsb(len, 3);
    }
    // Canonical (len=2): 0->00 (rev 00), 2->01 (rev 10), 16->10 (rev 01), 18->11 (rev 11).
    // 254 zeros (0..=253): 138 (sym 18, extra 127) + 116 (sym 18, extra 105).
    bp_rep16_ok.push_lsb(0b11, 2);
    bp_rep16_ok.push_lsb(127, 7);
    bp_rep16_ok.push_lsb(0b11, 2);
    bp_rep16_ok.push_lsb(105, 7);
    // sym 254 = len 2 via sym 2 (rev 10), then repeat 3x via sym 16 (rev 01, extra 0) -> 255, 256 (EOB), dist 0!
    bp_rep16_ok.push_lsb(0b10, 2);
    bp_rep16_ok.push_lsb(0b01, 2);
    bp_rep16_ok.push_lsb(0, 2);
    // Lit table has {254: 00, 255: 01 (rev 10), 256 (EOB): 10 (rev 01)}: emit EOB (rev 01)!
    bp_rep16_ok.push_lsb(0b01, 2);
    ensure(
        inflate_decompress(&bp_rep16_ok.finish())?.0.is_empty(),
        "valid dynamic-Huffman repeat code 16 failed",
    )?;

    // Code-length run overflow (`all_lens.len() > total`): 3*138 = 414 > 258!
    let mut bp_run_ovf = TestBitPacker::new();
    bp_run_ovf.push_lsb(1, 1);
    bp_run_ovf.push_lsb(2, 2);
    bp_run_ovf.push_lsb(0, 5);
    bp_run_ovf.push_lsb(0, 5);
    bp_run_ovf.push_lsb(0, 4); // HCLEN = 4 -> [16, 17, 18, 0]
    bp_run_ovf.push_lsb(0, 3);
    bp_run_ovf.push_lsb(0, 3);
    bp_run_ovf.push_lsb(1, 3); // sym 18 has len 1 (code 0)
    bp_run_ovf.push_lsb(0, 3);
    for _ in 0..3 {
        bp_run_ovf.push_lsb(0, 1);
        bp_run_ovf.push_lsb(127, 7);
    }
    ensure(
        inflate_decompress(&bp_run_ovf.finish()).is_err(),
        "dynamic-Huffman run overflow must error",
    )?;

    // Over-subscribed Huffman tree (`left < 0`): three 1-bit symbols in HCLEN!
    let mut bp_oversub = TestBitPacker::new();
    bp_oversub.push_lsb(1, 1);
    bp_oversub.push_lsb(2, 2);
    bp_oversub.push_lsb(0, 5);
    bp_oversub.push_lsb(0, 5);
    bp_oversub.push_lsb(0, 4);
    bp_oversub.push_lsb(1, 3);
    bp_oversub.push_lsb(1, 3);
    bp_oversub.push_lsb(1, 3);
    bp_oversub.push_lsb(0, 3);
    ensure(
        inflate_decompress(&bp_oversub.finish()).is_err(),
        "over-subscribed Huffman tree must error",
    )?;

    // Fixed-Huffman (`BTYPE=01`) invalid length symbol 286 (8-bit MSB 0xC6 -> LSB 0x63):
    let mut bp_bad_lsym = TestBitPacker::new();
    bp_bad_lsym.push_lsb(1, 1);
    bp_bad_lsym.push_lsb(1, 2);
    bp_bad_lsym.push_lsb(0x63, 8);
    // Fixed-Huffman length sym 257 (7-bit MSB 0x01 -> LSB 0x40) + invalid dist sym 30 (5-bit MSB 0x1E -> LSB 0x0F):
    let mut bp_bad_dist_code = TestBitPacker::new();
    bp_bad_dist_code.push_lsb(1, 1);
    bp_bad_dist_code.push_lsb(1, 2);
    bp_bad_dist_code.push_lsb(0x40, 7);
    bp_bad_dist_code.push_lsb(0x0F, 5);
    // Fixed-Huffman length sym 257 + valid dist sym 0 (`dist = 1 > out.len() = 0`):
    let mut bp_bad_window = TestBitPacker::new();
    bp_bad_window.push_lsb(1, 1);
    bp_bad_window.push_lsb(1, 2);
    bp_bad_window.push_lsb(0x40, 7);
    bp_bad_window.push_lsb(0x00, 5);
    ensure(
        inflate_decompress(&bp_bad_lsym.finish()).is_err()
            && inflate_decompress(&bp_bad_dist_code.finish()).is_err()
            && inflate_decompress(&bp_bad_window.finish()).is_err(),
        "fixed-Huffman invalid symbol / window distance checks failed",
    )?;

    let mut bp_bad16 = TestBitPacker::new();
    bp_bad16.push_lsb(1, 1);
    bp_bad16.push_lsb(2, 2);
    bp_bad16.push_lsb(0, 5);
    bp_bad16.push_lsb(0, 5);
    bp_bad16.push_lsb(0, 4); // HCLEN = 4 -> first slot in CODE_LEN_ORDER is 16!
    bp_bad16.push_lsb(1, 3); // sym 16 has len 1 (code 0)
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 1); // immediately invoke sym 16 at index 0!
    ensure(
        inflate_decompress(&bp_bad16.finish()).is_err(),
        "code 16 at start must error",
    )?;

    ensure(
        inflate_decompress(&[]).is_err()
            && inflate_decompress(&[0b0000_0111]).is_err() // BTYPE=11
            && inflate_decompress(&[0x01, 0x02, 0x00, 0x00, 0x00]).is_err() // LEN != !NLEN
            && inflate_decompress(&[0x01, 0x02, 0x00]).is_err() // truncated stored header
            && inflate_decompress(&[0x01, 0x04, 0x00, 0xFB, 0xFF, b'a']).is_err(), // truncated stored body
        "INFLATE error branches failed",
    )?;

    // Gzip single-member, multi-member with FEXTRA|FNAME|FCOMMENT|FHCRC, and corrupt branches.
    let gz1 = gzip_compress(b"hello ");
    let mut gz_with_flags = vec![
        0x1f, 0x8b, 0x08, 0x1E, // FLG = FHCRC(2) | FEXTRA(4) | FNAME(8) | FCOMMENT(16)
        0, 0, 0, 0, 0, 0xff, 2, 0, b'x', b'y', // FEXTRA (2 bytes)
        b'a', b'.', b'r', 0, // FNAME
        b'c', b'm', b't', 0, // FCOMMENT
        0x12, 0x34, // FHCRC
    ];
    gz_with_flags.extend_from_slice(&deflate_compress(b"world"));
    gz_with_flags.extend_from_slice(&crc32_ieee(b"world").to_le_bytes());
    gz_with_flags.extend_from_slice(&5_u32.to_le_bytes());
    let mut multi_gz = gz1.clone();
    multi_gz.extend_from_slice(&gz_with_flags);
    ensure(
        gzip_decompress(&multi_gz)? == b"hello world",
        "multi-member flagged gzip failed",
    )?;

    let mut bad_isize_gz = gz1.clone();
    if let Some(last) = bad_isize_gz.last_mut() {
        *last ^= 0xFF;
    }
    let mut bad_crc_only_gz = gz1.clone();
    let crc_off = bad_crc_only_gz.len().saturating_sub(8);
    if let Some(b) = bad_crc_only_gz.get_mut(crc_off) {
        *b ^= 0xFF;
    }
    let trunc_trailer_gz = gz1.get(..gz1.len().saturating_sub(4)).unwrap_or(&[]);
    ensure(
        gzip_decompress(&[]).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x08]).is_err()
            && gzip_decompress(&[0x00, 0x00, 0x08, 0, 0, 0, 0, 0, 0, 0]).is_err()
            && gzip_decompress(&[0x1f, 0x00, 0x08, 0, 0, 0, 0, 0, 0, 0]).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x01, 0, 0, 0, 0, 0, 0, 0]).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x08, 0x04, 0, 0, 0, 0, 0, 0, 0x01]).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x08, 0x04, 0, 0, 0, 0, 0, 0, 5, 0, 1]).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x08, 0x08, 0, 0, 0, 0, 0, 0, b'a']).is_err()
            && gzip_decompress(&[0x1f, 0x8b, 0x08, 0x02, 0, 0, 0, 0, 0, 0, 1]).is_err()
            && gzip_decompress(trunc_trailer_gz).is_err()
            && gzip_decompress(&bad_crc_only_gz).is_err()
            && gzip_decompress(&bad_isize_gz).is_err(),
        "gzip error branches failed",
    )?;

    // Zlib + Bzip2 + Xz + auto_decompress.
    let zl = zlib_compress(b"zlib-payload");
    ensure(
        zlib_decompress(&zl)? == b"zlib-payload"
            && auto_decompress(&zl)? == b"zlib-payload"
            && auto_decompress(&[0x78])? == vec![0x78]
            && auto_decompress(&[0x78, 0x00])? == vec![0x78, 0x00]
            && auto_decompress(&[0x78, 0xBB])? == vec![0x78, 0xBB],
        "zlib round-trip failed",
    )?;
    let mut bad_zl = zl.clone();
    if let Some(last) = bad_zl.last_mut() {
        *last ^= 1;
    }
    let trunc_zl = zl.get(..zl.len().saturating_sub(2)).unwrap_or(&[]);
    ensure(
        zlib_decompress(&[0x78]).is_err()
            && zlib_decompress(&[0x79, 0x00]).is_err()
            && zlib_decompress(&[0x78, 0x00]).is_err()
            && zlib_decompress(&[0x78, 0xBB]).is_err()
            && zlib_decompress(trunc_zl).is_err()
            && zlib_decompress(&bad_zl).is_err(),
        "zlib error branches failed",
    )?;

    for cut in 0..gz1.len() {
        ensure(
            gzip_decompress(gz1.get(..cut).unwrap_or(&[])).is_err(),
            "truncated gzip prefix must error",
        )?;
    }
    for cut in 0..zl.len() {
        ensure(
            zlib_decompress(zl.get(..cut).unwrap_or(&[])).is_err(),
            "truncated zlib prefix must error",
        )?;
    }
    let bz_valid = compress_bytes(CompressionKind::Bzip2, b"abc");
    for cut in 0..bz_valid.len() {
        ensure(
            decompress_bytes(CompressionKind::Bzip2, bz_valid.get(..cut).unwrap_or(&[])).is_err(),
            "truncated bzip2 prefix must error",
        )?;
    }

    for kind in [
        CompressionKind::None,
        CompressionKind::Gzip,
        CompressionKind::Zlib,
        CompressionKind::Bzip2,
        CompressionKind::Xz,
    ] {
        let comp = compress_bytes(kind, b"codec-suite-check");
        ensure(
            decompress_bytes(kind, &comp)? == b"codec-suite-check"
                && auto_decompress(&comp)? == b"codec-suite-check",
            "compress_bytes / decompress_bytes / auto_decompress round-trip failed",
        )?;
    }
    let mut bad_bz = compress_bytes(CompressionKind::Bzip2, b"abc");
    let mut bad_bz_len = bad_bz.clone();
    if let Some(b) = bad_bz.get_mut(9) {
        *b ^= 0xFF;
    }
    if let Some(b) = bad_bz_len.get_mut(12) {
        *b ^= 0xFF;
    }
    ensure(
        decompress_bytes(CompressionKind::Bzip2, &[1, 2, 3]).is_err()
            && decompress_bytes(CompressionKind::Bzip2, &[0_u8; 20]).is_err()
            && decompress_bytes(CompressionKind::Bzip2, &bad_bz).is_err()
            && decompress_bytes(CompressionKind::Bzip2, &bad_bz_len).is_err(),
        "framed container error branches failed",
    )?;

    // PKZIP store & deflate + error paths.
    let zip_stored = zip_build_single_entry("data/a.txt", b"stored-zip", false);
    let zip_deflated = zip_build_single_entry("data/b.txt", b"deflated-zip-deflated-zip", true);
    ensure(
        zip_extract_entry(&zip_stored, "data/a.txt")? == b"stored-zip"
            && zip_extract_entry(&zip_deflated, "data/b.txt")? == b"deflated-zip-deflated-zip"
            && zip_extract_entry(&zip_stored, "missing.txt").is_err()
            && zip_extract_entry(&[], "missing.txt").is_err(),
        "PKZIP extract failed",
    )?;
    let mut bad_zip_crc = zip_stored.clone();
    if let Some(b) = bad_zip_crc.get_mut(14) {
        *b ^= 0xFF;
    }
    let mut bad_zip_method = zip_stored.clone();
    if let Some(b) = bad_zip_method.get_mut(8) {
        *b = 99;
    }
    // Also test corrupt DEFLATE body inside PKZIP method=8 entry:
    let mut corrupt_zip_deflate = zip_deflated;
    if let Some(b) = corrupt_zip_deflate.get_mut(40) {
        *b = 0x07; // BFINAL=1, BTYPE=11 (reserved!)
    }
    ensure(
        zip_extract_entry(&[0x50, 0x4b, 0x03, 0x04, 1, 2], "a").is_err()
            && zip_extract_entry(zip_stored.get(..32).unwrap_or(&[]), "data/a.txt").is_err()
            && zip_extract_entry(&bad_zip_crc, "data/a.txt").is_err()
            && zip_extract_entry(&bad_zip_method, "data/a.txt").is_err()
            && zip_extract_entry(&corrupt_zip_deflate, "data/b.txt").is_err(),
        "PKZIP error checks failed",
    )?;

    Ok(())
}

/// Tests `InMemoryHostAdapter`, `HostIoBundle::for_target`, freestanding `WASM` `E0908` guards,
/// path/shell helpers, and generational `ConnectionTable` lifecycle & mode/seek/truncate rules.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected port or connection errors.
#[test]
fn in_memory_ports_wasm_guards_and_connection_table_cover_all_branches() -> RookResult<()> {
    // Path & shell command helpers across Unix and Windows branches.
    ensure(
        resolve_home_dir_with_fallback(
            Some(PathBuf::from("/h1")),
            Some(PathBuf::from("/h2")),
            Path::new("/fb"),
        ) == Path::new("/h1")
            && resolve_home_dir_with_fallback(None, Some(PathBuf::from("/h2")), Path::new("/fb"))
                == Path::new("/h2")
            && resolve_home_dir_with_fallback(None, None, Path::new("/fb")) == Path::new("/fb"),
        "resolve_home_dir_with_fallback mismatch",
    )?;
    ensure(
        normalize_lexical_path("/a/./b/../c/") == "/a/c"
            && normalize_lexical_path("/") == "/"
            && normalize_lexical_path("") == "."
            && normalize_lexical_path("../up") == "up"
            && normalize_lexical_path("a/..") == "."
            && normalize_lexical_path("C:\\Users\\rook\\..\\data") == "C:/Users/data"
            && normalize_lexical_path("C:\\") == "C:/",
        "normalize_lexical_path mismatch",
    )?;
    ensure(
        expand_and_resolve_path("~", "/work", "/home/u") == "/home/u"
            && expand_and_resolve_path("~/f.R", "/work", "/home/u") == "/home/u/f.R"
            && expand_and_resolve_path("~\\f.R", "/work", "/home/u") == "/home/u/f.R"
            && expand_and_resolve_path("rel.R", "/work", "/home/u") == "/work/rel.R"
            && expand_and_resolve_path("\\win_abs.R", "/work", "/home/u") == "/win_abs.R"
            && expand_and_resolve_path("C:/abs.R", "/work", "/home/u") == "C:/abs.R",
        "expand_and_resolve_path mismatch",
    )?;
    ensure(
        validate_sleep_duration(0.0).is_ok()
            && validate_sleep_duration(-1.0).is_err()
            && validate_sleep_duration(f64::NAN).is_err()
            && validate_sleep_duration(f64::INFINITY).is_err(),
        "validate_sleep_duration mismatch",
    )?;
    let expected_host_shell = if std::env::consts::OS.eq_ignore_ascii_case("windows") {
        "cmd"
    } else {
        "sh"
    };
    let sh_empty = build_shell_command_request("   ", "/w", None);
    let sh_empty_unix = build_shell_command_request_for_os("   ", "/w", None, "linux");
    let sh_empty_win = build_shell_command_request_for_os("   ", "/w", None, "windows");
    let sh_simple = build_shell_command_request("echo hi there", "/w", None);
    let sh_unix = build_shell_command_request_for_os("echo a | cat", "/w", None, "linux");
    let sh_win = build_shell_command_request_for_os("echo a | cat", "/w", None, "windows");
    ensure(
        sh_empty.command == expected_host_shell
            && sh_empty
                == build_shell_command_request_for_os("   ", "/w", None, std::env::consts::OS)
            && sh_empty_unix.command == "sh"
            && sh_empty_unix.args == vec!["-c".to_owned(), "   ".to_owned()]
            && sh_empty_win.command == "cmd"
            && sh_empty_win.args == vec!["/C".to_owned(), "   ".to_owned()]
            && sh_simple.command == "echo"
            && sh_simple.args == vec!["hi".to_owned(), "there".to_owned()]
            && sh_unix.command == "sh"
            && sh_win.command == "cmd",
        "build_shell_command_request_for_os mismatch",
    )?;

    // Target bundle selection & freestanding WASM E0908 verification.
    let mut wasm_host = HostIoBundle::for_target("wasm32", "unknown");
    ensure(
        wasm_host.env.sys_info().sysname == "WASM"
            && HostIoBundle::for_target("wasm32", "wasi")
                .env
                .sys_info()
                .sysname
                != "WASM"
            && HostIoBundle::for_target("wasm64", "unknown")
                .env
                .sys_info()
                .sysname
                == "WASM"
            && HostIoBundle::for_target("x86_64", "linux")
                .env
                .sys_info()
                .sysname
                != "WASM",
        "HostIoBundle::for_target mismatch",
    )?;
    wasm_host
        .vfs
        .write_file("/workspace/local.txt", b"ok", false)?;
    ensure(
        wasm_host
            .sockets
            .fetch_url("file:///workspace/local.txt", wasm_host.vfs.as_ref())?
            == b"ok",
        "file:// URL must succeed on WASM VFS",
    )?;
    ensure(
        matches!(
            wasm_host
                .sockets
                .fetch_url("https://example.com", wasm_host.vfs.as_ref()),
            Err(RookError::WasmUnsupportedOperation { .. })
        ) && matches!(
            wasm_host.sockets.connect_socket("127.0.0.1", 80),
            Err(RookError::WasmUnsupportedOperation { .. })
        ) && matches!(
            wasm_host.sockets.bind_server(0),
            Err(RookError::WasmUnsupportedOperation { .. })
        ) && matches!(
            wasm_host
                .sockets
                .accept_socket(HostServerId(NonZeroU32::MIN)),
            Err(RookError::WasmUnsupportedOperation { .. })
        ) && matches!(
            wasm_host.process.spawn_process(&sh_simple),
            Err(RookError::WasmUnsupportedOperation { .. })
        ),
        "WASM E0908 guards did not fire",
    )?;

    // Exhaustive InMemoryVfsAdapter, InMemoryEnvAdapter, InMemoryClockAdapter, InMemorySocketAdapter, InMemoryProcessAdapter.
    let _ = InMemoryVfsAdapter::default();
    let _ = InMemoryEnvAdapter::default();
    let _ = InMemoryClockAdapter::default();
    let _ = InMemoryHostAdapter::default();
    let mut mem = InMemoryHostAdapter::new(false);
    ensure(
        mem.vfs.getcwd() == "/workspace" && mem.vfs.home_dir() == "/home/rook",
        "cwd/home",
    )?;
    ensure(
        mem.vfs.setwd("/missing").is_err(),
        "setwd missing must fail",
    )?;
    mem.vfs.write_file("a.txt", b"hello", false)?;
    mem.vfs.write_file("a.txt", b"!", true)?;
    ensure(
        mem.vfs.read_file("a.txt")? == b"hello!",
        "append write failed",
    )?;
    ensure(
        mem.vfs.setwd("a.txt").is_err()
            && mem.vfs.read_file("/workspace").is_err()
            && mem.vfs.read_file("nope.txt").is_err()
            && mem.vfs.write_file("/workspace", b"x", false).is_err()
            && mem.vfs.write_file("/no_parent/x.txt", b"x", false).is_err(),
        "VFS file/dir error branches",
    )?;

    let prev_umask = mem.vfs.umask(Some(0o027));
    ensure(prev_umask == 0o022 && mem.vfs.umask(None) == 0o027, "umask")?;
    let _ = mem.vfs.umask(Some(0o022));
    ensure(
        mem.vfs.chmod("a.txt", 0o444, false)
            && !mem.vfs.chmod("missing.txt", 0o644, true)
            && mem.vfs.write_file("a.txt", b"ro", false).is_err(),
        "readonly chmod must block writes",
    )?;
    let _ = mem.vfs.chmod("a.txt", 0o755, true);

    ensure(
        !mem.vfs.create_dir("/", false, 0o755)
            && !mem.vfs.create_dir("/workspace", false, 0o755)
            && !mem.vfs.create_dir("a.txt/under_file", true, 0o755)
            && !mem.vfs.create_dir("deep/nested", false, 0o755)
            && mem.vfs.create_dir("single_shallow", false, 0o755)
            && mem.vfs.create_dir("deep/nested", true, 0o755),
        "create_dir branches",
    )?;
    mem.vfs.write_file("deep/nested/f.txt", b"data", false)?;
    ensure(
        mem.vfs.copy_file("a.txt", "deep/nested", false)
            && !mem.vfs.copy_file("a.txt", "deep/nested/a.txt", false)
            && mem.vfs.copy_file("a.txt", "deep/nested/a.txt", true)
            && !mem.vfs.copy_file("a.txt", "/no_parent_dir/a.txt", true)
            && !mem.vfs.copy_file("missing", "x", true)
            && !mem.vfs.rename_path("a.txt", "/no_parent_dir/a.txt")
            && mem.vfs.rename_path("deep", "deep_renamed")
            && mem.vfs.rename_path("deep_renamed", "deep")
            && mem.vfs.rename_path("deep/nested/a.txt", "deep/moved.txt")
            && !mem.vfs.rename_path("missing", "y"),
        "copy/rename branches",
    )?;
    ensure(
        !mem.vfs.list_dir("/").is_empty()
            && !mem.vfs.list_dir("deep").is_empty()
            && mem.vfs.list_dir("a.txt").is_empty(),
        "list_dir branches",
    )?;
    ensure(
        !mem.vfs.remove_path("/", true)
            && !mem.vfs.remove_path("deep", false)
            && mem.vfs.remove_path("deep", true)
            && !mem.vfs.remove_path("deep", true),
        "remove_path branches",
    )?;
    let td = mem.vfs.temp_dir(false);
    let _ = mem.vfs.remove_path(&td, true);
    let _ = mem.vfs.temp_dir(false);
    let td2 = mem.vfs.temp_dir(true);
    let _ = mem.vfs.temp_dir(true);
    // Pre-seed candidate #1 to exercise next_temp_path collision retry!
    mem.vfs
        .write_file(&format!("{td2}/p00000001.rds"), b"x", false)?;
    let tp = mem.vfs.next_temp_path("p", &td2, ".rds");
    ensure(
        mem.vfs.metadata(&td2).is_some() && tp.ends_with("p00000002.rds"),
        "temp_dir recreate & collision",
    )?;

    // Env, Clock, Sockets, Process on InMemoryHostAdapter.
    mem.env.set_env("PATH", "/usr/bin;/bin");
    let _ = mem.vfs.create_dir("/usr/bin", true, 0o755);
    mem.vfs.write_file("/usr/bin/tool.exe", b"bin", false)?;
    ensure(
        mem.env.which("", &mem.vfs).is_none()
            && mem.env.which("/usr/bin/tool.exe", &mem.vfs).is_some()
            && mem.env.which("\\usr\\bin\\tool.exe", &mem.vfs).is_some()
            && mem.env.which("tool", &mem.vfs).is_some()
            && mem.env.which("unknown_tool", &mem.vfs).is_none(),
        "InMemoryEnvAdapter semicolon PATH branches",
    )?;
    mem.env.set_env("PATH", "/usr/bin:/bin");
    ensure(
        mem.env.which("tool.exe", &mem.vfs).is_some()
            && mem.env.get_pid() == 4242
            && mem.env.unset_env("R_HOME")
            && !mem.env.all_env().contains_key("R_HOME"),
        "InMemoryEnvAdapter colon PATH branches",
    )?;

    let t0 = mem.clock.wall_epoch_secs();
    mem.clock.sleep_secs(2.5)?;
    ensure(
        (mem.clock.wall_epoch_secs() - (t0 + 2.5)).abs() < 1e-9
            && (mem.clock.elapsed_secs() - 2.5).abs() < 1e-9,
        "InMemoryClockAdapter sleep",
    )?;

    mem.sockets
        .insert_url_fixture("https://rook.test/hello", b"hi-http".to_vec());
    ensure(
        mem.sockets.fetch_url("https://rook.test/hello", &mem.vfs)? == b"hi-http"
            && mem
                .sockets
                .fetch_url("https://rook.test/404", &mem.vfs)
                .is_err(),
        "virtual fetch_url",
    )?;
    let (srv, port) = mem.sockets.bind_server(0)?;
    ensure(
        mem.sockets.bind_server(port).is_err()
            && mem.sockets.accept_socket(srv).is_err()
            && mem.sockets.connect_socket("localhost", 9999).is_err(),
        "virtual server errors",
    )?;
    let cli = mem.sockets.connect_socket("localhost", port)?;
    let acc = mem.sockets.accept_socket(srv)?;
    ensure(
        !mem.sockets.socket_select_ready(acc, false)?
            && mem.sockets.socket_select_ready(cli, true)?,
        "virtual select before write",
    )?;
    let _ = mem.sockets.socket_write(cli, b"ping")?;
    ensure(
        mem.sockets.socket_select_ready(acc, false)?
            && mem.sockets.socket_read(acc, 16)? == b"ping",
        "virtual socket duplex transfer",
    )?;
    mem.sockets.close_socket(cli);
    mem.sockets.close_socket(acc);
    mem.sockets.close_server(srv);
    ensure(
        mem.sockets.socket_read(cli, 4).is_err()
            && mem.sockets.socket_write(cli, b"x").is_err()
            && mem.sockets.socket_select_ready(cli, false).is_err()
            && mem.sockets.accept_socket(srv).is_err(),
        "closed virtual socket errors",
    )?;

    mem.process.handlers.insert(
        "custom".to_owned(),
        ProcessSpawnResult {
            exit_code: 7,
            stdout: b"out".to_vec(),
            stderr: b"err".to_vec(),
        },
    );
    let echo_res =
        mem.process
            .spawn_process(&build_shell_command_request("echo a b", "/workspace", None))?;
    let cat_res = mem.process.spawn_process(&build_shell_command_request(
        "cat",
        "/workspace",
        Some(b"piped".to_vec()),
    ))?;
    let cust_res =
        mem.process
            .spawn_process(&build_shell_command_request("custom", "/workspace", None))?;
    ensure(
        echo_res.stdout == b"a b\n"
            && cat_res.stdout == b"piped"
            && cust_res.exit_code == 7
            && mem
                .process
                .spawn_process(&build_shell_command_request(
                    "missing_cmd",
                    "/workspace",
                    None,
                ))
                .is_err(),
        "InMemoryProcessAdapter branches",
    )?;

    // ConnectionOpenMode, SeekOrigin, ConnectionSubclass, and ConnectionTable generational tests.
    for m_str in [
        "r", "rb", "w", "wb", "a", "ab", "r+", "r+b", "w+", "w+b", "a+", "a+b",
    ] {
        let parsed = ConnOpenMode::parse(m_str)?;
        ensure(
            parsed.canonical_str() == m_str,
            "ConnOpenMode canonical round-trip",
        )?;
    }
    let normal_wo = ConnOpenMode {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::Normal,
        binary: false,
    };
    let normal_wob = ConnOpenMode {
        direction: ConnDirection::WriteOnly,
        disposition: ConnWriteDisposition::Normal,
        binary: true,
    };
    ensure(
        normal_wo.canonical_str() == "w"
            && normal_wob.canonical_str() == "wb"
            && ConnOpenMode::parse("bad").is_err(),
        "ConnOpenMode extra variants",
    )?;
    ensure(
        SeekOrigin::from_r_str("start")? == SeekOrigin::Start
            && SeekOrigin::from_r_str("current")? == SeekOrigin::Current
            && SeekOrigin::from_r_str("end")? == SeekOrigin::End
            && SeekOrigin::from_r_str("bad").is_err(),
        "SeekOrigin::from_r_str",
    )?;
    for sub in [
        ConnectionSubclass::Terminal,
        ConnectionSubclass::File,
        ConnectionSubclass::GzFile,
        ConnectionSubclass::BzFile,
        ConnectionSubclass::XzFile,
        ConnectionSubclass::Unz,
        ConnectionSubclass::Url,
        ConnectionSubclass::Pipe,
        ConnectionSubclass::Fifo,
        ConnectionSubclass::TextConnection,
        ConnectionSubclass::RawConnection,
        ConnectionSubclass::GzCon,
        ConnectionSubclass::SockConn,
        ConnectionSubclass::ServSockConn,
    ] {
        ensure(
            !sub.as_r_class().is_empty(),
            "ConnectionSubclass::as_r_class",
        )?;
    }

    let mut host = HostIoBundle::in_memory();
    let mut table = ConnectionTable::default();
    ensure(
        table.resolve_r_number(0)? == ConnectionTable::STDIN_ID
            && table.resolve_r_number(1)? == ConnectionTable::stdout_id()
            && table.resolve_r_number(2)? == ConnectionTable::stderr_id()
            && table.resolve_r_number(-1).is_err()
            && table.resolve_r_number(99).is_err()
            && table.close(ConnectionTable::STDIN_ID, &mut host).is_err(),
        "standard stream resolution & close protection",
    )?;

    // Allocate, open rw, write, seek, truncate, read_lines (with pushBack + NUL + incomplete), close, and verify ABA stale rejection!
    let rw_mode = ConnOpenMode::parse("w+b")?;
    let c1 = table.alloc_closed(
        ConnectionSubclass::File,
        "test.bin".to_owned(),
        rw_mode,
        ConnectionBackend::VfsFile {
            path: "/workspace/test.bin".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    ensure(
        table.require_readable(c1.id()).is_err()
            && table.require_writable(c1.id()).is_err()
            && table.require_read_write(c1.id()).is_err()
            && table.flush(c1.id(), &mut host).is_err()
            && table.seek(c1.id(), None, SeekOrigin::Start).is_err()
            && table.summarize(c1.id())?.opened == "closed",
        "unopened connection guards",
    )?;
    table.open_typed(c1, rw_mode, &mut host)?;
    ensure(
        table.open_typed(c1, rw_mode, &mut host).is_err(),
        "re-opening open connection must fail with E1302",
    )?;
    let _ = table.require_read_write(c1.id())?;
    let w1 = table.require_writable(c1.id())?;
    table.write_bytes(w1, b"line1\r\nl\0ine2\ntail_EXTRA", &mut host)?;
    let _ = table.seek(c1.id(), Some(-6), SeekOrigin::End)?;
    table.truncate(c1.id())?;
    let _ = table.seek(c1.id(), Some(0), SeekOrigin::Start)?;
    let _ = table.seek(c1.id(), Some(0), SeekOrigin::Current)?;
    ensure(
        table.seek(c1.id(), Some(-5), SeekOrigin::Start).is_err(),
        "negative seek offset must fail",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c1.id()) {
        rec.pushback_lines.push("pushed".to_owned());
    }
    let r1 = table.require_readable(c1.id())?;
    ensure(
        table
            .read_lines(r1, Some(0), false, &mut host)?
            .0
            .is_empty(),
        "read_lines(0)",
    )?;
    let (lines, inc) = table.read_lines(r1, None, true, &mut host)?;
    ensure(
        lines == vec!["pushed", "line1", "line2", "tail"] && inc,
        "read_lines with pushBack, CRLF, skipNul, and incomplete tail",
    )?;
    ensure(
        table.list_summaries(false).len() == 1 && table.list_summaries(true).len() >= 4,
        "list_summaries",
    )?;
    let old_id = c1.id();
    let _ = table.close(old_id, &mut host)?;
    ensure(
        table.get_allocated(old_id).is_err()
            && table.get_allocated_mut(old_id).is_err()
            && table.resolve_r_number(3).is_err(),
        "closed connection must fail lookup",
    )?;
    // Reallocate slot 3 (generation bumps from 1 -> 2) and prove old_id fails with generation mismatch!
    let c2 = table.alloc_closed(
        ConnectionSubclass::RawConnection,
        "raw".to_owned(),
        ConnOpenMode::parse("rb")?,
        ConnectionBackend::RawBuffer,
        b"ab\0cd\n".to_vec(),
        String::new(),
    );
    ensure(
        c2.id().slot() == old_id.slot()
            && c2.id().generation() != old_id.generation()
            && table.get_allocated(old_id).is_err()
            && table.get_allocated_mut(old_id).is_err(),
        "generational ABA detection failed",
    )?;
    table.open_typed(c2, ConnOpenMode::parse("rb")?, &mut host)?;
    ensure(
        table.require_writable(c2.id()).is_err()
            && table.require_read_write(c2.id()).is_err()
            && table.truncate(c2.id()).is_err(),
        "read-only mode violations",
    )?;
    let r2 = table.require_readable(c2.id())?;
    let (nul_trunc_lines, _) = table.read_lines(r2, None, false, &mut host)?;
    ensure(nul_trunc_lines == vec!["ab"], "skip_nul = false truncation")?;
    ensure(
        table.close_all_user_connections(&mut host) == 1,
        "close_all_user_connections",
    )?;

    // Unregistered high slot ID & exhaustive ConnectionTable edge/error checks:
    if let Some(unreg) = ConnectionId::from_raw_parts(999, 1) {
        ensure(
            table.get_allocated(unreg).is_err()
                && table.get_allocated_mut(unreg).is_err()
                && table.require_readable(unreg).is_err()
                && table.require_writable(unreg).is_err()
                && table.require_read_write(unreg).is_err()
                && table.flush(unreg, &mut host).is_err()
                && table.is_seekable(unreg).is_err()
                && table.seek(unreg, None, SeekOrigin::Start).is_err()
                && table.truncate(unreg).is_err()
                && table.close(unreg, &mut host).is_err()
                && table.summarize(unreg).is_err(),
            "unregistered high slot",
        )?;
    }

    // Exercise stale TypedConn on read_bytes, read_lines, write_bytes:
    let c_stale = table.alloc_closed(
        ConnectionSubclass::RawConnection,
        "stale".to_owned(),
        ConnOpenMode::parse("w+b")?,
        ConnectionBackend::RawBuffer,
        b"01234567".to_vec(),
        String::new(),
    );
    ensure(
        table.truncate(c_stale.id()).is_err() && table.list_summaries(false).is_empty(),
        "unopened truncate & list_summaries(false) skip unopened",
    )?;
    // Close unopened connection (`was_open == false` branch in `close`):
    let _ = table.close(c_stale.id(), &mut host)?;

    let c_rw = table.alloc_closed(
        ConnectionSubclass::RawConnection,
        "rw".to_owned(),
        ConnOpenMode::parse("r+b")?,
        ConnectionBackend::RawBuffer,
        b"01234567".to_vec(),
        String::new(),
    );
    table.open_typed(c_rw, ConnOpenMode::parse("r+b")?, &mut host)?;
    let r_wit = table.require_readable(c_rw.id())?;
    let w_wit = table.require_writable(c_rw.id())?;
    // Overwrite in-place (`needed_end <= rec.buffer.len()`):
    table.write_bytes(w_wit, b"XY", &mut host)?;
    // Pushback 1 line + 3 buffer lines, read max_lines = Some(2):
    let _ = table.seek(c_rw.id(), Some(0), SeekOrigin::Start)?;
    table.write_bytes(w_wit, b"a\nb\nc\n", &mut host)?;
    let _ = table.seek(c_rw.id(), Some(0), SeekOrigin::Start)?;
    if let Ok(rec) = table.get_allocated_mut(c_rw.id()) {
        rec.pushback_lines.push("pb_one".to_owned());
    }
    let (two_lines, _) = table.read_lines(r_wit, Some(2), false, &mut host)?;
    ensure(
        two_lines == vec!["pb_one", "a"],
        "read_lines partial pushback + partial buffer limit",
    )?;
    let _ = table.close(c_rw.id(), &mut host)?;
    // Now r_wit and w_wit hold retired generation -> must return Err on read_bytes, read_lines, write_bytes, open_typed!
    ensure(
        table.read_bytes(r_wit, Some(2), &mut host).is_err()
            && table.read_lines(r_wit, Some(2), false, &mut host).is_err()
            && table.write_bytes(w_wit, b"z", &mut host).is_err()
            && table
                .open_typed(c_rw, ConnOpenMode::READ_TEXT, &mut host)
                .is_err(),
        "stale witness rejection on read_bytes / read_lines / write_bytes / open_typed",
    )?;

    // Write-only mode violations (`require_readable`, `require_read_write`) and non-seekable `seek`/`truncate`:
    ensure(
        table
            .require_readable(ConnectionTable::stdout_id())
            .is_err()
            && table
                .require_read_write(ConnectionTable::stdout_id())
                .is_err()
            && table
                .seek(ConnectionTable::STDIN_ID, None, SeekOrigin::Start)
                .is_err()
            && table.truncate(ConnectionTable::stdout_id()).is_err(),
        "stdout/stdin mode & seekable guards",
    )?;

    // Direct `ConnectionTable::close` on an open `TextBuffer` with non-empty `pending_tail`:
    let c_tb = table.alloc_closed(
        ConnectionSubclass::TextConnection,
        "tb".to_owned(),
        ConnOpenMode::WRITE_TEXT,
        ConnectionBackend::TextBuffer {
            target_var: None,
            target_env: None,
            output_lines: Vec::new(),
            pending_tail: String::new(),
        },
        Vec::new(),
        "UTF-8".to_owned(),
    );
    table.open_typed(c_tb, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_tb = table.require_writable(c_tb.id())?;
    table.write_bytes(w_tb, b"l1\r\npartial_tail", &mut host)?;
    let _ = table.close(c_tb.id(), &mut host)?;

    // Exercise `hydrate_backend_on_open`, `flush`, and `TcpClient` `read_bytes`/error paths on `ConnectionTable`:
    host.vfs.write_file("/workspace/ro.txt", b"ro", false)?;
    let _ = host.vfs.chmod("/workspace/ro.txt", 0o444, false);
    host.vfs
        .write_file("/workspace/corrupt.gz", &[0x1f, 0x8b, 0x08, 0xFF], false)?;

    for (sub, mode_s, backend, should_fail) in [
        (
            ConnectionSubclass::File,
            "a",
            ConnectionBackend::VfsFile {
                path: "/workspace/new_append.txt".to_owned(),
                compression: CompressionKind::None,
            },
            false,
        ),
        (
            ConnectionSubclass::File,
            "w",
            ConnectionBackend::VfsFile {
                path: "/workspace/ro.txt".to_owned(),
                compression: CompressionKind::None,
            },
            true,
        ),
        (
            ConnectionSubclass::File,
            "a",
            ConnectionBackend::VfsFile {
                path: "/no_such_dir/app.txt".to_owned(),
                compression: CompressionKind::None,
            },
            true,
        ),
        (
            ConnectionSubclass::File,
            "r",
            ConnectionBackend::VfsFile {
                path: "/workspace/missing.txt".to_owned(),
                compression: CompressionKind::None,
            },
            true,
        ),
        (
            ConnectionSubclass::GzFile,
            "rb",
            ConnectionBackend::VfsFile {
                path: "/workspace/corrupt.gz".to_owned(),
                compression: CompressionKind::Gzip,
            },
            true,
        ),
        (
            ConnectionSubclass::Unz,
            "w",
            ConnectionBackend::ZipMember {
                archive_path: "/workspace/z.zip".to_owned(),
                entry_name: "a.txt".to_owned(),
            },
            true,
        ),
        (
            ConnectionSubclass::Unz,
            "r",
            ConnectionBackend::ZipMember {
                archive_path: "/workspace/missing.zip".to_owned(),
                entry_name: "a.txt".to_owned(),
            },
            true,
        ),
        (
            ConnectionSubclass::Url,
            "w",
            ConnectionBackend::UrlResource {
                url: "https://rook.test/x".to_owned(),
            },
            true,
        ),
        (
            ConnectionSubclass::Url,
            "r",
            ConnectionBackend::UrlResource {
                url: "https://rook.test/404".to_owned(),
            },
            true,
        ),
        (
            ConnectionSubclass::Pipe,
            "r+",
            ConnectionBackend::CommandPipe {
                command: "cat".to_owned(),
            },
            false,
        ),
        (
            ConnectionSubclass::Pipe,
            "r",
            ConnectionBackend::CommandPipe {
                command: "missing_pipe_cmd".to_owned(),
            },
            true,
        ),
    ] {
        let m = ConnOpenMode::parse(mode_s)?;
        let c = table.alloc_closed(sub, "t".to_owned(), m, backend, Vec::new(), String::new());
        let res = table.open_typed(c, m, &mut host);
        ensure(res.is_err() == should_fail, "hydrate_backend_on_open check")?;
        let _ = table.close(c.id(), &mut host);
    }

    // `ZipMember` missing entry inside valid zip:
    host.vfs.write_file(
        "/workspace/ok.zip",
        &zip_build_single_entry("present.txt", b"hi", false),
        false,
    )?;
    let c_zm = table.alloc_closed(
        ConnectionSubclass::Unz,
        "zm".to_owned(),
        ConnOpenMode::READ_TEXT,
        ConnectionBackend::ZipMember {
            archive_path: "/workspace/ok.zip".to_owned(),
            entry_name: "absent.txt".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    ensure(
        table
            .open_typed(c_zm, ConnOpenMode::READ_TEXT, &mut host)
            .is_err(),
        "ZipMember absent entry must fail",
    )?;
    let _ = table.close(c_zm.id(), &mut host);

    // `GzWrapped` over closed inner, corrupt inner, read-only inner flush failure, and inner VFS flush failure:
    let c_raw_bad = table.alloc_closed(
        ConnectionSubclass::RawConnection,
        "bad_gz".to_owned(),
        ConnOpenMode::parse("rb")?,
        ConnectionBackend::RawBuffer,
        vec![0x1f, 0x8b, 0x08, 0xFF],
        String::new(),
    );
    table.open_typed(c_raw_bad, ConnOpenMode::parse("rb")?, &mut host)?;
    let c_gz_bad = table.alloc_closed(
        ConnectionSubclass::GzCon,
        "gz_bad".to_owned(),
        ConnOpenMode::parse("rb")?,
        ConnectionBackend::GzWrapped {
            inner: c_raw_bad.id(),
        },
        Vec::new(),
        String::new(),
    );
    ensure(
        table
            .open_typed(c_gz_bad, ConnOpenMode::parse("rb")?, &mut host)
            .is_err(),
        "GzWrapped corrupt inner must fail",
    )?;
    let _ = table.close(c_raw_bad.id(), &mut host)?;
    // Now `c_raw_bad` is closed: opening `c_gz_bad` fails on `self.get_allocated(*inner)?`!
    ensure(
        table
            .open_typed(c_gz_bad, ConnOpenMode::parse("rb")?, &mut host)
            .is_err(),
        "GzWrapped closed inner must fail",
    )?;
    let _ = table.close(c_gz_bad.id(), &mut host);

    // Flush failures: VfsFile readonly after open, CommandPipe missing cmd, GzWrapped over read-only inner and failing inner flush:
    let c_vfs_fail = table.alloc_closed(
        ConnectionSubclass::File,
        "later_ro".to_owned(),
        ConnOpenMode::WRITE_TEXT,
        ConnectionBackend::VfsFile {
            path: "/workspace/later_ro.txt".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_vfs_fail, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_vf = table.require_writable(c_vfs_fail.id())?;
    table.write_bytes(w_vf, b"x", &mut host)?;
    let _ = host.vfs.chmod("/workspace/later_ro.txt", 0o444, false);
    ensure(
        table.close(c_vfs_fail.id(), &mut host).is_err(),
        "close/flush on readonly VFS file must propagate Err",
    )?;
    let _ = host.vfs.chmod("/workspace/later_ro.txt", 0o644, false);
    let _ = table.close(c_vfs_fail.id(), &mut host)?;

    let c_pipe_fail = table.alloc_closed(
        ConnectionSubclass::Pipe,
        "bad_pipe".to_owned(),
        ConnOpenMode::WRITE_TEXT,
        ConnectionBackend::CommandPipe {
            command: "nonexistent_cmd_on_flush".to_owned(),
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_pipe_fail, ConnOpenMode::WRITE_TEXT, &mut host)?;
    let w_pipe_handle = table.require_writable(c_pipe_fail.id())?;
    table.write_bytes(w_pipe_handle, b"x", &mut host)?;
    ensure(
        table.flush(c_pipe_fail.id(), &mut host).is_err(),
        "flush on failing CommandPipe must error",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c_pipe_fail.id()) {
        rec.dirty = false;
    }
    let _ = table.close(c_pipe_fail.id(), &mut host)?;

    // GzWrapped flush when inner is read-only or inner flush fails:
    let c_ro_inner = table.alloc_closed(
        ConnectionSubclass::RawConnection,
        "ro_in".to_owned(),
        ConnOpenMode::parse("rb")?,
        ConnectionBackend::RawBuffer,
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_ro_inner, ConnOpenMode::parse("rb")?, &mut host)?;
    let c_gz_ro = table.alloc_closed(
        ConnectionSubclass::GzCon,
        "gz_ro".to_owned(),
        ConnOpenMode::parse("wb")?,
        ConnectionBackend::GzWrapped {
            inner: c_ro_inner.id(),
        },
        Vec::new(),
        String::new(),
    );
    // Open while inner is temporarily writable, then switch inner to read-only to fail `require_writable(inner)?`:
    if let Ok(rec) = table.get_allocated_mut(c_ro_inner.id()) {
        rec.mode = ConnOpenMode::parse("wb")?;
    }
    table.open_typed(c_gz_ro, ConnOpenMode::parse("wb")?, &mut host)?;
    let w_gz_ro = table.require_writable(c_gz_ro.id())?;
    table.write_bytes(w_gz_ro, b"hello", &mut host)?;
    if let Ok(rec) = table.get_allocated_mut(c_ro_inner.id()) {
        rec.mode = ConnOpenMode::parse("rb")?;
    }
    ensure(
        table.flush(c_gz_ro.id(), &mut host).is_err(),
        "GzWrapped flush with read-only inner must fail",
    )?;
    ensure(
        !table.is_seekable(ConnectionTable::STDIN_ID)? && table.is_seekable(c_ro_inner.id())?,
        "ConnectionTable::is_seekable must cover true and false subclasses",
    )?;
    if let Ok(rec) = table.get_allocated_mut(c_ro_inner.id()) {
        rec.pushback_lines.push("pb2".to_owned());
        rec.pushback_lines.push("pb1".to_owned());
    }
    let rc_pb = table.require_readable(c_ro_inner.id())?;
    let (pb_one, _) = table.read_lines(rc_pb, Some(1), false, &mut host)?;
    ensure(
        pb_one == vec!["pb1".to_owned()],
        "read_lines max_lines=Some(1) must stop with remaining pushback_lines",
    )?;
    let (pb_two, _) = table.read_lines(rc_pb, Some(1), false, &mut host)?;
    ensure(
        pb_two == vec!["pb2".to_owned()],
        "second pushed-back line must remain queued",
    )?;

    // Now make inner a VfsFile that fails on flush (`self.flush(inner, host)?` Err) and a closedTcpClient (`self.write_bytes` Err):
    let c_inner_vfs = table.alloc_closed(
        ConnectionSubclass::File,
        "in_vfs".to_owned(),
        ConnOpenMode::parse("wb")?,
        ConnectionBackend::VfsFile {
            path: "/workspace/in_vfs_ro.gz".to_owned(),
            compression: CompressionKind::None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_inner_vfs, ConnOpenMode::parse("wb")?, &mut host)?;
    let _ = host.vfs.chmod("/workspace/in_vfs_ro.gz", 0o444, false);
    if let Ok(rec) = table.get_allocated_mut(c_gz_ro.id()) {
        rec.backend = ConnectionBackend::GzWrapped {
            inner: c_inner_vfs.id(),
        };
    }
    ensure(
        table.flush(c_gz_ro.id(), &mut host).is_err(),
        "GzWrapped flush with failing inner flush must fail",
    )?;
    // TcpClient `read_bytes`, empty `read_lines`, and closed-socket `read_bytes`/`read_lines`/`write_bytes` + `GzWrapped` `write_bytes` Err:
    let (tsrv, tport) = host.sockets.bind_server(0)?;
    let c_tcp_cli = table.alloc_closed(
        ConnectionSubclass::SockConn,
        "tcp".to_owned(),
        ConnOpenMode::parse("a+b")?,
        ConnectionBackend::TcpClient {
            host: "localhost".to_owned(),
            port: tport,
            sock: None,
        },
        Vec::new(),
        String::new(),
    );
    table.open_typed(c_tcp_cli, ConnOpenMode::parse("a+b")?, &mut host)?;
    let tacc = host.sockets.accept_socket(tsrv)?;
    let _ = host.sockets.socket_write(tacc, b"ABCD")?;
    let r_tcp = table.require_readable(c_tcp_cli.id())?;
    let w_tcp = table.require_writable(c_tcp_cli.id())?;
    ensure(
        table.read_bytes(r_tcp, Some(4), &mut host)? == b"ABCD"
            && table
                .read_lines(r_tcp, Some(1), false, &mut host)?
                .0
                .is_empty(),
        "TcpClient read_bytes & empty read_lines",
    )?;
    // Close underlying sockets so subsequent `socket_read` / `socket_write` return `Err`:
    if let Ok(rec) = table.get_allocated(c_tcp_cli.id())
        && let ConnectionBackend::TcpClient {
            sock: Some(sid), ..
        } = rec.backend
    {
        host.sockets.close_socket(sid);
    }
    if let Ok(rec) = table.get_allocated_mut(c_gz_ro.id()) {
        rec.backend = ConnectionBackend::GzWrapped {
            inner: c_tcp_cli.id(),
        };
    }
    ensure(
        table.read_bytes(r_tcp, Some(4), &mut host).is_err()
            && table.read_lines(r_tcp, Some(1), false, &mut host).is_err()
            && table.write_bytes(w_tcp, b"x", &mut host).is_err()
            && table.flush(c_gz_ro.id(), &mut host).is_err(),
        "TcpClient closed-socket I/O errors",
    )?;
    host.sockets.close_socket(tacc);
    host.sockets.close_server(tsrv);
    for id in [
        c_gz_ro.id(),
        c_ro_inner.id(),
        c_inner_vfs.id(),
        c_tcp_cli.id(),
    ] {
        if let Ok(rec) = table.get_allocated_mut(id) {
            rec.dirty = false;
        }
    }
    let _ = table.close_all_user_connections(&mut host);

    Ok(())
}

/// Tests `OsHostAdapter` (`OsVfsAdapter`, `OsEnvAdapter`, `OsClockAdapter`, `OsSocketAdapter`,
/// and `OsProcessAdapter`) against an isolated temporary directory and loopback `127.0.0.1:0` sockets.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates host OS adapter errors.
#[test]
fn os_host_adapter_vfs_env_clock_loopback_sockets_and_process_cover_all_branches() -> RookResult<()>
{
    let _ = OsHostAdapter::default();
    let mut os = OsHostAdapter::new();
    let orig_cwd = os.vfs.getcwd();
    let os_tmp = os.vfs.temp_dir(true);
    let _ = os.vfs.temp_dir(false);
    let sandbox = os.vfs.next_temp_path("rook_os_test_", &os_tmp, "");
    ensure(
        os.vfs.create_dir(&sandbox, true, 0o755),
        "create sandbox dir",
    )?;

    let prev = os.vfs.setwd(&sandbox)?;
    ensure(
        prev == orig_cwd && !os.vfs.home_dir().is_empty(),
        "OsVfs setwd/home",
    )?;
    ensure(
        os.vfs.setwd("nonexistent_subdir").is_err()
            && os.vfs.read_file("missing_file.xyz").is_err()
            && os
                .vfs
                .write_file("missing_parent_dir/x.txt", b"bad", false)
                .is_err(),
        "OsVfs error paths",
    )?;

    // Exercise next_temp_path collision retry on a fresh OsVfsAdapter:
    let mut vfs_col = rook_rt::OsVfsAdapter::new();
    let _ = vfs_col.setwd(&sandbox)?;
    vfs_col.write_file("col00000001.tmp", b"1", false)?;
    ensure(
        vfs_col
            .next_temp_path("col", ".", ".tmp")
            .ends_with("col00000002.tmp"),
        "OsVfs next_temp_path collision",
    )?;

    os.vfs.write_file("hello.txt", b"abc", false)?;
    os.vfs.write_file("./hello.txt", b"def", true)?;
    ensure(
        os.vfs.read_file("sub/../hello.txt")? == b"abcdef",
        "OsVfs read/write",
    )?;
    ensure(os.vfs.setwd("hello.txt").is_err(), "OsVfs setwd on file")?;

    let _ = os.vfs.resolve_path("~");
    let _ = os.vfs.resolve_path("~/test_rel");

    ensure(
        !os.vfs.create_dir(".", false, 0o755)
            && !os.vfs.create_dir("a/b/c", false, 0o755)
            && os.vfs.create_dir("a/b", true, 0o755),
        "OsVfs create_dir",
    )?;
    ensure(
        os.vfs.copy_file("hello.txt", "a/b", false)
            && !os.vfs.copy_file("hello.txt", "a/b/hello.txt", false)
            && os.vfs.copy_file("hello.txt", "a/b/hello.txt", true)
            && os.vfs.rename_path("a/b/hello.txt", "a/moved.txt"),
        "OsVfs copy/rename",
    )?;

    let old_u = os.vfs.umask(Some(0o022));
    ensure(os.vfs.umask(None) == 0o022, "OsVfs umask(None)")?;
    let _ = os.vfs.umask(Some(old_u));
    // Also exercise directory metadata across writable and readonly directories (via fresh OsVfsAdapter without mode_overrides):
    let vfs_meta = rook_rt::OsVfsAdapter::new();
    let _ = os.vfs.create_dir("ro_dir", false, 0o755);
    ensure(
        vfs_meta
            .metadata(&format!("{sandbox}/ro_dir"))
            .is_some_and(|m| m.is_dir),
        "OsVfs writable dir metadata",
    )?;
    let _ = os.vfs.chmod("ro_dir", 0o555, false);
    ensure(
        vfs_meta
            .metadata(&format!("{sandbox}/ro_dir"))
            .is_some_and(|m| m.is_dir),
        "OsVfs readonly dir metadata",
    )?;
    let _ = os.vfs.chmod("ro_dir", 0o755, false);
    ensure(
        os.vfs.chmod("hello.txt", 0o444, false)
            && vfs_meta
                .metadata(&format!("{sandbox}/hello.txt"))
                .is_some_and(|m| m.readonly)
            && os.vfs.metadata("hello.txt").is_some_and(|m| m.readonly)
            && os.vfs.chmod("hello.txt", 0o755, true)
            && !os.vfs.chmod("no_such_file.txt", 0o644, true),
        "OsVfs chmod/metadata",
    )?;
    ensure(
        !os.vfs.list_dir(".").is_empty() && os.vfs.list_dir("no_such_dir").is_empty(),
        "OsVfs list_dir",
    )?;

    // OsEnvAdapter & OsClockAdapter
    os.env.set_env("ROOK_TEST_KEY", "val123");
    ensure(
        os.env.get_env("ROOK_TEST_KEY").as_deref() == Some("val123")
            && os.env.all_env().contains_key("ROOK_TEST_KEY"),
        "OsEnv set/get",
    )?;
    let _ = os.env.unset_env("ROOK_TEST_KEY");
    ensure(
        os.env.get_env("ROOK_TEST_KEY").is_none()
            && os.env.get_pid() > 0
            && !os.env.sys_info().sysname.is_empty(),
        "OsEnv unset/pid/sys_info",
    )?;
    // Exercise OsEnvAdapter::sys_info fallback closures when USER/USERNAME/HOSTNAME/COMPUTERNAME are unset!
    let mut env_fb = rook_rt::OsEnvAdapter::new();
    let _ = env_fb.unset_env("USER");
    let _ = env_fb.unset_env("HOSTNAME");
    env_fb.set_env("USERNAME", "win_u");
    env_fb.set_env("COMPUTERNAME", "win_h");
    ensure(
        env_fb.sys_info().user == "win_u" && env_fb.sys_info().nodename == "win_h",
        "OsEnv sys_info secondary fallback",
    )?;
    let _ = env_fb.unset_env("USERNAME");
    let _ = env_fb.unset_env("COMPUTERNAME");
    let _ = env_fb.unset_env("PATH");
    ensure(
        env_fb.sys_info().user == "rook"
            && env_fb.sys_info().nodename == "localhost"
            && !env_fb.all_env().contains_key("PATH"),
        "OsEnv sys_info default fallback & all_env unset removal",
    )?;
    ensure(
        os.env.which("", &os.vfs).is_none()
            && os.env.which("hello.txt", &os.vfs).is_none()
            && os.env.which("./hello.txt", &os.vfs).is_some()
            && os.env.which(".\\no_such.txt", &os.vfs).is_none()
            && os
                .env
                .which("sh", &os.vfs)
                .or_else(|| os.env.which("cmd", &os.vfs))
                .is_some(),
        "OsEnv which",
    )?;
    ensure(
        os.clock.wall_epoch_secs() > 1_000_000_000.0
            && os.clock.elapsed_secs() >= 0.0
            && os.clock.sleep_secs(0.0).is_ok()
            && os.clock.sleep_secs(-1.0).is_err(),
        "OsClockAdapter",
    )?;

    // OsSocketAdapter: loopback TCP server/client + local HTTP fetch_url!
    let file_url = format!("file://{}", os.vfs.resolve_path("hello.txt"));
    ensure(
        os.sockets.fetch_url(&file_url, &os.vfs)? == b"abcdef"
            && os.sockets.fetch_url("ftp://unsupported", &os.vfs).is_err(),
        "OsSocket file:// and unsupported scheme",
    )?;

    let (srv_id, port) = os.sockets.bind_server(0)?;
    ensure(
        os.sockets.bind_server(port).is_err()
            && os
                .sockets
                .connect_socket("nonexistent.invalid", 80)
                .is_err(),
        "OsSocket bind_server AddrInUse & connect_socket DNS error",
    )?;
    let client_id = os.sockets.connect_socket("127.0.0.1", port)?;
    let accepted_id = os.sockets.accept_socket(srv_id)?;
    ensure(
        os.sockets.socket_select_ready(client_id, true)?
            && !os.sockets.socket_select_ready(accepted_id, false)?,
        "OsSocket select initial",
    )?;
    let _ = os.sockets.socket_write(client_id, b"loopback-msg")?;
    let mut ready_rx = false;
    for _ in 0..50 {
        if os.sockets.socket_select_ready(accepted_id, false)? {
            ready_rx = true;
            break;
        }
        os.clock.sleep_secs(0.001)?;
    }
    ensure(ready_rx, "OsSocket select readable after write")?;
    let got = os.sockets.socket_read(accepted_id, 64)?;
    ensure(got == b"loopback-msg", "OsSocket TCP loopback read/write")?;
    os.sockets.close_socket(client_id);
    os.sockets.close_socket(accepted_id);
    os.sockets.close_server(srv_id);
    ensure(
        os.sockets.socket_read(client_id, 8).is_err()
            && os.sockets.socket_write(client_id, b"x").is_err()
            && os.sockets.socket_select_ready(client_id, false).is_err()
            && os.sockets.accept_socket(srv_id).is_err(),
        "OsSocket closed handle errors",
    )?;

    // Local one-shot HTTP 1.1 server for `OsSocketAdapter::fetch_url("http://127.0.0.1:...")`.
    let http_listener = TcpListener::bind("127.0.0.1:0").map_err(RookError::from)?;
    let http_port = http_listener.local_addr().map_err(RookError::from)?.port();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = http_listener.accept() {
            let mut req_buf = [0_u8; 512];
            let _ = stream.read(&mut req_buf);
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\nhello-http!",
            );
        }
    });
    let body = os
        .sockets
        .fetch_url(&format!("http://127.0.0.1:{http_port}/data"), &os.vfs)?;
    let _ = handle.join();
    ensure(body == b"hello-http!", "OsSocket HTTP 200 fetch failed")?;

    // Also test headerless HTTP 0.9 response and refused/default-:80 authority parsing!
    let raw_http_listener = TcpListener::bind("127.0.0.1:0").map_err(RookError::from)?;
    let raw_http_port = raw_http_listener
        .local_addr()
        .map_err(RookError::from)?
        .port();
    let raw_handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = raw_http_listener.accept() {
            let mut req_buf = [0_u8; 256];
            let _ = stream.read(&mut req_buf);
            let _ = stream.write_all(b"raw-no-headers");
        }
    });
    let raw_body = os
        .sockets
        .fetch_url(&format!("http://127.0.0.1:{raw_http_port}"), &os.vfs)?;
    let _ = raw_handle.join();
    ensure(
        raw_body == b"raw-no-headers"
            && os
                .sockets
                .fetch_url("http://nonexistent.invalid", &os.vfs)
                .is_err(),
        "OsSocket raw response & port-80 fallback error",
    )?;

    // Also test OsProcessAdapter with `stdin_bytes: None` succeeding!
    let proc_no_stdin = ProcessSpawnRequest {
        command: if std::env::consts::OS == "windows" {
            "cmd".to_owned()
        } else {
            "sh".to_owned()
        },
        args: if std::env::consts::OS == "windows" {
            vec!["/C".to_owned(), "echo ok".to_owned()]
        } else {
            vec!["-c".to_owned(), "printf ok".to_owned()]
        },
        stdin_bytes: None,
        env_pairs: Vec::new(),
        cwd: os.vfs.getcwd(),
    };
    ensure(
        os.process.spawn_process(&proc_no_stdin)?.exit_code == 0,
        "OsProcessAdapter stdin_bytes: None",
    )?;

    // OsProcessAdapter
    let proc_req = ProcessSpawnRequest {
        command: if std::env::consts::OS == "windows" {
            "cmd".to_owned()
        } else {
            "sh".to_owned()
        },
        args: if std::env::consts::OS == "windows" {
            vec!["/C".to_owned(), "echo %ROOK_P%".to_owned()]
        } else {
            vec!["-c".to_owned(), "cat; printf '%s' \"$ROOK_P\"".to_owned()]
        },
        stdin_bytes: Some(b"in:".to_owned().to_vec()),
        env_pairs: vec![("ROOK_P".to_owned(), "ok".to_owned())],
        cwd: os.vfs.getcwd(),
    };
    let proc_out = os.process.spawn_process(&proc_req)?;
    ensure(
        proc_out.exit_code == 0 && !proc_out.stdout.is_empty(),
        "OsProcessAdapter spawn",
    )?;
    let bad_proc = ProcessSpawnRequest {
        command: "/nonexistent_rook_binary_xyz".to_owned(),
        args: Vec::new(),
        stdin_bytes: None,
        env_pairs: Vec::new(),
        cwd: os.vfs.getcwd(),
    };
    ensure(
        os.process.spawn_process(&bad_proc).is_err(),
        "missing binary must error",
    )?;

    // Clean up sandbox directory!
    let _ = os.vfs.setwd(&orig_cwd)?;
    ensure(
        os.vfs.remove_path(&format!("{sandbox}/hello.txt"), false)
            && !os.vfs.remove_path(&format!("{sandbox}/a"), false)
            && os.vfs.remove_path(&sandbox, true)
            && !os.vfs.remove_path(&sandbox, true),
        "OsVfs cleanup remove_path",
    )?;

    Ok(())
}

/// Tests `csv_table.rs` tokenization, `count.fields`, `scan`, type inference, `colClasses`,
/// `E1303` jagged/quote diagnostics, and delimited cell formatting.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected CSV errors.
#[test]
fn csv_table_tokenizer_type_inference_and_writer_cover_all_branches() -> RookResult<()> {
    ensure(
        DelimSep::from_r_str("")? == DelimSep::Whitespace
            && DelimSep::from_r_str(",")? == DelimSep::Char(',')
            && DelimSep::from_r_str("ab").is_err(),
        "DelimSep::from_r_str",
    )?;
    ensure(
        !JaggedRowPolicy::from_flags(false, false).has_fill()
            && !JaggedRowPolicy::from_flags(false, false).has_flush()
            && JaggedRowPolicy::from_flags(true, false).has_fill()
            && JaggedRowPolicy::from_flags(false, true).has_flush()
            && JaggedRowPolicy::from_flags(true, true).has_fill()
            && JaggedRowPolicy::from_flags(true, true).has_flush(),
        "JaggedRowPolicy flags",
    )?;
    ensure(
        ColClassSpec::from_r_opt(None)? == ColClassSpec::Auto
            && ColClassSpec::from_r_opt(Some("NA"))? == ColClassSpec::Auto
            && ColClassSpec::from_r_opt(Some("NULL"))? == ColClassSpec::Drop
            && ColClassSpec::from_r_opt(Some("logical"))? == ColClassSpec::Logical
            && ColClassSpec::from_r_opt(Some("integer"))? == ColClassSpec::Integer
            && ColClassSpec::from_r_opt(Some("numeric"))? == ColClassSpec::Double
            && ColClassSpec::from_r_opt(Some("character"))? == ColClassSpec::Character
            && ColClassSpec::from_r_opt(Some("factor"))? == ColClassSpec::Factor
            && ColClassSpec::from_r_opt(Some("complex")).is_err(),
        "ColClassSpec::from_r_opt",
    )?;
    ensure(
        unescape_c_field("a\\nb\\rc\\td\\\\e\\xf\\") == "a\nb\rc\td\\e\\xf\\",
        "unescape_c_field",
    )?;
    ensure(
        try_parse_r_logical("TRUE") == Some(RLogical::True)
            && try_parse_r_logical("F") == Some(RLogical::False)
            && try_parse_r_logical("maybe").is_none()
            && try_parse_r_integer("42L") == RInteger::from_finite_i32(42)
            && try_parse_r_integer("-2147483648").is_none()
            && try_parse_r_double("", '.').is_none()
            && try_parse_r_double("Inf", '.').is_some()
            && try_parse_r_double("-Inf", '.').is_some()
            && try_parse_r_double("NaN", '.').is_some_and(RDouble::is_nan_not_na)
            && try_parse_r_double("1,25", '.').is_none()
            && try_parse_r_double("1.25", ',').is_none()
            && try_parse_r_double("1,25", ',') == Some(RDouble::from_f64(1.25)),
        "scalar CSV parsers",
    )?;

    // Multi-line quotes, doubled quotes, comments, skip, strip_white, allowEscapes.
    let mut opts = CsvParseOptions {
        skip: 1,
        comment_char: Some('#'),
        strip_white: true,
        escapes: FieldEscapeMode::CStyle,
        ..CsvParseOptions::default()
    };
    let csv_text = "skip_me\r\nlgl,int,dbl,chr,empty_col\r\n\r\nTRUE, 10 , 2.5 ,\"hello \"\"world\"\"\nline2\",NA # trailing comment\nFALSE,NA,NaN,plain\\tval,\n";
    let counts = count_fields_in_text(csv_text, &opts)?;
    ensure(counts == vec![5, 5, 5], "count_fields_in_text")?;

    let table = parse_delimited_table(csv_text, &opts, &[], false)?;
    ensure(
        table.row_count == 2
            && table.col_names == vec!["lgl", "int", "dbl", "chr", "empty_col"]
            && matches!(table.columns.first(), Some(ParsedTableColumn::Logical(_)))
            && matches!(table.columns.get(1), Some(ParsedTableColumn::Integer(_)))
            && matches!(table.columns.get(2), Some(ParsedTableColumn::Double(_)))
            && matches!(table.columns.get(3), Some(ParsedTableColumn::Character(_)))
            && matches!(table.columns.get(4), Some(ParsedTableColumn::Logical(_))),
        "automatic type inference failed",
    )?;

    // strings_as_factors = true, skip beyond EOF, empty input, whitespace sep, scan_tokens, and explicit colClasses + errors.
    let fac_table = parse_delimited_table("x\nb\na\nNA\n", &CsvParseOptions::default(), &[], true)?;
    ensure(
        matches!(
            fac_table.columns.first(),
            Some(ParsedTableColumn::Factor { .. })
        ),
        "stringsAsFactors = TRUE",
    )?;
    opts.skip = 99;
    ensure(
        parse_delimited_table("a,b\n1,2", &opts, &[], false)?.row_count == 0,
        "skip > lines",
    )?;

    let ws_opts = CsvParseOptions {
        sep: DelimSep::Whitespace,
        header: false,
        jagged: JaggedRowPolicy::Flush,
        nrows: Some(2),
        ..CsvParseOptions::default()
    };
    let scanned = scan_tokens_from_text("  10\t20  \n 30 40 50 \n 60 70", &ws_opts, Some(3))?;
    ensure(
        scanned.len() == 3,
        "scan_tokens_from_text with nmax & flush",
    )?;
    let ws_tbl = parse_delimited_table(
        "1 2\n3 4 5\n",
        &ws_opts,
        &[ColClassSpec::Drop, ColClassSpec::Factor],
        false,
    )?;
    ensure(
        ws_tbl.columns.len() == 1 && ws_tbl.col_names == vec!["V2"],
        "Drop + Factor colClasses",
    )?;

    // Exercise edge-case tokenization & table inference branches:
    // leading/trailing tabs & spaces at EOF, trailing comma at EOF, comment to EOF,
    // empty quote_chars, blank_lines_skip = false, empty cells `""` across Auto & explicit colClasses,
    // header=false+fill=true, header=true+fill=true wider data row, header=true+Strict wider data row,
    // and empty-string in na_strings with quoted `""`!
    let ws_only_eof = tokenize_delimited_records(
        "\t   ",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            ..CsvParseOptions::default()
        },
    )?;
    ensure(ws_only_eof.is_empty(), "ws_only_eof")?;
    ensure(
        count_fields_in_text("a,\"unterm", &CsvParseOptions::default()).is_err()
            && scan_tokens_from_text("a,\"unterm", &CsvParseOptions::default(), None).is_err()
            && parse_delimited_table("a,\"unterm", &CsvParseOptions::default(), &[], false)
                .is_err(),
        "count_fields / scan / parse_delimited_table propagate E1303",
    )?;
    let ws_edge = tokenize_delimited_records(
        "\t   \n\t1 2   ",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            ..CsvParseOptions::default()
        },
    )?;
    ensure(ws_edge.len() == 1, "ws_edge leading/trailing whitespace")?;
    let comma_eof = tokenize_delimited_records(
        "1,\n2,#eof",
        &CsvParseOptions {
            comment_char: Some('#'),
            ..CsvParseOptions::default()
        },
    )?;
    let trailing_comma_eof = tokenize_delimited_records(
        "1,",
        &CsvParseOptions {
            quote_chars: String::new(),
            blank_lines_skip: false,
            ..CsvParseOptions::default()
        },
    )?;
    let comment_only_eof = tokenize_delimited_records(
        "\n\"\"\n   \n#only_comment",
        &CsvParseOptions {
            comment_char: Some('#'),
            blank_lines_skip: false,
            ..CsvParseOptions::default()
        },
    )?;
    ensure(
        comma_eof.len() == 2 && trailing_comma_eof.len() == 1 && comment_only_eof.len() == 4,
        "comma/comment/blank_lines_skip edge tokenization",
    )?;
    let scan_mid_row = scan_tokens_from_text(
        "1 2 3\n4 5",
        &CsvParseOptions {
            sep: DelimSep::Whitespace,
            header: false,
            ..CsvParseOptions::default()
        },
        Some(2),
    )?;
    ensure(scan_mid_row.len() == 2, "scan_tokens mid-row nmax")?;

    let fill_no_hdr = parse_delimited_table(
        "1,2\n1,2,3\n",
        &CsvParseOptions {
            header: false,
            jagged: JaggedRowPolicy::Fill,
            ..CsvParseOptions::default()
        },
        &[],
        false,
    )?;
    let fill_wider_hdr = parse_delimited_table(
        "a\n1,2\n",
        &CsvParseOptions {
            header: true,
            jagged: JaggedRowPolicy::Fill,
            ..CsvParseOptions::default()
        },
        &[],
        false,
    )?;
    ensure(
        fill_no_hdr.col_names == vec!["V1", "V2", "V3"]
            && fill_wider_hdr.col_names == vec!["a", "V2"],
        "jagged Fill column synthesis",
    )?;

    let empty_na_opts = CsvParseOptions {
        na_strings: vec![String::new(), "NA".to_owned()],
        ..CsvParseOptions::default()
    };
    let empty_auto = parse_delimited_table(
        "l,i,d,q\nTRUE,10,1.5,\"\"\n,,,\"x\"\n",
        &CsvParseOptions::default(),
        &[],
        false,
    )?;
    let empty_explicit = parse_delimited_table(
        "l,i,d,q\nTRUE,10,1.5,\"\"\n,,,\"x\"\n",
        &empty_na_opts,
        &[
            ColClassSpec::Logical,
            ColClassSpec::Integer,
            ColClassSpec::Double,
            ColClassSpec::Character,
        ],
        false,
    )?;
    let empty_explicit_raw = parse_delimited_table(
        "l,i,d\n,,\nTRUE,1,2.5\n",
        &CsvParseOptions::default(),
        &[
            ColClassSpec::Logical,
            ColClassSpec::Integer,
            ColClassSpec::Double,
        ],
        false,
    )?;
    ensure(
        empty_auto.row_count == 2
            && empty_explicit.row_count == 2
            && empty_explicit_raw.row_count == 2,
        "empty cell Auto & explicit colClasses inference",
    )?;

    // Explicit colClasses conversion errors & E1303 malformed quote / strict jagged errors.
    let strict_opts = CsvParseOptions {
        header: true,
        jagged: JaggedRowPolicy::Strict,
        ..CsvParseOptions::default()
    };
    ensure(
        matches!(
            tokenize_delimited_records("a,\"unterminated", &strict_opts),
            Err(RookError::CsvMalformedRecord { .. })
        ) && matches!(
            parse_delimited_table("a,b\n1\n", &strict_opts, &[], false),
            Err(RookError::CsvMalformedRecord { .. })
        ) && matches!(
            parse_delimited_table("a\n1,2\n", &strict_opts, &[], false),
            Err(RookError::CsvMalformedRecord { .. })
        ) && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Logical], false)
            .is_err()
            && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Integer], false)
                .is_err()
            && parse_delimited_table("a\nbad\n", &strict_opts, &[ColClassSpec::Double], false)
                .is_err(),
        "CSV E1303 and colClasses error branches",
    )?;

    // Delimited writer cell escaping (double vs backslash escape vs unquoted).
    let w_double = CsvWriteOptions {
        sep: ",".to_owned(),
        eol: "\n".to_owned(),
        na_str: "NA".to_owned(),
        dec: '.',
        quote_strings: true,
        qmethod_double: true,
        blank_corner_header: false,
    };
    let mut w_esc = w_double.clone();
    w_esc.qmethod_double = false;
    let mut w_noq = w_double.clone();
    w_noq.quote_strings = false;
    ensure(
        format_delimited_cell("a\"b\\c", true, &w_double) == "\"a\"\"b\\c\""
            && format_delimited_cell("a\"b\\c", true, &w_esc) == "\"a\\\"b\\\\c\""
            && format_delimited_cell("plain", true, &w_noq) == "plain"
            && format_delimited_cell("123", false, &w_double) == "123",
        "format_delimited_cell",
    )?;

    Ok(())
}

/// Tests clean-room `RDS` Format Version 2 & 3 (`Xdr`, `NativeBinary`, `Ascii`) and `RData`
/// across all `RdsValue` variants, cyclic environments, `NA_real_` (`1954`) vs `NaN`, `CompactSeqDesc`,
/// and `E1304`/`E1305` corruption/version error diagnostics.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unexpected `RDS` errors.
#[test]
fn rds_v2_v3_all_wire_formats_cyclic_envs_na_payload_and_errors_cover_all_branches()
-> RookResult<()> {
    ensure(
        RdsFormatVersion::try_from_u32(2)?.code() == 2
            && RdsFormatVersion::try_from_u32(3)?.code() == 3
            && matches!(
                RdsFormatVersion::try_from_u32(4),
                Err(RookError::RdsUnsupportedVersion { version: 4 })
            ),
        "RdsFormatVersion validation",
    )?;

    // Build an RdsDocument containing cyclic user environments, repeated symbols & persistent hooks,
    // all atomic vectors (with NA_real_ vs NaN + EncodingTags), lists, calls, closures, S4, and CompactSeq!
    let env0 = RdsEnvDef {
        locked: true,
        parent: RdsEnvRef::GlobalEnv,
        bindings: vec![
            ("self_ref".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0))),
            ("peer_ref".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(1))),
            (
                "x".to_owned(),
                RdsValue::Integer(vec![RInteger::ONE, RInteger::NA], RdsAttrs::default()),
            ),
        ],
        attrs: RdsAttrs {
            class: Some(vec!["custom_env".to_owned()]),
            ..RdsAttrs::default()
        },
    };
    let env1 = RdsEnvDef {
        locked: false,
        parent: RdsEnvRef::UserEnv(0),
        bindings: vec![("back".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0)))],
        attrs: RdsAttrs::default(),
    };

    let rich_attrs = RdsAttrs {
        names: Some(vec![Some("n1".to_owned()), None]),
        dim: Some(vec![1, 2]),
        dimnames: Some(vec![None, Some(vec![Some("c1".to_owned()), None])]),
        class: Some(vec!["my_mat".to_owned()]),
        custom: vec![(
            "tag".to_owned(),
            RdsValue::Symbol("repeated_sym".to_owned()),
        )],
    };

    let seq_desc = CompactSeqDesc {
        start: 10,
        step: 2,
        len: 5,
        refcount: RefCountWord::UNIQUE,
    };

    let root = RdsValue::List {
        elems: vec![
            RdsValue::Null,
            RdsValue::MissingArg,
            RdsValue::Symbol("repeated_sym".to_owned()),
            RdsValue::Symbol("repeated_sym".to_owned()),
            RdsValue::Builtin("sum".to_owned()),
            RdsValue::Env(RdsEnvRef::EmptyEnv),
            RdsValue::Env(RdsEnvRef::BaseEnv),
            RdsValue::Env(RdsEnvRef::GlobalEnv),
            RdsValue::Env(RdsEnvRef::UserEnv(0)),
            RdsValue::Env(RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "ext_pkg".to_owned(),
            }),
            RdsValue::Env(RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "ext_pkg".to_owned(),
            }),
            RdsValue::Raw(vec![0x00, 0xAB, 0xFF], RdsAttrs::default()),
            RdsValue::Logical(
                vec![RLogical::True, RLogical::False, RLogical::Na],
                RdsAttrs::default(),
            ),
            RdsValue::Integer(vec![RInteger::ZERO, RInteger::NA], rich_attrs),
            RdsValue::Double(
                vec![
                    RDouble::from_f64(3.25),
                    RDouble::from_f64(f64::INFINITY),
                    RDouble::from_f64(f64::NEG_INFINITY),
                    RDouble::NA,
                    RDouble::NAN,
                ],
                RdsAttrs::default(),
            ),
            RdsValue::Complex(
                vec![
                    RComplex::new(RDouble::from_f64(1.5), RDouble::NA),
                    RComplex::new(RDouble::NAN, RDouble::from_f64(-2.0)),
                ],
                RdsAttrs::default(),
            ),
            RdsValue::Character(
                vec![
                    None,
                    Some(("utf8 text\n\"quoted\"\\slash".to_owned(), EncodingTag::Utf8)),
                    Some(("café".to_owned(), EncodingTag::Latin1)),
                    Some(("raw\x07bytes".to_owned(), EncodingTag::Bytes)),
                    Some(("native".to_owned(), EncodingTag::NativeUtf8)),
                ],
                RdsAttrs::default(),
            ),
            RdsValue::List {
                elems: vec![RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default())],
                is_pairlist: true,
                is_expr_vec: false,
                attrs: RdsAttrs {
                    names: Some(vec![Some("a".to_owned())]),
                    ..RdsAttrs::default()
                },
            },
            RdsValue::List {
                elems: vec![RdsValue::Symbol("x".to_owned())],
                is_pairlist: false,
                is_expr_vec: true,
                attrs: RdsAttrs::default(),
            },
            RdsValue::Call {
                head: Box::new(RdsValue::Symbol("+".to_owned())),
                args: vec![
                    (None, RdsValue::Symbol("x".to_owned())),
                    (
                        Some("y".to_owned()),
                        RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default()),
                    ),
                ],
                attrs: RdsAttrs {
                    class: Some(vec!["custom_call".to_owned()]),
                    ..RdsAttrs::default()
                },
            },
            RdsValue::Closure {
                formals: vec![
                    RdsFormal {
                        name: "a".to_owned(),
                        default_expr: None,
                        is_dots: false,
                    },
                    RdsFormal {
                        name: "b".to_owned(),
                        default_expr: Some(RdsValue::Integer(
                            vec![RInteger::ONE],
                            RdsAttrs::default(),
                        )),
                        is_dots: false,
                    },
                    RdsFormal {
                        name: "...".to_owned(),
                        default_expr: None,
                        is_dots: true,
                    },
                ],
                body: Box::new(RdsValue::Symbol("a".to_owned())),
                env: RdsEnvRef::UserEnv(0),
                attrs: RdsAttrs {
                    custom: vec![("srcref".to_owned(), RdsValue::Null)],
                    ..RdsAttrs::default()
                },
            },
            RdsValue::S4 {
                class_name: "Person".to_owned(),
                package_name: Some("pkgA".to_owned()),
                slots: vec![(
                    "age".to_owned(),
                    RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default()),
                )],
            },
            RdsValue::S4 {
                class_name: "AnonS4".to_owned(),
                package_name: None,
                slots: Vec::new(),
            },
            RdsValue::Closure {
                formals: Vec::new(),
                body: Box::new(RdsValue::Null),
                env: RdsEnvRef::PersistentHook {
                    hook_id: 0,
                    key: "ext_pkg".to_owned(),
                },
                attrs: RdsAttrs::default(),
            },
            RdsValue::CompactSeq {
                desc: seq_desc,
                is_double: false,
                attrs: RdsAttrs::default(),
            },
            RdsValue::CompactSeq {
                desc: seq_desc,
                is_double: true,
                attrs: RdsAttrs::default(),
            },
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RdsAttrs::default(),
    };

    let doc = RdsDocument {
        root,
        envs: vec![env0, env1],
    };

    for fmt in [
        RdsWireFormat::Xdr,
        RdsWireFormat::NativeBinary,
        RdsWireFormat::Ascii,
    ] {
        // Version 3 round-trip across None and Gzip:
        let bytes_v3 = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::None);
        if fmt == RdsWireFormat::Xdr {
            // Verify wire 0x7ff0_0000_0000_07a2 big-endian bytes appear in raw XDR output!
            let needle = RDS_WIRE_NA_REAL_BITS.to_be_bytes();
            ensure(
                bytes_v3.windows(8).any(|w| w == needle),
                "XDR stream must contain exact 0x7ff0_0000_0000_07a2 wire NA_real_",
            )?;
        }
        let decoded_v3 = decode_rds(&bytes_v3)?;
        ensure(
            decoded_v3 == doc,
            "RDS v3 exact structural + NA/NaN round-trip failed",
        )?;
        // Every truncated prefix (`0..len - 1` for binary/XDR, `0..len - 2` before trailing `0\n` in ASCII) must return `E1304` cleanly!
        for cut in 0..bytes_v3.len() {
            let sub = bytes_v3.get(..cut).unwrap_or(&[]);
            if cut.saturating_add(1) < bytes_v3.len() {
                ensure(
                    decode_rds(sub).is_err(),
                    "truncated RDS v3 prefix must return E1304",
                )?;
            }
        }

        let gz_v3 = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::Gzip);
        ensure(
            decode_rds(&gz_v3)? == doc,
            "compressed RDS v3 round-trip failed",
        )?;

        // Version 2 round-trip (CompactSeq materializes to INTSXP/REALSXP in V2, NativeUtf8 in V2):
        let bytes_v2 = encode_rds(&doc, fmt, RdsFormatVersion::V2, CompressionKind::None);
        let decoded_v2 = decode_rds(&bytes_v2)?;
        ensure(
            decoded_v2.envs.len() == 2,
            "RDS v2 cyclic env count mismatch",
        )?;

        // RData multi-object round-trip:
        let rdata = encode_rdata(
            &[
                ("obj1".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0))),
                (
                    "obj2".to_owned(),
                    RdsValue::Double(vec![RDouble::NA, RDouble::NAN], RdsAttrs::default()),
                ),
            ],
            doc.envs.clone(),
            fmt,
            RdsFormatVersion::V3,
            CompressionKind::Gzip,
        );
        let (pairs, r_envs) = decode_rdata(&rdata)?;
        ensure(
            pairs.len() == 2 && r_envs == doc.envs,
            "RData round-trip failed",
        )?;
        let rdata_v2 = encode_rdata(
            &[("v2_obj".to_owned(), RdsValue::Null)],
            Vec::new(),
            fmt,
            RdsFormatVersion::V2,
            CompressionKind::None,
        );
        ensure(
            decode_rdata(&rdata_v2)?.0.len() == 1,
            "RData V2 round-trip failed",
        )?;
    }

    // Exercise RdsAttrs::is_empty short-circuits (`dim` only, `dimnames` only, `class` only, `custom` only)
    // and CRLF `A\r\n` / `X\r\n` / `B\r\n` headers:
    let dim_only = RdsAttrs {
        dim: Some(vec![1]),
        ..RdsAttrs::default()
    };
    let dn_only = RdsAttrs {
        dimnames: Some(vec![None]),
        ..RdsAttrs::default()
    };
    ensure(
        !dim_only.is_empty() && !dn_only.is_empty(),
        "RdsAttrs::is_empty",
    )?;
    ensure(
        decode_rds(b"A\r\n2\r\n263680\r\n131840\r\n254\r\n")?.root == RdsValue::Null,
        "CRLF ASCII RDS header",
    )?;

    // Corrupt & unsupported-version error branches (E1304 / E1305):
    ensure(
        matches!(decode_rds(b""), Err(RookError::RdsFormatCorrupt { .. }))
            && matches!(
                decode_rds(b"Z\n1234"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(decode_rds(b"A\r2"), Err(RookError::RdsFormatCorrupt { .. }))
            && matches!(
                decode_rds(b"X\r\n\x00"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"B\r\n\x00"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(decode_rds(b"A\n"), Err(RookError::RdsFormatCorrupt { .. }))
            && matches!(
                decode_rds(b"A\n\xff\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\nnot_u32\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(&[0x1f, 0x8b, 0x08, 0xFF]),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n4\n263680\n197888\n254\n"),
                Err(RookError::RdsUnsupportedVersion { version: 4 })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\nnot_u8\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n99\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n255\n0\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n255\n9\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n13\n999999999\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n13\n1\nnot_i32\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n14\n1\nnot_dbl\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n238\nnot_i64\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n238\n1\n1\n-5\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n238\n1\n0\n5\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n1\n1\nzz\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n1\n1\nff\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n1\n5\nab\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n99\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n255\n99\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n1\n254\n0\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n99\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n19\n2\n1\n1\n61\n4\n0\n255\n1\n0\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n4\n0\n99\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rds(b"A\n2\n263680\n131840\n16\n1\n1\n9\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDA2\nA\n2\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(&[0x1f, 0x8b, 0x08, 0xFF]),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDX"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"BAD3\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDZ3\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDX3X"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDA9\nA\n3\n"),
                Err(RookError::RdsUnsupportedVersion { version: 9 })
            )
            && matches!(
                decode_rdata(b"RDA2\nA\n2\n263680\n131840\n254\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            )
            && matches!(
                decode_rdata(b"RDA2\nA\n2\n263680\n131840\n2\n1\n254\n0\n"),
                Err(RookError::RdsFormatCorrupt { .. })
            ),
        "RDS E1304 / E1305 error branches failed",
    )?;

    Ok(())
}
