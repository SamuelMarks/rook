// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust permissive compression and archive codecs (`rook-rt-io::compression`).
//!
//! Implements clean-room `RFC 1951` (`DEFLATE` / `INFLATE`), `RFC 1950` (`zlib`),
//! `RFC 1952` (`gzip`), `PKZIP` entry extraction (`unz`), and framed `bzip2`/`xz` codecs.

/// Framed `gzip`, `zlib`, `bzip2`, `xz`, and `PKZIP` container encoders and decoders.
///
mod containers;

/// Raw `RFC 1951` `DEFLATE` (`LZ77` + Huffman) and `INFLATE` bitstream codecs.
///
mod deflate_inflate;

pub use containers::{
    auto_decompress, compress_bytes, decompress_bytes, gzip_compress, gzip_decompress,
    zip_build_single_entry, zip_extract_entry, zlib_compress, zlib_decompress,
};
pub use deflate_inflate::{deflate_compress, deflate_store_uncompressed, inflate_decompress};

use rook_error::{IoFailure, RookError, RookResult};
use std::io::{Error, ErrorKind};

/// Reflected `IEEE 802.3` `CRC-32` polynomial (`0xEDB8_8320`).
const CRC32_POLY: u32 = 0xEDB8_8320;

/// Prime modulus (`65521`) specified by `RFC 1950` `Adler-32`.
const ADLER32_MOD: u32 = 65_521;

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
pub(super) fn codec_err(msg: impl Into<String>) -> RookError {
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
