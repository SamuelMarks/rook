// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Legacy `ROOKAOT\x01` binary payload deserializer for backwards-compatible `.rookb` decoding.

use super::corrupt;
use crate::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, classify_closure_purity, compile_closure_plan_for_env,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_eval_core::vm::EnvGenId;
use rook_rt_core::{CompactSeqDesc, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Optional per-axis dimension label list (`dimnames`).
type DimNamesList = Vec<Option<Vec<Option<String>>>>;

/// Decodes a legacy `ROOKAOT\x01` payload buffer into top-level [`RVal`] statements.
///
/// # Arguments
/// * `payload` - Checksum-verified `ROOKAOT\x01` payload slice.
///
/// # Returns
/// Decoded `Vec<RVal>` statements.
///
/// # Errors
/// Returns [`rook_error::RookError::AotBundleCorrupt`] on truncation, bad tags, or trailing bytes.
pub(super) fn decode_v1_payload(payload: &[u8]) -> RookResult<Vec<RVal>> {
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
    Ok(statements)
}

/// Bounds-checked binary payload cursor for legacy `ROOKAOT\x01` decoding.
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
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] if fewer than `n` bytes remain.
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
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on EOF or byte `> 1`.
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
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] if count exceeds remaining bytes.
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
    /// Propagates EOF or length overflow errors.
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
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on EOF or invalid UTF-8 bytes.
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
        let dimnames = self.read_dimnames_attr()?;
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

    /// Reads the optional `dimnames` axis list inside [`Self::read_attrs`].
    ///
    /// # Returns
    /// Decoded optional `dimnames` axes.
    ///
    /// # Errors
    /// Propagates truncation or string decoding errors.
    fn read_dimnames_attr(&mut self) -> RookResult<Option<DimNamesList>> {
        if !self.read_bool()? {
            return Ok(None);
        }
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
        Ok(Some(axes))
    }

    /// Reads an [`AtomicStorage`] vector payload.
    ///
    /// # Returns
    /// Decoded [`AtomicStorage`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on unknown storage tag or truncation.
    fn read_atomic(&mut self) -> RookResult<AtomicStorage> {
        match self.read_u8()? {
            0 => Ok(AtomicStorage::Raw(self.read_len_prefixed_slice()?.to_vec())),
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

    /// Reads any [`RVal`] recursively from `ROOKAOT\x01`.
    ///
    /// # Returns
    /// Decoded [`RVal`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::AotBundleCorrupt`] on unknown [`RVal`] tag or truncation.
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
            8 => Ok(RVal::Builtin(self.read_str()?)),
            9 => Ok(RVal::Env(self.read_u32()?)),
            tag @ (5..=7 | 10) => self.read_compound_rval(tag),
            other => Err(corrupt(format!("invalid RVal tag {other}"))),
        }
    }

    /// Reads a compound `List` (`5`), `Call` (`6`), `Closure` (`7`), or `S4` (`10`) [`RVal`].
    ///
    /// # Arguments
    /// * `tag` - Compound `RVal` discriminant byte.
    ///
    /// # Returns
    /// Decoded [`RVal`].
    ///
    /// # Errors
    /// Propagates truncation or element decode errors.
    fn read_compound_rval(&mut self, tag: u8) -> RookResult<RVal> {
        match tag {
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
                    args.push((self.read_opt_str()?, self.read_rval()?));
                }
                let attrs = self.read_attrs()?;
                Ok(RVal::Call(Rc::new(LangCall { head, args, attrs })))
            }
            7 => self.read_closure_rval(),
            _ => {
                let class_name = self.read_str()?;
                let n = self.read_len()?;
                let mut slots = BTreeMap::new();
                for _ in 0..n {
                    slots.insert(self.read_str()?, self.read_rval()?);
                }
                Ok(RVal::S4(Rc::new(S4Box { class_name, slots })))
            }
        }
    }

    /// Reads a `Closure` (`7`) [`RVal`] and pre-compiles its fast plan when eligible.
    ///
    /// # Returns
    /// Decoded [`RVal::Closure`].
    ///
    /// # Errors
    /// Propagates truncation or formal/body decode errors.
    fn read_closure_rval(&mut self) -> RookResult<RVal> {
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
        let purity_tier = classify_closure_purity(&params, &body);
        let fast_plan = if purity_tier == ClosurePurityTier::EligibleFastPlan {
            compile_closure_plan_for_env(
                &params,
                &body,
                BaseGuardEpoch::INITIAL,
                EnvGenId::new(env_id, 0),
                &[],
            )
        } else {
            None
        };
        Ok(RVal::Closure(Rc::new(ClosureVal {
            id,
            params,
            body,
            env_id,
            purity_tier,
            fast_plan,
            attrs: RAttrs::default(),
        })))
    }
}
