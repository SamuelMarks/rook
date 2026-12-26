// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Framed `gzip`, `zlib`, `bzip2`/`xz`, and `PKZIP` containers (`rook-rt-io::compression::containers`).

use super::deflate_inflate::{deflate_compress, inflate_decompress};
use super::{CompressionKind, adler32_sum, codec_err, crc32_ieee};
use rook_error::RookResult;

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

/// Compresses `input` into a single-member `RFC 1952` `gzip` stream.
///
/// # Arguments
/// * `input` - Raw uncompressed bytes.
///
/// # Returns
/// `RFC 1952` `gzip` byte vector (`0x1f 0x8b 0x08 ...` + `CRC-32` + `ISIZE`).
#[must_use]
pub fn gzip_compress(input: &[u8]) -> Vec<u8> {
    let deflated = deflate_compress(input);
    let mut out = Vec::with_capacity(deflated.len().saturating_add(18));
    out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff]);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&crc32_ieee(input).to_le_bytes());
    let isize = u32::try_from(u64::try_from(input.len()).unwrap_or(0) & 0xFFFF_FFFF).unwrap_or(0);
    out.extend_from_slice(&isize.to_le_bytes());
    out
}

/// Advances `cursor` past optional `FEXTRA`, `FNAME`, `FCOMMENT`, and `FHCRC` `gzip` header fields.
///
/// # Arguments
/// * `input` - Complete `gzip` byte stream.
/// * `flg` - `RFC 1952` header `FLG` byte.
/// * `start_cursor` - Offset immediately following the 10-byte fixed `gzip` header.
///
/// # Returns
/// Byte offset of the `DEFLATE` member payload.
///
/// # Errors
/// Returns [`rook_error::RookError::Io`] if any flagged optional header field is truncated or unterminated.
fn skip_gzip_optional_headers(input: &[u8], flg: u8, start_cursor: usize) -> RookResult<usize> {
    let mut cursor = start_cursor;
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
    if (flg & 0x02) != 0 {
        cursor = cursor.saturating_add(2);
        if cursor > input.len() {
            return Err(codec_err("truncated gzip FHCRC field"));
        }
    }
    Ok(cursor)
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
/// Returns [`rook_error::RookError::Io`] on invalid magic bytes, unsupported compression method,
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
        cursor = skip_gzip_optional_headers(input, flg, cursor.saturating_add(10))?;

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
/// Returns [`rook_error::RookError::Io`] on invalid `zlib` header, preset dictionary, or `Adler-32` mismatch.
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
/// Returns [`rook_error::RookError::Io`] on magic mismatch, truncated header, or `CRC-32` failure.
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

/// Decompresses `input` using an explicit [`CompressionKind`].
///
/// [`CompressionKind::Gzip`] also accepts `RFC 1950` `zlib` framing for `memDecompress`.
///
/// # Arguments
/// * `kind` - Expected [`CompressionKind`].
/// * `input` - Compressed byte slice.
///
/// # Returns
/// Decompressed payload byte vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Io`] if decompression or integrity checks fail.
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

/// Auto-detects `gzip`, `bzip2`, `xz`, or `zlib` framing, returning uncompressed bytes if none match.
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
/// Returns [`rook_error::RookError::Io`] if a recognized compressed stream is corrupt.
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
    out.extend_from_slice(&ZIP_LOCAL_HEADER_SIG.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&comp_len.to_le_bytes());
    out.extend_from_slice(&uncomp_len.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(name_bytes);
    out.extend_from_slice(&body);

    let cd_offset = u32::try_from(out.len()).unwrap_or(0);
    out.extend_from_slice(&ZIP_CENTRAL_DIR_SIG.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&20_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&comp_len.to_le_bytes());
    out.extend_from_slice(&uncomp_len.to_le_bytes());
    out.extend_from_slice(&name_len.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(name_bytes);
    let cd_size = u32::try_from(out.len())
        .unwrap_or(0)
        .saturating_sub(cd_offset);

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
/// Returns [`rook_error::RookError::Io`] if `archive` is malformed, uses an unsupported compression method,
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
