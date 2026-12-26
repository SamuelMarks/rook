// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cyclic `Vm` -> `RdsDocument` graph serializer and shared `RDS` wire-format option helpers.

use rook_core::RLogical;
use rook_error::RookResult;
use rook_eval_core::coerce::{materialize_altrep_to_atomic, to_chr_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalFlow, FlowResult, RAttrs, RVal, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use rook_eval_data::string_builtins::{HIDDEN_ENC_ATTR_KEY, extract_encoded_chr_vec};
use rook_rt_io::{
    CompressionKind, RdsAttrs, RdsDocument, RdsEnvDef, RdsEnvRef, RdsFormal, RdsFormatVersion,
    RdsValue,
};
use std::collections::BTreeMap;

/// Exports an [`RVal`] (including cyclic environments, closures, S3/S4 objects, and `AltRep`)
/// into a thread-safe [`RdsDocument`] snapshot (`Send + Sync + Clone`).
///
/// # Arguments
/// * `vm` - Source [`Vm`] session.
/// * `obj` - Value to snapshot.
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Thread-safe [`RdsDocument`].
///
/// # Errors
/// Propagates promise-forcing, active-binding, or `RDS` export errors.
pub fn export_rval_to_rds_doc(vm: &mut Vm, obj: &RVal, env_id: u32) -> FlowResult<RdsDocument> {
    let mut exporter = RdsExportCtx::new(None, env_id);
    let res = exporter.export_val(vm, obj);
    let envs = exporter.into_envs();
    res.map(|root| RdsDocument { root, envs })
}

/// Stateful graph exporter translating `Vm` [`RVal`]s and cyclic lexical environments into [`RdsDocument`].
pub struct RdsExportCtx {
    /// Mapping from `Vm::envs` slot ID (`>= 3`) to `RdsDocument::envs` index.
    env_map: BTreeMap<u32, u32>,
    /// Exported user environments in discovery order.
    envs: Vec<RdsEnvDef>,
    /// Memoized `refhook` externalizations keyed by `Vm::envs` slot ID -> `(hook_id, key)`.
    hook_map: BTreeMap<u32, (u32, String)>,
    /// Next unique `PERSISTSXP` hook slot counter.
    next_hook_id: u32,
    /// Optional R `refhook` callable (`function(e) -> character(1) | NULL`).
    refhook: Option<RVal>,
    /// Caller environment ID used when invoking `refhook`.
    caller_env: u32,
}

impl RdsExportCtx {
    /// Creates an empty [`RdsExportCtx`].
    ///
    /// # Arguments
    /// * `refhook` - Optional `refhook` R callable.
    /// * `caller_env` - Caller environment ID.
    ///
    /// # Returns
    /// Initialized [`RdsExportCtx`].
    #[must_use]
    pub const fn new(refhook: Option<RVal>, caller_env: u32) -> Self {
        Self {
            env_map: BTreeMap::new(),
            envs: Vec::new(),
            hook_map: BTreeMap::new(),
            next_hook_id: 0,
            refhook,
            caller_env,
        }
    }

    /// Consumes the exporter and returns the accumulated [`RdsEnvDef`] arena.
    ///
    /// # Returns
    /// Ordered user environment definitions.
    #[must_use]
    pub fn into_envs(self) -> Vec<RdsEnvDef> {
        self.envs
    }

    /// Exports an [`RVal`] node into an [`RdsValue`], recording shared/cyclic environments in `self.envs`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `val` - Runtime value to serialize.
    ///
    /// # Returns
    /// Serialized [`RdsValue`].
    ///
    /// # Errors
    /// Propagates `refhook` callback or promise forcing errors.
    pub fn export_val(&mut self, vm: &mut Vm, val: &RVal) -> FlowResult<RdsValue> {
        let is_chr = matches!(
            val,
            RVal::Atomic(vb) if matches!(vb.storage, AtomicStorage::Character(_))
        );
        let exported_attrs = match val.attrs() {
            Some(at) => self.export_attrs(vm, at, is_chr)?,
            None => RdsAttrs::default(),
        };
        match val {
            RVal::Null | RVal::ExternalPtr(_) | RVal::WeakRef(_) => Ok(RdsValue::Null),
            RVal::MissingArg => Ok(RdsValue::MissingArg),
            RVal::Symbol(s) => Ok(RdsValue::Symbol(s.clone())),
            RVal::Builtin(b) => Ok(RdsValue::Builtin(b.clone())),
            RVal::Env(eid) => Ok(RdsValue::Env(self.export_env_ref(vm, *eid)?)),
            RVal::CompactSeq(desc, mode, _) => Ok(RdsValue::CompactSeq {
                desc: *desc,
                is_double: *mode == CompactSeqMode::Double,
                attrs: exported_attrs,
            }),
            RVal::Atomic(vb) => Ok(Self::export_atomic_storage(
                val,
                &vb.storage,
                exported_attrs,
            )),
            RVal::List(lb) => {
                let mut elems = Vec::with_capacity(lb.elems.len());
                for el in &lb.elems {
                    elems.push(self.export_val(vm, el)?);
                }
                Ok(RdsValue::List {
                    elems,
                    is_pairlist: lb.is_pairlist,
                    is_expr_vec: lb.is_expr_vec,
                    attrs: exported_attrs,
                })
            }
            RVal::Call(lc) => {
                let head = Box::new(self.export_val(vm, &lc.head)?);
                let mut args = Vec::with_capacity(lc.args.len());
                for (tag, a) in &lc.args {
                    args.push((tag.clone(), self.export_val(vm, a)?));
                }
                Ok(RdsValue::Call {
                    head,
                    args,
                    attrs: exported_attrs,
                })
            }
            RVal::Closure(cl) => self.export_closure_val(vm, cl, exported_attrs),
            RVal::AltRep(ab) => {
                if let Some(state) = ab.vec.backing.serialize_state()? {
                    return Ok(RdsValue::AltRepState {
                        package_name: ab.vec.package_name.clone(),
                        class_name: ab.vec.class_name.clone(),
                        state,
                        attrs: exported_attrs,
                    });
                }
                let mat = materialize_altrep_to_atomic(ab)?;
                self.export_val(vm, &mat)
            }
            RVal::S4(sb) => {
                let mut slots = Vec::with_capacity(sb.slots.len());
                for (k, v) in &sb.slots {
                    slots.push((k.clone(), self.export_val(vm, v)?));
                }
                Ok(RdsValue::S4 {
                    class_name: sb.class_name.clone(),
                    package_name: None,
                    slots,
                })
            }
        }
    }

    /// Exports an [`AtomicStorage`] buffer and its [`RdsAttrs`] into an [`RdsValue`].
    ///
    /// # Arguments
    /// * `val` - Enclosing [`RVal`] (used to extract per-element character encoding tags).
    /// * `storage` - Atomic vector storage payload.
    /// * `attrs` - Exported [`RdsAttrs`].
    ///
    /// # Returns
    /// Atomic [`RdsValue`].
    fn export_atomic_storage(val: &RVal, storage: &AtomicStorage, attrs: RdsAttrs) -> RdsValue {
        match storage {
            AtomicStorage::Raw(v) => RdsValue::Raw(v.clone(), attrs),
            AtomicStorage::Logical(v) => RdsValue::Logical(v.clone(), attrs),
            AtomicStorage::Integer(v) => RdsValue::Integer(v.clone(), attrs),
            AtomicStorage::Double(v) => RdsValue::Double(v.clone(), attrs),
            AtomicStorage::Complex(v) => RdsValue::Complex(v.clone(), attrs),
            AtomicStorage::Character(_) => {
                let pairs = extract_encoded_chr_vec(val)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|opt| opt.map(|el| (el.display_utf8(), el.effective_tag())))
                    .collect();
                RdsValue::Character(pairs, attrs)
            }
        }
    }

    /// Exports a [`ClosureVal`] (formals, body, lexical environment, and attributes) into [`RdsValue::Closure`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `cl` - Closure value to serialize.
    /// * `attrs` - Exported [`RdsAttrs`].
    ///
    /// # Returns
    /// [`RdsValue::Closure`].
    ///
    /// # Errors
    /// Propagates default-expression or lexical-environment export errors.
    fn export_closure_val(
        &mut self,
        vm: &mut Vm,
        cl: &ClosureVal,
        attrs: RdsAttrs,
    ) -> FlowResult<RdsValue> {
        let mut formals = Vec::with_capacity(cl.params.len());
        for p in &cl.params {
            let def = match &p.default_expr {
                Some(e) => Some(self.export_val(vm, e)?),
                None => None,
            };
            formals.push(RdsFormal {
                name: p.name.clone(),
                default_expr: def,
                is_dots: p.is_dots,
            });
        }
        let body = Box::new(self.export_val(vm, &cl.body)?);
        let env = self.export_env_ref(vm, cl.env_id)?;
        Ok(RdsValue::Closure {
            formals,
            body,
            env,
            attrs,
        })
    }

    /// Exports an [`RAttrs`] bundle into [`RdsAttrs`], optionally stripping [`HIDDEN_ENC_ATTR_KEY`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `attrs` - Source [`RAttrs`].
    /// * `strip_hidden_enc` - `true` on `Character` vectors whose encoding is carried natively in `CHARSXP`.
    ///
    /// # Returns
    /// Converted [`RdsAttrs`].
    ///
    /// # Errors
    /// Propagates custom attribute value export errors.
    fn export_attrs(
        &mut self,
        vm: &mut Vm,
        attrs: &RAttrs,
        strip_hidden_enc: bool,
    ) -> FlowResult<RdsAttrs> {
        let mut custom = Vec::new();
        for (k, v) in &attrs.custom {
            if strip_hidden_enc && k == HIDDEN_ENC_ATTR_KEY {
                continue;
            }
            custom.push((k.clone(), self.export_val(vm, v)?));
        }
        Ok(RdsAttrs {
            names: attrs.names.clone(),
            dim: attrs.dim.clone(),
            dimnames: attrs.dimnames.clone(),
            class: attrs.class.clone(),
            custom,
        })
    }

    /// Invokes `self.refhook` on environment `eid` when configured.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `eid` - Candidate environment ID.
    ///
    /// # Returns
    /// `Ok(Some(RdsEnvRef::PersistentHook { .. }))` if externalized, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Returns error if `refhook` fails or returns neither `NULL` nor `character(1)`.
    fn try_invoke_export_refhook(
        &mut self,
        vm: &mut Vm,
        eid: u32,
    ) -> FlowResult<Option<RdsEnvRef>> {
        if let Some((hid, key)) = self.hook_map.get(&eid) {
            return Ok(Some(RdsEnvRef::PersistentHook {
                hook_id: *hid,
                key: key.clone(),
            }));
        }
        let Some(hook_fn) = self.refhook.clone() else {
            return Ok(None);
        };
        let hook_out = vm
            .invoke_evaluated_callable(hook_fn, vec![(None, RVal::Env(eid))], self.caller_env)?
            .value;
        if matches!(hook_out, RVal::Null) {
            return Ok(None);
        }
        if hook_out.typeof_str() != "character" || hook_out.r_len_u64() != 1 {
            return Err(
                rt_err("refhook function must return NULL or a character(1) string").into(),
            );
        }
        let key = to_chr_vec(&hook_out)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("refhook returned NA_character_"))?;
        let hid = self.next_hook_id;
        self.next_hook_id = self.next_hook_id.saturating_add(1);
        self.hook_map.insert(eid, (hid, key.clone()));
        Ok(Some(RdsEnvRef::PersistentHook { hook_id: hid, key }))
    }

    /// Exports a lexical environment `eid` into an [`RdsEnvRef`], breaking cycles via pre-body slot reservation.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `eid` - Environment ID in `Vm::envs`.
    ///
    /// # Returns
    /// [`RdsEnvRef`].
    ///
    /// # Errors
    /// Propagates `refhook`, promise-forcing, or active-binding evaluation errors.
    fn export_env_ref(&mut self, vm: &mut Vm, eid: u32) -> FlowResult<RdsEnvRef> {
        match eid {
            Vm::EMPTY_ENV => return Ok(RdsEnvRef::EmptyEnv),
            Vm::BASE_ENV => return Ok(RdsEnvRef::BaseEnv),
            Vm::GLOBAL_ENV => return Ok(RdsEnvRef::GlobalEnv),
            _ if Some(eid) == vm.namespaces.base_ns_env_id => return Ok(RdsEnvRef::BaseEnv),
            _ => {}
        }
        if let Some(hook_ref) = self.try_invoke_export_refhook(vm, eid)? {
            return Ok(hook_ref);
        }
        if let Some(&existing_idx) = self.env_map.get(&eid) {
            return Ok(RdsEnvRef::UserEnv(existing_idx));
        }

        let new_idx = u32::try_from(self.envs.len()).unwrap_or(0);
        self.env_map.insert(eid, new_idx);
        self.envs.push(RdsEnvDef {
            locked: false,
            parent: RdsEnvRef::GlobalEnv,
            bindings: Vec::new(),
            attrs: RdsAttrs::default(),
        });

        let (is_locked, env_attrs_clone, parent_opt, raw_slots) = vm
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .map_or_else(
                || (false, RAttrs::default(), Some(Vm::GLOBAL_ENV), Vec::new()),
                |slot| {
                    let slots: Vec<(String, VarSlot)> = slot
                        .bindings
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    (slot.is_locked, slot.env_attrs.clone(), slot.parent, slots)
                },
            );

        let exported_env_attrs = self.export_attrs(vm, &env_attrs_clone, false)?;
        let parent_ref = self.export_env_ref(vm, parent_opt.unwrap_or(Vm::EMPTY_ENV))?;
        let exported_bindings = self.export_env_slots(vm, eid, raw_slots)?;
        let _ = self
            .envs
            .get_mut(usize::try_from(new_idx).unwrap_or(usize::MAX))
            .map(|target_def| {
                target_def.locked = is_locked;
                target_def.parent = parent_ref;
                target_def.bindings = exported_bindings;
                target_def.attrs = exported_env_attrs;
            });
        Ok(RdsEnvRef::UserEnv(new_idx))
    }

    /// Forces/evaluates and exports each [`VarSlot`] inside environment `eid`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `eid` - Owning environment ID.
    /// * `raw_slots` - Cloned `(symbol, VarSlot)` bindings.
    ///
    /// # Returns
    /// Exported `(symbol, RdsValue)` binding pairs.
    ///
    /// # Errors
    /// Propagates promise forcing or active-binding evaluation errors.
    fn export_env_slots(
        &mut self,
        vm: &mut Vm,
        eid: u32,
        raw_slots: Vec<(String, VarSlot)>,
    ) -> FlowResult<Vec<(String, RdsValue)>> {
        let mut exported_bindings = Vec::with_capacity(raw_slots.len());
        for (sym, vslot) in raw_slots {
            match vslot {
                VarSlot::Eager(v) => exported_bindings.push((sym, self.export_val(vm, &v)?)),
                VarSlot::Promise { pid, .. } => {
                    let forced = vm.force_promise(pid)?;
                    exported_bindings.push((sym, self.export_val(vm, &forced)?));
                }
                VarSlot::ActiveBinding { func, .. } => {
                    let computed = vm.invoke_evaluated_callable(func, Vec::new(), eid)?.value;
                    exported_bindings.push((sym, self.export_val(vm, &computed)?));
                }
                VarSlot::Missing => exported_bindings.push((sym, RdsValue::MissingArg)),
                VarSlot::Dots(_) => {}
            }
        }
        Ok(exported_bindings)
    }
}

/// Extracts a shared reference to the [`RdsAttrs`] of `rv` when present.
///
/// # Arguments
/// * `rv` - Decoded [`RdsValue`].
///
/// # Returns
/// `Some(&RdsAttrs)` for value variants carrying attributes, else `None`.
pub(super) const fn rds_val_attrs(rv: &RdsValue) -> Option<&RdsAttrs> {
    match rv {
        RdsValue::Raw(_, a)
        | RdsValue::Logical(_, a)
        | RdsValue::Integer(_, a)
        | RdsValue::Double(_, a)
        | RdsValue::Complex(_, a)
        | RdsValue::Character(_, a) => Some(a),
        RdsValue::List { attrs, .. }
        | RdsValue::Call { attrs, .. }
        | RdsValue::CompactSeq { attrs, .. }
        | RdsValue::Closure { attrs, .. }
        | RdsValue::AltRepState { attrs, .. } => Some(attrs),
        RdsValue::Null
        | RdsValue::MissingArg
        | RdsValue::Symbol(_)
        | RdsValue::Builtin(_)
        | RdsValue::Env(_)
        | RdsValue::S4 { .. } => None,
    }
}

/// Reads all raw bytes from a filename string (via `VfsPort::read_file`) or open binary connection.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `target` - File path `character(1)` or `"connection"` [`RVal`].
///
/// # Returns
/// Raw byte vector.
///
/// # Errors
/// Propagates `VfsPort` or connection read errors.
pub(super) fn read_all_binary_from_conn_arg(vm: &mut Vm, target: &RVal) -> RookResult<Vec<u8>> {
    if target.typeof_str() == "character" {
        let path = to_chr_vec(target)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid 'file' argument"))?;
        return vm.io_host.vfs.read_file(&path);
    }
    let scoped = vm.acquire_scoped_conn(target, "rb")?;
    let res = vm
        .connections
        .require_readable(scoped.id)
        .and_then(|rc| vm.connections.read_bytes(rc, None, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    res
}

/// Writes already-framed `RDS` / `RData` `bytes` to a file path or writable connection.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `target` - Destination path `character(1)` or `"connection"` [`RVal`].
/// * `bytes` - Encoded `RDS` or `RData` payload.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates `VfsPort` or connection write errors.
pub(super) fn write_raw_rds_to_target(vm: &mut Vm, target: &RVal, bytes: &[u8]) -> RookResult<()> {
    if target.typeof_str() == "character" {
        let path = to_chr_vec(target)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        return vm.io_host.vfs.write_file(&path, bytes, false);
    }
    let scoped = vm.acquire_scoped_conn(target, "wb")?;
    let res = vm
        .connections
        .require_writable(scoped.id)
        .and_then(|wc| vm.connections.write_bytes(wc, bytes, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    res
}

/// Parses an R `ascii = FALSE / TRUE / NA` flag (`NA` selects ASCII format in `serialize`).
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `arg` - Optional `ascii` argument.
///
/// # Returns
/// `true` for ASCII wire format, `false` for binary/XDR.
///
/// # Errors
/// Propagates non-logical coercion errors.
pub(super) fn parse_ascii_flag(vm: &Vm, arg: Option<&RVal>) -> FlowResult<bool> {
    let _ = vm;
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(false);
    };
    let lv = to_lgl_vec(v)?.first().copied().unwrap_or(RLogical::False);
    Ok(matches!(lv, RLogical::True | RLogical::Na))
}

/// Parses and validates an `RDS` `version` argument (`NULL` -> `V3`, `2` -> `V2`, `3` -> `V3`, else `E1305`).
///
/// # Arguments
/// * `arg` - Optional `version` [`RVal`].
///
/// # Returns
/// Validated [`RdsFormatVersion`].
///
/// # Errors
/// Returns [`rook_error::RookError::RdsUnsupportedVersion`] (`E1305`) if version is not `2` or `3`.
pub(super) fn parse_rds_version_arg(arg: Option<&RVal>) -> FlowResult<RdsFormatVersion> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(RdsFormatVersion::V3);
    };
    let mut warns = Vec::new();
    let iv = to_int_vec(v, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| EvalFlow::from(rt_err("invalid 'version' in serialize/saveRDS")))?;
    Ok(RdsFormatVersion::try_from_u32(
        u32::try_from(iv).unwrap_or(u32::MAX),
    )?)
}

/// Parses `compress = TRUE | FALSE | "gzip" | "bzip2" | "xz"` for `saveRDS` and `save`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `arg` - Optional `compress` [`RVal`].
/// * `default_gzip` - Whether omitted `compress` defaults to `Gzip`.
///
/// # Returns
/// Validated [`CompressionKind`].
///
/// # Errors
/// Propagates unknown compression algorithm errors.
pub(super) fn parse_rds_compression_arg(
    vm: &Vm,
    arg: Option<&RVal>,
    default_gzip: bool,
) -> FlowResult<CompressionKind> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(if default_gzip {
            CompressionKind::Gzip
        } else {
            CompressionKind::None
        });
    };
    if v.typeof_str() == "character" {
        let label = to_chr_vec(v)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        return Ok(CompressionKind::from_r_type(&label, true)?);
    }
    Ok(if vm.eval_scalar_cond(v)? {
        CompressionKind::Gzip
    } else {
        CompressionKind::None
    })
}

/// Rejects empty `""` file path strings in `saveRDS`, `readRDS`, `save`, and `load`.
///
/// # Arguments
/// * `file_val` - File path or connection [`RVal`].
/// * `caller` - Builtin name for error diagnostics.
///
/// # Returns
/// `Ok(())` when `file_val` is non-empty or a non-character connection object.
///
/// # Errors
/// Returns runtime error if `file_val` is `""` or empty character vector.
pub(super) fn reject_empty_file_path(file_val: &RVal, caller: &str) -> FlowResult<()> {
    if file_val.typeof_str() == "character" {
        let ok = to_chr_vec(file_val)
            .unwrap_or_default()
            .first()
            .and_then(Option::as_deref)
            .is_some_and(|s| !s.is_empty());
        if !ok {
            return Err(rt_err(format!("'file' must be non-empty in {caller}")).into());
        }
    }
    Ok(())
}
