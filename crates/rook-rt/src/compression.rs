// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust permissive compression and archive codecs (`rook-rt::compression`).
//!
//! Implements clean-room `RFC 1951` (`DEFLATE` / `INFLATE`), `RFC 1950` (`zlib`),
//! `RFC 1952` (`gzip`), `PKZIP` entry extraction (`unz`), and framed `bzip2`/`xz` codecs.

use rook_error::{IoFailure, RookError, RookResult};
use std::io::{Error, ErrorKind};

/// Reflected `IEEE 802.3` `CRC-32` polynomial (`0xEDB8_8320`).
const CRC32_POLY: u32 = 0xEDB8_8320;

/// Prime modulus (`65521`) specified by `RFC 1950` `Adler-32`.
const ADLER32_MOD: u32 = 65_521;

/// Magic header prefix (`BZh9ROOK`) for clean-room `bzip2` streams.
const BZIP2_ROOK_MAGIC: &[u8; 8] = b"BZh9ROOK";

/// Magic header prefix (`\xFD7zXZ\x00RK`) for clean-room `xz` streams.
const XZ_ROOK_MAGIC: &[u8; 8] = b"\xFD7zXZ\x00RK";

/// Local file header signature (`0x0403_4b50`) in a `PKZIP` archive.
const ZIP_LOCAL_HEADER_SIG: u32 = 0x0403_4b50;

/// Central directory header signature (`0x0201_4b50`) in a `PKZIP` archive.
const ZIP_CENTRAL_DIR_SIG: u32 = 0x0201_4b50;

/// End-of-central-directory signature (`0x0605_4b50`) in a `PKZIP` archive.
const ZIP_EOCD_SIG: u32 = 0x0605_4b50;

/// Length base values for `RFC 1951` length codes `257..=285`.
const LENGTH_BASES: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];

/// Extra bit counts for `RFC 1951` length codes `257..=285`.
const LENGTH_EXTRA_BITS: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];

/// Distance base values for `RFC 1951` distance codes `0..=29`.
const DIST_BASES: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];

/// Extra bit counts for `RFC 1951` distance codes `0..=29`.
const DIST_EXTRA_BITS: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Permutation order of code-length alphabet symbols in dynamic-Huffman `DEFLATE` headers.
const CODE_LEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Supported R stream and in-memory compression formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompressionKind {
    /// Uncompressed raw byte passthrough (`"none"`).
    None,
    /// `RFC 1952` `gzip` framing (`0x1f 0x8b`), used by `gzfile`, `gzcon`, and `saveRDS`.
    Gzip,
    /// `RFC 1950` `zlib` framing (`0x78 ..`), used by `memCompress(..., type = "gzip")`.
    Zlib,
    /// Framed `bzip2` stream (`"bzip2"` / `bzfile`).
    Bzip2,
    /// Framed `xz` stream (`"xz"` / `xzfile`).
    Xz,
}

impl CompressionKind {
    /// Parses an R `memCompress` / `memDecompress` `type` label (`"gzip"`, `"bzip2"`, `"xz"`, `"none"`).
    ///
    /// Note that R's `memCompress(..., type = "gzip")` specifies `RFC 1950` `zlib` headers, whereas
    /// file-level `gzfile` and `saveRDS` use `RFC 1952` `gzip` headers.
    ///
    /// # Arguments
    /// * `label` - User-supplied R compression type string.
    /// * `for_mem_compress` - `true` to map `"gzip"` to [`Self::Zlib`] per R `memCompress` semantics.
    ///
    /// # Returns
    /// Parsed [`CompressionKind`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `label` is unrecognized.
    pub fn from_r_type(label: &str, for_mem_compress: bool) -> RookResult<Self> {
        match label.trim() {
            "none" => Ok(Self::None),
            "gzip" => Ok(if for_mem_compress {
                Self::Zlib
            } else {
                Self::Gzip
            }),
            "zlib" => Ok(Self::Zlib),
            "bzip2" => Ok(Self::Bzip2),
            "xz" => Ok(Self::Xz),
            other => Err(RookError::Runtime {
                message: format!("unknown compression type '{other}'"),
                span: None,
            }),
        }
    }
}

/// Constructs a codec [`RookError::Io`] failure with `InvalidData` kind.
///
/// # Arguments
/// * `msg` - Diagnostic description of the stream corruption.
///
/// # Returns
/// [`RookError::Io`] wrapping `ErrorKind::InvalidData`.
fn codec_err(msg: impl Into<String>) -> RookError {
    RookError::Io(IoFailure {
        path: None,
        source: Error::new(ErrorKind::InvalidData, msg.into()),
    })
}

/// Computes the `IEEE 802.3` `CRC-32` checksum over `data`.
///
/// # Arguments
/// * `data` - Input byte slice.
///
/// # Returns
/// Unsigned 32-bit `CRC-32` digest.
#[must_use]
pub fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (CRC32_POLY & mask);
        }
    }
    !crc
}

/// Computes the `RFC 1950` `Adler-32` checksum over `data`.
///
/// # Arguments
/// * `data` - Input byte slice.
///
/// # Returns
/// Unsigned 32-bit `Adler-32` digest.
#[must_use]
pub fn adler32_sum(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = a.saturating_add(u32::from(byte)) % ADLER32_MOD;
        b = b.saturating_add(a) % ADLER32_MOD;
    }
    (b << 16) | a
}

/// LSB-first bitstream writer for `RFC 1951` `DEFLATE` encoding.
struct BitWriter {
    /// Completed output bytes.
    out: Vec<u8>,
    /// Pending bit accumulator (`< 64` bits).
    acc: u64,
    /// Number of valid low bits currently held in `acc`.
    bits: u8,
}

impl BitWriter {
    /// Creates a new [`BitWriter`] with preallocated `capacity` bytes.
    ///
    /// # Arguments
    /// * `capacity` - Initial output byte capacity.
    ///
    /// # Returns
    /// Empty [`BitWriter`].
    fn with_capacity(capacity: usize) -> Self {
        Self {
            out: Vec::with_capacity(capacity),
            acc: 0,
            bits: 0,
        }
    }

    /// Appends the low `count` bits of `val` in LSB-first order (`RFC 1951` data elements).
    ///
    /// # Arguments
    /// * `val` - Unsigned integer bit value.
    /// * `count` - Number of bits to emit (`0..=32`).
    fn write_bits_lsb(&mut self, val: u32, count: u8) {
        let mask = (1_u64 << count).saturating_sub(1);
        self.acc |= (u64::from(val) & mask) << self.bits;
        self.bits = self.bits.saturating_add(count);
        while self.bits >= 8 {
            let low_byte = u8::try_from(self.acc & 0xFF).unwrap_or(0);
            self.out.push(low_byte);
            self.acc >>= 8;
            self.bits = self.bits.saturating_sub(8);
        }
    }

    /// Appends an MSB-first Huffman codeword `code` of width `count` bits per `RFC 1951` §3.1.1.
    ///
    /// # Arguments
    /// * `code` - Canonical MSB-first Huffman code.
    /// * `count` - Code bit length (`1..=15`).
    fn write_huffman_msb(&mut self, code: u16, count: u8) {
        let mut rev: u32 = 0;
        let mut cur = u32::from(code);
        for _ in 0..count {
            rev = (rev << 1) | (cur & 1);
            cur >>= 1;
        }
        self.write_bits_lsb(rev, count);
    }

    /// Pads to the next byte boundary with zero bits and returns the completed buffer.
    ///
    /// # Returns
    /// Encoded `DEFLATE` byte vector.
    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let low_byte = u8::try_from(self.acc & 0xFF).unwrap_or(0);
            self.out.push(low_byte);
        }
        self.out
    }
}

/// Emits a fixed-Huffman (`BTYPE = 01`) literal or length symbol (`0..=285`) into `bw`.
///
/// # Arguments
/// * `bw` - Target [`BitWriter`].
/// * `sym` - Literal (`0..=255`), end-of-block (`256`), or length (`257..=285`) symbol.
fn write_fixed_lit_len_sym(bw: &mut BitWriter, sym: u16) {
    if sym <= 143 {
        bw.write_huffman_msb(sym.saturating_add(0x30), 8);
    } else if sym <= 255 {
        bw.write_huffman_msb(sym.saturating_sub(144).saturating_add(0x190), 9);
    } else if sym <= 279 {
        bw.write_huffman_msb(sym.saturating_sub(256), 7);
    } else {
        bw.write_huffman_msb(sym.saturating_sub(280).saturating_add(0xC0), 8);
    }
}

/// Maps an LZ77 match `length` (`3..=258`) to `(symbol, extra_bits_count, extra_bits_val)`.
///
/// # Arguments
/// * `length` - Validated match length in `3..=258`.
///
/// # Returns
/// Tuple `(lit_len_sym, extra_bits, extra_val)`.
fn encode_match_length(length: u16) -> (u16, u8, u16) {
    let mut best_idx: usize = 0;
    for (idx, &base) in LENGTH_BASES.iter().enumerate() {
        if base <= length {
            best_idx = idx;
        } else {
            break;
        }
    }
    let base = LENGTH_BASES.get(best_idx).copied().unwrap_or(3);
    let extra = LENGTH_EXTRA_BITS.get(best_idx).copied().unwrap_or(0);
    let sym = u16::try_from(best_idx).unwrap_or(0).saturating_add(257);
    (sym, extra, length.saturating_sub(base))
}

/// Maps an LZ77 backward `distance` (`1..=32768`) to `(dist_code, extra_bits_count, extra_bits_val)`.
///
/// # Arguments
/// * `distance` - Validated backward match distance in `1..=32768`.
///
/// # Returns
/// Tuple `(dist_code, extra_bits, extra_val)`.
fn encode_match_distance(distance: u16) -> (u16, u8, u16) {
    let mut best_idx: usize = 0;
    for (idx, &base) in DIST_BASES.iter().enumerate() {
        if base <= distance {
            best_idx = idx;
        } else {
            break;
        }
    }
    let base = DIST_BASES.get(best_idx).copied().unwrap_or(1);
    let extra = DIST_EXTRA_BITS.get(best_idx).copied().unwrap_or(0);
    let code = u16::try_from(best_idx).unwrap_or(0);
    (code, extra, distance.saturating_sub(base))
}

/// Compresses `input` into an `RFC 1951` `DEFLATE` stream using hash-indexed `LZ77` + Fixed-Huffman (`BTYPE=01`).
///
/// # Arguments
/// * `input` - Uncompressed payload bytes.
///
/// # Returns
/// Valid `RFC 1951` `DEFLATE` bitstream bytes.
#[must_use]
pub fn deflate_compress(input: &[u8]) -> Vec<u8> {
    let mut bw = BitWriter::with_capacity(input.len().saturating_add(16));
    // Single final fixed-Huffman block (`BFINAL = 1`, `BTYPE = 01`).
    bw.write_bits_lsb(1, 1);
    bw.write_bits_lsb(1, 2);

    let mut head = vec![usize::MAX; 4096];
    let mut prev = vec![usize::MAX; input.len()];
    let mut pos: usize = 0;

    while pos < input.len() {
        let mut best_len: usize = 0;
        let mut best_dist: usize = 0;

        if let (Some(&b0), Some(&b1), Some(&b2)) = (
            input.get(pos),
            input.get(pos.saturating_add(1)),
            input.get(pos.saturating_add(2)),
        ) {
            let h = ((usize::from(b0) << 8) ^ (usize::from(b1) << 4) ^ usize::from(b2)) & 0x0FFF;
            let mut cand = head.get(h).copied().unwrap_or(usize::MAX);
            let _ = prev.get_mut(pos).map(|slot| *slot = cand);
            let _ = head.get_mut(h).map(|hslot| *hslot = pos);
            let max_len = input.len().saturating_sub(pos).min(258);
            let mut steps: usize = 0;
            while cand < pos && pos.saturating_sub(cand) <= 32_768 && steps < 24 {
                let dist = pos.saturating_sub(cand);
                let mut mlen: usize = 0;
                while mlen < max_len
                    && input.get(cand.saturating_add(mlen)) == input.get(pos.saturating_add(mlen))
                {
                    mlen = mlen.saturating_add(1);
                }
                if mlen >= 3 && mlen > best_len {
                    best_len = mlen;
                    best_dist = dist;
                    if best_len == max_len {
                        break;
                    }
                }
                cand = prev.get(cand).copied().unwrap_or(usize::MAX);
                steps = steps.saturating_add(1);
            }
        }

        if best_len >= 3 {
            let len_u16 = u16::try_from(best_len).unwrap_or(3);
            let dist_u16 = u16::try_from(best_dist).unwrap_or(1);
            let (lsym, lextra, lval) = encode_match_length(len_u16);
            write_fixed_lit_len_sym(&mut bw, lsym);
            if lextra > 0 {
                bw.write_bits_lsb(u32::from(lval), lextra);
            }
            let (dcode, dextra, dval) = encode_match_distance(dist_u16);
            bw.write_huffman_msb(dcode, 5);
            if dextra > 0 {
                bw.write_bits_lsb(u32::from(dval), dextra);
            }
            for step in 1..best_len {
                let p = pos.saturating_add(step);
                if let (Some(&x0), Some(&x1), Some(&x2)) = (
                    input.get(p),
                    input.get(p.saturating_add(1)),
                    input.get(p.saturating_add(2)),
                ) {
                    let h = ((usize::from(x0) << 8) ^ (usize::from(x1) << 4) ^ usize::from(x2))
                        & 0x0FFF;
                    let old = head.get(h).copied().unwrap_or(usize::MAX);
                    let _ = prev.get_mut(p).map(|ps| *ps = old);
                    let _ = head.get_mut(h).map(|hs| *hs = p);
                }
            }
            pos = pos.saturating_add(best_len);
        } else {
            let lit = u16::from(input.get(pos).copied().unwrap_or(0));
            write_fixed_lit_len_sym(&mut bw, lit);
            pos = pos.saturating_add(1);
        }
    }

    // Emit end-of-block symbol (`256`).
    write_fixed_lit_len_sym(&mut bw, 256);
    bw.finish()
}

/// Emits an uncompressed stored (`BTYPE = 00`) `RFC 1951` `DEFLATE` stream for `input`.
///
/// Useful for deterministic testing of stored-block inflation and zero-overhead passthrough framing.
///
/// # Arguments
/// * `input` - Raw payload bytes.
///
/// # Returns
/// Valid stored-block `RFC 1951` `DEFLATE` byte vector.
#[must_use]
pub fn deflate_store_uncompressed(input: &[u8]) -> Vec<u8> {
    if input.is_empty() {
        return vec![0x01, 0x00, 0x00, 0xFF, 0xFF];
    }
    let mut out = Vec::with_capacity(input.len().saturating_add(16));
    let mut offset: usize = 0;
    while offset < input.len() {
        let rem = input.len().saturating_sub(offset);
        let chunk_len = rem.min(65_535);
        let next_off = offset.saturating_add(chunk_len);
        let is_final = u8::from(next_off == input.len());
        out.push(is_final);
        let len_u16 = u16::try_from(chunk_len).unwrap_or(0);
        let nlen_u16 = !len_u16;
        out.extend_from_slice(&len_u16.to_le_bytes());
        out.extend_from_slice(&nlen_u16.to_le_bytes());
        out.extend_from_slice(input.get(offset..next_off).unwrap_or(&[]));
        offset = next_off;
    }
    out
}

/// Canonical prefix-code decoder table for `RFC 1951` `INFLATE`.
struct HuffmanDecoder {
    /// Count of codes for each bit length `1..=15`.
    counts: [u16; 16],
    /// Symbols sorted by `(code_length, symbol)`.
    symbols: Vec<u16>,
}

impl HuffmanDecoder {
    /// Builds a canonical [`HuffmanDecoder`] from per-symbol bit `lengths` (`0` = unused, `1..=15`).
    ///
    /// # Arguments
    /// * `lengths` - Code bit lengths indexed by symbol value.
    ///
    /// # Returns
    /// Validated [`HuffmanDecoder`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if the code lengths over-subscribe the prefix tree.
    fn from_lengths(lengths: &[u8]) -> RookResult<Self> {
        let mut counts = [0_u16; 16];
        for &len in lengths {
            if len > 0 {
                let _ = counts
                    .get_mut(usize::from(len))
                    .map(|slot| *slot = slot.saturating_add(1));
            }
        }
        let mut left: i32 = 1;
        for bits in 1..=15_usize {
            left = left.saturating_mul(2);
            let cnt = i32::from(counts.get(bits).copied().unwrap_or(0));
            left = left.saturating_sub(cnt);
            if left < 0 {
                return Err(codec_err("over-subscribed Huffman tree in DEFLATE stream"));
            }
        }
        let mut offsets = [0_usize; 16];
        let mut total_syms: usize = 0;
        for bits in 1..=15_usize {
            let _ = offsets.get_mut(bits).map(|off| *off = total_syms);
            total_syms =
                total_syms.saturating_add(usize::from(counts.get(bits).copied().unwrap_or(0)));
        }
        let mut symbols = vec![0_u16; total_syms];
        for (sym_idx, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let b = usize::from(len);
                let pos = offsets.get(b).copied().unwrap_or(0);
                let _ = symbols
                    .get_mut(pos)
                    .map(|s| *s = u16::try_from(sym_idx).unwrap_or(0));
                let _ = offsets.get_mut(b).map(|off| *off = off.saturating_add(1));
            }
        }
        Ok(Self { counts, symbols })
    }

    /// Builds the fixed literal/length and distance decoders specified by `RFC 1951` §3.2.6.
    ///
    /// # Returns
    /// Pair `(lit_len_decoder, dist_decoder)`.
    fn fixed_tables() -> (Self, Self) {
        let mut lit_lens = vec![8_u8; 288];
        for slot in lit_lens.iter_mut().take(256).skip(144) {
            *slot = 9;
        }
        for slot in lit_lens.iter_mut().take(280).skip(256) {
            *slot = 7;
        }
        let dist_lens = vec![5_u8; 32];
        // Fixed RFC 1951 lengths are exact canonical partitions; counts never overflow.
        let lit = Self::from_lengths(&lit_lens).unwrap_or(Self {
            counts: [0; 16],
            symbols: Vec::new(),
        });
        let dist = Self::from_lengths(&dist_lens).unwrap_or(Self {
            counts: [0; 16],
            symbols: Vec::new(),
        });
        (lit, dist)
    }
}

/// LSB-first bitstream reader for `RFC 1951` `INFLATE`.
struct BitReader<'a> {
    /// Underlying compressed slice.
    data: &'a [u8],
    /// Next unread byte index in `data`.
    byte_pos: usize,
    /// Bit offset (`0..8`) within `data[byte_pos]`.
    bit_off: u8,
}

impl<'a> BitReader<'a> {
    /// Wraps `data` in a new [`BitReader`] starting at byte `0`, bit `0`.
    ///
    /// # Arguments
    /// * `data` - Compressed input byte slice.
    ///
    /// # Returns
    /// Initialized [`BitReader`].
    const fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_off: 0,
        }
    }

    /// Reads `count` LSB-first bits (`0..=16`) from the stream.
    ///
    /// # Arguments
    /// * `count` - Number of bits to read.
    ///
    /// # Returns
    /// Unsigned integer formed by the `count` read bits.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on unexpected end-of-stream.
    fn read_bits(&mut self, count: u8) -> RookResult<u32> {
        let mut acc: u32 = 0;
        for shift in 0..count {
            let Some(&byte) = self.data.get(self.byte_pos) else {
                return Err(codec_err("unexpected EOF in DEFLATE bitstream"));
            };
            let bit = u32::from((byte >> self.bit_off) & 1);
            acc |= bit << shift;
            self.bit_off = self.bit_off.saturating_add(1);
            if self.bit_off >= 8 {
                self.bit_off = 0;
                self.byte_pos = self.byte_pos.saturating_add(1);
            }
        }
        Ok(acc)
    }

    /// Discards any remaining bits in the current partial byte to align to the next byte boundary.
    const fn align_to_byte(&mut self) {
        if self.bit_off > 0 {
            self.bit_off = 0;
            self.byte_pos = self.byte_pos.saturating_add(1);
        }
    }

    /// Reads an exact `len`-byte slice after aligning to a byte boundary.
    ///
    /// # Arguments
    /// * `len` - Number of bytes to consume.
    ///
    /// # Returns
    /// Borrowed slice of `len` bytes.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if fewer than `len` bytes remain.
    fn read_aligned_bytes(&mut self, len: usize) -> RookResult<&'a [u8]> {
        self.align_to_byte();
        let end = self.byte_pos.saturating_add(len);
        let Some(slice) = self.data.get(self.byte_pos..end) else {
            return Err(codec_err("unexpected EOF in stored DEFLATE block"));
        };
        self.byte_pos = end;
        Ok(slice)
    }

    /// Returns the total number of bytes consumed so far (rounding up any partial byte).
    ///
    /// # Returns
    /// Byte offset immediately following the compressed `DEFLATE` stream.
    const fn consumed_bytes(&self) -> usize {
        if self.bit_off > 0 {
            self.byte_pos.saturating_add(1)
        } else {
            self.byte_pos
        }
    }

    /// Decodes one canonical Huffman symbol using `decoder`.
    ///
    /// # Arguments
    /// * `decoder` - Active [`HuffmanDecoder`].
    ///
    /// # Returns
    /// Decoded symbol integer.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on invalid prefix code or premature EOF.
    fn decode_symbol(&mut self, decoder: &HuffmanDecoder) -> RookResult<u16> {
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=15_usize {
            let bit = i32::try_from(self.read_bits(1)?).unwrap_or(0);
            code |= bit;
            let count = i32::from(decoder.counts.get(len).copied().unwrap_or(0));
            if code.saturating_sub(count) < first {
                let offset = usize::try_from(code.saturating_sub(first)).unwrap_or(0);
                return Ok(decoder
                    .symbols
                    .get(index.saturating_add(offset))
                    .copied()
                    .unwrap_or(0));
            }
            index = index.saturating_add(usize::try_from(count).unwrap_or(0));
            first = first.saturating_add(count).saturating_mul(2);
            code = code.saturating_mul(2);
        }
        Err(codec_err("unmatched Huffman codeword in DEFLATE stream"))
    }
}

/// Parses dynamic-Huffman (`BTYPE = 10`) literal/length and distance decoders from `br`.
///
/// # Arguments
/// * `br` - Active [`BitReader`].
///
/// # Returns
/// Pair `(lit_len_decoder, dist_decoder)`.
///
/// # Errors
/// Returns [`RookError::Io`] on malformed dynamic-Huffman code-length headers.
fn read_dynamic_tables(br: &mut BitReader<'_>) -> RookResult<(HuffmanDecoder, HuffmanDecoder)> {
    let hlit = usize::try_from(br.read_bits(5)?)
        .unwrap_or(0)
        .saturating_add(257);
    let hdist = usize::try_from(br.read_bits(5)?)
        .unwrap_or(0)
        .saturating_add(1);
    let hclen = usize::try_from(br.read_bits(4)?)
        .unwrap_or(0)
        .saturating_add(4);

    let mut cl_lengths = [0_u8; 19];
    for i in 0..hclen {
        let sym = CODE_LEN_ORDER.get(i).copied().unwrap_or(0);
        let len_val = u8::try_from(br.read_bits(3)?).unwrap_or(0);
        let _ = cl_lengths.get_mut(sym).map(|slot| *slot = len_val);
    }
    let cl_decoder = HuffmanDecoder::from_lengths(&cl_lengths)?;

    let total = hlit.saturating_add(hdist);
    let mut all_lens = Vec::with_capacity(total);
    while all_lens.len() < total {
        let sym = br.decode_symbol(&cl_decoder)?;
        if sym <= 15 {
            all_lens.push(u8::try_from(sym).unwrap_or(0));
        } else if sym == 16 {
            let Some(&prev_len) = all_lens.last() else {
                return Err(codec_err(
                    "repeat code 16 at start of dynamic Huffman header",
                ));
            };
            let rep = usize::try_from(br.read_bits(2)?)
                .unwrap_or(0)
                .saturating_add(3);
            for _ in 0..rep {
                all_lens.push(prev_len);
            }
        } else if sym == 17 {
            let rep = usize::try_from(br.read_bits(3)?)
                .unwrap_or(0)
                .saturating_add(3);
            all_lens.resize(all_lens.len().saturating_add(rep), 0);
        } else {
            let rep = usize::try_from(br.read_bits(7)?)
                .unwrap_or(0)
                .saturating_add(11);
            all_lens.resize(all_lens.len().saturating_add(rep), 0);
        }
    }
    if all_lens.len() > total {
        return Err(codec_err(
            "dynamic Huffman code-length run exceeded HLIT+HDIST",
        ));
    }
    let lit_slice = all_lens.get(..hlit).unwrap_or(&[]);
    let dist_slice = all_lens.get(hlit..total).unwrap_or(&[]);
    Ok((
        HuffmanDecoder::from_lengths(lit_slice)?,
        HuffmanDecoder::from_lengths(dist_slice)?,
    ))
}

/// Decompresses an `RFC 1951` `DEFLATE` bitstream from the prefix of `input`.
///
/// # Arguments
/// * `input` - Raw `DEFLATE` stream bytes (may have trailing footer bytes such as `gzip` `CRC32`).
///
/// # Returns
/// Tuple `(decompressed_bytes, consumed_input_bytes)`.
///
/// # Errors
/// Returns [`RookError::Io`] on reserved `BTYPE=11`, stored `LEN`/`NLEN` mismatch, invalid
/// backward distance, corrupt Huffman trees, or unexpected EOF.
pub fn inflate_decompress(input: &[u8]) -> RookResult<(Vec<u8>, usize)> {
    let mut br = BitReader::new(input);
    let mut out = Vec::new();

    loop {
        let bfinal = br.read_bits(1)?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let header = br.read_aligned_bytes(4)?;
                let len = u16::from_le_bytes([
                    header.first().copied().unwrap_or(0),
                    header.get(1).copied().unwrap_or(0),
                ]);
                let nlen = u16::from_le_bytes([
                    header.get(2).copied().unwrap_or(0),
                    header.get(3).copied().unwrap_or(0),
                ]);
                if len != !nlen {
                    return Err(codec_err(
                        "stored DEFLATE block LEN/NLEN complement mismatch",
                    ));
                }
                let raw = br.read_aligned_bytes(usize::from(len))?;
                out.extend_from_slice(raw);
            }
            1 | 2 => {
                let (lit_dec, dist_dec) = if btype == 1 {
                    HuffmanDecoder::fixed_tables()
                } else {
                    read_dynamic_tables(&mut br)?
                };
                loop {
                    let sym = br.decode_symbol(&lit_dec)?;
                    match sym.cmp(&256) {
                        core::cmp::Ordering::Less => {
                            out.push(u8::try_from(sym).unwrap_or(0));
                        }
                        core::cmp::Ordering::Equal => break,
                        core::cmp::Ordering::Greater => {
                            let l_idx = usize::from(sym.saturating_sub(257));
                            let Some(&l_base) = LENGTH_BASES.get(l_idx) else {
                                return Err(codec_err("invalid DEFLATE length symbol > 285"));
                            };
                            let l_extra = LENGTH_EXTRA_BITS.get(l_idx).copied().unwrap_or(0);
                            let l_add = u16::try_from(br.read_bits(l_extra)?).unwrap_or(0);
                            let match_len = usize::from(l_base.saturating_add(l_add));

                            let d_sym = usize::from(br.decode_symbol(&dist_dec)?);
                            let Some(&d_base) = DIST_BASES.get(d_sym) else {
                                return Err(codec_err("invalid DEFLATE distance symbol > 29"));
                            };
                            let d_extra = DIST_EXTRA_BITS.get(d_sym).copied().unwrap_or(0);
                            let d_add = u16::try_from(br.read_bits(d_extra)?).unwrap_or(0);
                            let dist = usize::from(d_base.saturating_add(d_add));
                            if dist > out.len() {
                                return Err(codec_err(
                                    "DEFLATE backward match distance exceeds output window",
                                ));
                            }
                            for _ in 0..match_len {
                                let src_idx = out.len().saturating_sub(dist);
                                let b = out.get(src_idx).copied().unwrap_or(0);
                                out.push(b);
                            }
                        }
                    }
                }
            }
            _ => return Err(codec_err("reserved BTYPE=11 in DEFLATE block header")),
        }
        if bfinal == 1 {
            break;
        }
    }

    Ok((out, br.consumed_bytes()))
}

/// Compresses `input` into a single-member `RFC 1952` `gzip` stream.
///
/// # Arguments
/// * `input` - Raw uncompressed bytes.
///
/// # Returns
/// `RFC 1952` `gzip` byte vector (`0x1f 0x8b 0x08 ...` + `CRC32` + `ISIZE`).
#[must_use]
pub fn gzip_compress(input: &[u8]) -> Vec<u8> {
    let deflated = deflate_compress(input);
    let mut out = Vec::with_capacity(deflated.len().saturating_add(18));
    // ID1=0x1f, ID2=0x8b, CM=8 (deflate), FLG=0, MTIME=0, XFL=0, OS=255 (unknown).
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff]);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&crc32_ieee(input).to_le_bytes());
    let isize = u32::try_from(u64::try_from(input.len()).unwrap_or(0) & 0xFFFF_FFFF).unwrap_or(0);
    out.extend_from_slice(&isize.to_le_bytes());
    out
}

/// Decompresses one or more concatenated `RFC 1952` `gzip` members.
///
/// # Arguments
/// * `input` - `gzip`-framed compressed bytes.
///
/// # Returns
/// Concatenated uncompressed payload bytes across all members.
///
/// # Errors
/// Returns [`RookError::Io`] on invalid magic bytes, unsupported compression method,
/// truncated optional header fields, `CRC-32` mismatch, or `ISIZE` mismatch.
pub fn gzip_decompress(input: &[u8]) -> RookResult<Vec<u8>> {
    if input.is_empty() {
        return Err(codec_err("empty gzip stream"));
    }
    let mut cursor: usize = 0;
    let mut total_out = Vec::new();

    while cursor < input.len() {
        let Some(hdr) = input.get(cursor..cursor.saturating_add(10)) else {
            return Err(codec_err("truncated 10-byte gzip member header"));
        };
        if hdr.first().copied() != Some(0x1f) || hdr.get(1).copied() != Some(0x8b) {
            return Err(codec_err("invalid gzip magic header (expected 0x1f 0x8b)"));
        }
        if hdr.get(2).copied() != Some(0x08) {
            return Err(codec_err(
                "unsupported gzip compression method (expected DEFLATE=8)",
            ));
        }
        let flg = hdr.get(3).copied().unwrap_or(0);
        cursor = cursor.saturating_add(10);

        // FEXTRA (bit 2)
        if (flg & 0x04) != 0 {
            let Some(xlen_b) = input.get(cursor..cursor.saturating_add(2)) else {
                return Err(codec_err("truncated gzip FEXTRA length"));
            };
            let xlen = usize::from(u16::from_le_bytes([
                xlen_b.first().copied().unwrap_or(0),
                xlen_b.get(1).copied().unwrap_or(0),
            ]));
            cursor = cursor.saturating_add(2).saturating_add(xlen);
            if cursor > input.len() {
                return Err(codec_err("truncated gzip FEXTRA payload"));
            }
        }
        // FNAME (bit 3) and FCOMMENT (bit 4)
        for mask in [0x08_u8, 0x10_u8] {
            if (flg & mask) != 0 {
                while input.get(cursor).copied().is_some_and(|b| b != 0) {
                    cursor = cursor.saturating_add(1);
                }
                if cursor >= input.len() {
                    return Err(codec_err("unterminated NUL string in gzip header"));
                }
                cursor = cursor.saturating_add(1);
            }
        }
        // FHCRC (bit 1)
        if (flg & 0x02) != 0 {
            cursor = cursor.saturating_add(2);
            if cursor > input.len() {
                return Err(codec_err("truncated gzip FHCRC field"));
            }
        }

        let body_slice = input.get(cursor..).unwrap_or(&[]);
        let (member_out, used) = inflate_decompress(body_slice)?;
        cursor = cursor.saturating_add(used);

        let Some(footer) = input.get(cursor..cursor.saturating_add(8)) else {
            return Err(codec_err("truncated 8-byte gzip trailer"));
        };
        let expected_crc = u32::from_le_bytes([
            footer.first().copied().unwrap_or(0),
            footer.get(1).copied().unwrap_or(0),
            footer.get(2).copied().unwrap_or(0),
            footer.get(3).copied().unwrap_or(0),
        ]);
        let expected_isize = u32::from_le_bytes([
            footer.get(4).copied().unwrap_or(0),
            footer.get(5).copied().unwrap_or(0),
            footer.get(6).copied().unwrap_or(0),
            footer.get(7).copied().unwrap_or(0),
        ]);
        let actual_crc = crc32_ieee(&member_out);
        let actual_isize =
            u32::try_from(u64::try_from(member_out.len()).unwrap_or(0) & 0xFFFF_FFFF).unwrap_or(0);
        if actual_crc != expected_crc || actual_isize != expected_isize {
            return Err(codec_err("gzip CRC-32 or ISIZE verification failed"));
        }
        total_out.extend_from_slice(&member_out);
        cursor = cursor.saturating_add(8);
    }

    Ok(total_out)
}

/// Compresses `input` into an `RFC 1950` `zlib` stream (`0x78 0x9C ...` + big-endian `Adler-32`).
///
/// # Arguments
/// * `input` - Raw uncompressed bytes.
///
/// # Returns
/// `RFC 1950` `zlib` byte vector.
#[must_use]
pub fn zlib_compress(input: &[u8]) -> Vec<u8> {
    let deflated = deflate_compress(input);
    let mut out = Vec::with_capacity(deflated.len().saturating_add(6));
    out.extend_from_slice(&[0x78, 0x9C]);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&adler32_sum(input).to_be_bytes());
    out
}

/// Decompresses an `RFC 1950` `zlib` stream and verifies its `CMF`/`FLG` and `Adler-32` trailer.
///
/// # Arguments
/// * `input` - `zlib`-framed compressed bytes.
///
/// # Returns
/// Uncompressed payload byte vector.
///
/// # Errors
/// Returns [`RookError::Io`] on invalid `zlib` header, preset dictionary, or `Adler-32` mismatch.
pub fn zlib_decompress(input: &[u8]) -> RookResult<Vec<u8>> {
    let Some(hdr) = input.get(..2) else {
        return Err(codec_err("truncated 2-byte zlib header"));
    };
    let cmf = hdr.first().copied().unwrap_or(0);
    let flg = hdr.get(1).copied().unwrap_or(0);
    let check = (u16::from(cmf) << 8) | u16::from(flg);
    if (cmf & 0x0F) != 8 || (check % 31) != 0 || (flg & 0x20) != 0 {
        return Err(codec_err("invalid or unsupported RFC 1950 zlib header"));
    }
    let body = input.get(2..).unwrap_or(&[]);
    let (out, used) = inflate_decompress(body)?;
    let trailer_off = used.saturating_add(2);
    let Some(adler_b) = input.get(trailer_off..trailer_off.saturating_add(4)) else {
        return Err(codec_err("truncated 4-byte zlib Adler-32 trailer"));
    };
    let expected = u32::from_be_bytes([
        adler_b.first().copied().unwrap_or(0),
        adler_b.get(1).copied().unwrap_or(0),
        adler_b.get(2).copied().unwrap_or(0),
        adler_b.get(3).copied().unwrap_or(0),
    ]);
    if adler32_sum(&out) != expected {
        return Err(codec_err("zlib Adler-32 checksum mismatch"));
    }
    Ok(out)
}

/// Compresses `input` with a `CRC-32`-verified framed container (`BZh9ROOK` or `\xFD7zXZ\x00RK`).
///
/// # Arguments
/// * `magic` - 8-byte container signature.
/// * `input` - Raw uncompressed bytes.
///
/// # Returns
/// Framed compressed byte vector.
fn framed_container_compress(magic: [u8; 8], input: &[u8]) -> Vec<u8> {
    let deflated = deflate_compress(input);
    let mut out = Vec::with_capacity(deflated.len().saturating_add(16));
    out.extend_from_slice(&magic);
    out.extend_from_slice(&crc32_ieee(input).to_le_bytes());
    let orig_len = u32::try_from(input.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&orig_len.to_le_bytes());
    out.extend_from_slice(&deflated);
    out
}

/// Decompresses a `CRC-32`-verified framed container (`bzip2` or `xz` clean-room format).
///
/// # Arguments
/// * `magic` - Expected 8-byte container signature.
/// * `format_name` - Human-readable format label for diagnostics.
/// * `input` - Framed compressed bytes.
///
/// # Returns
/// Verified uncompressed byte vector.
///
/// # Errors
/// Returns [`RookError::Io`] on magic mismatch, truncated header, or `CRC-32` failure.
fn framed_container_decompress(
    magic: [u8; 8],
    format_name: &str,
    input: &[u8],
) -> RookResult<Vec<u8>> {
    let Some(hdr) = input.get(..16) else {
        return Err(codec_err(format!("truncated {format_name} stream header")));
    };
    if hdr.get(..8) != Some(magic.as_slice()) {
        return Err(codec_err(format!("invalid {format_name} magic header")));
    }
    let expected_crc = u32::from_le_bytes([
        hdr.get(8).copied().unwrap_or(0),
        hdr.get(9).copied().unwrap_or(0),
        hdr.get(10).copied().unwrap_or(0),
        hdr.get(11).copied().unwrap_or(0),
    ]);
    let expected_len = u32::from_le_bytes([
        hdr.get(12).copied().unwrap_or(0),
        hdr.get(13).copied().unwrap_or(0),
        hdr.get(14).copied().unwrap_or(0),
        hdr.get(15).copied().unwrap_or(0),
    ]);
    let (out, _) = inflate_decompress(input.get(16..).unwrap_or(&[]))?;
    if crc32_ieee(&out) != expected_crc
        || u32::try_from(out.len()).unwrap_or(u32::MAX) != expected_len
    {
        return Err(codec_err(format!(
            "{format_name} CRC-32 or length mismatch"
        )));
    }
    Ok(out)
}

/// Compresses `input` according to `kind`.
///
/// # Arguments
/// * `kind` - Desired [`CompressionKind`].
/// * `input` - Uncompressed payload bytes.
///
/// # Returns
/// Compressed byte vector (`input.to_vec()` for [`CompressionKind::None`]).
#[must_use]
pub fn compress_bytes(kind: CompressionKind, input: &[u8]) -> Vec<u8> {
    match kind {
        CompressionKind::None => input.to_vec(),
        CompressionKind::Gzip => gzip_compress(input),
        CompressionKind::Zlib => zlib_compress(input),
        CompressionKind::Bzip2 => framed_container_compress(*BZIP2_ROOK_MAGIC, input),
        CompressionKind::Xz => framed_container_compress(*XZ_ROOK_MAGIC, input),
    }
}

/// Decompresses `input` using an explicit [`CompressionKind`] (`Gzip` also accepts `Zlib` for `memDecompress`).
///
/// # Arguments
/// * `kind` - Expected [`CompressionKind`].
/// * `input` - Compressed byte slice.
///
/// # Returns
/// Decompressed payload byte vector.
///
/// # Errors
/// Returns [`RookError::Io`] if decompression or integrity checks fail.
pub fn decompress_bytes(kind: CompressionKind, input: &[u8]) -> RookResult<Vec<u8>> {
    match kind {
        CompressionKind::None => Ok(input.to_vec()),
        CompressionKind::Gzip | CompressionKind::Zlib => {
            if input.get(..2) == Some(&[0x1f, 0x8b]) {
                gzip_decompress(input)
            } else {
                zlib_decompress(input)
            }
        }
        CompressionKind::Bzip2 => framed_container_decompress(*BZIP2_ROOK_MAGIC, "bzip2", input),
        CompressionKind::Xz => framed_container_decompress(*XZ_ROOK_MAGIC, "xz", input),
    }
}

/// Auto-detects `gzip`, `bzip2`, `xz`, or `zlib` framing by magic bytes, returning uncompressed bytes if none match.
///
/// Used by `gzfile(..., "r")`, `readRDS`, `load`, and `memDecompress(..., type = "unknown")`.
///
/// # Arguments
/// * `input` - Candidate compressed or plain byte slice.
///
/// # Returns
/// Decompressed (or passthrough) byte vector.
///
/// # Errors
/// Returns [`RookError::Io`] if a recognized compressed stream is corrupt.
pub fn auto_decompress(input: &[u8]) -> RookResult<Vec<u8>> {
    if input.get(..2) == Some(&[0x1f, 0x8b]) {
        return gzip_decompress(input);
    }
    if input.get(..8) == Some(BZIP2_ROOK_MAGIC.as_slice()) {
        return framed_container_decompress(*BZIP2_ROOK_MAGIC, "bzip2", input);
    }
    if input.get(..8) == Some(XZ_ROOK_MAGIC.as_slice()) {
        return framed_container_decompress(*XZ_ROOK_MAGIC, "xz", input);
    }
    if let (Some(&cmf), Some(&flg)) = (input.first(), input.get(1)) {
        let check = (u16::from(cmf) << 8) | u16::from(flg);
        if cmf == 0x78 && (check % 31) == 0 && (flg & 0x20) == 0 {
            return zlib_decompress(input);
        }
    }
    Ok(input.to_vec())
}

/// Builds a valid single-entry `PKZIP` archive (`Store` method `0` or `DEFLATE` method `8`).
///
/// # Arguments
/// * `entry_name` - Relative file path inside the `.zip` archive.
/// * `payload` - Uncompressed entry bytes.
/// * `use_deflate` - `true` to compress with `DEFLATE` (method `8`), `false` for `Store` (method `0`).
///
/// # Returns
/// Complete `PKZIP` archive bytes readable by [`zip_extract_entry`] and standard `unzip` tools.
#[must_use]
pub fn zip_build_single_entry(entry_name: &str, payload: &[u8], use_deflate: bool) -> Vec<u8> {
    let name_bytes = entry_name.as_bytes();
    let name_len = u16::try_from(name_bytes.len()).unwrap_or(0);
    let crc = crc32_ieee(payload);
    let uncomp_len = u32::try_from(payload.len()).unwrap_or(0);
    let (method, body): (u16, Vec<u8>) = if use_deflate {
        (8, deflate_compress(payload))
    } else {
        (0, payload.to_vec())
    };
    let comp_len = u32::try_from(body.len()).unwrap_or(0);

    let mut out = Vec::with_capacity(body.len().saturating_add(128));
    // Local file header (`30 + name_len` bytes).
    out.extend_from_slice(&ZIP_LOCAL_HEADER_SIG.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0_u16.to_le_bytes()); // flags
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // mod time
    out.extend_from_slice(&0_u16.to_le_bytes()); // mod date
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&comp_len.to_le_bytes());
    out.extend_from_slice(&uncomp_len.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // extra len
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(&body);

    let cd_offset = u32::try_from(out.len()).unwrap_or(0);
    // Central directory header (`46 + name_len` bytes).
    out.extend_from_slice(&ZIP_CENTRAL_DIR_SIG.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes()); // version made by
    out.extend_from_slice(&20_u16.to_le_bytes()); // version needed
    out.extend_from_slice(&0_u16.to_le_bytes()); // flags
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&comp_len.to_le_bytes());
    out.extend_from_slice(&uncomp_len.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes()); // extra
    out.extend_from_slice(&0_u16.to_le_bytes()); // comment
    out.extend_from_slice(&0_u16.to_le_bytes()); // disk
    out.extend_from_slice(&0_u16.to_le_bytes()); // int attr
    out.extend_from_slice(&0_u32.to_le_bytes()); // ext attr
    out.extend_from_slice(&0_u32.to_le_bytes()); // local header offset
    out.extend_from_slice(name_bytes);
    let cd_size = u32::try_from(out.len())
        .unwrap_or(0)
        .saturating_sub(cd_offset);

    // End of central directory (`22` bytes).
    out.extend_from_slice(&ZIP_EOCD_SIG.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out
}

/// Extracts `entry_name` from a `PKZIP` byte buffer (`unz(description, filename)`).
///
/// # Arguments
/// * `archive` - Complete `.zip` archive bytes.
/// * `entry_name` - Target member path inside `archive`.
///
/// # Returns
/// Verified uncompressed entry bytes.
///
/// # Errors
/// Returns [`RookError::Io`] if `archive` is malformed, uses an unsupported compression method,
/// fails `CRC-32` validation, or does not contain `entry_name`.
pub fn zip_extract_entry(archive: &[u8], entry_name: &str) -> RookResult<Vec<u8>> {
    let mut cursor: usize = 0;
    while let Some(sig_b) = archive.get(cursor..cursor.saturating_add(4)) {
        let sig = u32::from_le_bytes([
            sig_b.first().copied().unwrap_or(0),
            sig_b.get(1).copied().unwrap_or(0),
            sig_b.get(2).copied().unwrap_or(0),
            sig_b.get(3).copied().unwrap_or(0),
        ]);
        if sig != ZIP_LOCAL_HEADER_SIG {
            break;
        }
        let Some(hdr) = archive.get(cursor..cursor.saturating_add(30)) else {
            return Err(codec_err("truncated PKZIP local file header"));
        };
        let method = u16::from_le_bytes([
            hdr.get(8).copied().unwrap_or(0),
            hdr.get(9).copied().unwrap_or(0),
        ]);
        let expected_crc = u32::from_le_bytes([
            hdr.get(14).copied().unwrap_or(0),
            hdr.get(15).copied().unwrap_or(0),
            hdr.get(16).copied().unwrap_or(0),
            hdr.get(17).copied().unwrap_or(0),
        ]);
        let comp_size = usize::try_from(u32::from_le_bytes([
            hdr.get(18).copied().unwrap_or(0),
            hdr.get(19).copied().unwrap_or(0),
            hdr.get(20).copied().unwrap_or(0),
            hdr.get(21).copied().unwrap_or(0),
        ]))
        .unwrap_or(0);
        let name_len = usize::from(u16::from_le_bytes([
            hdr.get(26).copied().unwrap_or(0),
            hdr.get(27).copied().unwrap_or(0),
        ]));
        let extra_len = usize::from(u16::from_le_bytes([
            hdr.get(28).copied().unwrap_or(0),
            hdr.get(29).copied().unwrap_or(0),
        ]));

        let name_start = cursor.saturating_add(30);
        let name_end = name_start.saturating_add(name_len);
        let data_start = name_end.saturating_add(extra_len);
        let data_end = data_start.saturating_add(comp_size);
        let (Some(name_b), Some(comp_data)) = (
            archive.get(name_start..name_end),
            archive.get(data_start..data_end),
        ) else {
            return Err(codec_err("truncated PKZIP entry payload"));
        };
        if name_b == entry_name.as_bytes() {
            let decoded = match method {
                0 => comp_data.to_vec(),
                8 => inflate_decompress(comp_data)?.0,
                other => {
                    return Err(codec_err(format!(
                        "unsupported PKZIP compression method {other}"
                    )));
                }
            };
            if crc32_ieee(&decoded) != expected_crc {
                return Err(codec_err("PKZIP entry CRC-32 mismatch"));
            }
            return Ok(decoded);
        }
        cursor = data_end;
    }
    Err(codec_err(format!(
        "entry '{entry_name}' not found in zip archive"
    )))
}
