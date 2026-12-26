// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary codec (`ROOKAOT\x02` / `ROOKAOT\x01`) for pre-lowered standalone `.rookb` program bundles.

/// Legacy `ROOKAOT\x01` binary payload deserializer.
///
mod v1_codec;

pub use crate::bundle_plan::precompile_bundle_closures;

use crate::bundle_plan::{decode_v2_payload, encode_v2_payload};
use rook_core::{FileId, RLogical};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::materialize_altrep_to_atomic;
use rook_eval_core::lower_ast::parse_and_lower_r;
use rook_eval_core::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal};
use v1_codec::decode_v1_payload;

/// Legacy 8-byte ASCII + version magic header identifying a `ROOKAOT\x01` program bundle.
pub const BUNDLE_MAGIC_V1: &[u8; 8] = b"ROOKAOT\x01";

/// Compact deduplicated 8-byte ASCII + version magic header (`ROOKAOT\x02`) for `.rookb` bundles.
pub const BUNDLE_MAGIC_V2: &[u8; 8] = b"ROOKAOT\x02";

/// Default 8-byte magic header emitted by [`AotBundle::encode`] (`ROOKAOT\x02`).
pub const BUNDLE_MAGIC: &[u8; 8] = BUNDLE_MAGIC_V2;

/// Total byte size of the fixed [`AotBundle`] header (`8` magic + `1` opt tag + `8` checksum).
const HEADER_LEN: usize = 17;

/// FNV-1a 64-bit offset basis constant.
const FNV1A_64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;

/// FNV-1a 64-bit prime multiplier constant.
const FNV1A_64_PRIME: u64 = 0x0100_0000_01b3;

/// Optimization tier recorded inside an [`AotBundle`] header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptLevelTag {
    /// `-O0`: Unoptimized tier (`0`).
    O0,
    /// `-O1`: Basic optimization tier (`1`).
    O1,
    /// `-O2`: Standard vectorization tier (`2`).
    O2,
    /// `-O3`: Aggressive loop-tiling and SIMD tier (`3`).
    O3,
}

impl OptLevelTag {
    /// Encodes this [`OptLevelTag`] as its canonical header byte (`0..=3`).
    ///
    /// # Returns
    /// Canonical tag byte.
    #[must_use]
    pub const fn to_byte(self) -> u8 {
        match self {
            Self::O0 => 0,
            Self::O1 => 1,
            Self::O2 => 2,
            Self::O3 => 3,
        }
    }

    /// Decodes an [`OptLevelTag`] from a raw header `byte`.
    ///
    /// # Arguments
    /// * `byte` - Raw optimization tag byte from the bundle header.
    ///
    /// # Returns
    /// Validated [`OptLevelTag`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] when `byte` is outside `0..=3`.
    pub fn from_byte(byte: u8) -> RookResult<Self> {
        match byte {
            0 => Ok(Self::O0),
            1 => Ok(Self::O1),
            2 => Ok(Self::O2),
            3 => Ok(Self::O3),
            other => Err(corrupt(format!("invalid OptLevelTag byte {other}"))),
        }
    }
}

/// Pre-lowered homoiconic R program bundle ready for zero-parse execution in an R session.
#[derive(Debug, Clone, PartialEq)]
pub struct AotBundle {
    /// Optimization tier under which the standalone artifact was built.
    pub opt_level: OptLevelTag,
    /// Ordered top-level homoiconic [`RVal`] statements.
    pub statements: Vec<RVal>,
}

impl AotBundle {
    /// Constructs a new [`AotBundle`] from pre-lowered `statements` and `opt_level`.
    ///
    /// # Arguments
    /// * `opt_level` - Recorded [`OptLevelTag`].
    /// * `statements` - Top-level homoiconic [`RVal`] statements.
    ///
    /// # Returns
    /// Constructed [`AotBundle`].
    #[must_use]
    pub const fn new(opt_level: OptLevelTag, statements: Vec<RVal>) -> Self {
        Self {
            opt_level,
            statements,
        }
    }

    /// Lexes, parses, lowers UTF-8 R `source`, and pre-compiles top-level `.GlobalEnv` closures.
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`].
    /// * `source` - Full UTF-8 R script text.
    /// * `opt_level` - Optimization tier tag to record in the bundle header.
    ///
    /// # Returns
    /// Verified [`AotBundle`].
    ///
    /// # Errors
    /// Propagates lexical or syntax [`RookError`]s from [`parse_and_lower_r`].
    pub fn compile_source(file: FileId, source: &str, opt_level: OptLevelTag) -> RookResult<Self> {
        let mut statements = parse_and_lower_r(file, source)?;
        precompile_bundle_closures(&mut statements);
        Ok(Self::new(opt_level, statements))
    }

    /// Serializes this [`AotBundle`] into a compact `ROOKAOT\x02` byte buffer with FNV-1a64 checksum.
    ///
    /// # Returns
    /// Complete binary bundle bytes (`magic_v2 || opt_tag || checksum_le64 || v2_payload`).
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let payload = encode_v2_payload(&self.statements);
        let checksum = fnv1a64(&payload);
        let mut out = Vec::with_capacity(HEADER_LEN.saturating_add(payload.len()));
        out.extend_from_slice(BUNDLE_MAGIC);
        out.push(self.opt_level.to_byte());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&payload);
        out
    }

    /// Serializes this [`AotBundle`] using the legacy `ROOKAOT\x01` format.
    ///
    /// # Returns
    /// Complete legacy `ROOKAOT\x01` binary bundle bytes.
    #[must_use]
    pub fn encode_v1(&self) -> Vec<u8> {
        let mut payload = BundleWriter::default();
        payload.write_len(self.statements.len());
        for stmt in &self.statements {
            payload.write_rval(stmt);
        }
        let checksum = fnv1a64(&payload.buf);
        let mut out = Vec::with_capacity(HEADER_LEN.saturating_add(payload.buf.len()));
        out.extend_from_slice(BUNDLE_MAGIC_V1);
        out.push(self.opt_level.to_byte());
        out.extend_from_slice(&checksum.to_le_bytes());
        out.extend_from_slice(&payload.buf);
        out
    }

    /// Validates and deserializes an [`AotBundle`] (`ROOKAOT\x02` or legacy `ROOKAOT\x01`) from `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Raw binary bundle buffer.
    ///
    /// # Returns
    /// Verified [`AotBundle`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on truncated headers/payloads, bad magic, or checksum mismatch.
    pub fn decode(bytes: &[u8]) -> RookResult<Self> {
        let header = bytes
            .get(0..HEADER_LEN)
            .ok_or_else(|| corrupt("bundle shorter than 17-byte header"))?;
        let magic = header.get(0..8);
        let is_v2 = if magic == Some(BUNDLE_MAGIC_V2.as_slice()) {
            true
        } else if magic == Some(BUNDLE_MAGIC_V1.as_slice()) {
            false
        } else {
            return Err(corrupt("invalid ROOKAOT magic header"));
        };
        let opt_byte = header.get(8).copied().unwrap_or(255);
        let opt_level = OptLevelTag::from_byte(opt_byte)?;
        let expected_csum = u64::from_le_bytes([
            header.get(9).copied().unwrap_or(0),
            header.get(10).copied().unwrap_or(0),
            header.get(11).copied().unwrap_or(0),
            header.get(12).copied().unwrap_or(0),
            header.get(13).copied().unwrap_or(0),
            header.get(14).copied().unwrap_or(0),
            header.get(15).copied().unwrap_or(0),
            header.get(16).copied().unwrap_or(0),
        ]);
        let payload = bytes.get(HEADER_LEN..).unwrap_or_default();
        let actual_csum = fnv1a64(payload);
        if actual_csum != expected_csum {
            return Err(corrupt(format!(
                "FNV-1a64 checksum mismatch (expected {expected_csum:#018x}, got {actual_csum:#018x})"
            )));
        }
        let statements = if is_v2 {
            decode_v2_payload(payload)?
        } else {
            decode_v1_payload(payload)?
        };
        Ok(Self {
            opt_level,
            statements,
        })
    }
}

/// Computes deterministic 64-bit FNV-1a hash over `bytes`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
///
/// # Returns
/// 64-bit FNV-1a digest.
#[must_use]
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV1A_64_OFFSET;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
    }
    hash
}

/// Constructs [`RookError::AotBundleCorrupt`] from a human-readable `reason`.
///
/// # Arguments
/// * `reason` - Explanation of the bundle corruption.
///
/// # Returns
/// [`RookError::AotBundleCorrupt`].
fn corrupt(reason: impl Into<String>) -> RookError {
    RookError::AotBundleCorrupt {
        reason: reason.into(),
    }
}

/// Little-endian legacy `ROOKAOT\x01` binary payload encoder for [`AotBundle::encode_v1`].
#[derive(Default)]
struct BundleWriter {
    /// Output byte buffer.
    buf: Vec<u8>,
}

impl BundleWriter {
    /// Appends a single byte `v`.
    ///
    /// # Arguments
    /// * `v` - Byte to append.
    fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    /// Appends a boolean flag `b` (`0` or `1`).
    ///
    /// # Arguments
    /// * `b` - Boolean value.
    fn write_bool(&mut self, b: bool) {
        self.write_u8(u8::from(b));
    }

    /// Appends a little-endian `u32` `v`.
    ///
    /// # Arguments
    /// * `v` - Unsigned 32-bit integer.
    fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// Appends a little-endian `i32` `v`.
    ///
    /// # Arguments
    /// * `v` - Signed 32-bit integer.
    fn write_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// Appends a little-endian `u64` `v`.
    ///
    /// # Arguments
    /// * `v` - Unsigned 64-bit integer.
    fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// Appends a little-endian `i64` `v`.
    ///
    /// # Arguments
    /// * `v` - Signed 64-bit integer.
    fn write_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// Appends a collection length `len` as little-endian `u32`.
    ///
    /// # Arguments
    /// * `len` - Element or byte length.
    fn write_len(&mut self, len: usize) {
        self.write_u32(u32::try_from(len).unwrap_or(u32::MAX));
    }

    /// Appends a length-prefixed byte slice `bytes`.
    ///
    /// # Arguments
    /// * `bytes` - Raw byte slice.
    fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_len(bytes.len());
        self.buf.extend_from_slice(bytes);
    }

    /// Appends a length-prefixed UTF-8 string `s`.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string slice.
    fn write_str(&mut self, s: &str) {
        self.write_bytes(s.as_bytes());
    }

    /// Appends an optional UTF-8 string `opt`.
    ///
    /// # Arguments
    /// * `opt` - Optional string reference (`None` for missing / `NA_character_`).
    fn write_opt_str(&mut self, opt: Option<&str>) {
        match opt {
            None => self.write_bool(false),
            Some(s) => {
                self.write_bool(true);
                self.write_str(s);
            }
        }
    }

    /// Appends an [`RAttrs`] attribute bundle.
    ///
    /// # Arguments
    /// * `attrs` - Object attributes to serialize.
    fn write_attrs(&mut self, attrs: &RAttrs) {
        if attrs.is_completely_empty() {
            self.write_bool(false);
            return;
        }
        self.write_bool(true);
        match &attrs.names {
            None => self.write_bool(false),
            Some(nms) => {
                self.write_bool(true);
                self.write_len(nms.len());
                for nm in nms {
                    self.write_opt_str(nm.as_deref());
                }
            }
        }
        match &attrs.dim {
            None => self.write_bool(false),
            Some(dims) => {
                self.write_bool(true);
                self.write_len(dims.len());
                for &d in dims {
                    self.write_len(d);
                }
            }
        }
        self.write_dimnames_and_class(attrs);
        self.write_len(attrs.custom.len());
        for (k, v) in &attrs.custom {
            self.write_str(k);
            self.write_rval(v);
        }
    }

    /// Appends `dimnames` and `class` sections of an [`RAttrs`] bundle.
    ///
    /// # Arguments
    /// * `attrs` - Object attributes being serialized.
    fn write_dimnames_and_class(&mut self, attrs: &RAttrs) {
        match &attrs.dimnames {
            None => self.write_bool(false),
            Some(dn_list) => {
                self.write_bool(true);
                self.write_len(dn_list.len());
                for ax in dn_list {
                    match ax {
                        None => self.write_bool(false),
                        Some(ax_nms) => {
                            self.write_bool(true);
                            self.write_len(ax_nms.len());
                            for nm in ax_nms {
                                self.write_opt_str(nm.as_deref());
                            }
                        }
                    }
                }
            }
        }
        match &attrs.class {
            None => self.write_bool(false),
            Some(cls) => {
                self.write_bool(true);
                self.write_len(cls.len());
                for c in cls {
                    self.write_str(c);
                }
            }
        }
    }

    /// Appends an [`AtomicStorage`] vector payload.
    ///
    /// # Arguments
    /// * `storage` - Atomic vector buffer to serialize.
    fn write_atomic(&mut self, storage: &AtomicStorage) {
        match storage {
            AtomicStorage::Raw(v) => {
                self.write_u8(0);
                self.write_bytes(v);
            }
            AtomicStorage::Logical(v) => {
                self.write_u8(1);
                self.write_len(v.len());
                for l in v {
                    self.write_u8(match l {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => 2,
                    });
                }
            }
            AtomicStorage::Integer(v) => {
                self.write_u8(2);
                self.write_len(v.len());
                for i in v {
                    self.write_i32(i.raw_abi());
                }
            }
            AtomicStorage::Double(v) => {
                self.write_u8(3);
                self.write_len(v.len());
                for d in v {
                    self.write_u64(d.to_bits());
                }
            }
            AtomicStorage::Complex(v) => {
                self.write_u8(4);
                self.write_len(v.len());
                for z in v {
                    self.write_u64(z.re.to_bits());
                    self.write_u64(z.im.to_bits());
                }
            }
            AtomicStorage::Character(v) => {
                self.write_u8(5);
                self.write_len(v.len());
                for s in v {
                    self.write_opt_str(s.as_deref());
                }
            }
        }
    }

    /// Appends any [`RVal`] recursively in `ROOKAOT\x01` format.
    ///
    /// # Arguments
    /// * `val` - Runtime value or homoiconic AST node to serialize.
    fn write_rval(&mut self, val: &RVal) {
        match val {
            RVal::Null | RVal::ExternalPtr(_) | RVal::WeakRef(_) => self.write_u8(0),
            RVal::MissingArg => self.write_u8(1),
            RVal::Symbol(s) => {
                self.write_u8(2);
                self.write_str(s);
            }
            RVal::Atomic(vb) => {
                self.write_u8(3);
                self.write_atomic(&vb.storage);
                self.write_attrs(&vb.attrs);
            }
            RVal::CompactSeq(seq, mode, attrs) => {
                self.write_u8(4);
                self.write_i64(seq.start);
                self.write_i64(seq.step);
                self.write_u64(seq.len);
                self.write_u8(match mode {
                    CompactSeqMode::Integer => 0,
                    CompactSeqMode::Double => 1,
                });
                self.write_attrs(attrs);
            }
            RVal::Builtin(name) => {
                self.write_u8(8);
                self.write_str(name);
            }
            RVal::Env(eid) => {
                self.write_u8(9);
                self.write_u32(*eid);
            }
            RVal::AltRep(ab) => {
                if let Ok(mat) = materialize_altrep_to_atomic(ab) {
                    self.write_rval(&mat);
                } else {
                    self.write_u8(0);
                }
            }
            RVal::List(lb) => self.write_list_rval(lb),
            RVal::Call(lc) => self.write_call_rval(lc),
            RVal::Closure(cl) => self.write_closure_rval(cl),
            RVal::S4(s4) => self.write_s4_rval(s4),
        }
    }

    /// Appends a [`rook_eval_core::value::ListBox`] in `ROOKAOT\x01` format.
    ///
    /// # Arguments
    /// * `lb` - List payload to serialize.
    fn write_list_rval(&mut self, lb: &rook_eval_core::value::ListBox) {
        self.write_u8(5);
        self.write_len(lb.elems.len());
        for elem in &lb.elems {
            self.write_rval(elem);
        }
        self.write_bool(lb.is_pairlist);
        self.write_bool(lb.is_expr_vec);
        self.write_attrs(&lb.attrs);
    }

    /// Appends a [`rook_eval_core::value::LangCall`] in `ROOKAOT\x01` format.
    ///
    /// # Arguments
    /// * `lc` - Call AST node to serialize.
    fn write_call_rval(&mut self, lc: &rook_eval_core::value::LangCall) {
        self.write_u8(6);
        self.write_rval(&lc.head);
        self.write_len(lc.args.len());
        for (tag, arg) in &lc.args {
            self.write_opt_str(tag.as_deref());
            self.write_rval(arg);
        }
        self.write_attrs(&lc.attrs);
    }

    /// Appends a [`rook_eval_core::value::ClosureVal`] in `ROOKAOT\x01` format.
    ///
    /// # Arguments
    /// * `cl` - Closure value to serialize.
    fn write_closure_rval(&mut self, cl: &rook_eval_core::value::ClosureVal) {
        self.write_u8(7);
        self.write_u32(cl.id);
        self.write_len(cl.params.len());
        for p in &cl.params {
            self.write_str(&p.name);
            match &p.default_expr {
                None => self.write_bool(false),
                Some(def) => {
                    self.write_bool(true);
                    self.write_rval(def);
                }
            }
            self.write_bool(p.is_dots);
        }
        self.write_rval(&cl.body);
        self.write_u32(cl.env_id);
    }

    /// Appends an [`rook_eval_core::value::S4Box`] in `ROOKAOT\x01` format.
    ///
    /// # Arguments
    /// * `s4` - S4 instance payload to serialize.
    fn write_s4_rval(&mut self, s4: &rook_eval_core::value::S4Box) {
        self.write_u8(10);
        self.write_str(&s4.class_name);
        self.write_len(s4.slots.len());
        for (k, v) in &s4.slots {
            self.write_str(k);
            self.write_rval(v);
        }
    }
}
