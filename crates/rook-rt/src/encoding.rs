// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 character encoding metadata and cross-platform `iconv` transcoding.
//!
//! Implements `UTF-8`/`latin1`/`bytes` validation, `utf8ToInt` / `intToUtf8` codecs, and pure-Rust
//! `iconv` across Linux, macOS, Windows `MSVC`, and freestanding `WebAssembly`.

use rook_core::EncodingTag;
use rook_error::{RookError, RookResult};

/// Sorted canonical list of character encodings supported by [`CanonicalCharset`] and `iconvlist()`.
pub const ICONV_SUPPORTED_LIST: &[&str] = &[
    "ASCII",
    "CP1252",
    "ISO-8859-1",
    "UTF-16",
    "UTF-16BE",
    "UTF-16LE",
    "UTF-32",
    "UTF-32BE",
    "UTF-32LE",
    "UTF-8",
    "Windows-1252",
    "latin1",
];

/// Canonical character-set codec supported by clean-room `iconv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CanonicalCharset {
    /// RFC-3629 `UTF-8` (`""` native R 4.6 session encoding, `"UTF-8"`, `"UTF8"`).
    Utf8,
    /// 7-bit `US-ASCII` (`"ASCII"`, `"US-ASCII"`, `"C"`, `"ANSI_X3.4-1968"`).
    Ascii,
    /// `ISO-8859-1` / R `"latin1"` single-byte Western European encoding.
    Latin1,
    /// `Windows-1252` (`"CP1252"`) single-byte Western European encoding (`0x80..=0x9F` printable extensions).
    Windows1252,
    /// Little-endian `UTF-16` without mandatory byte-order mark (`"UTF-16LE"`).
    Utf16Le,
    /// Big-endian `UTF-16` without mandatory byte-order mark (`"UTF-16BE"`).
    Utf16Be,
    /// Byte-order-mark-aware `UTF-16` (`"UTF-16"`: auto-detects `BOM` on decode, emits big-endian with `FE FF` `BOM` on encode).
    Utf16,
    /// Little-endian `UTF-32` (`"UTF-32LE"`).
    Utf32Le,
    /// Big-endian `UTF-32` (`"UTF-32BE"`).
    Utf32Be,
    /// Byte-order-mark-aware `UTF-32` (`"UTF-32"`: auto-detects `BOM` on decode, emits big-endian with `00 00 FE FF` `BOM` on encode).
    Utf32,
}

impl CanonicalCharset {
    /// Resolves an R / IANA charset name (case- and punctuation-insensitive; `""` = native `UTF-8`)
    /// into a [`CanonicalCharset`].
    ///
    /// # Arguments
    /// * `label` - Input encoding label (without `//TRANSLIT` or `//IGNORE` suffixes).
    ///
    /// # Returns
    /// Resolved [`CanonicalCharset`].
    ///
    /// # Errors
    /// Returns [`RookError::EncodingConversionFailed`] (`E1103`) if `label` is unsupported.
    pub fn parse(label: &str) -> RookResult<Self> {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return Ok(Self::Utf8);
        }
        let mut norm = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if !matches!(ch, '-' | '_' | ' ') {
                norm.push(ch.to_ascii_uppercase());
            }
        }
        match norm.as_str() {
            "UTF8" | "NATIVE.ENC" | "NATIVEENC" => Ok(Self::Utf8),
            "ASCII" | "USASCII" | "C" | "POSIX" | "ANSIX3.41968" => Ok(Self::Ascii),
            "LATIN1" | "ISO88591" | "L1" | "CP819" => Ok(Self::Latin1),
            "WINDOWS1252" | "CP1252" | "MSANSI" => Ok(Self::Windows1252),
            "UTF16LE" => Ok(Self::Utf16Le),
            "UTF16BE" => Ok(Self::Utf16Be),
            "UTF16" => Ok(Self::Utf16),
            "UTF32LE" => Ok(Self::Utf32Le),
            "UTF32BE" => Ok(Self::Utf32Be),
            "UTF32" => Ok(Self::Utf32),
            _ => Err(RookError::EncodingConversionFailed {
                from_enc: trimmed.to_owned(),
                to_enc: "CanonicalCharset".to_owned(),
                detail: format!("unsupported encoding '{trimmed}'"),
            }),
        }
    }

    /// Returns the canonical human-readable name for this charset.
    ///
    /// # Returns
    /// Static encoding name matching [`ICONV_SUPPORTED_LIST`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Ascii => "ASCII",
            Self::Latin1 => "latin1",
            Self::Windows1252 => "Windows-1252",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Utf16 => "UTF-16",
            Self::Utf32Le => "UTF-32LE",
            Self::Utf32Be => "UTF-32BE",
            Self::Utf32 => "UTF-32",
        }
    }
}

/// Parsed `to` target specification for `iconv`, capturing `//TRANSLIT` and `//IGNORE` options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconvTargetSpec {
    /// Destination [`CanonicalCharset`].
    pub charset: CanonicalCharset,
    /// Whether `//TRANSLIT` ASCII fallback transliteration is enabled.
    pub translit: bool,
    /// Whether `//IGNORE` silent omission of invalid/unencodable units is enabled.
    pub ignore: bool,
}

impl IconvTargetSpec {
    /// Parses an R `to` argument (e.g., `"UTF-8"`, `"ASCII//TRANSLIT"`, `"latin1//IGNORE"`).
    ///
    /// # Arguments
    /// * `to_label` - Target encoding specification string.
    ///
    /// # Returns
    /// Validated [`IconvTargetSpec`].
    ///
    /// # Errors
    /// Returns [`RookError::EncodingConversionFailed`] (`E1103`) if the base encoding or option suffix is invalid.
    pub fn parse(to_label: &str) -> RookResult<Self> {
        let mut parts = to_label.split("//");
        let base = parts.next().unwrap_or("");
        let charset = CanonicalCharset::parse(base)?;
        let mut translit = false;
        let mut ignore = false;
        for opt in parts {
            if opt.is_empty() {
                continue;
            }
            if opt.eq_ignore_ascii_case("TRANSLIT") {
                translit = true;
            } else if opt.eq_ignore_ascii_case("IGNORE") {
                ignore = true;
            } else {
                return Err(RookError::EncodingConversionFailed {
                    from_enc: "UTF-8".to_owned(),
                    to_enc: to_label.to_owned(),
                    detail: format!("unsupported iconv target option '//{opt}'"),
                });
            }
        }
        Ok(Self {
            charset,
            translit,
            ignore,
        })
    }
}

/// Substitution policy governed by R's `sub` argument in `iconv(x, from, to, sub = NA)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconvSubPolicy {
    /// `sub = NA` (default): any undecodable byte or unrepresentable character yields `NA_character_` (or `NULL` when `toRaw = TRUE`).
    ReturnNa,
    /// `sub = "byte"`: replaces invalid bytes or UTF-8 bytes of unencodable characters with `<xx>` lowercase hex.
    ByteHex,
    /// `sub = "Unicode"`: replaces unencodable Unicode scalar values with `<U+XXXX>` / `<U+XXXXXX>`.
    UnicodeHex,
    /// `sub = "c99"`: replaces unencodable Unicode scalar values with `\uXXXX` / `\UXXXXXXXX`.
    C99Hex,
    /// Arbitrary literal replacement string (e.g., `sub = ""` to delete or `sub = "?"` to substitute `"?"`).
    Literal(
        /// Replacement text inserted for each unconvertible unit.
        String,
    ),
}

impl IconvSubPolicy {
    /// Parses an optional R `sub` string (`None` represents `NA_character_`).
    ///
    /// # Arguments
    /// * `sub_arg` - `None` for `NA`, or `Some(label)` for `"byte"`, `"Unicode"`, `"c99"`, or literal text.
    ///
    /// # Returns
    /// Corresponding [`IconvSubPolicy`].
    #[must_use]
    pub fn from_r_arg(sub_arg: Option<&str>) -> Self {
        match sub_arg {
            None => Self::ReturnNa,
            Some("byte") => Self::ByteHex,
            Some("Unicode") => Self::UnicodeHex,
            Some("c99") => Self::C99Hex,
            Some(lit) => Self::Literal(lit.to_owned()),
        }
    }
}

/// Per-element character representation pairing R's [`EncodingTag`] with exact underlying bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedStringElem {
    /// Declared [`EncodingTag`] (`NativeUtf8`, `Utf8`, `Latin1`, or `Bytes`).
    pub tag: EncodingTag,
    /// Raw byte buffer of the string element.
    pub bytes: Vec<u8>,
}

impl EncodedStringElem {
    /// Constructs an [`EncodedStringElem`] from a valid UTF-8 string slice, marking non-ASCII strings
    /// as [`EncodingTag::Utf8`] and pure-ASCII strings as [`EncodingTag::NativeUtf8`].
    ///
    /// # Arguments
    /// * `s` - Valid UTF-8 string slice.
    ///
    /// # Returns
    /// Initialized [`EncodedStringElem`].
    #[must_use]
    pub fn from_utf8_str(s: &str) -> Self {
        let tag = if s.is_ascii() {
            EncodingTag::NativeUtf8
        } else {
            EncodingTag::Utf8
        };
        Self {
            tag,
            bytes: s.as_bytes().to_vec(),
        }
    }

    /// Constructs an [`EncodedStringElem`] from raw `bytes` and an explicit `tag`, normalizing
    /// pure-ASCII payloads to [`EncodingTag::NativeUtf8`] per R 4.6 rules.
    ///
    /// # Arguments
    /// * `bytes` - Raw string bytes.
    /// * `tag` - Requested [`EncodingTag`].
    ///
    /// # Returns
    /// Normalized [`EncodedStringElem`].
    #[must_use]
    pub fn from_bytes_and_tag(bytes: Vec<u8>, tag: EncodingTag) -> Self {
        let eff_tag = if bytes.is_ascii() {
            EncodingTag::NativeUtf8
        } else {
            tag
        };
        Self {
            tag: eff_tag,
            bytes,
        }
    }

    /// Returns the effective R `Encoding(x)` tag (`"unknown"` whenever all bytes are `< 0x80`).
    ///
    /// # Returns
    /// Effective [`EncodingTag`].
    #[must_use]
    pub fn effective_tag(&self) -> EncodingTag {
        if self.bytes.is_ascii() {
            EncodingTag::NativeUtf8
        } else {
            self.tag
        }
    }

    /// Relabels `self` with `new_tag` without transcoding `self.bytes` (`Encoding(x) <- value`).
    ///
    /// # Arguments
    /// * `new_tag` - New [`EncodingTag`] assigned to the raw byte sequence.
    ///
    /// # Returns
    /// Relabeled [`EncodedStringElem`].
    #[must_use]
    pub fn with_relabelled_tag(&self, new_tag: EncodingTag) -> Self {
        Self::from_bytes_and_tag(self.bytes.clone(), new_tag)
    }

    /// Implements `validUTF8(x)` on a single element (`true` iff `self.bytes` is valid RFC-3629 `UTF-8`,
    /// regardless of `self.tag`).
    ///
    /// # Returns
    /// `true` iff `self.bytes` forms valid `UTF-8`.
    #[must_use]
    pub fn is_valid_utf8(&self) -> bool {
        core::str::from_utf8(&self.bytes).is_ok()
    }

    /// Implements `validEnc(x)` on a single element under R 4.6 `UTF-8` native session rules.
    ///
    /// # Returns
    /// `true` for all `Latin1` and `Bytes` elements, and `self.is_valid_utf8()` for `Utf8` / `NativeUtf8`.
    #[must_use]
    pub fn is_valid_enc(&self) -> bool {
        match self.effective_tag() {
            EncodingTag::Latin1 | EncodingTag::Bytes => true,
            EncodingTag::NativeUtf8 | EncodingTag::Utf8 => self.is_valid_utf8(),
        }
    }

    /// Converts `self` to `UTF-8` per R 4.6 `enc2utf8(x)` / `enc2native(x)` semantics.
    ///
    /// - `Bytes` elements remain unchanged (`Encoding == "bytes"`).
    /// - `Latin1` elements are transcoded losslessly from `ISO-8859-1` to `UTF-8`.
    /// - Valid `UTF-8` elements are marked [`EncodingTag::Utf8`] (or `NativeUtf8` if pure ASCII).
    /// - Invalid `UTF-8` bytes under `NativeUtf8`/`Utf8` are escaped as `<xx>` hex so output is valid `UTF-8`.
    ///
    /// # Returns
    /// `UTF-8`-normalized [`EncodedStringElem`] (or unchanged `Bytes` element).
    #[must_use]
    pub fn enc_to_utf8(&self) -> Self {
        match self.effective_tag() {
            EncodingTag::Bytes => self.clone(),
            EncodingTag::Latin1 => Self::from_utf8_str(&decode_latin1_to_utf8(&self.bytes)),
            EncodingTag::NativeUtf8 | EncodingTag::Utf8 => core::str::from_utf8(&self.bytes)
                .map_or_else(
                    |_| Self::from_utf8_str(&escape_invalid_utf8_bytes(&self.bytes)),
                    Self::from_utf8_str,
                ),
        }
    }

    /// Produces a valid Rust `String` suitable for `AtomicStorage::Character` display/comparison.
    ///
    /// # Returns
    /// Lossless `UTF-8` string for valid `UTF-8` and `Latin1`, or `<xx>`-escaped `UTF-8` for `Bytes` / invalid sequences.
    #[must_use]
    pub fn display_utf8(&self) -> String {
        match self.effective_tag() {
            EncodingTag::Latin1 => decode_latin1_to_utf8(&self.bytes),
            EncodingTag::NativeUtf8 | EncodingTag::Utf8 => core::str::from_utf8(&self.bytes)
                .map_or_else(
                    |_| escape_invalid_utf8_bytes(&self.bytes),
                    ToOwned::to_owned,
                ),
            EncodingTag::Bytes => escape_non_ascii_bytes(&self.bytes),
        }
    }
}

/// Decodes an `ISO-8859-1` (`latin1`) byte slice losslessly into a `UTF-8` [`String`].
///
/// # Arguments
/// * `bytes` - Raw `ISO-8859-1` bytes (`0x00..=0xFF`).
///
/// # Returns
/// Decoded `UTF-8` [`String`].
#[must_use]
pub fn decode_latin1_to_utf8(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        out.push(char::from(b));
    }
    out
}

/// Escapes invalid `UTF-8` byte sequences inside `bytes` using R's `<xx>` lowercase hex notation
/// while preserving valid `UTF-8` runs verbatim.
///
/// # Arguments
/// * `bytes` - Candidate `UTF-8` byte slice.
///
/// # Returns
/// Valid `UTF-8` [`String`] with `<xx>` escapes for malformed bytes.
#[must_use]
pub fn escape_invalid_utf8_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match core::str::from_utf8(rest) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let up_to = err.valid_up_to();
                let valid_prefix = rest
                    .get(..up_to)
                    .and_then(|s| core::str::from_utf8(s).ok())
                    .unwrap_or("");
                out.push_str(valid_prefix);
                let bad_len = err.error_len().unwrap_or(1).max(1);
                let end_bad = up_to.saturating_add(bad_len).min(rest.len());
                for &b in rest.get(up_to..end_bad).unwrap_or(&[]) {
                    push_hex_byte_angle(&mut out, b);
                }
                rest = rest.get(end_bad..).unwrap_or(&[]);
            }
        }
    }
    out
}

/// Escapes non-printable or non-ASCII bytes (`< 0x20`, `0x7F`, or `>= 0x80`) as `\xhh` for `"bytes"` display.
///
/// # Arguments
/// * `bytes` - Raw byte slice.
///
/// # Returns
/// Valid ASCII [`String`].
#[must_use]
pub fn escape_non_ascii_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if (0x20..0x7F).contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('\\');
            out.push('x');
            push_lower_hex_byte(&mut out, b);
        }
    }
    out
}

/// Appends `<xx>` lowercase hexadecimal byte representation to `dst`.
///
/// # Arguments
/// * `dst` - Destination [`String`].
/// * `byte` - Byte value to format.
fn push_hex_byte_angle(dst: &mut String, byte: u8) {
    dst.push('<');
    push_lower_hex_byte(dst, byte);
    dst.push('>');
}

/// Appends two lowercase hex digits for `byte` to `dst`.
///
/// # Arguments
/// * `dst` - Destination [`String`].
/// * `byte` - Byte value to format.
fn push_lower_hex_byte(dst: &mut String, byte: u8) {
    let hi = byte >> 4_u8;
    let lo = byte & 0x0F_u8;
    dst.push(nibble_to_lower_hex(hi));
    dst.push(nibble_to_lower_hex(lo));
}

/// Converts a 4-bit nibble (`0..=15`) into its lowercase hexadecimal ASCII `char`.
///
/// # Arguments
/// * `nibble` - 4-bit unsigned value (`0..=15`).
///
/// # Returns
/// `'0'..='9'` or `'a'..='f'`.
fn nibble_to_lower_hex(nibble: u8) -> char {
    let ascii = if nibble < 10 {
        b'0'.saturating_add(nibble)
    } else {
        b'a'.saturating_add(nibble.saturating_sub(10))
    };
    char::from(ascii)
}

/// Lookup table for `Windows-1252` (`CP1252`) range `0x80..=0x9F` (`None` for the 5 unassigned code positions).
const CP1252_EXT_TABLE: [Option<char>; 32] = [
    Some('\u{20AC}'), // 0x80 Euro Sign
    None,             // 0x81 Undefined
    Some('\u{201A}'), // 0x82 Single Low-9 Quotation Mark
    Some('\u{0192}'), // 0x83 Latin Small Letter F With Hook
    Some('\u{201E}'), // 0x84 Double Low-9 Quotation Mark
    Some('\u{2026}'), // 0x85 Horizontal Ellipsis
    Some('\u{2020}'), // 0x86 Dagger
    Some('\u{2021}'), // 0x87 Double Dagger
    Some('\u{02C6}'), // 0x88 Modifier Letter Circumflex Accent
    Some('\u{2030}'), // 0x89 Per Mille Sign
    Some('\u{0160}'), // 0x8A Latin Capital Letter S With Caron
    Some('\u{2039}'), // 0x8B Single Left-Pointing Angle Quotation Mark
    Some('\u{0152}'), // 0x8C Latin Capital Ligature OE
    None,             // 0x8D Undefined
    Some('\u{017D}'), // 0x8E Latin Capital Letter Z With Caron
    None,             // 0x8F Undefined
    None,             // 0x90 Undefined
    Some('\u{2018}'), // 0x91 Left Single Quotation Mark
    Some('\u{2019}'), // 0x92 Right Single Quotation Mark
    Some('\u{201C}'), // 0x93 Left Double Quotation Mark
    Some('\u{201D}'), // 0x94 Right Double Quotation Mark
    Some('\u{2022}'), // 0x95 Bullet
    Some('\u{2013}'), // 0x96 En Dash
    Some('\u{2014}'), // 0x97 Em Dash
    Some('\u{02DC}'), // 0x98 Small Tilde
    Some('\u{2122}'), // 0x99 Trade Mark Sign
    Some('\u{0161}'), // 0x9A Latin Small Letter S With Caron
    Some('\u{203A}'), // 0x9B Single Right-Pointing Angle Quotation Mark
    Some('\u{0153}'), // 0x9C Latin Small Ligature OE
    None,             // 0x9D Undefined
    Some('\u{017E}'), // 0x9E Latin Small Letter Z With Caron
    Some('\u{0178}'), // 0x9F Latin Capital Letter Y With Diaeresis
];

/// Maps a Unicode `char` to its `Windows-1252` byte (`Some(u8)`), or `None` if unrepresentable.
///
/// # Arguments
/// * `ch` - Input Unicode scalar value.
///
/// # Returns
/// `Some(byte)` in `Windows-1252`, or `None`.
#[must_use]
pub fn encode_cp1252_char(ch: char) -> Option<u8> {
    let cp = u32::from(ch);
    if cp < 0x80 || (0xA0..=0xFF).contains(&cp) {
        return u8::try_from(cp).ok();
    }
    for (idx, entry) in CP1252_EXT_TABLE.iter().enumerate() {
        if *entry == Some(ch) {
            return u8::try_from(idx.saturating_add(0x80)).ok();
        }
    }
    None
}

/// Decodes raw `bytes` according to `charset` into a sequence of `Ok(char)` scalar values
/// and `Err(u8)` invalid input bytes.
///
/// # Arguments
/// * `bytes` - Raw input byte slice.
/// * `charset` - Source [`CanonicalCharset`].
///
/// # Returns
/// Ordered token stream of decoded characters or offending raw bytes.
#[must_use]
pub fn decode_charset_stream(bytes: &[u8], charset: CanonicalCharset) -> Vec<Result<char, u8>> {
    match charset {
        CanonicalCharset::Utf8 => decode_utf8_stream(bytes),
        CanonicalCharset::Ascii => bytes
            .iter()
            .map(|&b| if b < 0x80 { Ok(char::from(b)) } else { Err(b) })
            .collect(),
        CanonicalCharset::Latin1 => bytes.iter().map(|&b| Ok(char::from(b))).collect(),
        CanonicalCharset::Windows1252 => bytes
            .iter()
            .map(|&b| {
                if (0x80..0xA0).contains(&b) {
                    let idx = usize::from(b.saturating_sub(0x80));
                    CP1252_EXT_TABLE.get(idx).copied().flatten().ok_or(b)
                } else {
                    Ok(char::from(b))
                }
            })
            .collect(),
        CanonicalCharset::Utf16Le => decode_utf16_stream(bytes, false),
        CanonicalCharset::Utf16Be => decode_utf16_stream(bytes, true),
        CanonicalCharset::Utf16 => match (bytes.first().copied(), bytes.get(1).copied()) {
            (Some(0xFE), Some(0xFF)) => decode_utf16_stream(bytes.get(2..).unwrap_or(&[]), true),
            (Some(0xFF), Some(0xFE)) => decode_utf16_stream(bytes.get(2..).unwrap_or(&[]), false),
            _ => decode_utf16_stream(bytes, true),
        },
        CanonicalCharset::Utf32Le => decode_utf32_stream(bytes, false),
        CanonicalCharset::Utf32Be => decode_utf32_stream(bytes, true),
        CanonicalCharset::Utf32 => match (
            bytes.first().copied(),
            bytes.get(1).copied(),
            bytes.get(2).copied(),
            bytes.get(3).copied(),
        ) {
            (Some(0x00), Some(0x00), Some(0xFE), Some(0xFF)) => {
                decode_utf32_stream(bytes.get(4..).unwrap_or(&[]), true)
            }
            (Some(0xFF), Some(0xFE), Some(0x00), Some(0x00)) => {
                decode_utf32_stream(bytes.get(4..).unwrap_or(&[]), false)
            }
            _ => decode_utf32_stream(bytes, true),
        },
    }
}

/// Decodes `UTF-8` bytes into `Ok(char)` tokens and per-byte `Err(u8)` invalid sequences.
///
/// # Arguments
/// * `bytes` - Input `UTF-8` byte slice.
///
/// # Returns
/// Token stream of decoded `char`s and invalid `u8` bytes.
fn decode_utf8_stream(bytes: &[u8]) -> Vec<Result<char, u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match core::str::from_utf8(rest) {
            Ok(valid) => {
                out.extend(valid.chars().map(Ok));
                break;
            }
            Err(err) => {
                let up_to = err.valid_up_to();
                let valid_prefix = rest
                    .get(..up_to)
                    .and_then(|s| core::str::from_utf8(s).ok())
                    .unwrap_or("");
                out.extend(valid_prefix.chars().map(Ok));
                let bad_len = err.error_len().unwrap_or(1).max(1);
                let end_bad = up_to.saturating_add(bad_len).min(rest.len());
                out.extend(
                    rest.get(up_to..end_bad)
                        .unwrap_or(&[])
                        .iter()
                        .copied()
                        .map(Err),
                );
                rest = rest.get(end_bad..).unwrap_or(&[]);
            }
        }
    }
    out
}

/// Decodes `UTF-16` (`big_endian = true` for `BE`, `false` for `LE`) into `Ok(char)` and `Err(u8)` tokens.
///
/// # Arguments
/// * `bytes` - Raw `UTF-16` byte slice.
/// * `big_endian` - `true` for big-endian code units, `false` for little-endian.
///
/// # Returns
/// Token stream of decoded scalar values and malformed bytes.
fn decode_utf16_stream(bytes: &[u8], big_endian: bool) -> Vec<Result<char, u8>> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut idx = 0_usize;
    while let Some(&b0) = bytes.get(idx) {
        let Some(&b1) = bytes.get(idx.saturating_add(1)) else {
            out.push(Err(b0));
            break;
        };
        let u0 = if big_endian {
            u16::from_be_bytes([b0, b1])
        } else {
            u16::from_le_bytes([b0, b1])
        };
        if (0xD800..=0xDBFF).contains(&u0) {
            if let (Some(&b2), Some(&b3)) = (
                bytes.get(idx.saturating_add(2)),
                bytes.get(idx.saturating_add(3)),
            ) {
                let u1 = if big_endian {
                    u16::from_be_bytes([b2, b3])
                } else {
                    u16::from_le_bytes([b2, b3])
                };
                if (0xDC00..=0xDFFF).contains(&u1) {
                    let hi = u32::from(u0.saturating_sub(0xD800));
                    let lo = u32::from(u1.saturating_sub(0xDC00));
                    let cp = 0x1_0000_u32.saturating_add(hi << 10_u32).saturating_add(lo);
                    out.push(Ok(char::from_u32(cp).unwrap_or('\u{FFFD}')));
                    idx = idx.saturating_add(4);
                    continue;
                }
            }
            out.push(Err(b0));
            out.push(Err(b1));
        } else if let Some(ch) = char::from_u32(u32::from(u0)) {
            out.push(Ok(ch));
        } else {
            out.push(Err(b0));
            out.push(Err(b1));
        }
        idx = idx.saturating_add(2);
    }
    out
}

/// Decodes `UTF-32` (`big_endian = true` for `BE`, `false` for `LE`) into `Ok(char)` and `Err(u8)` tokens.
///
/// # Arguments
/// * `bytes` - Raw `UTF-32` byte slice.
/// * `big_endian` - `true` for big-endian 32-bit units, `false` for little-endian.
///
/// # Returns
/// Token stream of decoded scalar values and malformed bytes.
fn decode_utf32_stream(bytes: &[u8], big_endian: bool) -> Vec<Result<char, u8>> {
    let mut out = Vec::with_capacity(bytes.len() / 4);
    let mut idx = 0_usize;
    while idx < bytes.len() {
        let (Some(&b0), Some(&b1), Some(&b2), Some(&b3)) = (
            bytes.get(idx),
            bytes.get(idx.saturating_add(1)),
            bytes.get(idx.saturating_add(2)),
            bytes.get(idx.saturating_add(3)),
        ) else {
            out.extend(bytes.get(idx..).unwrap_or(&[]).iter().copied().map(Err));
            break;
        };
        let cp = if big_endian {
            u32::from_be_bytes([b0, b1, b2, b3])
        } else {
            u32::from_le_bytes([b0, b1, b2, b3])
        };
        if let Some(ch) = char::from_u32(cp) {
            out.push(Ok(ch));
        } else {
            out.extend([Err(b0), Err(b1), Err(b2), Err(b3)]);
        }
        idx = idx.saturating_add(4);
    }
    out
}

/// Appends the encoded byte representation of `ch` in `charset` to `dst`, returning `true` on success
/// or `false` if `ch` cannot be represented in `charset`.
///
/// # Arguments
/// * `ch` - Unicode scalar value to encode.
/// * `charset` - Destination [`CanonicalCharset`].
/// * `dst` - Destination byte buffer.
///
/// # Returns
/// `true` if `ch` was encoded into `dst`, `false` if `ch` is outside `charset`'s repertoire.
pub fn try_encode_char_in_charset(ch: char, charset: CanonicalCharset, dst: &mut Vec<u8>) -> bool {
    match charset {
        CanonicalCharset::Utf8 => {
            let mut buf = [0_u8; 4];
            let s = ch.encode_utf8(&mut buf);
            dst.extend_from_slice(s.as_bytes());
            true
        }
        CanonicalCharset::Ascii => {
            let cp = u32::from(ch);
            if cp < 0x80 {
                dst.push(u8::try_from(cp).unwrap_or(0));
                true
            } else {
                false
            }
        }
        CanonicalCharset::Latin1 => {
            let cp = u32::from(ch);
            u8::try_from(cp).is_ok_and(|b| {
                dst.push(b);
                true
            })
        }
        CanonicalCharset::Windows1252 => encode_cp1252_char(ch).is_some_and(|b| {
            dst.push(b);
            true
        }),
        CanonicalCharset::Utf16Le => {
            let mut buf = [0_u16; 2];
            for &unit in ch.encode_utf16(&mut buf).iter() {
                dst.extend_from_slice(&unit.to_le_bytes());
            }
            true
        }
        CanonicalCharset::Utf16Be | CanonicalCharset::Utf16 => {
            let mut buf = [0_u16; 2];
            for &unit in ch.encode_utf16(&mut buf).iter() {
                dst.extend_from_slice(&unit.to_be_bytes());
            }
            true
        }
        CanonicalCharset::Utf32Le => {
            dst.extend_from_slice(&u32::from(ch).to_le_bytes());
            true
        }
        CanonicalCharset::Utf32Be | CanonicalCharset::Utf32 => {
            dst.extend_from_slice(&u32::from(ch).to_be_bytes());
            true
        }
    }
}

/// Encodes an entire `UTF-8` replacement string `rep` into `charset`, returning `false` if any character
/// in `rep` cannot be represented in `charset`.
///
/// # Arguments
/// * `rep` - Replacement text.
/// * `charset` - Destination [`CanonicalCharset`].
/// * `dst` - Destination byte buffer.
///
/// # Returns
/// `true` if all characters of `rep` were encoded into `dst`.
fn try_encode_str_in_charset(rep: &str, charset: CanonicalCharset, dst: &mut Vec<u8>) -> bool {
    let checkpoint = dst.len();
    for ch in rep.chars() {
        if !try_encode_char_in_charset(ch, charset, dst) {
            dst.truncate(checkpoint);
            return false;
        }
    }
    true
}

/// Clean-room ASCII transliteration table for `iconv(..., to = "...//TRANSLIT")`.
///
/// # Arguments
/// * `ch` - Non-ASCII Unicode scalar value.
///
/// # Returns
/// `Some(ascii_approximation)` when a clean-room Latin/punctuation transliteration exists, else `None`.
#[must_use]
pub const fn transliterate_to_ascii(ch: char) -> Option<&'static str> {
    match ch {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => Some("A"),
        'Æ' => Some("AE"),
        'Ç' | 'Ć' | 'Ĉ' | 'Ċ' | 'Č' => Some("C"),
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ĕ' | 'Ė' | 'Ę' | 'Ě' => Some("E"),
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ĩ' | 'Ī' | 'Ĭ' | 'Į' | 'İ' => Some("I"),
        'Ð' | 'Ď' | 'Đ' => Some("D"),
        'Ñ' | 'Ń' | 'Ņ' | 'Ň' => Some("N"),
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ŏ' | 'Ő' => Some("O"),
        'Œ' => Some("OE"),
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ũ' | 'Ū' | 'Ŭ' | 'Ů' | 'Ű' | 'Ų' => Some("U"),
        'Ý' | 'Ÿ' | 'Ŷ' => Some("Y"),
        'Þ' => Some("TH"),
        'ß' => Some("ss"),
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => Some("a"),
        'æ' => Some("ae"),
        'ç' | 'ć' | 'ĉ' | 'ċ' | 'č' => Some("c"),
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ĕ' | 'ė' | 'ę' | 'ě' => Some("e"),
        'ì' | 'í' | 'î' | 'ï' | 'ĩ' | 'ī' | 'ĭ' | 'į' | 'ı' => Some("i"),
        'ð' | 'ď' | 'đ' => Some("d"),
        'ñ' | 'ń' | 'ņ' | 'ň' => Some("n"),
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ŏ' | 'ő' => Some("o"),
        'œ' => Some("oe"),
        'ù' | 'ú' | 'û' | 'ü' | 'ũ' | 'ū' | 'ŭ' | 'ů' | 'ű' | 'ų' => Some("u"),
        'ý' | 'ÿ' | 'ŷ' => Some("y"),
        'þ' => Some("th"),
        'Ł' => Some("L"),
        'ł' => Some("l"),
        'Ś' | 'Ŝ' | 'Ş' | 'Š' => Some("S"),
        'ś' | 'ŝ' | 'ş' | 'š' => Some("s"),
        'Ź' | 'Ż' | 'Ž' => Some("Z"),
        'ź' | 'ż' | 'ž' => Some("z"),
        '€' => Some("EUR"),
        '£' => Some("GBP"),
        '¥' => Some("JPY"),
        '©' => Some("(C)"),
        '®' => Some("(R)"),
        '™' => Some("(TM)"),
        '–' | '—' | '−' => Some("-"),
        '‘' | '’' | '‚' => Some("'"),
        '“' | '”' | '„' | '«' | '»' => Some("\""),
        '…' => Some("..."),
        '\u{00A0}' => Some(" "),
        _ => None,
    }
}

/// Transcodes a single [`EncodedStringElem`] from `from_opt` (`None` = use element's declared tag or `from` charset)
/// into `target` using `sub` and `mark`.
///
/// # Arguments
/// * `elem` - Input [`EncodedStringElem`].
/// * `explicit_from` - Explicit source [`CanonicalCharset`] when `from != ""`, or `None` when `from == ""` (auto-respects element's `Latin1` vs `UTF-8` mark!).
/// * `target` - Destination [`IconvTargetSpec`].
/// * `sub` - Unconvertible byte/character [`IconvSubPolicy`].
/// * `mark` - Whether to attach R [`EncodingTag`] metadata (`UTF-8` / `latin1` / `bytes`) to output.
///
/// # Returns
/// `Some(EncodedStringElem)` on successful conversion, or `None` when `sub == ReturnNa` and conversion fails.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn iconv_transcode_elem(
    elem: &EncodedStringElem,
    explicit_from: Option<CanonicalCharset>,
    target: IconvTargetSpec,
    sub: &IconvSubPolicy,
    mark: bool,
) -> Option<EncodedStringElem> {
    let source_charset = explicit_from.unwrap_or_else(|| match elem.effective_tag() {
        EncodingTag::Latin1 => CanonicalCharset::Latin1,
        EncodingTag::NativeUtf8 | EncodingTag::Utf8 | EncodingTag::Bytes => CanonicalCharset::Utf8,
    });

    let tokens = decode_charset_stream(&elem.bytes, source_charset);
    let mut out_bytes: Vec<u8> = Vec::with_capacity(elem.bytes.len());
    if !elem.bytes.is_empty() {
        match target.charset {
            CanonicalCharset::Utf16 => out_bytes.extend_from_slice(&[0xFE, 0xFF]),
            CanonicalCharset::Utf32 => out_bytes.extend_from_slice(&[0x00, 0x00, 0xFE, 0xFF]),
            CanonicalCharset::Utf8
            | CanonicalCharset::Ascii
            | CanonicalCharset::Latin1
            | CanonicalCharset::Windows1252
            | CanonicalCharset::Utf16Le
            | CanonicalCharset::Utf16Be
            | CanonicalCharset::Utf32Le
            | CanonicalCharset::Utf32Be => {}
        }
    }

    for tok in tokens {
        match tok {
            Err(bad_byte) => {
                if target.ignore {
                    continue;
                }
                match sub {
                    IconvSubPolicy::ReturnNa => return None,
                    IconvSubPolicy::ByteHex
                    | IconvSubPolicy::UnicodeHex
                    | IconvSubPolicy::C99Hex => {
                        let mut hex = String::with_capacity(4);
                        push_hex_byte_angle(&mut hex, bad_byte);
                        let _ = try_encode_str_in_charset(&hex, target.charset, &mut out_bytes);
                    }
                    IconvSubPolicy::Literal(rep) => {
                        if !try_encode_str_in_charset(rep, target.charset, &mut out_bytes) {
                            return None;
                        }
                    }
                }
            }
            Ok(ch) => {
                if try_encode_char_in_charset(ch, target.charset, &mut out_bytes) {
                    continue;
                }
                if target.translit
                    && let Some(approx) = transliterate_to_ascii(ch)
                {
                    let _ = try_encode_str_in_charset(approx, target.charset, &mut out_bytes);
                    continue;
                }
                if target.ignore {
                    continue;
                }
                match sub {
                    IconvSubPolicy::ReturnNa => return None,
                    IconvSubPolicy::ByteHex => {
                        let mut u8_buf = [0_u8; 4];
                        let s = ch.encode_utf8(&mut u8_buf);
                        let mut hex = String::with_capacity(s.len().saturating_mul(4));
                        for &b in s.as_bytes() {
                            push_hex_byte_angle(&mut hex, b);
                        }
                        let _ = try_encode_str_in_charset(&hex, target.charset, &mut out_bytes);
                    }
                    IconvSubPolicy::UnicodeHex => {
                        let cp = u32::from(ch);
                        let esc = if cp <= 0xFFFF {
                            format!("<U+{cp:04X}>")
                        } else {
                            format!("<U+{cp:06X}>")
                        };
                        let _ = try_encode_str_in_charset(&esc, target.charset, &mut out_bytes);
                    }
                    IconvSubPolicy::C99Hex => {
                        let cp = u32::from(ch);
                        let esc = if cp <= 0xFFFF {
                            format!("\\u{cp:04x}")
                        } else {
                            format!("\\U{cp:08x}")
                        };
                        let _ = try_encode_str_in_charset(&esc, target.charset, &mut out_bytes);
                    }
                    IconvSubPolicy::Literal(rep) => {
                        if !try_encode_str_in_charset(rep, target.charset, &mut out_bytes) {
                            return None;
                        }
                    }
                }
            }
        }
    }

    let out_tag = if mark {
        match target.charset {
            CanonicalCharset::Utf8 | CanonicalCharset::Ascii => EncodingTag::Utf8,
            CanonicalCharset::Latin1 | CanonicalCharset::Windows1252 => EncodingTag::Latin1,
            CanonicalCharset::Utf16Le
            | CanonicalCharset::Utf16Be
            | CanonicalCharset::Utf16
            | CanonicalCharset::Utf32Le
            | CanonicalCharset::Utf32Be
            | CanonicalCharset::Utf32 => EncodingTag::Bytes,
        }
    } else {
        EncodingTag::NativeUtf8
    };
    Some(EncodedStringElem::from_bytes_and_tag(out_bytes, out_tag))
}

/// Converts a single [`EncodedStringElem`] into its Unicode code-point vector (`utf8ToInt(x)`).
///
/// # Arguments
/// * `elem` - Input string element.
///
/// # Returns
/// Vector of signed 32-bit Unicode scalar values (`Vec<i32>`).
///
/// # Errors
/// Returns [`RookError::EncodingConversionFailed`] (`E1103`) if `elem` is marked `"bytes"` or
/// contains malformed `UTF-8` sequences.
pub fn utf8_elem_to_codepoints(elem: &EncodedStringElem) -> RookResult<Vec<i32>> {
    if elem.effective_tag() == EncodingTag::Bytes {
        return Err(RookError::EncodingConversionFailed {
            from_enc: "bytes".to_owned(),
            to_enc: "UTF-32".to_owned(),
            detail: "utf8ToInt() does not accept 'bytes'-encoded strings".to_owned(),
        });
    }
    let normalized = elem.enc_to_utf8();
    if !elem.is_valid_enc() {
        return Err(RookError::EncodingConversionFailed {
            from_enc: elem.effective_tag().as_r_label().to_owned(),
            to_enc: "UTF-8".to_owned(),
            detail: "invalid UTF-8 byte sequence in utf8ToInt()".to_owned(),
        });
    }
    let s = core::str::from_utf8(&normalized.bytes).unwrap_or("");
    Ok(s.chars()
        .map(|c| i32::try_from(u32::from(c)).unwrap_or(0))
        .collect())
}

/// Converts optional 32-bit integer code points (`None` = `NA_integer_`) into `UTF-8` string(s)
/// matching R 4.6 `intToUtf8(x, multiple = FALSE, allow_surrogate_pairs = FALSE)`.
///
/// # Arguments
/// * `codes` - Slice of optional integer code points (`None` represents `NA_integer_`).
/// * `multiple` - When `false`, concatenates into a single 1-element vector (omitting `0`s); when `true`, produces one string per code point (`0` -> `""`).
/// * `allow_surrogate_pairs` - When `true` (with `multiple == false`), combines adjacent `UTF-16` high/low surrogate code points (`0xD800..=0xDBFF`, `0xDC00..=0xDFFF`) into supplementary characters.
///
/// # Returns
/// Vector of optional `UTF-8` strings (`None` represents `NA_character_`).
///
/// # Errors
/// Returns [`RookError::EncodingConversionFailed`] (`E1103`) on negative, `> 0x10FFFF`, or unpaired surrogate code points.
pub fn codepoints_to_utf8_strings(
    codes: &[Option<i32>],
    multiple: bool,
    allow_surrogate_pairs: bool,
) -> RookResult<Vec<Option<String>>> {
    if multiple {
        let mut out = Vec::with_capacity(codes.len());
        for &opt_cp in codes {
            let Some(cp) = opt_cp else {
                out.push(None);
                continue;
            };
            if cp == 0 {
                out.push(Some(String::new()));
                continue;
            }
            let ch = validate_single_codepoint(cp)?;
            out.push(Some(ch.to_string()));
        }
        return Ok(out);
    }

    if codes.contains(&None) {
        return Ok(vec![None]);
    }
    let mut combined = String::with_capacity(codes.len());
    let mut idx = 0_usize;
    while idx < codes.len() {
        let cp = codes.get(idx).copied().flatten().unwrap_or(0);
        if cp == 0 {
            idx = idx.saturating_add(1);
            continue;
        }
        if allow_surrogate_pairs
            && (0xD800..=0xDBFF).contains(&cp)
            && let Some(Some(next_cp)) = codes.get(idx.saturating_add(1)).copied()
            && (0xDC00..=0xDFFF).contains(&next_cp)
        {
            let hi = u32::try_from(cp.saturating_sub(0xD800)).unwrap_or(0);
            let lo = u32::try_from(next_cp.saturating_sub(0xDC00)).unwrap_or(0);
            let full = 0x1_0000_u32.saturating_add(hi << 10_u32).saturating_add(lo);
            combined.push(char::from_u32(full).unwrap_or('\u{FFFD}'));
            idx = idx.saturating_add(2);
            continue;
        }
        let ch = validate_single_codepoint(cp)?;
        combined.push(ch);
        idx = idx.saturating_add(1);
    }
    Ok(vec![Some(combined)])
}

/// Validates a non-zero signed 32-bit integer as a Unicode scalar value.
///
/// # Arguments
/// * `cp` - Candidate non-zero integer code point.
///
/// # Returns
/// Validated `char`.
///
/// # Errors
/// Returns [`RookError::EncodingConversionFailed`] (`E1103`) if `cp < 0`, `cp > 0x10FFFF`, or `cp` is a `UTF-16` surrogate.
fn validate_single_codepoint(cp: i32) -> RookResult<char> {
    u32::try_from(cp)
        .ok()
        .and_then(char::from_u32)
        .ok_or_else(|| RookError::EncodingConversionFailed {
            from_enc: "integer".to_owned(),
            to_enc: "UTF-8".to_owned(),
            detail: format!("illegal Unicode code point {cp}"),
        })
}
