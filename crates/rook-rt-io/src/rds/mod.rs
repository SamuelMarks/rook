// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `RDS` Format Version 2/3 and `RData` serializer & deserializer (`rook-rt-io::rds`).
//!
//! Supports `XDR` (`"X\n"`), Native-Binary (`"B\n"`), and `ASCII` (`"A\n"`) wire formats across
//! all atomic vectors (preserving `NA_real_` payload `1954` vs `NaN` and `EncodingTag`),
//! `list`, `pairlist`, `expression`, `symbol`, `language` calls, `closure`s, cyclic lexical
//! environments (`REFSXP` reference-table deduplication), `PERSISTSXP` `refhook` external
//! references, `S3`/`S4` objects, attributes, and `O(1)` `CompactSeqDesc` `ALTREP` sequences.

/// Stateful `RDS` tree/graph decoder reconstructing cyclic environments and `REFSXP` references.
///
mod decoder;

/// Stateful `RDS` tree/graph encoder maintaining the `1`-based `REFSXP` deduplication table.
///
mod encoder;

/// Low-level `XDR`, `NativeBinary`, and `ASCII` wire sink and source primitives.
///
mod wire;

use crate::compression::{CompressionKind, auto_decompress, compress_bytes};
use decoder::RdsDecoder;
use encoder::RdsEncoder;
use rook_core::{EncodingTag, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt_core::seq::CompactSeqDesc;

/// Canonical wire IEEE-754 word (`0x7ff0_0000_0000_07a2`, payload `1954`) for `NA_real_` in `RDS`.
pub const RDS_WIRE_NA_REAL_BITS: u64 = 0x7ff0_0000_0000_07a2;

/// Packed R writer version integer for R `4.6.0` (`(4 << 16) | (6 << 8) | 0`).
pub const RDS_WRITER_VERSION_R46: u32 = 0x0004_0600;

/// Packed minimum reader R version for Format Version 3 (`3.5.0`).
pub(super) const RDS_MIN_READER_V3: u32 = 0x0003_0500;

/// Packed minimum reader R version for Format Version 2 (`2.3.0`).
pub(super) const RDS_MIN_READER_V2: u32 = 0x0002_0300;

/// Maximum single vector allocation count accepted from an untrusted `RDS` stream (`256M` elements).
pub(super) const MAX_RDS_VECTOR_LEN: usize = 268_435_456;

/// Wire tag (`1`) for interned symbols (`SYMSXP`).
pub(super) const TAG_SYM: u8 = 1;
/// Wire tag (`2`) for dotted pairlists (`LISTSXP`).
pub(super) const TAG_PAIRLIST: u8 = 2;
/// Wire tag (`3`) for lexical closures (`CLOSXP`).
pub(super) const TAG_CLOSURE: u8 = 3;
/// Wire tag (`4`) for lexical environments (`ENVSXP`).
pub(super) const TAG_ENV: u8 = 4;
/// Wire tag (`6`) for homoiconic language calls (`LANGSXP`).
pub(super) const TAG_LANG: u8 = 6;
/// Wire tag (`8`) for builtin primitives (`BUILTINSXP`).
pub(super) const TAG_BUILTIN: u8 = 8;
/// Wire tag (`10`) for three-valued logical vectors (`LGLSXP`).
pub(super) const TAG_LGL: u8 = 10;
/// Wire tag (`13`) for 32-bit integer vectors (`INTSXP`).
pub(super) const TAG_INT: u8 = 13;
/// Wire tag (`14`) for IEEE-754 double vectors (`REALSXP`).
pub(super) const TAG_REAL: u8 = 14;
/// Wire tag (`15`) for complex vectors (`CPLXSXP`).
pub(super) const TAG_CPLX: u8 = 15;
/// Wire tag (`16`) for character vectors (`STRSXP`).
pub(super) const TAG_STR: u8 = 16;
/// Wire tag (`19`) for generic lists (`VECSXP`).
pub(super) const TAG_VEC_LIST: u8 = 19;
/// Wire tag (`20`) for expression vectors (`EXPRSXP`).
pub(super) const TAG_EXPR_VEC: u8 = 20;
/// Wire tag (`24`) for raw byte vectors (`RAWSXP`).
pub(super) const TAG_RAW: u8 = 24;
/// Wire tag (`25`) for S4 instances (`S4SXP`).
pub(super) const TAG_S4: u8 = 25;
/// Wire tag (`238`) for `ALTREP` compact arithmetic sequences.
pub(super) const TAG_ALTREP_SEQ: u8 = 238;
/// Wire tag (`239`) for extensible `ALTREP` custom/built-in serialized state payloads.
pub(super) const TAG_ALTREP_STATE: u8 = 239;
/// Wire tag (`241`) for `baseenv()`.
pub(super) const TAG_BASEENV: u8 = 241;
/// Wire tag (`242`) for `emptyenv()`.
pub(super) const TAG_EMPTYENV: u8 = 242;
/// Wire tag (`247`) for `refhook` persistent external references (`PERSISTSXP`).
pub(super) const TAG_PERSIST: u8 = 247;
/// Wire tag (`251`) for `MissingArg`.
pub(super) const TAG_MISSINGARG: u8 = 251;
/// Wire tag (`253`) for `.GlobalEnv`.
pub(super) const TAG_GLOBALENV: u8 = 253;
/// Wire tag (`254`) for `NULL` (`NILVALUE_SXP`).
pub(super) const TAG_NIL: u8 = 254;
/// Wire tag (`255`) for `1`-based reference-table backreferences (`REFSXP`).
pub(super) const TAG_REF: u8 = 255;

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
        /// Opaque reconstruction payload produced by `AltRepBacking::serialize_state`.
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

/// Serializes `doc` into an `RDS` stream with optional stream compression (`serialize` / `saveRDS`).
///
/// # Arguments
/// * `doc` - Object and environment graph to serialize.
/// * `format` - Wire format (`Xdr`, `NativeBinary`, or `Ascii`).
/// * `version` - Format version (`V2` or `V3`).
/// * `compression` - Stream compression (`None` for `serialize`, `Gzip`/`Bzip2`/`Xz` for `saveRDS`).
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

/// Deserializes an `RDS` stream (`unserialize` / `readRDS`), auto-decompressing framed containers.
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
