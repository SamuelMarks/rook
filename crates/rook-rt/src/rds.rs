// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `RDS` Format Version 2/3 and `RData` serializer & deserializer (`rook-rt::rds`).
//!
//! Supports `XDR` (`"X\n"`), Native-Binary (`"B\n"`), and `ASCII` (`"A\n"`) wire formats across
//! all atomic vectors (preserving `NA_real_` payload `1954` vs `NaN` and `EncodingTag`),
//! `list`, `pairlist`, `expression`, `symbol`, `language` calls, `closure`s, cyclic lexical
//! environments (`REFSXP` reference-table deduplication), `PERSISTSXP` `refhook` external
//! references, `S3`/`S4` objects, attributes, and `O(1)` `CompactSeqDesc` `ALTREP` sequences.

use crate::RefCountWord;
use crate::compression::{CompressionKind, auto_decompress, compress_bytes};
use crate::seq::CompactSeqDesc;
use rook_core::{EncodingTag, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// Canonical wire IEEE-754 word (`0x7ff0_0000_0000_07a2`, payload `1954`) representing `NA_real_` in `RDS` streams.
pub const RDS_WIRE_NA_REAL_BITS: u64 = 0x7ff0_0000_0000_07a2;

/// Packed R writer version integer for R `4.6.0` (`(4 << 16) | (6 << 8) | 0`).
pub const RDS_WRITER_VERSION_R46: u32 = 0x0004_0600;

/// Packed minimum reader R version for Format Version 3 (`3.5.0`).
const RDS_MIN_READER_V3: u32 = 0x0003_0500;

/// Packed minimum reader R version for Format Version 2 (`2.3.0`).
const RDS_MIN_READER_V2: u32 = 0x0002_0300;

/// Maximum single vector allocation count accepted from an untrusted `RDS` stream (`256M` elements).
const MAX_RDS_VECTOR_LEN: usize = 268_435_456;

/// Wire tag (`1`) for interned symbols (`SYMSXP`).
const TAG_SYM: u8 = 1;
/// Wire tag (`2`) for dotted pairlists (`LISTSXP`).
const TAG_PAIRLIST: u8 = 2;
/// Wire tag (`3`) for lexical closures (`CLOSXP`).
const TAG_CLOSURE: u8 = 3;
/// Wire tag (`4`) for lexical environments (`ENVSXP`).
const TAG_ENV: u8 = 4;
/// Wire tag (`6`) for homoiconic language calls (`LANGSXP`).
const TAG_LANG: u8 = 6;
/// Wire tag (`8`) for builtin primitives (`BUILTINSXP`).
const TAG_BUILTIN: u8 = 8;
/// Wire tag (`10`) for three-valued logical vectors (`LGLSXP`).
const TAG_LGL: u8 = 10;
/// Wire tag (`13`) for 32-bit integer vectors (`INTSXP`).
const TAG_INT: u8 = 13;
/// Wire tag (`14`) for IEEE-754 double vectors (`REALSXP`).
const TAG_REAL: u8 = 14;
/// Wire tag (`15`) for complex vectors (`CPLXSXP`).
const TAG_CPLX: u8 = 15;
/// Wire tag (`16`) for character vectors (`STRSXP`).
const TAG_STR: u8 = 16;
/// Wire tag (`19`) for generic lists (`VECSXP`).
const TAG_VEC_LIST: u8 = 19;
/// Wire tag (`20`) for expression vectors (`EXPRSXP`).
const TAG_EXPR_VEC: u8 = 20;
/// Wire tag (`24`) for raw byte vectors (`RAWSXP`).
const TAG_RAW: u8 = 24;
/// Wire tag (`25`) for S4 instances (`S4SXP`).
const TAG_S4: u8 = 25;
/// Wire tag (`238`) for `ALTREP` compact arithmetic sequences.
const TAG_ALTREP_SEQ: u8 = 238;
/// Wire tag (`239`) for extensible `ALTREP` custom/built-in serialized state payloads.
const TAG_ALTREP_STATE: u8 = 239;
/// Wire tag (`241`) for `baseenv()`.
const TAG_BASEENV: u8 = 241;
/// Wire tag (`242`) for `emptyenv()`.
const TAG_EMPTYENV: u8 = 242;
/// Wire tag (`247`) for `refhook` persistent external references (`PERSISTSXP`).
const TAG_PERSIST: u8 = 247;
/// Wire tag (`251`) for `MissingArg`.
const TAG_MISSINGARG: u8 = 251;
/// Wire tag (`253`) for `.GlobalEnv`.
const TAG_GLOBALENV: u8 = 253;
/// Wire tag (`254`) for `NULL` (`NILVALUE_SXP`).
const TAG_NIL: u8 = 254;
/// Wire tag (`255`) for `1`-based reference-table backreferences (`REFSXP`).
const TAG_REF: u8 = 255;

/// Wire representation format of an `RDS` stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RdsWireFormat {
    /// Network big-endian `XDR` binary format (`"X\n"`, R default).
    Xdr,
    /// Little-endian native binary format (`"B\n"`).
    NativeBinary,
    /// Human-readable `ASCII` token format (`"A\n"`).
    Ascii,
}

impl RdsWireFormat {
    /// Returns the 2-byte `RDS` stream header (`b"X\n"`, `b"B\n"`, or `b"A\n"`).
    ///
    /// # Returns
    /// Two-byte magic slice.
    #[must_use]
    pub const fn rds_magic(self) -> [u8; 2] {
        match self {
            Self::Xdr => *b"X\n",
            Self::NativeBinary => *b"B\n",
            Self::Ascii => *b"A\n",
        }
    }

    /// Returns the 5-byte `RData` container header (`b"RDX3\n"`, `b"RDB3\n"`, `b"RDA3\n"`, etc.).
    ///
    /// # Arguments
    /// * `version` - Active [`RdsFormatVersion`].
    ///
    /// # Returns
    /// Five-byte `RData` magic header.
    #[must_use]
    pub const fn rdata_magic(self, version: RdsFormatVersion) -> [u8; 5] {
        let fmt_byte = match self {
            Self::Xdr => b'X',
            Self::NativeBinary => b'B',
            Self::Ascii => b'A',
        };
        let ver_byte = match version {
            RdsFormatVersion::V2 => b'2',
            RdsFormatVersion::V3 => b'3',
        };
        [b'R', b'D', fmt_byte, ver_byte, b'\n']
    }
}

/// Supported `RDS` serialization format version (`2` or `3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RdsFormatVersion {
    /// Legacy R 2.x–3.4 Format Version 2.
    V2,
    /// Modern R 3.5–4.6 Format Version 3 (default; includes native encoding & `ALTREP` support).
    V3,
}

impl RdsFormatVersion {
    /// Validates a raw integer version number (`2` or `3`).
    ///
    /// # Arguments
    /// * `raw` - Version integer from user argument or stream header.
    ///
    /// # Returns
    /// Validated [`RdsFormatVersion`].
    ///
    /// # Errors
    /// Returns [`RookError::RdsUnsupportedVersion`] (`E1305`) if `raw` is not `2` or `3`.
    pub const fn try_from_u32(raw: u32) -> RookResult<Self> {
        match raw {
            2 => Ok(Self::V2),
            3 => Ok(Self::V3),
            other => Err(RookError::RdsUnsupportedVersion { version: other }),
        }
    }

    /// Numeric version code (`2` or `3`).
    ///
    /// # Returns
    /// Integer format version.
    #[must_use]
    pub const fn code(self) -> u32 {
        match self {
            Self::V2 => 2,
            Self::V3 => 3,
        }
    }
}

/// Environment reference inside an [`RdsDocument`] supporting cycles and `refhook` externalization.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RdsEnvRef {
    /// Canonical `emptyenv()`.
    EmptyEnv,
    /// Canonical `baseenv()`.
    BaseEnv,
    /// Canonical `.GlobalEnv`.
    GlobalEnv,
    /// Zero-based index into [`RdsDocument::envs`] (deduplicated via `REFSXP` across cycles).
    UserEnv(
        /// Zero-based environment table index.
        u32,
    ),
    /// External persistent reference string produced by a `refhook` callback (`PERSISTSXP`).
    PersistentHook {
        /// Deduplication slot ID so shared `refhook` objects restore to the identical instance.
        hook_id: u32,
        /// User `refhook` identifier string.
        key: String,
    },
}

/// Serialized lexical environment frame inside [`RdsDocument::envs`].
#[derive(Debug, Clone, PartialEq)]
pub struct RdsEnvDef {
    /// Whether the environment is locked (`lockEnvironment`).
    pub locked: bool,
    /// Enclosing parent environment reference.
    pub parent: RdsEnvRef,
    /// Bound `(symbol, value)` entries in deterministic order.
    pub bindings: Vec<(String, RdsValue)>,
    /// Optional attributes attached to the environment (`class`, custom attributes).
    pub attrs: RdsAttrs,
}

/// Serialized object attribute set (`names`, `dim`, `dimnames`, `class`, and custom attributes).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RdsAttrs {
    /// Optional element names (`None` entry = `NA_character_`).
    pub names: Option<Vec<Option<String>>>,
    /// Optional tensor extents.
    pub dim: Option<Vec<usize>>,
    /// Optional per-axis dimension names.
    pub dimnames: Option<Vec<Option<Vec<Option<String>>>>>,
    /// Optional explicit S3 `class` vector.
    pub class: Option<Vec<String>>,
    /// Arbitrary named custom attributes.
    pub custom: Vec<(String, RdsValue)>,
}

impl RdsAttrs {
    /// Returns `true` when no attributes are attached.
    ///
    /// # Returns
    /// `true` if all five attribute fields are empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.names.is_none()
            && self.dim.is_none()
            && self.dimnames.is_none()
            && self.class.is_none()
            && self.custom.is_empty()
    }
}

/// Formal parameter specification of a serialized R [`RdsValue::Closure`].
#[derive(Debug, Clone, PartialEq)]
pub struct RdsFormal {
    /// Formal parameter name (`"..."` when `is_dots` is `true`).
    pub name: String,
    /// Optional default expression (`None` -> `MissingArg`).
    pub default_expr: Option<RdsValue>,
    /// `true` when this formal is variadic `...`.
    pub is_dots: bool,
}

/// Self-contained intermediate `RDS` value node decoupled from `rook-eval` VM pointers.
#[derive(Debug, Clone, PartialEq)]
pub enum RdsValue {
    /// R `NULL`.
    Null,
    /// R `MissingArg` sentinel (empty formal default or empty call argument).
    MissingArg,
    /// Interned R symbol.
    Symbol(
        /// Symbol text.
        String,
    ),
    /// Builtin primitive function reference.
    Builtin(
        /// Canonical builtin name.
        String,
    ),
    /// Lexical environment reference.
    Env(
        /// Target [`RdsEnvRef`].
        RdsEnvRef,
    ),
    /// Raw byte vector (`typeof == "raw"`).
    Raw(
        /// Byte elements.
        Vec<u8>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Three-valued logical vector (`typeof == "logical"`).
    Logical(
        /// Logical elements.
        Vec<RLogical>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Signed 32-bit integer vector (`typeof == "integer"`).
    Integer(
        /// Integer elements.
        Vec<RInteger>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Double-precision vector (`typeof == "double"`).
    Double(
        /// Double elements (`NA_real_` vs `NaN` preserved).
        Vec<RDouble>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Complex double-pair vector (`typeof == "complex"`).
    Complex(
        /// Complex elements.
        Vec<RComplex>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Character vector preserving per-element `NA_character_` and [`EncodingTag`].
    Character(
        /// Elements (`None` = `NA_character_`, `Some((text, enc))` = non-NA string).
        Vec<Option<(String, EncodingTag)>>,
        /// Attached attributes.
        RdsAttrs,
    ),
    /// Generic `list`, `pairlist`, or `expression` vector.
    List {
        /// Element values.
        elems: Vec<Self>,
        /// `true` for `pairlist`.
        is_pairlist: bool,
        /// `true` for `expression` vector.
        is_expr_vec: bool,
        /// Attached attributes.
        attrs: RdsAttrs,
    },
    /// Homoiconic language call (`LANGSXP`).
    Call {
        /// Callee expression.
        head: Box<Self>,
        /// Tagged argument list.
        args: Vec<(Option<String>, Self)>,
        /// Attached attributes (e.g. formula `class = "formula"` and `.Environment`).
        attrs: RdsAttrs,
    },
    /// Lexical R closure (`CLOSXP`).
    Closure {
        /// Ordered formal parameters.
        formals: Vec<RdsFormal>,
        /// Function body expression.
        body: Box<Self>,
        /// Enclosing environment reference.
        env: RdsEnvRef,
        /// Attached attributes.
        attrs: RdsAttrs,
    },
    /// S4 object instance (`S4SXP`).
    S4 {
        /// S4 class name.
        class_name: String,
        /// Optional defining package attribute.
        package_name: Option<String>,
        /// Ordered `(slot_name, slot_value)` pairs.
        slots: Vec<(String, Self)>,
    },
    /// `O(1)` `ALTREP` compact arithmetic sequence (`CompactSeqDesc`).
    CompactSeq {
        /// Start, step, and length descriptor.
        desc: CompactSeqDesc,
        /// `true` for `double` storage mode, `false` for `integer`.
        is_double: bool,
        /// Attached attributes.
        attrs: RdsAttrs,
    },
    /// Extensible `ALTREP` vector carrying compact reconstruction state bytes (`Format Version 3`).
    AltRepState {
        /// Defining package or embedder namespace name.
        package_name: String,
        /// Registered `AltRep` class name.
        class_name: String,
        /// Opaque reconstruction payload produced by [`crate::altrep::AltRepBacking::serialize_state`].
        state: Vec<u8>,
        /// Attached R object attributes.
        attrs: RdsAttrs,
    },
}

/// Complete `RDS` object graph pairing a root [`RdsValue`] with its deduplicated [`RdsEnvDef`] table.
#[derive(Debug, Clone, PartialEq)]
pub struct RdsDocument {
    /// Root serialized value.
    pub root: RdsValue,
    /// Arena of user lexical environments referenced anywhere in `root` or transitively.
    pub envs: Vec<RdsEnvDef>,
}

// ============================================================================
// Section 1: Low-Level Wire Sink & Source Primitives (XDR, NativeBinary, ASCII)
// ============================================================================

/// Deduplicated reference entry tracked in `REFSXP` (`1`-based wire index).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum RefKey {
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
enum DecodedRef {
    /// Previously decoded symbol name.
    Sym(
        /// Symbol identifier.
        String,
    ),
    /// Previously allocated user environment index (recorded *before* reading body to break cycles!).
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
struct WireWriter {
    /// Selected wire format.
    format: RdsWireFormat,
    /// Output byte buffer.
    buf: Vec<u8>,
}

impl WireWriter {
    /// Creates a new [`WireWriter`] emitting the 2-byte `RDS` format magic header (`"X\n"`, `"B\n"`, or `"A\n"`).
    ///
    /// # Arguments
    /// * `format` - Target [`RdsWireFormat`].
    ///
    /// # Returns
    /// Initialized [`WireWriter`].
    fn new(format: RdsWireFormat) -> Self {
        let mut buf = Vec::with_capacity(256);
        buf.extend_from_slice(&format.rds_magic());
        Self { format, buf }
    }

    /// Writes a single unsigned `u8` tag/flag byte.
    ///
    /// # Arguments
    /// * `v` - Byte value.
    fn write_u8(&mut self, v: u8) {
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
    fn write_i32(&mut self, v: i32) {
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
    fn write_u32(&mut self, v: u32) {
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
    fn write_i64(&mut self, v: i64) {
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
    fn write_rdouble(&mut self, d: RDouble) {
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
    fn write_bytes(&mut self, bytes: &[u8]) {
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
    fn write_str(&mut self, s: &str) {
        self.write_bytes(s.as_bytes());
    }
}

/// Format-polymorphic primitive reader for `XDR`, `NativeBinary`, and `ASCII` `RDS` streams.
struct WireReader<'a> {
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
    /// Returns [`RookError::RdsFormatCorrupt`] (`E1304`) if the 2-byte magic header is missing or unknown.
    fn new(data: &'a [u8]) -> RookResult<Self> {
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

    /// Constructs a [`RookError::RdsFormatCorrupt`] (`E1304`) annotated with the current stream byte offset.
    ///
    /// # Arguments
    /// * `reason` - Detailed corruption description.
    ///
    /// # Returns
    /// [`RookError::RdsFormatCorrupt`].
    fn corrupt(&self, reason: impl Into<String>) -> RookError {
        RookError::RdsFormatCorrupt {
            offset: u64::try_from(self.pos).unwrap_or(u64::MAX),
            reason: reason.into(),
        }
    }

    /// Reads one exact `N`-byte slice in binary/XDR mode.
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
    /// Returns `E1304` on EOF or malformed ASCII integer.
    fn read_u8(&mut self) -> RookResult<u8> {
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
    /// Returns `E1304` on EOF or malformed ASCII integer.
    fn read_i32(&mut self) -> RookResult<i32> {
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
    /// Returns `E1304` on EOF or malformed ASCII integer.
    fn read_u32(&mut self) -> RookResult<u32> {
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
    /// Returns `E1304` on EOF or malformed ASCII integer.
    fn read_i64(&mut self) -> RookResult<i64> {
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

    /// Reads an [`RDouble`], mapping wire `1954`-payload `NaN` (`0x7ff0_0000_0000_07a2` / `0x7ff8_0000_0000_07a2`) to [`RDouble::NA`].
    ///
    /// # Returns
    /// Decoded [`RDouble`].
    ///
    /// # Errors
    /// Returns `E1304` on EOF or malformed ASCII float.
    fn read_rdouble(&mut self) -> RookResult<RDouble> {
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
    /// Returns `E1304` if length exceeds [`MAX_RDS_VECTOR_LEN`].
    fn read_checked_len(&mut self) -> RookResult<usize> {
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
    /// Returns `E1304` on oversized length, truncated bytes, or invalid ASCII hex digits.
    fn read_bytes(&mut self) -> RookResult<Vec<u8>> {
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
    fn read_str(&mut self) -> RookResult<String> {
        let bytes = self.read_bytes()?;
        String::from_utf8(bytes).map_err(|_| self.corrupt("invalid UTF-8 string in RDS stream"))
    }
}

// ============================================================================
// Section 2: `RDS` v2 / v3 Graph Encoder & Decoder
// ============================================================================

/// Stateful `RDS` tree/graph encoder maintaining the `1`-based `REFSXP` deduplication table.
struct RdsEncoder<'a> {
    /// Underlying wire writer.
    w: WireWriter,
    /// Borrowed user environment definitions from [`RdsDocument`].
    envs: &'a [RdsEnvDef],
    /// `1`-based shared reference index table for symbols, environments, and `refhook` items.
    refs: BTreeMap<RefKey, u32>,
}

impl<'a> RdsEncoder<'a> {
    /// Encodes `doc` into an uncompressed `RDS` stream with `format` and `version`.
    ///
    /// # Arguments
    /// * `doc` - Root [`RdsDocument`] to serialize.
    /// * `format` - [`RdsWireFormat`] (`Xdr`, `NativeBinary`, or `Ascii`).
    /// * `version` - [`RdsFormatVersion`] (`V2` or `V3`).
    ///
    /// # Returns
    /// Serialized `RDS` bytes.
    fn encode_doc(
        doc: &'a RdsDocument,
        format: RdsWireFormat,
        version: RdsFormatVersion,
    ) -> Vec<u8> {
        let mut w = WireWriter::new(format);
        w.write_u32(version.code());
        w.write_u32(RDS_WRITER_VERSION_R46);
        let min_reader = match version {
            RdsFormatVersion::V3 => RDS_MIN_READER_V3,
            RdsFormatVersion::V2 => RDS_MIN_READER_V2,
        };
        w.write_u32(min_reader);
        if version == RdsFormatVersion::V3 {
            w.write_str("UTF-8");
        }
        let mut enc = Self {
            w,
            envs: &doc.envs,
            refs: BTreeMap::new(),
        };
        enc.write_value(&doc.root);
        enc.w.buf
    }

    /// Allocates and records the next `1`-based `REFSXP` index for `key`.
    ///
    /// # Arguments
    /// * `key` - Deduplication [`RefKey`].
    fn register_ref(&mut self, key: RefKey) {
        let next_idx = u32::try_from(self.refs.len().saturating_add(1)).unwrap_or(u32::MAX);
        self.refs.insert(key, next_idx);
    }

    /// Writes an interned symbol, emitting `TAG_REF` if previously serialized.
    ///
    /// # Arguments
    /// * `sym` - Symbol string.
    fn write_symbol(&mut self, sym: &str) {
        let key = RefKey::Sym(sym.to_owned());
        if let Some(&ref_idx) = self.refs.get(&key) {
            self.w.write_u8(TAG_REF);
            self.w.write_u32(ref_idx);
        } else {
            self.register_ref(key);
            self.w.write_u8(TAG_SYM);
            self.w.write_str(sym);
        }
    }

    /// Writes an [`RdsEnvRef`], breaking cycles via pre-body `REFSXP` registration.
    ///
    /// # Arguments
    /// * `env_ref` - Environment reference to serialize.
    fn write_env_ref(&mut self, env_ref: &RdsEnvRef) {
        match env_ref {
            RdsEnvRef::EmptyEnv => self.w.write_u8(TAG_EMPTYENV),
            RdsEnvRef::BaseEnv => self.w.write_u8(TAG_BASEENV),
            RdsEnvRef::GlobalEnv => self.w.write_u8(TAG_GLOBALENV),
            RdsEnvRef::PersistentHook { hook_id, key } => {
                let rkey = RefKey::Persist(*hook_id);
                if let Some(&ref_idx) = self.refs.get(&rkey) {
                    self.w.write_u8(TAG_REF);
                    self.w.write_u32(ref_idx);
                } else {
                    self.register_ref(rkey);
                    self.w.write_u8(TAG_PERSIST);
                    self.w.write_str(key);
                }
            }
            RdsEnvRef::UserEnv(idx) => {
                let rkey = RefKey::UserEnv(*idx);
                if let Some(&ref_idx) = self.refs.get(&rkey) {
                    self.w.write_u8(TAG_REF);
                    self.w.write_u32(ref_idx);
                } else {
                    // Register BEFORE writing parent/bindings so self-referential closures & envs emit TAG_REF!
                    self.register_ref(rkey);
                    self.w.write_u8(TAG_ENV);
                    let fallback = RdsEnvDef {
                        locked: false,
                        parent: RdsEnvRef::GlobalEnv,
                        bindings: Vec::new(),
                        attrs: RdsAttrs::default(),
                    };
                    let def = self
                        .envs
                        .get(usize::try_from(*idx).unwrap_or(usize::MAX))
                        .unwrap_or(&fallback);
                    self.w.write_u8(u8::from(def.locked));
                    self.write_env_ref(&def.parent);
                    let count = u32::try_from(def.bindings.len()).unwrap_or(0);
                    self.w.write_u32(count);
                    for (bname, bval) in &def.bindings {
                        self.write_symbol(bname);
                        self.write_value(bval);
                    }
                    self.write_attrs(&def.attrs);
                }
            }
        }
    }

    /// Encodes an [`EncodingTag`] to its 1-byte wire discriminant.
    ///
    /// # Arguments
    /// * `enc` - [`EncodingTag`].
    ///
    /// # Returns
    /// Wire byte (`0..=3`).
    const fn enc_to_byte(enc: EncodingTag) -> u8 {
        match enc {
            EncodingTag::NativeUtf8 => 0,
            EncodingTag::Utf8 => 1,
            EncodingTag::Latin1 => 2,
            EncodingTag::Bytes => 3,
        }
    }

    /// Writes an optional `character(1)` (`None` -> `NA_character_`).
    ///
    /// # Arguments
    /// * `opt` - Optional string reference.
    fn write_opt_str(&mut self, opt: Option<&str>) {
        match opt {
            None => self.w.write_i32(-1),
            Some(s) => {
                let len = i32::try_from(s.len()).unwrap_or(i32::MAX);
                self.w.write_i32(len);
                self.w.write_bytes(s.as_bytes());
            }
        }
    }

    /// Writes [`RdsAttrs`] compactly (`0` byte when empty, `1` + structured fields when present).
    ///
    /// # Arguments
    /// * `attrs` - Object attributes.
    fn write_attrs(&mut self, attrs: &RdsAttrs) {
        if attrs.is_empty() {
            self.w.write_u8(0);
            return;
        }
        self.w.write_u8(1);
        // 1. names
        match &attrs.names {
            None => self.w.write_u8(0),
            Some(nms) => {
                self.w.write_u8(1);
                self.w.write_u32(u32::try_from(nms.len()).unwrap_or(0));
                for nm in nms {
                    self.write_opt_str(nm.as_deref());
                }
            }
        }
        // 2. dim
        match &attrs.dim {
            None => self.w.write_u8(0),
            Some(dims) => {
                self.w.write_u8(1);
                self.w.write_u32(u32::try_from(dims.len()).unwrap_or(0));
                for &d in dims {
                    self.w.write_u32(u32::try_from(d).unwrap_or(0));
                }
            }
        }
        // 3. dimnames
        match &attrs.dimnames {
            None => self.w.write_u8(0),
            Some(dn) => {
                self.w.write_u8(1);
                self.w.write_u32(u32::try_from(dn.len()).unwrap_or(0));
                for axis_opt in dn {
                    match axis_opt {
                        None => self.w.write_u8(0),
                        Some(axis_nms) => {
                            self.w.write_u8(1);
                            self.w.write_u32(u32::try_from(axis_nms.len()).unwrap_or(0));
                            for nm in axis_nms {
                                self.write_opt_str(nm.as_deref());
                            }
                        }
                    }
                }
            }
        }
        // 4. class
        match &attrs.class {
            None => self.w.write_u8(0),
            Some(cls) => {
                self.w.write_u8(1);
                self.w.write_u32(u32::try_from(cls.len()).unwrap_or(0));
                for c in cls {
                    self.w.write_str(c);
                }
            }
        }
        // 5. custom attributes
        self.w
            .write_u32(u32::try_from(attrs.custom.len()).unwrap_or(0));
        for (k, v) in &attrs.custom {
            self.write_symbol(k);
            self.write_value(v);
        }
    }

    /// Writes any [`RdsValue`] recursively into `self.w`.
    ///
    /// # Arguments
    /// * `val` - Value node to serialize.
    #[allow(clippy::too_many_lines)]
    fn write_value(&mut self, val: &RdsValue) {
        match val {
            RdsValue::Null => self.w.write_u8(TAG_NIL),
            RdsValue::MissingArg => self.w.write_u8(TAG_MISSINGARG),
            RdsValue::Symbol(s) => self.write_symbol(s),
            RdsValue::Builtin(b) => {
                self.w.write_u8(TAG_BUILTIN);
                self.w.write_str(b);
            }
            RdsValue::Env(eref) => self.write_env_ref(eref),
            RdsValue::Raw(bytes, attrs) => {
                self.w.write_u8(TAG_RAW);
                self.w.write_bytes(bytes);
                self.write_attrs(attrs);
            }
            RdsValue::Logical(vals, attrs) => {
                self.w.write_u8(TAG_LGL);
                self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
                for &lv in vals {
                    let word = match lv {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => i32::MIN,
                    };
                    self.w.write_i32(word);
                }
                self.write_attrs(attrs);
            }
            RdsValue::Integer(vals, attrs) => {
                self.w.write_u8(TAG_INT);
                self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
                for &iv in vals {
                    self.w.write_i32(iv.to_finite_i32().unwrap_or(i32::MIN));
                }
                self.write_attrs(attrs);
            }
            RdsValue::Double(vals, attrs) => {
                self.w.write_u8(TAG_REAL);
                self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
                for &dv in vals {
                    self.w.write_rdouble(dv);
                }
                self.write_attrs(attrs);
            }
            RdsValue::Complex(vals, attrs) => {
                self.w.write_u8(TAG_CPLX);
                self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
                for &cv in vals {
                    self.w.write_rdouble(cv.re);
                    self.w.write_rdouble(cv.im);
                }
                self.write_attrs(attrs);
            }
            RdsValue::Character(elems, attrs) => {
                self.w.write_u8(TAG_STR);
                self.w.write_u32(u32::try_from(elems.len()).unwrap_or(0));
                for elem in elems {
                    match elem {
                        None => self.w.write_u8(0),
                        Some((s, enc)) => {
                            self.w.write_u8(1);
                            self.w.write_u8(Self::enc_to_byte(*enc));
                            self.w.write_str(s);
                        }
                    }
                }
                self.write_attrs(attrs);
            }
            RdsValue::List {
                elems,
                is_pairlist,
                is_expr_vec,
                attrs,
            } => {
                let tag = if *is_pairlist {
                    TAG_PAIRLIST
                } else if *is_expr_vec {
                    TAG_EXPR_VEC
                } else {
                    TAG_VEC_LIST
                };
                self.w.write_u8(tag);
                self.w.write_u32(u32::try_from(elems.len()).unwrap_or(0));
                for e in elems {
                    self.write_value(e);
                }
                self.write_attrs(attrs);
            }
            RdsValue::Call { head, args, attrs } => {
                self.w.write_u8(TAG_LANG);
                self.write_value(head);
                self.w.write_u32(u32::try_from(args.len()).unwrap_or(0));
                for (tag_opt, aval) in args {
                    self.write_opt_str(tag_opt.as_deref());
                    self.write_value(aval);
                }
                self.write_attrs(attrs);
            }
            RdsValue::Closure {
                formals,
                body,
                env,
                attrs,
            } => {
                self.w.write_u8(TAG_CLOSURE);
                self.write_env_ref(env);
                self.w.write_u32(u32::try_from(formals.len()).unwrap_or(0));
                for f in formals {
                    self.write_symbol(&f.name);
                    self.w.write_u8(u8::from(f.is_dots));
                    match &f.default_expr {
                        None => self.w.write_u8(0),
                        Some(d) => {
                            self.w.write_u8(1);
                            self.write_value(d);
                        }
                    }
                }
                self.write_value(body);
                self.write_attrs(attrs);
            }
            RdsValue::S4 {
                class_name,
                package_name,
                slots,
            } => {
                self.w.write_u8(TAG_S4);
                self.w.write_str(class_name);
                self.write_opt_str(package_name.as_deref());
                self.w.write_u32(u32::try_from(slots.len()).unwrap_or(0));
                for (sname, sval) in slots {
                    self.write_symbol(sname);
                    self.write_value(sval);
                }
            }
            RdsValue::CompactSeq {
                desc,
                is_double,
                attrs,
            } => {
                self.w.write_u8(TAG_ALTREP_SEQ);
                self.w.write_i64(desc.start);
                self.w.write_i64(desc.step);
                self.w.write_i64(i64::try_from(desc.len).unwrap_or(0));
                self.w.write_u8(u8::from(*is_double));
                self.write_attrs(attrs);
            }
            RdsValue::AltRepState {
                package_name,
                class_name,
                state,
                attrs,
            } => {
                self.w.write_u8(TAG_ALTREP_STATE);
                self.w.write_str(package_name);
                self.w.write_str(class_name);
                self.w.write_bytes(state);
                self.write_attrs(attrs);
            }
        }
    }
}

/// Stateful `RDS` tree/graph decoder reconstructing cyclic environments and `REFSXP` references.
struct RdsDecoder<'a> {
    /// Underlying wire reader.
    r: WireReader<'a>,
    /// Reconstructed user environments.
    envs: Vec<RdsEnvDef>,
    /// `0`-indexed `REFSXP` table (`wire_ref_idx - 1`).
    refs: Vec<DecodedRef>,
    /// Monotonic counter assigning distinct `hook_id`s to decoded `PERSISTSXP` references.
    next_persist_id: u32,
}

impl<'a> RdsDecoder<'a> {
    /// Decodes an uncompressed `RDS` stream into an [`RdsDocument`].
    ///
    /// # Arguments
    /// * `data` - Decompressed `RDS` payload bytes.
    ///
    /// # Returns
    /// Reconstructed [`RdsDocument`].
    ///
    /// # Errors
    /// Returns [`RookError::RdsUnsupportedVersion`] (`E1305`) on unsupported version, or
    /// [`RookError::RdsFormatCorrupt`] (`E1304`) on malformed structure.
    fn decode_doc(data: &'a [u8]) -> RookResult<RdsDocument> {
        let mut r = WireReader::new(data)?;
        let raw_ver = r.read_u32()?;
        let version = RdsFormatVersion::try_from_u32(raw_ver)?;
        let _writer_ver = r.read_u32()?;
        let _min_reader = r.read_u32()?;
        if version == RdsFormatVersion::V3 {
            let _native_enc = r.read_str()?;
        }
        let mut dec = Self {
            r,
            envs: Vec::new(),
            refs: Vec::new(),
            next_persist_id: 0,
        };
        let root = dec.read_value()?;
        Ok(RdsDocument {
            root,
            envs: dec.envs,
        })
    }

    /// Looks up a `1`-based `REFSXP` handle in `self.refs`.
    ///
    /// # Arguments
    /// * `wire_idx` - `1`-based reference index.
    ///
    /// # Returns
    /// Cloned [`DecodedRef`].
    ///
    /// # Errors
    /// Returns `E1304` if `wire_idx == 0` or exceeds `self.refs.len()`.
    fn resolve_ref(&self, wire_idx: u32) -> RookResult<DecodedRef> {
        let Some(zb) = wire_idx
            .checked_sub(1)
            .and_then(|z| usize::try_from(z).ok())
        else {
            return Err(self.r.corrupt("zero REFSXP index in RDS stream"));
        };
        self.refs.get(zb).cloned().ok_or_else(|| {
            self.r
                .corrupt(format!("out-of-bounds REFSXP index {wire_idx}"))
        })
    }

    /// Reads an interned symbol (`TAG_SYM` or `TAG_REF` pointing to `DecodedRef::Sym`).
    ///
    /// # Returns
    /// Symbol name string.
    ///
    /// # Errors
    /// Returns `E1304` on invalid tag or non-symbol `REFSXP`.
    fn read_symbol(&mut self) -> RookResult<String> {
        let tag = self.r.read_u8()?;
        match tag {
            TAG_SYM => {
                let s = self.r.read_str()?;
                self.refs.push(DecodedRef::Sym(s.clone()));
                Ok(s)
            }
            TAG_REF => {
                let idx = self.r.read_u32()?;
                match self.resolve_ref(idx)? {
                    DecodedRef::Sym(s) => Ok(s),
                    DecodedRef::UserEnv(_) | DecodedRef::Persist(..) => Err(self
                        .r
                        .corrupt("REFSXP expected symbol, got environment/hook")),
                }
            }
            other => Err(self
                .r
                .corrupt(format!("expected SYMSXP/REFSXP tag, found {other}"))),
        }
    }

    /// Reads an [`RdsEnvRef`] from a pre-read `tag` byte.
    ///
    /// # Arguments
    /// * `tag` - Already-consumed wire tag byte.
    ///
    /// # Returns
    /// Decoded [`RdsEnvRef`].
    ///
    /// # Errors
    /// Returns `E1304` on invalid environment tag or malformed bindings.
    fn read_env_from_tag(&mut self, tag: u8) -> RookResult<RdsEnvRef> {
        match tag {
            TAG_EMPTYENV => Ok(RdsEnvRef::EmptyEnv),
            TAG_BASEENV => Ok(RdsEnvRef::BaseEnv),
            TAG_GLOBALENV => Ok(RdsEnvRef::GlobalEnv),
            TAG_PERSIST => {
                let key = self.r.read_str()?;
                let hid = self.next_persist_id;
                self.next_persist_id = self.next_persist_id.saturating_add(1);
                self.refs.push(DecodedRef::Persist(hid, key.clone()));
                Ok(RdsEnvRef::PersistentHook { hook_id: hid, key })
            }
            TAG_REF => {
                let idx = self.r.read_u32()?;
                match self.resolve_ref(idx)? {
                    DecodedRef::UserEnv(eid) => Ok(RdsEnvRef::UserEnv(eid)),
                    DecodedRef::Persist(hid, key) => {
                        Ok(RdsEnvRef::PersistentHook { hook_id: hid, key })
                    }
                    DecodedRef::Sym(_) => {
                        Err(self.r.corrupt("REFSXP expected environment, got symbol"))
                    }
                }
            }
            TAG_ENV => {
                // Pre-allocate placeholder slot and push to `self.refs` BEFORE reading body!
                let slot_u32 = u32::try_from(self.envs.len()).unwrap_or(0);
                self.envs.push(RdsEnvDef {
                    locked: false,
                    parent: RdsEnvRef::EmptyEnv,
                    bindings: Vec::new(),
                    attrs: RdsAttrs::default(),
                });
                self.refs.push(DecodedRef::UserEnv(slot_u32));

                let locked = self.r.read_u8()? != 0;
                let parent_tag = self.r.read_u8()?;
                let parent = self.read_env_from_tag(parent_tag)?;
                let bcount = self.r.read_checked_len()?;
                let mut bindings = Vec::with_capacity(bcount.min(1024));
                for _ in 0..bcount {
                    let bname = self.read_symbol()?;
                    let bval = self.read_value()?;
                    bindings.push((bname, bval));
                }
                let attrs = self.read_attrs()?;
                let _ = self
                    .envs
                    .get_mut(usize::try_from(slot_u32).unwrap_or(0))
                    .map(|slot| {
                        *slot = RdsEnvDef {
                            locked,
                            parent,
                            bindings,
                            attrs,
                        };
                    });
                Ok(RdsEnvRef::UserEnv(slot_u32))
            }
            other => Err(self
                .r
                .corrupt(format!("invalid environment tag {other} in RDS stream"))),
        }
    }

    /// Decodes a 1-byte encoding discriminant into [`EncodingTag`].
    ///
    /// # Arguments
    /// * `b` - Wire encoding byte.
    ///
    /// # Returns
    /// [`EncodingTag`].
    ///
    /// # Errors
    /// Returns `E1304` on unknown encoding byte `> 3`.
    fn byte_to_enc(&self, b: u8) -> RookResult<EncodingTag> {
        match b {
            0 => Ok(EncodingTag::NativeUtf8),
            1 => Ok(EncodingTag::Utf8),
            2 => Ok(EncodingTag::Latin1),
            3 => Ok(EncodingTag::Bytes),
            other => Err(self.r.corrupt(format!("invalid EncodingTag byte {other}"))),
        }
    }

    /// Reads an optional string (`-1` -> `None`, `>= 0` -> `Some(String)`).
    ///
    /// # Returns
    /// `Option<String>`.
    ///
    /// # Errors
    /// Returns `E1304` on malformed UTF-8 or truncated stream.
    fn read_opt_str(&mut self) -> RookResult<Option<String>> {
        let marker = self.r.read_i32()?;
        if marker < 0 {
            return Ok(None);
        }
        Ok(Some(self.r.read_str()?))
    }

    /// Reads an [`RdsAttrs`] block.
    ///
    /// # Returns
    /// Decoded [`RdsAttrs`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated or corrupt attribute fields.
    fn read_attrs(&mut self) -> RookResult<RdsAttrs> {
        let present = self.r.read_u8()?;
        if present == 0 {
            return Ok(RdsAttrs::default());
        }
        let names = if self.r.read_u8()? != 0 {
            let n = self.r.read_checked_len()?;
            let mut v = Vec::with_capacity(n.min(1024));
            for _ in 0..n {
                v.push(self.read_opt_str()?);
            }
            Some(v)
        } else {
            None
        };
        let dim = if self.r.read_u8()? != 0 {
            let n = self.r.read_checked_len()?;
            let mut v = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                let d = usize::try_from(self.r.read_u32()?).unwrap_or(0);
                v.push(d);
            }
            Some(v)
        } else {
            None
        };
        let dimnames = if self.r.read_u8()? != 0 {
            let rank = self.r.read_checked_len()?;
            let mut axes = Vec::with_capacity(rank.min(64));
            for _ in 0..rank {
                if self.r.read_u8()? == 0 {
                    axes.push(None);
                } else {
                    let alen = self.r.read_checked_len()?;
                    let mut anms = Vec::with_capacity(alen.min(1024));
                    for _ in 0..alen {
                        anms.push(self.read_opt_str()?);
                    }
                    axes.push(Some(anms));
                }
            }
            Some(axes)
        } else {
            None
        };
        let class = if self.r.read_u8()? != 0 {
            let n = self.r.read_checked_len()?;
            let mut cls = Vec::with_capacity(n.min(64));
            for _ in 0..n {
                cls.push(self.r.read_str()?);
            }
            Some(cls)
        } else {
            None
        };
        let ccount = self.r.read_checked_len()?;
        let mut custom = Vec::with_capacity(ccount.min(256));
        for _ in 0..ccount {
            let k = self.read_symbol()?;
            let v = self.read_value()?;
            custom.push((k, v));
        }
        Ok(RdsAttrs {
            names,
            dim,
            dimnames,
            class,
            custom,
        })
    }

    /// Reads any [`RdsValue`] recursively from `self.r`.
    ///
    /// # Returns
    /// Decoded [`RdsValue`].
    ///
    /// # Errors
    /// Returns `E1304` on unknown tag, truncated payload, or invalid reference index.
    #[allow(clippy::too_many_lines)]
    fn read_value(&mut self) -> RookResult<RdsValue> {
        let tag = self.r.read_u8()?;
        match tag {
            TAG_NIL => Ok(RdsValue::Null),
            TAG_MISSINGARG => Ok(RdsValue::MissingArg),
            TAG_SYM => {
                let s = self.r.read_str()?;
                self.refs.push(DecodedRef::Sym(s.clone()));
                Ok(RdsValue::Symbol(s))
            }
            TAG_REF => {
                let idx = self.r.read_u32()?;
                match self.resolve_ref(idx)? {
                    DecodedRef::Sym(s) => Ok(RdsValue::Symbol(s)),
                    DecodedRef::UserEnv(eid) => Ok(RdsValue::Env(RdsEnvRef::UserEnv(eid))),
                    DecodedRef::Persist(hid, key) => Ok(RdsValue::Env(RdsEnvRef::PersistentHook {
                        hook_id: hid,
                        key,
                    })),
                }
            }
            TAG_BUILTIN => Ok(RdsValue::Builtin(self.r.read_str()?)),
            TAG_EMPTYENV | TAG_BASEENV | TAG_GLOBALENV | TAG_ENV | TAG_PERSIST => {
                Ok(RdsValue::Env(self.read_env_from_tag(tag)?))
            }
            TAG_RAW => {
                let bytes = self.r.read_bytes()?;
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Raw(bytes, attrs))
            }
            TAG_LGL => {
                let n = self.r.read_checked_len()?;
                let mut vals = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let w = self.r.read_i32()?;
                    let lv = match w {
                        0 => RLogical::False,
                        i32::MIN => RLogical::Na,
                        _ => RLogical::True,
                    };
                    vals.push(lv);
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Logical(vals, attrs))
            }
            TAG_INT => {
                let n = self.r.read_checked_len()?;
                let mut vals = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let w = self.r.read_i32()?;
                    vals.push(RInteger::from_finite_i32(w).unwrap_or(RInteger::NA));
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Integer(vals, attrs))
            }
            TAG_REAL => {
                let n = self.r.read_checked_len()?;
                let mut vals = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    vals.push(self.r.read_rdouble()?);
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Double(vals, attrs))
            }
            TAG_CPLX => {
                let n = self.r.read_checked_len()?;
                let mut vals = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let re = self.r.read_rdouble()?;
                    let im = self.r.read_rdouble()?;
                    vals.push(RComplex::new(re, im));
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Complex(vals, attrs))
            }
            TAG_STR => {
                let n = self.r.read_checked_len()?;
                let mut elems = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    if self.r.read_u8()? == 0 {
                        elems.push(None);
                    } else {
                        let enc_byte = self.r.read_u8()?;
                        let enc = self.byte_to_enc(enc_byte)?;
                        let s = self.r.read_str()?;
                        elems.push(Some((s, enc)));
                    }
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Character(elems, attrs))
            }
            TAG_VEC_LIST | TAG_PAIRLIST | TAG_EXPR_VEC => {
                let n = self.r.read_checked_len()?;
                let mut elems = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    elems.push(self.read_value()?);
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::List {
                    elems,
                    is_pairlist: tag == TAG_PAIRLIST,
                    is_expr_vec: tag == TAG_EXPR_VEC,
                    attrs,
                })
            }
            TAG_LANG => {
                let head = Box::new(self.read_value()?);
                let n = self.r.read_checked_len()?;
                let mut args = Vec::with_capacity(n.min(256));
                for _ in 0..n {
                    let t = self.read_opt_str()?;
                    let v = self.read_value()?;
                    args.push((t, v));
                }
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Call { head, args, attrs })
            }
            TAG_CLOSURE => {
                let etag = self.r.read_u8()?;
                let env = self.read_env_from_tag(etag)?;
                let n = self.r.read_checked_len()?;
                let mut formals = Vec::with_capacity(n.min(128));
                for _ in 0..n {
                    let name = self.read_symbol()?;
                    let is_dots = self.r.read_u8()? != 0;
                    let default_expr = if self.r.read_u8()? != 0 {
                        Some(self.read_value()?)
                    } else {
                        None
                    };
                    formals.push(RdsFormal {
                        name,
                        default_expr,
                        is_dots,
                    });
                }
                let body = Box::new(self.read_value()?);
                let attrs = self.read_attrs()?;
                Ok(RdsValue::Closure {
                    formals,
                    body,
                    env,
                    attrs,
                })
            }
            TAG_S4 => {
                let class_name = self.r.read_str()?;
                let package_name = self.read_opt_str()?;
                let n = self.r.read_checked_len()?;
                let mut slots = Vec::with_capacity(n.min(128));
                for _ in 0..n {
                    let sname = self.read_symbol()?;
                    let sval = self.read_value()?;
                    slots.push((sname, sval));
                }
                Ok(RdsValue::S4 {
                    class_name,
                    package_name,
                    slots,
                })
            }
            TAG_ALTREP_SEQ => {
                let start = self.r.read_i64()?;
                let step = self.r.read_i64()?;
                let raw_len = self.r.read_i64()?;
                let Ok(len) = u64::try_from(raw_len) else {
                    return Err(self.r.corrupt("negative ALTREP sequence length"));
                };
                if step == 0 {
                    return Err(self.r.corrupt("zero ALTREP sequence step"));
                }
                let is_double = self.r.read_u8()? != 0;
                let attrs = self.read_attrs()?;
                Ok(RdsValue::CompactSeq {
                    desc: CompactSeqDesc {
                        start,
                        step,
                        len,
                        refcount: RefCountWord::UNIQUE,
                    },
                    is_double,
                    attrs,
                })
            }
            TAG_ALTREP_STATE => {
                let package_name = self.r.read_str()?;
                let class_name = self.r.read_str()?;
                let state = self.r.read_bytes()?;
                let attrs = self.read_attrs()?;
                Ok(RdsValue::AltRepState {
                    package_name,
                    class_name,
                    state,
                    attrs,
                })
            }
            other => Err(self.r.corrupt(format!("unrecognized RDS SEXP tag {other}"))),
        }
    }
}

// ============================================================================
// Section 3: Public `RDS` (`serialize` / `saveRDS`) & `RData` (`save` / `load`) APIs
// ============================================================================

/// Serializes `doc` into an `RDS` stream with optional stream compression (`serialize` / `saveRDS`).
///
/// # Arguments
/// * `doc` - Object and environment graph to serialize.
/// * `format` - Wire format (`Xdr`, `NativeBinary`, or `Ascii`).
/// * `version` - Format version (`V2` or `V3`).
/// * `compression` - Stream compression (`None` for raw `serialize`, `Gzip`/`Bzip2`/`Xz` for `saveRDS`).
///
/// # Returns
/// Encoded (and optionally compressed) `RDS` byte vector.
#[must_use]
pub fn encode_rds(
    doc: &RdsDocument,
    format: RdsWireFormat,
    version: RdsFormatVersion,
    compression: CompressionKind,
) -> Vec<u8> {
    let raw = RdsEncoder::encode_doc(doc, format, version);
    compress_bytes(compression, &raw)
}

/// Deserializes an `RDS` stream (`unserialize` / `readRDS`), transparently decompressing `gzip`/`zlib`/`bzip2`/`xz`.
///
/// # Arguments
/// * `input` - Raw or compressed `RDS` stream bytes.
///
/// # Returns
/// Reconstructed [`RdsDocument`].
///
/// # Errors
/// Returns [`RookError::RdsFormatCorrupt`] (`E1304`) if decompression or wire decoding fails, or
/// [`RookError::RdsUnsupportedVersion`] (`E1305`) if the format version is not `2` or `3`.
pub fn decode_rds(input: &[u8]) -> RookResult<RdsDocument> {
    let decompressed = auto_decompress(input).map_err(|e| RookError::RdsFormatCorrupt {
        offset: 0,
        reason: format!("compressed RDS framing corrupt: {e}"),
    })?;
    RdsDecoder::decode_doc(&decompressed)
}

/// Encodes a multi-object `RData` workspace archive (`save(..., file)`).
///
/// Wraps `named_objects` into an `RDX3\n` / `RDB3\n` / `RDA3\n` (or `*2\n`) container followed by
/// an `RDS` tagged pairlist sharing `envs`.
///
/// # Arguments
/// * `named_objects` - Ordered `(binding_name, value)` pairs to save.
/// * `envs` - Shared user environment arena referenced by `named_objects`.
/// * `format` - Wire format (`Xdr`, `NativeBinary`, or `Ascii`).
/// * `version` - Format version (`V2` or `V3`).
/// * `compression` - Stream compression (`Gzip` default when `!ascii`).
///
/// # Returns
/// Serialized `RData` byte vector.
#[must_use]
pub fn encode_rdata(
    named_objects: &[(String, RdsValue)],
    envs: Vec<RdsEnvDef>,
    format: RdsWireFormat,
    version: RdsFormatVersion,
    compression: CompressionKind,
) -> Vec<u8> {
    let mut names = Vec::with_capacity(named_objects.len());
    let mut elems = Vec::with_capacity(named_objects.len());
    for (nm, val) in named_objects {
        names.push(Some(nm.clone()));
        elems.push(val.clone());
    }
    let root = RdsValue::List {
        elems,
        is_pairlist: true,
        is_expr_vec: false,
        attrs: RdsAttrs {
            names: Some(names),
            ..RdsAttrs::default()
        },
    };
    let doc = RdsDocument { root, envs };
    let rds_body = RdsEncoder::encode_doc(&doc, format, version);
    let mut container = Vec::with_capacity(rds_body.len().saturating_add(5));
    container.extend_from_slice(&format.rdata_magic(version));
    container.extend_from_slice(&rds_body);
    compress_bytes(compression, &container)
}

/// Decoded multi-object `RData` workspace payload `(named_objects, shared_envs)`.
pub type RDataContents = (Vec<(String, RdsValue)>, Vec<RdsEnvDef>);

/// Decodes a multi-object `RData` workspace archive (`load(file, envir)`).
///
/// # Arguments
/// * `input` - Raw or compressed `RData` file bytes.
///
/// # Returns
/// Decoded [`RDataContents`] `(named_objects, shared_envs)`.
///
/// # Errors
/// Returns [`RookError::RdsFormatCorrupt`] (`E1304`) on invalid `RD*` magic or corrupt body, or
/// [`RookError::RdsUnsupportedVersion`] (`E1305`) on unsupported `RData` version digit.
pub fn decode_rdata(input: &[u8]) -> RookResult<RDataContents> {
    let decompressed = auto_decompress(input).map_err(|e| RookError::RdsFormatCorrupt {
        offset: 0,
        reason: format!("compressed RData framing corrupt: {e}"),
    })?;
    let Some(magic) = decompressed.get(..5) else {
        return Err(RookError::RdsFormatCorrupt {
            offset: 0,
            reason: "stream shorter than 5-byte RData header".to_owned(),
        });
    };
    if magic.get(..2) != Some(b"RD")
        || !matches!(magic.get(2), Some(b'X' | b'B' | b'A'))
        || magic.get(4) != Some(&b'\n')
    {
        return Err(RookError::RdsFormatCorrupt {
            offset: 0,
            reason: "invalid RData magic header (expected RDX3/RDB3/RDA3)".to_owned(),
        });
    }
    let ver_digit = magic.get(3).copied().unwrap_or(0);
    let ver_num = u32::from(ver_digit.wrapping_sub(b'0'));
    let _ = RdsFormatVersion::try_from_u32(ver_num)?;

    let body = decompressed.get(5..).unwrap_or(&[]);
    let doc = RdsDecoder::decode_doc(body)?;
    let RdsValue::List {
        elems,
        is_pairlist: true,
        attrs,
        ..
    } = doc.root
    else {
        return Err(RookError::RdsFormatCorrupt {
            offset: 5,
            reason: "RData root payload is not a tagged pairlist".to_owned(),
        });
    };
    let names = attrs.names.unwrap_or_default();
    let mut pairs = Vec::with_capacity(elems.len());
    for (idx, val) in elems.into_iter().enumerate() {
        let Some(Some(nm)) = names.get(idx) else {
            return Err(RookError::RdsFormatCorrupt {
                offset: 5,
                reason: "RData pairlist entry missing symbol name".to_owned(),
            });
        };
        pairs.push((nm.clone(), val));
    }
    Ok((pairs, doc.envs))
}
