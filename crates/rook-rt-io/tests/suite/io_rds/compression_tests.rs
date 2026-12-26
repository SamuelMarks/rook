// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and branch-coverage tests for `rook_rt_io::compression`.

use rook_error::{RookResult, ensure};
use rook_rt_io::{
    CompressionKind, adler32_sum, auto_decompress, compress_bytes, crc32_ieee, decompress_bytes,
    deflate_compress, deflate_store_uncompressed, gzip_compress, gzip_decompress,
    inflate_decompress, zip_build_single_entry, zip_extract_entry, zlib_compress, zlib_decompress,
};

/// Dynamic-Huffman code-length permutation order (`RFC 1951` §3.2.7).
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Helper appending LSB-first bits into a buffer for synthetic `DEFLATE` test bitstreams.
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

/// Tests `CompressionKind::from_r_type`, checksums, `LZ77` `DEFLATE`/`INFLATE`, and stored blocks.
#[test]
fn compression_kind_checksums_and_deflate_lz77_roundtrip() -> RookResult<()> {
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
    Ok(())
}

/// Tests valid dynamic-Huffman (`BTYPE=10`), truncated prefixes, and unmatched Huffman codewords.
#[test]
fn dynamic_huffman_and_truncated_prefix_streams_decode_and_reject() -> RookResult<()> {
    let mut bp2 = TestBitPacker::new();
    bp2.push_lsb(1, 1);
    bp2.push_lsb(2, 2);
    bp2.push_lsb(0, 5);
    bp2.push_lsb(3, 5);
    bp2.push_lsb(15, 4);
    for sym in CL_ORDER {
        let len = u32::from(matches!(sym, 1 | 16 | 17 | 18)).saturating_mul(2);
        bp2.push_lsb(len, 3);
    }
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(54, 7);
    bp2.push_lsb(0b00, 2);
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(127, 7);
    bp2.push_lsb(0b11, 2);
    bp2.push_lsb(38, 7);
    bp2.push_lsb(0b01, 2);
    bp2.push_lsb(0, 3);
    bp2.push_lsb(0b00, 2);
    bp2.push_lsb(0b00, 2);
    bp2.push_lsb(0b01, 2);
    bp2.push_lsb(0, 3);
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

    let fixed_match_def = deflate_compress(b"ABCDEFGHIJKLXXXXXXXXXXXXABCDEFGHIJKL");
    for cut in 0..fixed_match_def.len() {
        ensure(
            inflate_decompress(fixed_match_def.get(..cut).unwrap_or(&[])).is_err(),
            "truncated fixed-Huffman match prefix must return Err",
        )?;
    }

    let mut bp_unmatched = TestBitPacker::new();
    bp_unmatched.push_lsb(1, 1);
    bp_unmatched.push_lsb(2, 2);
    bp_unmatched.push_lsb(0, 5);
    bp_unmatched.push_lsb(0, 5);
    bp_unmatched.push_lsb(0, 4);
    bp_unmatched.push_lsb(1, 3);
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0, 3);
    bp_unmatched.push_lsb(0x7FFF, 15);
    ensure(
        inflate_decompress(&bp_unmatched.finish()).is_err(),
        "unmatched Huffman codeword must error",
    )?;
    Ok(())
}

/// Tests over-subscribed literal/distance Huffman trees and exact bit-boundary truncations.
#[test]
fn huffman_tree_oversubscription_and_block_boundary_truncations_error() -> RookResult<()> {
    let mut bp_bad_lit_tree = TestBitPacker::new();
    bp_bad_lit_tree.push_lsb(1, 1);
    bp_bad_lit_tree.push_lsb(2, 2);
    bp_bad_lit_tree.push_lsb(0, 5);
    bp_bad_lit_tree.push_lsb(0, 5);
    bp_bad_lit_tree.push_lsb(15, 4);
    for sym in CL_ORDER {
        let len = u32::from(matches!(sym, 1 | 18));
        bp_bad_lit_tree.push_lsb(len, 3);
    }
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
    Ok(())
}

/// Tests over-subscribed distance trees and dynamic code-length repeat symbols (`16`, `17`, `18`).
#[test]
fn dynamic_repeat_codes_and_oversubscribed_distance_tree_cover_edges() -> RookResult<()> {
    let mut bp_bad_dist_tree = TestBitPacker::new();
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(2, 2);
    bp_bad_dist_tree.push_lsb(0, 5);
    bp_bad_dist_tree.push_lsb(2, 5);
    bp_bad_dist_tree.push_lsb(15, 4);
    for sym in CL_ORDER {
        let len = u32::from(matches!(sym, 1 | 18));
        bp_bad_dist_tree.push_lsb(len, 3);
    }
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(127, 7);
    bp_bad_dist_tree.push_lsb(1, 1);
    bp_bad_dist_tree.push_lsb(107, 7);
    bp_bad_dist_tree.push_lsb(0, 1);
    bp_bad_dist_tree.push_lsb(0, 1);
    bp_bad_dist_tree.push_lsb(0, 1);
    bp_bad_dist_tree.push_lsb(0, 1);
    ensure(
        inflate_decompress(&bp_bad_dist_tree.finish()).is_err(),
        "over-subscribed distance Huffman tree must error",
    )?;

    let mut bp_trunc17 = TestBitPacker::new();
    bp_trunc17.push_lsb(1, 1);
    bp_trunc17.push_lsb(2, 2);
    bp_trunc17.push_lsb(0, 5);
    bp_trunc17.push_lsb(0, 5);
    bp_trunc17.push_lsb(0, 4);
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(1, 3);
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(0, 3);
    bp_trunc17.push_lsb(0, 1);
    ensure(
        inflate_decompress(&bp_trunc17.finish()).is_err(),
        "truncated sym 17 extra bits must error",
    )?;

    let mut bp_trunc16 = TestBitPacker::new();
    bp_trunc16.push_lsb(1, 1);
    bp_trunc16.push_lsb(2, 2);
    bp_trunc16.push_lsb(0, 5);
    bp_trunc16.push_lsb(0, 5);
    bp_trunc16.push_lsb(0, 4);
    bp_trunc16.push_lsb(1, 3);
    bp_trunc16.push_lsb(0, 3);
    bp_trunc16.push_lsb(0, 3);
    bp_trunc16.push_lsb(1, 3);
    bp_trunc16.push_lsb(0, 1);
    bp_trunc16.push_lsb(1, 1);
    ensure(
        inflate_decompress(&bp_trunc16.finish()).is_err(),
        "truncated sym 16 extra bits must error",
    )?;

    let mut bp_rep16_ok = TestBitPacker::new();
    bp_rep16_ok.push_lsb(1, 1);
    bp_rep16_ok.push_lsb(2, 2);
    bp_rep16_ok.push_lsb(0, 5);
    bp_rep16_ok.push_lsb(0, 5);
    bp_rep16_ok.push_lsb(15, 4);
    for sym in CL_ORDER {
        let len = u32::from(matches!(sym, 0 | 2 | 16 | 18)).saturating_mul(2);
        bp_rep16_ok.push_lsb(len, 3);
    }
    bp_rep16_ok.push_lsb(0b11, 2);
    bp_rep16_ok.push_lsb(127, 7);
    bp_rep16_ok.push_lsb(0b11, 2);
    bp_rep16_ok.push_lsb(105, 7);
    bp_rep16_ok.push_lsb(0b10, 2);
    bp_rep16_ok.push_lsb(0b01, 2);
    bp_rep16_ok.push_lsb(0, 2);
    bp_rep16_ok.push_lsb(0b01, 2);
    ensure(
        inflate_decompress(&bp_rep16_ok.finish())?.0.is_empty(),
        "valid dynamic-Huffman repeat code 16 failed",
    )?;
    Ok(())
}

/// Tests run overflow, `HCLEN` oversubscription, fixed-Huffman symbol/window bounds, and block errors.
#[test]
fn fixed_symbol_bounds_run_overflow_and_block_header_errors_reject() -> RookResult<()> {
    let mut bp_run_ovf = TestBitPacker::new();
    bp_run_ovf.push_lsb(1, 1);
    bp_run_ovf.push_lsb(2, 2);
    bp_run_ovf.push_lsb(0, 5);
    bp_run_ovf.push_lsb(0, 5);
    bp_run_ovf.push_lsb(0, 4);
    bp_run_ovf.push_lsb(0, 3);
    bp_run_ovf.push_lsb(0, 3);
    bp_run_ovf.push_lsb(1, 3);
    bp_run_ovf.push_lsb(0, 3);
    for _ in 0..3 {
        bp_run_ovf.push_lsb(0, 1);
        bp_run_ovf.push_lsb(127, 7);
    }
    ensure(
        inflate_decompress(&bp_run_ovf.finish()).is_err(),
        "dynamic-Huffman run overflow must error",
    )?;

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

    let mut bp_bad_lsym = TestBitPacker::new();
    bp_bad_lsym.push_lsb(1, 1);
    bp_bad_lsym.push_lsb(1, 2);
    bp_bad_lsym.push_lsb(0x63, 8);
    let mut bp_bad_dist_code = TestBitPacker::new();
    bp_bad_dist_code.push_lsb(1, 1);
    bp_bad_dist_code.push_lsb(1, 2);
    bp_bad_dist_code.push_lsb(0x40, 7);
    bp_bad_dist_code.push_lsb(0x0F, 5);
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
    bp_bad16.push_lsb(0, 4);
    bp_bad16.push_lsb(1, 3);
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 3);
    bp_bad16.push_lsb(0, 1);
    ensure(
        inflate_decompress(&bp_bad16.finish()).is_err()
            && inflate_decompress(&[]).is_err()
            && inflate_decompress(&[0b0000_0111]).is_err()
            && inflate_decompress(&[0x01, 0x02, 0x00, 0x00, 0x00]).is_err()
            && inflate_decompress(&[0x01, 0x02, 0x00]).is_err()
            && inflate_decompress(&[0x01, 0x04, 0x00, 0xFB, 0xFF, b'a']).is_err(),
        "INFLATE error branches failed",
    )?;
    Ok(())
}

/// Tests single-member and multi-member `gzip` streams with optional header flags and corruptions.
#[test]
fn gzip_multi_member_flags_and_corrupt_streams_cover_all_branches() -> RookResult<()> {
    let gz1 = gzip_compress(b"hello ");
    let mut gz_with_flags = vec![
        0x1f, 0x8b, 0x08, 0x1E, 0, 0, 0, 0, 0, 0xff, 2, 0, b'x', b'y', b'a', b'.', b'r', 0, b'c',
        b'm', b't', 0, 0x12, 0x34,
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
    for cut in 0..gz1.len() {
        ensure(
            gzip_decompress(gz1.get(..cut).unwrap_or(&[])).is_err(),
            "truncated gzip prefix must error",
        )?;
    }
    Ok(())
}

/// Tests `zlib`, `bzip2`/`xz` framed containers, and `auto_decompress`.
#[test]
fn zlib_and_framed_containers_cover_all_branches() -> RookResult<()> {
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
    Ok(())
}

/// Tests `PKZIP` stored and `DEFLATE` entry building, extraction, and corrupt archive errors.
#[test]
fn pkzip_store_deflate_and_corrupt_entries_cover_all_branches() -> RookResult<()> {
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
    let mut corrupt_zip_deflate = zip_deflated;
    if let Some(b) = corrupt_zip_deflate.get_mut(40) {
        *b = 0x07;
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
