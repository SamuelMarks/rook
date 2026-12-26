// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stateful `RDS` v2/v3 object-graph decoder (`rook-rt-io::rds::decoder`).

use super::wire::{DecodedRef, WireReader};
use super::{
    RdsAttrs, RdsDocument, RdsEnvDef, RdsEnvRef, RdsFormal, RdsFormatVersion, RdsValue,
    TAG_ALTREP_SEQ, TAG_ALTREP_STATE, TAG_BASEENV, TAG_BUILTIN, TAG_CLOSURE, TAG_CPLX,
    TAG_EMPTYENV, TAG_ENV, TAG_EXPR_VEC, TAG_GLOBALENV, TAG_INT, TAG_LANG, TAG_LGL, TAG_MISSINGARG,
    TAG_NIL, TAG_PAIRLIST, TAG_PERSIST, TAG_RAW, TAG_REAL, TAG_REF, TAG_S4, TAG_STR, TAG_SYM,
    TAG_VEC_LIST,
};
use rook_core::{EncodingTag, RComplex, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::{RefCountWord, seq::CompactSeqDesc};

/// Optional per-axis dimension names tensor type stored in [`RdsAttrs::dimnames`].
type OptionalDimnames = Option<Vec<Option<Vec<Option<String>>>>>;

/// Stateful `RDS` tree/graph decoder reconstructing cyclic environments and `REFSXP` references.
pub(super) struct RdsDecoder<'a> {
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
    /// Returns [`rook_error::RookError::RdsUnsupportedVersion`] (`E1305`) on unsupported version, or
    /// [`rook_error::RookError::RdsFormatCorrupt`] (`E1304`) on malformed structure.
    pub(super) fn decode_doc(data: &'a [u8]) -> RookResult<RdsDocument> {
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

    /// Reads the optional `dimnames` attribute block inside [`RdsAttrs`].
    ///
    /// # Returns
    /// Decoded [`OptionalDimnames`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated or corrupt dimension name vectors.
    fn read_dimnames_attr(&mut self) -> RookResult<OptionalDimnames> {
        if self.r.read_u8()? == 0 {
            return Ok(None);
        }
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
        Ok(Some(axes))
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
        let dimnames = self.read_dimnames_attr()?;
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

    /// Reads an atomic numeric (`TAG_LGL`, `TAG_INT`, `TAG_REAL`, `TAG_CPLX`) vector payload.
    ///
    /// # Arguments
    /// * `tag` - Wire tag (`TAG_LGL`, `TAG_INT`, `TAG_REAL`, or `TAG_CPLX`).
    ///
    /// # Returns
    /// Decoded atomic [`RdsValue`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated elements or attributes.
    fn read_numeric_or_lgl_vec(&mut self, tag: u8) -> RookResult<RdsValue> {
        let n = self.r.read_checked_len()?;
        let cap = n.min(4096);
        if tag == TAG_LGL {
            let mut vals = Vec::with_capacity(cap);
            for _ in 0..n {
                let lv = match self.r.read_i32()? {
                    0 => RLogical::False,
                    i32::MIN => RLogical::Na,
                    _ => RLogical::True,
                };
                vals.push(lv);
            }
            return Ok(RdsValue::Logical(vals, self.read_attrs()?));
        }
        if tag == TAG_INT {
            let mut vals = Vec::with_capacity(cap);
            for _ in 0..n {
                let w = self.r.read_i32()?;
                vals.push(RInteger::from_finite_i32(w).unwrap_or(RInteger::NA));
            }
            return Ok(RdsValue::Integer(vals, self.read_attrs()?));
        }
        if tag == TAG_REAL {
            let mut vals = Vec::with_capacity(cap);
            for _ in 0..n {
                vals.push(self.r.read_rdouble()?);
            }
            return Ok(RdsValue::Double(vals, self.read_attrs()?));
        }
        let mut vals = Vec::with_capacity(cap);
        for _ in 0..n {
            let re = self.r.read_rdouble()?;
            let im = self.r.read_rdouble()?;
            vals.push(RComplex::new(re, im));
        }
        Ok(RdsValue::Complex(vals, self.read_attrs()?))
    }

    /// Reads an [`RdsValue::Character`] vector payload (`TAG_STR`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::Character`].
    ///
    /// # Errors
    /// Returns `E1304` on invalid [`EncodingTag`] byte or truncated string.
    fn read_character_vec(&mut self) -> RookResult<RdsValue> {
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

    /// Reads a generic `list`, `pairlist`, or `expression` vector payload.
    ///
    /// # Arguments
    /// * `tag` - Wire tag (`TAG_VEC_LIST`, `TAG_PAIRLIST`, or `TAG_EXPR_VEC`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::List`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated child elements or attributes.
    fn read_list_vec(&mut self, tag: u8) -> RookResult<RdsValue> {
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

    /// Reads a homoiconic language call payload (`TAG_LANG`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::Call`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated callee, arguments, or attributes.
    fn read_call(&mut self) -> RookResult<RdsValue> {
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

    /// Reads a lexical closure payload (`TAG_CLOSURE`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::Closure`].
    ///
    /// # Errors
    /// Returns `E1304` on invalid environment, formals, body, or attributes.
    fn read_closure(&mut self) -> RookResult<RdsValue> {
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

    /// Reads an S4 instance payload (`TAG_S4`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::S4`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated class name, package, or slots.
    fn read_s4(&mut self) -> RookResult<RdsValue> {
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

    /// Reads an `O(1)` `ALTREP` compact arithmetic sequence payload (`TAG_ALTREP_SEQ`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::CompactSeq`].
    ///
    /// # Errors
    /// Returns `E1304` on negative length, zero step, or truncated stream.
    fn read_compact_seq(&mut self) -> RookResult<RdsValue> {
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

    /// Reads an extensible `ALTREP` serialized state payload (`TAG_ALTREP_STATE`).
    ///
    /// # Returns
    /// Decoded [`RdsValue::AltRepState`].
    ///
    /// # Errors
    /// Returns `E1304` on truncated package/class names, state bytes, or attributes.
    fn read_altrep_state(&mut self) -> RookResult<RdsValue> {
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

    /// Reads any [`RdsValue`] recursively from `self.r`.
    ///
    /// # Returns
    /// Decoded [`RdsValue`].
    ///
    /// # Errors
    /// Returns `E1304` on unknown tag, truncated payload, or invalid reference index.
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
            TAG_LGL | TAG_INT | TAG_REAL | TAG_CPLX => self.read_numeric_or_lgl_vec(tag),
            TAG_STR => self.read_character_vec(),
            TAG_VEC_LIST | TAG_PAIRLIST | TAG_EXPR_VEC => self.read_list_vec(tag),
            TAG_LANG => self.read_call(),
            TAG_CLOSURE => self.read_closure(),
            TAG_S4 => self.read_s4(),
            TAG_ALTREP_SEQ => self.read_compact_seq(),
            TAG_ALTREP_STATE => self.read_altrep_state(),
            other => Err(self.r.corrupt(format!("unrecognized RDS SEXP tag {other}"))),
        }
    }
}
