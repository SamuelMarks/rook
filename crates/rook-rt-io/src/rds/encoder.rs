// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stateful `RDS` v2/v3 object-graph encoder (`rook-rt-io::rds::encoder`).

use super::wire::{RefKey, WireWriter};
use super::{
    RDS_MIN_READER_V2, RDS_MIN_READER_V3, RDS_WRITER_VERSION_R46, RdsAttrs, RdsDocument, RdsEnvDef,
    RdsEnvRef, RdsFormal, RdsFormatVersion, RdsValue, RdsWireFormat, TAG_ALTREP_SEQ,
    TAG_ALTREP_STATE, TAG_BASEENV, TAG_BUILTIN, TAG_CLOSURE, TAG_CPLX, TAG_EMPTYENV, TAG_ENV,
    TAG_EXPR_VEC, TAG_GLOBALENV, TAG_INT, TAG_LANG, TAG_LGL, TAG_MISSINGARG, TAG_NIL, TAG_PAIRLIST,
    TAG_PERSIST, TAG_RAW, TAG_REAL, TAG_REF, TAG_S4, TAG_STR, TAG_SYM, TAG_VEC_LIST,
};
use rook_core::{EncodingTag, RComplex, RDouble, RInteger, RLogical};
use rook_rt_core::seq::CompactSeqDesc;
use std::collections::BTreeMap;

/// Stateful `RDS` tree/graph encoder maintaining the `1`-based `REFSXP` deduplication table.
pub(super) struct RdsEncoder<'a> {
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
    pub(super) fn encode_doc(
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

    /// Writes the optional `dimnames` tensor axis list inside [`RdsAttrs`].
    ///
    /// # Arguments
    /// * `dimnames` - Optional per-axis dimension name vectors.
    fn write_dimnames_attr(&mut self, dimnames: Option<&[Option<Vec<Option<String>>>]>) {
        match dimnames {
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
        self.write_dimnames_attr(attrs.dimnames.as_deref());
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
        self.w
            .write_u32(u32::try_from(attrs.custom.len()).unwrap_or(0));
        for (k, v) in &attrs.custom {
            self.write_symbol(k);
            self.write_value(v);
        }
    }

    /// Serializes a three-valued [`RdsValue::Logical`] vector (`TAG_LGL`).
    ///
    /// # Arguments
    /// * `vals` - Logical elements.
    /// * `attrs` - Attached attributes.
    fn write_logical_vec(&mut self, vals: &[RLogical], attrs: &RdsAttrs) {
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

    /// Serializes a 32-bit [`RdsValue::Integer`] vector (`TAG_INT`).
    ///
    /// # Arguments
    /// * `vals` - Integer elements.
    /// * `attrs` - Attached attributes.
    fn write_integer_vec(&mut self, vals: &[RInteger], attrs: &RdsAttrs) {
        self.w.write_u8(TAG_INT);
        self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
        for &iv in vals {
            self.w.write_i32(iv.to_finite_i32().unwrap_or(i32::MIN));
        }
        self.write_attrs(attrs);
    }

    /// Serializes an IEEE-754 [`RdsValue::Double`] vector (`TAG_REAL`).
    ///
    /// # Arguments
    /// * `vals` - Double elements.
    /// * `attrs` - Attached attributes.
    fn write_double_vec(&mut self, vals: &[RDouble], attrs: &RdsAttrs) {
        self.w.write_u8(TAG_REAL);
        self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
        for &dv in vals {
            self.w.write_rdouble(dv);
        }
        self.write_attrs(attrs);
    }

    /// Serializes an [`RdsValue::Complex`] vector (`TAG_CPLX`).
    ///
    /// # Arguments
    /// * `vals` - Complex elements.
    /// * `attrs` - Attached attributes.
    fn write_complex_vec(&mut self, vals: &[RComplex], attrs: &RdsAttrs) {
        self.w.write_u8(TAG_CPLX);
        self.w.write_u32(u32::try_from(vals.len()).unwrap_or(0));
        for &cv in vals {
            self.w.write_rdouble(cv.re);
            self.w.write_rdouble(cv.im);
        }
        self.write_attrs(attrs);
    }

    /// Serializes an [`RdsValue::Character`] vector (`TAG_STR`) preserving [`EncodingTag`].
    ///
    /// # Arguments
    /// * `elems` - Optional `(text, encoding)` string elements.
    /// * `attrs` - Attached attributes.
    fn write_character_vec(&mut self, elems: &[Option<(String, EncodingTag)>], attrs: &RdsAttrs) {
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

    /// Serializes a generic `list`, `pairlist`, or `expression` vector.
    ///
    /// # Arguments
    /// * `elems` - Child value nodes.
    /// * `is_pairlist` - `true` for `TAG_PAIRLIST`.
    /// * `is_expr_vec` - `true` for `TAG_EXPR_VEC`.
    /// * `attrs` - Attached attributes.
    fn write_list_vec(
        &mut self,
        elems: &[RdsValue],
        is_pairlist: bool,
        is_expr_vec: bool,
        attrs: &RdsAttrs,
    ) {
        let tag = if is_pairlist {
            TAG_PAIRLIST
        } else if is_expr_vec {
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

    /// Serializes a homoiconic language call (`TAG_LANG`).
    ///
    /// # Arguments
    /// * `head` - Callee expression node.
    /// * `args` - Tagged call arguments.
    /// * `attrs` - Attached attributes.
    fn write_call(
        &mut self,
        head: &RdsValue,
        args: &[(Option<String>, RdsValue)],
        attrs: &RdsAttrs,
    ) {
        self.w.write_u8(TAG_LANG);
        self.write_value(head);
        self.w.write_u32(u32::try_from(args.len()).unwrap_or(0));
        for (tag_opt, aval) in args {
            self.write_opt_str(tag_opt.as_deref());
            self.write_value(aval);
        }
        self.write_attrs(attrs);
    }

    /// Serializes a lexical R closure (`TAG_CLOSURE`).
    ///
    /// # Arguments
    /// * `formals` - Ordered formal parameter descriptors.
    /// * `body` - Closure body expression.
    /// * `env` - Enclosing lexical environment reference.
    /// * `attrs` - Attached attributes.
    fn write_closure(
        &mut self,
        formals: &[RdsFormal],
        body: &RdsValue,
        env: &RdsEnvRef,
        attrs: &RdsAttrs,
    ) {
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

    /// Serializes an S4 object instance (`TAG_S4`).
    ///
    /// # Arguments
    /// * `class_name` - S4 class name.
    /// * `package_name` - Optional defining package name.
    /// * `slots` - Ordered `(slot_name, slot_value)` pairs.
    fn write_s4(
        &mut self,
        class_name: &str,
        package_name: Option<&str>,
        slots: &[(String, RdsValue)],
    ) {
        self.w.write_u8(TAG_S4);
        self.w.write_str(class_name);
        self.write_opt_str(package_name);
        self.w.write_u32(u32::try_from(slots.len()).unwrap_or(0));
        for (sname, sval) in slots {
            self.write_symbol(sname);
            self.write_value(sval);
        }
    }

    /// Serializes an `O(1)` `ALTREP` compact sequence descriptor (`TAG_ALTREP_SEQ`).
    ///
    /// # Arguments
    /// * `desc` - Arithmetic sequence descriptor.
    /// * `is_double` - Whether storage mode is `double` rather than `integer`.
    /// * `attrs` - Attached attributes.
    fn write_compact_seq(&mut self, desc: &CompactSeqDesc, is_double: bool, attrs: &RdsAttrs) {
        self.w.write_u8(TAG_ALTREP_SEQ);
        self.w.write_i64(desc.start);
        self.w.write_i64(desc.step);
        self.w.write_i64(i64::try_from(desc.len).unwrap_or(0));
        self.w.write_u8(u8::from(is_double));
        self.write_attrs(attrs);
    }

    /// Writes any [`RdsValue`] recursively into `self.w`.
    ///
    /// # Arguments
    /// * `val` - Value node to serialize.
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
            RdsValue::Logical(vals, attrs) => self.write_logical_vec(vals, attrs),
            RdsValue::Integer(vals, attrs) => self.write_integer_vec(vals, attrs),
            RdsValue::Double(vals, attrs) => self.write_double_vec(vals, attrs),
            RdsValue::Complex(vals, attrs) => self.write_complex_vec(vals, attrs),
            RdsValue::Character(elems, attrs) => self.write_character_vec(elems, attrs),
            RdsValue::List {
                elems,
                is_pairlist,
                is_expr_vec,
                attrs,
            } => self.write_list_vec(elems, *is_pairlist, *is_expr_vec, attrs),
            RdsValue::Call { head, args, attrs } => self.write_call(head, args, attrs),
            RdsValue::Closure {
                formals,
                body,
                env,
                attrs,
            } => self.write_closure(formals, body, env, attrs),
            RdsValue::S4 {
                class_name,
                package_name,
                slots,
            } => self.write_s4(class_name, package_name.as_deref(), slots),
            RdsValue::CompactSeq {
                desc,
                is_double,
                attrs,
            } => self.write_compact_seq(desc, *is_double, attrs),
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
