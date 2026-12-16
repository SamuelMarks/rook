// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary codec for pre-lowered standalone AOT program bundles (`rook-eval::bundle`).
//!
//! Eliminates runtime lexing, Pratt parsing, and `HLRIR`/`RIR`/`MLIR` re-lowering inside
//! standalone AOT binaries produced by `rook build`.

pub use crate::bundle_plan::precompile_bundle_closures;
use crate::bundle_plan::{decode_v2_payload, encode_v2_payload};
use crate::fast_plan::BaseGuardEpoch;
use crate::lower_ast::parse_and_lower_r;
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{CompactSeqDesc, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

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

/// Pre-lowered homoiconic R program bundle ready for zero-parse execution in [`crate::RSession`].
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

    /// Lexes, parses, lowers UTF-8 R `source`, and pre-compiles top-level `.GlobalEnv` closures
    /// into [`crate::fast_plan::CompiledClosurePlan`]s ahead of execution.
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

    /// Serializes this [`AotBundle`] into a compact `ROOKAOT\x02` byte buffer with a deduplicated
    /// string pool, `ULEB128`/`SLEB128` varints, pre-compiled closure plans, and FNV-1a64 checksum.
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

    /// Serializes this [`AotBundle`] using the legacy `ROOKAOT\x01` format (for backwards-compatibility tests).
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
    /// Returns [`RookError::AotBundleCorrupt`] on truncated headers/payloads, bad magic bytes,
    /// invalid enum tags, UTF-8 errors, checksum mismatches, or trailing unconsumed bytes.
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

        if is_v2 {
            let statements = decode_v2_payload(payload)?;
            return Ok(Self {
                opt_level,
                statements,
            });
        }

        let mut reader = BundleReader {
            buf: payload,
            pos: 0,
        };
        let count = reader.read_len()?;
        let mut statements = Vec::with_capacity(count.min(4096));
        for _ in 0..count {
            statements.push(reader.read_rval()?);
        }
        if reader.pos != payload.len() {
            return Err(corrupt("unexpected trailing bytes after bundle payload"));
        }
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

/// Little-endian binary payload encoder for [`AotBundle`].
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
        self.write_len(attrs.custom.len());
        for (k, v) in &attrs.custom {
            self.write_str(k);
            self.write_rval(v);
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
                    let b = match l {
                        RLogical::False => 0,
                        RLogical::True => 1,
                        RLogical::Na => 2,
                    };
                    self.write_u8(b);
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

    /// Appends any [`RVal`] recursively.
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
            RVal::List(lb) => {
                self.write_u8(5);
                self.write_len(lb.elems.len());
                for elem in &lb.elems {
                    self.write_rval(elem);
                }
                self.write_bool(lb.is_pairlist);
                self.write_bool(lb.is_expr_vec);
                self.write_attrs(&lb.attrs);
            }
            RVal::Call(lc) => {
                self.write_u8(6);
                self.write_rval(&lc.head);
                self.write_len(lc.args.len());
                for (tag, arg) in &lc.args {
                    self.write_opt_str(tag.as_deref());
                    self.write_rval(arg);
                }
                self.write_attrs(&lc.attrs);
            }
            RVal::Closure(cl) => {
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
            RVal::Builtin(name) => {
                self.write_u8(8);
                self.write_str(name);
            }
            RVal::Env(eid) => {
                self.write_u8(9);
                self.write_u32(*eid);
            }
            RVal::S4(s4) => {
                self.write_u8(10);
                self.write_str(&s4.class_name);
                self.write_len(s4.slots.len());
                for (k, v) in &s4.slots {
                    self.write_str(k);
                    self.write_rval(v);
                }
            }
            RVal::AltRep(ab) => {
                if let Ok(mat) = crate::coerce::materialize_altrep_to_atomic(ab) {
                    self.write_rval(&mat);
                } else {
                    self.write_u8(0);
                }
            }
        }
    }
}

/// Bounds-checked binary payload cursor for [`AotBundle::decode`].
struct BundleReader<'a> {
    /// Payload slice.
    buf: &'a [u8],
    /// Current byte offset inside `buf`.
    pos: usize,
}

impl<'a> BundleReader<'a> {
    /// Reads `n` contiguous bytes from `self.buf` and advances `self.pos`.
    ///
    /// # Arguments
    /// * `n` - Exact byte count to consume.
    ///
    /// # Returns
    /// Subslice of length `n`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] if fewer than `n` bytes remain.
    fn read_slice(&mut self, n: usize) -> RookResult<&'a [u8]> {
        let end = self.pos.saturating_add(n);
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| corrupt("unexpected EOF in bundle payload"))?;
        self.pos = end;
        Ok(slice)
    }

    /// Reads one `u8` byte.
    ///
    /// # Returns
    /// Next byte.
    ///
    /// # Errors
    /// Propagates EOF error from [`Self::read_slice`].
    fn read_u8(&mut self) -> RookResult<u8> {
        let s = self.read_slice(1)?;
        Ok(s.first().copied().unwrap_or(0))
    }

    /// Reads a validated boolean byte (`0` or `1`).
    ///
    /// # Returns
    /// Decoded `bool`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or byte `> 1`.
    fn read_bool(&mut self) -> RookResult<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(corrupt(format!("invalid boolean tag byte {other}"))),
        }
    }

    /// Reads a little-endian `u32`.
    ///
    /// # Returns
    /// Decoded `u32`.
    ///
    /// # Errors
    /// Propagates EOF error from [`Self::read_slice`].
    fn read_u32(&mut self) -> RookResult<u32> {
        let s = self.read_slice(4)?;
        Ok(u32::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
            s.get(2).copied().unwrap_or(0),
            s.get(3).copied().unwrap_or(0),
        ]))
    }

    /// Reads a little-endian `i32`.
    ///
    /// # Returns
    /// Decoded `i32`.
    ///
    /// # Errors
    /// Propagates EOF error from [`Self::read_slice`].
    fn read_i32(&mut self) -> RookResult<i32> {
        let s = self.read_slice(4)?;
        Ok(i32::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
            s.get(2).copied().unwrap_or(0),
            s.get(3).copied().unwrap_or(0),
        ]))
    }

    /// Reads a little-endian `u64`.
    ///
    /// # Returns
    /// Decoded `u64`.
    ///
    /// # Errors
    /// Propagates EOF error from [`Self::read_slice`].
    fn read_u64(&mut self) -> RookResult<u64> {
        let s = self.read_slice(8)?;
        Ok(u64::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
            s.get(2).copied().unwrap_or(0),
            s.get(3).copied().unwrap_or(0),
            s.get(4).copied().unwrap_or(0),
            s.get(5).copied().unwrap_or(0),
            s.get(6).copied().unwrap_or(0),
            s.get(7).copied().unwrap_or(0),
        ]))
    }

    /// Reads a little-endian `i64`.
    ///
    /// # Returns
    /// Decoded `i64`.
    ///
    /// # Errors
    /// Propagates EOF error from [`Self::read_slice`].
    fn read_i64(&mut self) -> RookResult<i64> {
        let s = self.read_slice(8)?;
        Ok(i64::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
            s.get(2).copied().unwrap_or(0),
            s.get(3).copied().unwrap_or(0),
            s.get(4).copied().unwrap_or(0),
            s.get(5).copied().unwrap_or(0),
            s.get(6).copied().unwrap_or(0),
            s.get(7).copied().unwrap_or(0),
        ]))
    }

    /// Reads a `u32` length prefix validated against remaining buffer size.
    ///
    /// # Returns
    /// Validated `usize` count.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] if EOF is reached or the count exceeds remaining bytes.
    fn read_len(&mut self) -> RookResult<usize> {
        let raw = self.read_u32()?;
        let len = usize::try_from(raw).unwrap_or(usize::MAX);
        let remaining = self.buf.len().saturating_sub(self.pos);
        if len > remaining {
            return Err(corrupt(
                "declared collection length exceeds remaining bundle bytes",
            ));
        }
        Ok(len)
    }

    /// Reads a `u32` length prefix and consumes that exact number of payload bytes.
    ///
    /// # Returns
    /// Subslice of length `raw_len`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] if EOF is reached or the byte count exceeds remaining payload.
    fn read_len_prefixed_slice(&mut self) -> RookResult<&'a [u8]> {
        let n = self.read_len()?;
        let end = self.pos.saturating_add(n);
        let slice = self.buf.get(self.pos..end).unwrap_or_default();
        self.pos = end;
        Ok(slice)
    }

    /// Reads a length-prefixed UTF-8 `String`.
    ///
    /// # Returns
    /// Decoded `String`.
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on EOF or invalid UTF-8 bytes.
    fn read_str(&mut self) -> RookResult<String> {
        let bytes = self.read_len_prefixed_slice()?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| corrupt("invalid UTF-8 string in bundle"))
    }

    /// Reads an optional UTF-8 `String`.
    ///
    /// # Returns
    /// `Ok(Some(String))` or `Ok(None)`.
    ///
    /// # Errors
    /// Propagates boolean or string decoding errors.
    fn read_opt_str(&mut self) -> RookResult<Option<String>> {
        if self.read_bool()? {
            self.read_str().map(Some)
        } else {
            Ok(None)
        }
    }

    /// Reads an [`RAttrs`] attribute bundle.
    ///
    /// # Returns
    /// Decoded [`RAttrs`].
    ///
    /// # Errors
    /// Propagates corrupt tag or truncation errors.
    fn read_attrs(&mut self) -> RookResult<RAttrs> {
        if !self.read_bool()? {
            return Ok(RAttrs::default());
        }
        let names = if self.read_bool()? {
            let n = self.read_len()?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(self.read_opt_str()?);
            }
            Some(v)
        } else {
            None
        };
        let dim = if self.read_bool()? {
            let n = self.read_len()?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                let d32 = self.read_u32()?;
                v.push(usize::try_from(d32).unwrap_or(0));
            }
            Some(v)
        } else {
            None
        };
        let dimnames = if self.read_bool()? {
            let n_ax = self.read_len()?;
            let mut axes = Vec::with_capacity(n_ax);
            for _ in 0..n_ax {
                if self.read_bool()? {
                    let m = self.read_len()?;
                    let mut ax_v = Vec::with_capacity(m);
                    for _ in 0..m {
                        ax_v.push(self.read_opt_str()?);
                    }
                    axes.push(Some(ax_v));
                } else {
                    axes.push(None);
                }
            }
            Some(axes)
        } else {
            None
        };
        let class = if self.read_bool()? {
            let n = self.read_len()?;
            let mut v = Vec::with_capacity(n);
            for _ in 0..n {
                v.push(self.read_str()?);
            }
            Some(v)
        } else {
            None
        };
        let n_custom = self.read_len()?;
        let mut custom = BTreeMap::new();
        for _ in 0..n_custom {
            let k = self.read_str()?;
            let v = self.read_rval()?;
            custom.insert(k, v);
        }
        Ok(RAttrs {
            names,
            dim,
            dimnames,
            class,
            custom,
        })
    }

    /// Reads an [`AtomicStorage`] vector payload.
    ///
    /// # Returns
    /// Decoded [`AtomicStorage`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on unknown storage tag or truncation.
    fn read_atomic(&mut self) -> RookResult<AtomicStorage> {
        match self.read_u8()? {
            0 => {
                let s = self.read_len_prefixed_slice()?;
                Ok(AtomicStorage::Raw(s.to_vec()))
            }
            1 => {
                let bytes = self.read_len_prefixed_slice()?;
                let mut v = Vec::with_capacity(bytes.len());
                for &tag in bytes {
                    let l = match tag {
                        0 => RLogical::False,
                        1 => RLogical::True,
                        2 => RLogical::Na,
                        other => return Err(corrupt(format!("invalid RLogical tag {other}"))),
                    };
                    v.push(l);
                }
                Ok(AtomicStorage::Logical(v))
            }
            2 => {
                let n = self.read_len()?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(RInteger::from_raw_abi(self.read_i32()?));
                }
                Ok(AtomicStorage::Integer(v))
            }
            3 => {
                let n = self.read_len()?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(RDouble::from_raw_bits(self.read_u64()?));
                }
                Ok(AtomicStorage::Double(v))
            }
            4 => {
                let n = self.read_len()?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    let re = RDouble::from_raw_bits(self.read_u64()?);
                    let im = RDouble::from_raw_bits(self.read_u64()?);
                    v.push(RComplex::new(re, im));
                }
                Ok(AtomicStorage::Complex(v))
            }
            5 => {
                let n = self.read_len()?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.read_opt_str()?);
                }
                Ok(AtomicStorage::Character(v))
            }
            other => Err(corrupt(format!("invalid AtomicStorage tag {other}"))),
        }
    }

    /// Reads any [`RVal`] recursively.
    ///
    /// # Returns
    /// Decoded [`RVal`].
    ///
    /// # Errors
    /// Returns [`RookError::AotBundleCorrupt`] on unknown [`RVal`] tag or truncation.
    #[allow(clippy::too_many_lines)]
    fn read_rval(&mut self) -> RookResult<RVal> {
        match self.read_u8()? {
            0 => Ok(RVal::Null),
            1 => Ok(RVal::MissingArg),
            2 => Ok(RVal::Symbol(self.read_str()?)),
            3 => {
                let storage = self.read_atomic()?;
                let attrs = self.read_attrs()?;
                let no_na = match &storage {
                    AtomicStorage::Double(ds) => ds.iter().all(|d| !d.is_na_real()),
                    AtomicStorage::Raw(_) => true,
                    AtomicStorage::Logical(_)
                    | AtomicStorage::Integer(_)
                    | AtomicStorage::Complex(_)
                    | AtomicStorage::Character(_) => false,
                };
                Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    storage, attrs, no_na,
                ))))
            }
            4 => {
                let start = self.read_i64()?;
                let step = self.read_i64()?;
                let len = self.read_u64()?;
                let mode = match self.read_u8()? {
                    0 => CompactSeqMode::Integer,
                    1 => CompactSeqMode::Double,
                    other => return Err(corrupt(format!("invalid CompactSeqMode tag {other}"))),
                };
                let attrs = self.read_attrs()?;
                let seq = CompactSeqDesc {
                    start,
                    step,
                    len,
                    refcount: RefCountWord::UNIQUE,
                };
                Ok(RVal::CompactSeq(seq, mode, Rc::new(attrs)))
            }
            5 => {
                let n = self.read_len()?;
                let mut elems = Vec::with_capacity(n);
                for _ in 0..n {
                    elems.push(self.read_rval()?);
                }
                let is_pairlist = self.read_bool()?;
                let is_expr_vec = self.read_bool()?;
                let attrs = self.read_attrs()?;
                Ok(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist,
                    is_expr_vec,
                    attrs,
                })))
            }
            6 => {
                let head = self.read_rval()?;
                let n = self.read_len()?;
                let mut args = Vec::with_capacity(n);
                for _ in 0..n {
                    let tag = self.read_opt_str()?;
                    let val = self.read_rval()?;
                    args.push((tag, val));
                }
                let attrs = self.read_attrs()?;
                Ok(RVal::Call(Rc::new(LangCall { head, args, attrs })))
            }
            7 => {
                let id = self.read_u32()?;
                let n = self.read_len()?;
                let mut params = Vec::with_capacity(n);
                for _ in 0..n {
                    let name = self.read_str()?;
                    let default_expr = if self.read_bool()? {
                        Some(self.read_rval()?)
                    } else {
                        None
                    };
                    let is_dots = self.read_bool()?;
                    params.push(FormalSpec {
                        name,
                        default_expr,
                        is_dots,
                    });
                }
                let body = self.read_rval()?;
                let env_id = self.read_u32()?;
                Ok(RVal::Closure(Rc::new(ClosureVal::new(
                    id,
                    params,
                    body,
                    env_id,
                    BaseGuardEpoch::INITIAL,
                ))))
            }
            8 => Ok(RVal::Builtin(self.read_str()?)),
            9 => Ok(RVal::Env(self.read_u32()?)),
            10 => {
                let class_name = self.read_str()?;
                let n = self.read_len()?;
                let mut slots = BTreeMap::new();
                for _ in 0..n {
                    let k = self.read_str()?;
                    let v = self.read_rval()?;
                    slots.insert(k, v);
                }
                Ok(RVal::S4(Rc::new(S4Box { class_name, slots })))
            }
            other => Err(corrupt(format!("invalid RVal tag {other}"))),
        }
    }
}
