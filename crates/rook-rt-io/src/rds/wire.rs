// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Low-level `XDR`, `NativeBinary`, and `ASCII` wire sink and source primitives (`rook-rt-io::rds::wire`).

use super::{MAX_RDS_VECTOR_LEN, RDS_WIRE_NA_REAL_BITS, RdsWireFormat};
use rook_core::RDouble;
use rook_error::{RookError, RookResult};

/// Deduplicated reference entry tracked in `REFSXP` (`1`-based wire index).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum RefKey {
    /// Interned symbol string.
    Sym(
        /// Symbol identifier.
        String,
    ),
    /// User environment arena index.
    UserEnv(
        /// Index into `RdsDocument::envs`.
        u32,
    ),
    /// External `refhook` slot index.
    Persist(
        /// Hook instance identifier.
        u32,
    ),
}

/// Decoded reference entry recorded during `RDS` deserialization.
#[derive(Debug, Clone)]
pub(super) enum DecodedRef {
    /// Previously decoded symbol name.
    Sym(
        /// Symbol identifier.
        String,
    ),
    /// Previously allocated user environment index (recorded before reading body to break cycles).
    UserEnv(
        /// Index into `envs`.
        u32,
    ),
    /// Previously decoded `PERSISTSXP` hook `(hook_id, key)`.
    Persist(
        /// Deduplicated hook instance identifier.
        u32,
        /// Hook key string.
        String,
    ),
}

/// Format-polymorphic primitive writer for `XDR`, `NativeBinary`, and `ASCII` `RDS` streams.
pub(super) struct WireWriter {
    /// Selected wire format.
    format: RdsWireFormat,
    /// Output byte buffer.
    pub(super) buf: Vec<u8>,
}

impl WireWriter {
    /// Creates a new [`WireWriter`] emitting the 2-byte `RDS` magic header (`"X\n"`, `"B\n"`, or `"A\n"`).
    ///
    /// # Arguments
    /// * `format` - Target [`RdsWireFormat`].
    ///
    /// # Returns
    /// Initialized [`WireWriter`].
    pub(super) fn new(format: RdsWireFormat) -> Self {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&format.rds_magic());
        Self { format, buf }
    }

    /// Writes a single unsigned `u8` tag/flag byte.
    ///
    /// # Arguments
    /// * `v` - Byte value.
    pub(super) fn write_u8(&mut self, v: u8) {
        match self.format {
            RdsWireFormat::Xdr | RdsWireFormat::NativeBinary => self.buf.push(v),
            RdsWireFormat::Ascii => {
                self.buf.extend_from_slice(v.to_string().as_bytes());
                self.buf.push(b'\n');
            }
        }
    }

    /// Writes a signed 32-bit integer (`i32`).
    ///
    /// # Arguments
    /// * `v` - 32-bit signed integer.
    pub(super) fn write_i32(&mut self, v: i32) {
        match self.format {
            RdsWireFormat::Xdr => self.buf.extend_from_slice(&v.to_be_bytes()),
            RdsWireFormat::NativeBinary => self.buf.extend_from_slice(&v.to_le_bytes()),
            RdsWireFormat::Ascii => {
                if v == i32::MIN {
                    self.buf.extend_from_slice(b"NA\n");
                } else {
                    self.buf.extend_from_slice(v.to_string().as_bytes());
                    self.buf.push(b'\n');
                }
            }
        }
    }

    /// Writes an unsigned 32-bit integer (`u32`).
    ///
    /// # Arguments
    /// * `v` - 32-bit unsigned integer.
    pub(super) fn write_u32(&mut self, v: u32) {
        match self.format {
            RdsWireFormat::Xdr => self.buf.extend_from_slice(&v.to_be_bytes()),
            RdsWireFormat::NativeBinary => self.buf.extend_from_slice(&v.to_le_bytes()),
            RdsWireFormat::Ascii => {
                self.buf.extend_from_slice(v.to_string().as_bytes());
                self.buf.push(b'\n');
            }
        }
    }

    /// Writes a signed 64-bit integer (`i64`).
    ///
    /// # Arguments
    /// * `v` - 64-bit signed integer.
    pub(super) fn write_i64(&mut self, v: i64) {
        match self.format {
            RdsWireFormat::Xdr => self.buf.extend_from_slice(&v.to_be_bytes()),
            RdsWireFormat::NativeBinary => self.buf.extend_from_slice(&v.to_le_bytes()),
            RdsWireFormat::Ascii => {
                self.buf.extend_from_slice(v.to_string().as_bytes());
                self.buf.push(b'\n');
            }
        }
    }

    /// Writes an [`RDouble`] translating `NA_real_` to [`RDS_WIRE_NA_REAL_BITS`] (`0x7ff0_0000_0000_07a2`).
    ///
    /// # Arguments
    /// * `d` - R double value.
    pub(super) fn write_rdouble(&mut self, d: RDouble) {
        let bits = if d.is_na_real() {
            RDS_WIRE_NA_REAL_BITS
        } else {
            d.to_bits()
        };
        match self.format {
            RdsWireFormat::Xdr => self.buf.extend_from_slice(&bits.to_be_bytes()),
            RdsWireFormat::NativeBinary => self.buf.extend_from_slice(&bits.to_le_bytes()),
            RdsWireFormat::Ascii => {
                if d.is_na_real() {
                    self.buf.extend_from_slice(b"NA\n");
                } else if d.is_nan_not_na() {
                    self.buf.extend_from_slice(b"NaN\n");
                } else {
                    let f = d.to_f64();
                    if f == f64::INFINITY {
                        self.buf.extend_from_slice(b"Inf\n");
                    } else if f == f64::NEG_INFINITY {
                        self.buf.extend_from_slice(b"-Inf\n");
                    } else {
                        self.buf.extend_from_slice(format!("{f:?}\n").as_bytes());
                    }
                }
            }
        }
    }

    /// Writes a length-prefixed raw byte slice (`u32` length + bytes; hex line in `ASCII`).
    ///
    /// # Arguments
    /// * `bytes` - Raw byte slice.
    pub(super) fn write_bytes(&mut self, bytes: &[u8]) {
        let len = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
        self.write_u32(len);
        match self.format {
            RdsWireFormat::Xdr | RdsWireFormat::NativeBinary => {
                self.buf.extend_from_slice(bytes);
            }
            RdsWireFormat::Ascii => {
                for &b in bytes {
                    let hi = char::from_digit(u32::from(b >> 4), 16).unwrap_or('0');
                    let lo = char::from_digit(u32::from(b & 0x0F), 16).unwrap_or('0');
                    self.buf.push(u8::try_from(hi).unwrap_or(b'0'));
                    self.buf.push(u8::try_from(lo).unwrap_or(b'0'));
                }
                self.buf.push(b'\n');
            }
        }
    }

    /// Writes a UTF-8 string as length-prefixed bytes.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string slice.
    pub(super) fn write_str(&mut self, s: &str) {
        self.write_bytes(s.as_bytes());
    }
}

/// Format-polymorphic primitive reader for `XDR`, `NativeBinary`, and `ASCII` `RDS` streams.
pub(super) struct WireReader<'a> {
    /// Detected wire format.
    format: RdsWireFormat,
    /// Input byte slice.
    data: &'a [u8],
    /// Current 0-based byte offset.
    pos: usize,
}

impl<'a> WireReader<'a> {
    /// Parses the 2-byte `RDS` format header (`"X\n"`, `"B\n"`, or `"A\n"`) from `data`.
    ///
    /// # Arguments
    /// * `data` - Raw (already decompressed) `RDS` byte slice.
    ///
    /// # Returns
    /// Initialized [`WireReader`].
    ///
    /// # Errors
    /// Returns [`RookError::RdsFormatCorrupt`] (`E1304`) if the 2-byte magic header is invalid.
    pub(super) fn new(data: &'a [u8]) -> RookResult<Self> {
        let Some(hdr) = data.get(..2) else {
            return Err(RookError::RdsFormatCorrupt {
                offset: 0,
                reason: "stream shorter than 2-byte RDS magic header".to_owned(),
            });
        };
        let format = match hdr {
            b"X\n" => RdsWireFormat::Xdr,
            b"B\n" => RdsWireFormat::NativeBinary,
            b"A\n" => RdsWireFormat::Ascii,
            b"X\r" | b"B\r" | b"A\r" => {
                if data.get(2) != Some(&b'\n') {
                    return Err(RookError::RdsFormatCorrupt {
                        offset: 0,
                        reason:
                            "unrecognized RDS format magic (expected 'X\\n', 'B\\n', or 'A\\n')"
                                .to_owned(),
                    });
                }
                let fmt = match hdr.first().copied().unwrap_or(b'X') {
                    b'B' => RdsWireFormat::NativeBinary,
                    b'A' => RdsWireFormat::Ascii,
                    _ => RdsWireFormat::Xdr,
                };
                return Ok(Self {
                    format: fmt,
                    data,
                    pos: 3,
                });
            }
            _ => {
                return Err(RookError::RdsFormatCorrupt {
                    offset: 0,
                    reason: "unrecognized RDS format magic (expected 'X\\n', 'B\\n', or 'A\\n')"
                        .to_owned(),
                });
            }
        };
        Ok(Self {
            format,
            data,
            pos: 2,
        })
    }

    /// Constructs a [`RookError::RdsFormatCorrupt`] (`E1304`) annotated with the stream byte offset.
    ///
    /// # Arguments
    /// * `reason` - Detailed corruption description.
    ///
    /// # Returns
    /// [`RookError::RdsFormatCorrupt`].
    pub(super) fn corrupt(&self, reason: impl Into<String>) -> RookError {
        RookError::RdsFormatCorrupt {
            offset: u64::try_from(self.pos).unwrap_or(u64::MAX),
            reason: reason.into(),
        }
    }

    /// Reads one exact `len`-byte slice in binary/`XDR` mode.
    ///
    /// # Arguments
    /// * `len` - Byte count to consume.
    ///
    /// # Returns
    /// Borrowed slice of `len` bytes.
    ///
    /// # Errors
    /// Returns [`RookError::RdsFormatCorrupt`] on premature EOF.
    fn take_raw(&mut self, len: usize) -> RookResult<&'a [u8]> {
        let end = self.pos.saturating_add(len);
        let Some(slice) = self.data.get(self.pos..end) else {
            return Err(self.corrupt("unexpected end of RDS stream"));
        };
        self.pos = end;
        Ok(slice)
    }

    /// Reads one line token in `ASCII` mode (stripping trailing `\r`).
    ///
    /// # Returns
    /// Borrowed UTF-8 line slice.
    ///
    /// # Errors
    /// Returns [`RookError::RdsFormatCorrupt`] on EOF or invalid UTF-8 token.
    fn read_ascii_line(&mut self) -> RookResult<&'a str> {
        let rem = self.data.get(self.pos..).unwrap_or(&[]);
        if rem.is_empty() {
            return Err(self.corrupt("unexpected EOF waiting for ASCII RDS token"));
        }
        let (raw_line, step) = rem
            .iter()
            .position(|&b| b == b'\n')
            .map_or((rem, rem.len()), |nl| {
                (rem.get(..nl).unwrap_or(&[]), nl.saturating_add(1))
            });
        self.pos = self.pos.saturating_add(step);
        let trimmed = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        core::str::from_utf8(trimmed)
            .map_err(|_| self.corrupt("non-UTF-8 token in ASCII RDS stream"))
    }

    /// Reads a single `u8` tag/flag byte.
    ///
    /// # Returns
    /// Parsed `u8`.
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed `ASCII` integer.
    pub(super) fn read_u8(&mut self) -> RookResult<u8> {
        match self.format {
            RdsWireFormat::Xdr | RdsWireFormat::NativeBinary => {
                Ok(self.take_raw(1)?.first().copied().unwrap_or(0))
            }
            RdsWireFormat::Ascii => {
                let line = self.read_ascii_line()?;
                line.parse::<u8>()
                    .map_err(|_| self.corrupt(format!("invalid u8 token '{line}'")))
            }
        }
    }

    /// Reads a signed 32-bit integer (`i32`).
    ///
    /// # Returns
    /// Parsed `i32`.
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed `ASCII` integer.
    pub(super) fn read_i32(&mut self) -> RookResult<i32> {
        match self.format {
            RdsWireFormat::Xdr => {
                let b = self.take_raw(4)?;
                Ok(i32::from_be_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::NativeBinary => {
                let b = self.take_raw(4)?;
                Ok(i32::from_le_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::Ascii => {
                let line = self.read_ascii_line()?;
                if line == "NA" {
                    Ok(i32::MIN)
                } else {
                    line.parse::<i32>()
                        .map_err(|_| self.corrupt(format!("invalid i32 token '{line}'")))
                }
            }
        }
    }

    /// Reads an unsigned 32-bit integer (`u32`).
    ///
    /// # Returns
    /// Parsed `u32`.
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed `ASCII` integer.
    pub(super) fn read_u32(&mut self) -> RookResult<u32> {
        match self.format {
            RdsWireFormat::Xdr => {
                let b = self.take_raw(4)?;
                Ok(u32::from_be_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::NativeBinary => {
                let b = self.take_raw(4)?;
                Ok(u32::from_le_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::Ascii => {
                let line = self.read_ascii_line()?;
                line.parse::<u32>()
                    .map_err(|_| self.corrupt(format!("invalid u32 token '{line}'")))
            }
        }
    }

    /// Reads a signed 64-bit integer (`i64`).
    ///
    /// # Returns
    /// Parsed `i64`.
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed `ASCII` integer.
    pub(super) fn read_i64(&mut self) -> RookResult<i64> {
        match self.format {
            RdsWireFormat::Xdr => {
                let b = self.take_raw(8)?;
                Ok(i64::from_be_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                    b.get(4).copied().unwrap_or(0),
                    b.get(5).copied().unwrap_or(0),
                    b.get(6).copied().unwrap_or(0),
                    b.get(7).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::NativeBinary => {
                let b = self.take_raw(8)?;
                Ok(i64::from_le_bytes([
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                    b.get(4).copied().unwrap_or(0),
                    b.get(5).copied().unwrap_or(0),
                    b.get(6).copied().unwrap_or(0),
                    b.get(7).copied().unwrap_or(0),
                ]))
            }
            RdsWireFormat::Ascii => {
                let line = self.read_ascii_line()?;
                line.parse::<i64>()
                    .map_err(|_| self.corrupt(format!("invalid i64 token '{line}'")))
            }
        }
    }

    /// Reads an [`RDouble`], mapping wire `1954`-payload `NaN` words to [`RDouble::NA`].
    ///
    /// # Returns
    /// Decoded [`RDouble`].
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed `ASCII` float.
    pub(super) fn read_rdouble(&mut self) -> RookResult<RDouble> {
        match self.format {
            RdsWireFormat::Xdr | RdsWireFormat::NativeBinary => {
                let b = self.take_raw(8)?;
                let arr = [
                    b.first().copied().unwrap_or(0),
                    b.get(1).copied().unwrap_or(0),
                    b.get(2).copied().unwrap_or(0),
                    b.get(3).copied().unwrap_or(0),
                    b.get(4).copied().unwrap_or(0),
                    b.get(5).copied().unwrap_or(0),
                    b.get(6).copied().unwrap_or(0),
                    b.get(7).copied().unwrap_or(0),
                ];
                let bits = if self.format == RdsWireFormat::Xdr {
                    u64::from_be_bytes(arr)
                } else {
                    u64::from_le_bytes(arr)
                };
                if (bits & 0x7ff0_0000_0000_0000) == 0x7ff0_0000_0000_0000
                    && (bits & 0xffff_ffff) == 0x07a2
                {
                    Ok(RDouble::NA)
                } else {
                    Ok(RDouble::from_raw_bits(bits))
                }
            }
            RdsWireFormat::Ascii => {
                let line = self.read_ascii_line()?;
                match line {
                    "NA" => Ok(RDouble::NA),
                    "NaN" => Ok(RDouble::NAN),
                    "Inf" => Ok(RDouble::from_f64(f64::INFINITY)),
                    "-Inf" => Ok(RDouble::from_f64(f64::NEG_INFINITY)),
                    other => other
                        .parse::<f64>()
                        .map(RDouble::from_f64)
                        .map_err(|_| self.corrupt(format!("invalid double token '{other}'"))),
                }
            }
        }
    }

    /// Reads a validated vector element count (`<= MAX_RDS_VECTOR_LEN`).
    ///
    /// # Returns
    /// Validated `usize` length.
    ///
    /// # Errors
    /// Returns `E1304` if length exceeds `MAX_RDS_VECTOR_LEN`.
    pub(super) fn read_checked_len(&mut self) -> RookResult<usize> {
        let raw = self.read_u32()?;
        let len = usize::try_from(raw).unwrap_or(usize::MAX);
        if len > MAX_RDS_VECTOR_LEN {
            return Err(self.corrupt(format!(
                "RDS vector length {len} exceeds sanity limit {MAX_RDS_VECTOR_LEN}"
            )));
        }
        Ok(len)
    }

    /// Reads a length-prefixed raw byte vector.
    ///
    /// # Returns
    /// Decoded `Vec<u8>`.
    ///
    /// # Errors
    /// Returns `E1304` on oversized length, truncated bytes, or invalid `ASCII` hex digits.
    pub(super) fn read_bytes(&mut self) -> RookResult<Vec<u8>> {
        let len = self.read_checked_len()?;
        match self.format {
            RdsWireFormat::Xdr | RdsWireFormat::NativeBinary => Ok(self.take_raw(len)?.to_vec()),
            RdsWireFormat::Ascii => {
                let hex_line = self.read_ascii_line()?;
                if hex_line.len() != len.saturating_mul(2) {
                    return Err(self.corrupt("ASCII hex byte line length mismatch"));
                }
                let mut out = Vec::with_capacity(len);
                let hb = hex_line.as_bytes();
                let mut idx: usize = 0;
                while idx < hb.len() {
                    let hi_c = char::from(hb.get(idx).copied().unwrap_or(b'0'));
                    let lo_c = char::from(hb.get(idx.saturating_add(1)).copied().unwrap_or(b'0'));
                    let (Some(hi), Some(lo)) = (hi_c.to_digit(16), lo_c.to_digit(16)) else {
                        return Err(self.corrupt("non-hex digit in ASCII raw payload"));
                    };
                    let byte = u8::try_from((hi << 4) | lo).unwrap_or(0);
                    out.push(byte);
                    idx = idx.saturating_add(2);
                }
                Ok(out)
            }
        }
    }

    /// Reads a length-prefixed UTF-8 string.
    ///
    /// # Returns
    /// Owned `String`.
    ///
    /// # Errors
    /// Returns `E1304` on truncated bytes or invalid UTF-8.
    pub(super) fn read_str(&mut self) -> RookResult<String> {
        let bytes = self.read_bytes()?;
        String::from_utf8(bytes).map_err(|_| self.corrupt("invalid UTF-8 string in RDS stream"))
    }
}
