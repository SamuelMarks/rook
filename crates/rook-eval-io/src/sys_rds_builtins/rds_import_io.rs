// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cyclic `RdsDocument` -> `Vm` graph importer and `saveRDS`/`readRDS`/`serialize`/`save`/`load` builtins.

use super::rds_export::{
    RdsExportCtx, parse_ascii_flag, parse_rds_compression_arg, parse_rds_version_arg,
    rds_val_attrs, read_all_binary_from_conn_arg, reject_empty_file_path, write_raw_rds_to_target,
};
use rook_core::EncodingTag;
use rook_eval_core::coerce::{to_chr_vec, to_raw_vec};
use rook_eval_core::core_types::opt_bool_arg;
use rook_eval_core::fast_ir::BaseGuardEpoch;
use rook_eval_core::value::{
    AltRepBox, AtomicStorage, ClosureVal, CompactSeqMode, EvalOutput, FlowResult, FormalSpec,
    LangCall, ListBox, RAttrs, RVal, S4Box, VecBox, rt_err,
};
use rook_eval_core::vm::{EnvGenId, Vm};
use rook_eval_data::string_builtins::build_encoded_chr_rval;
use rook_rt_io::{
    CompressionKind, RdsAttrs, RdsDocument, RdsEnvDef, RdsEnvRef, RdsFormal, RdsValue,
    RdsWireFormat, decode_rdata, decode_rds, encode_rdata, encode_rds,
};
use rook_rt_text::EncodedStringElem;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Reconstructs an [`RVal`] inside `vm` from a thread-safe [`RdsDocument`] snapshot.
///
/// # Arguments
/// * `vm` - Target [`Vm`] session.
/// * `doc` - Thread-safe [`RdsDocument`] snapshot.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Hydrated [`RVal`].
///
/// # Errors
/// Propagates `RDS` environment or `AltRep` hydration errors.
pub fn import_rds_doc_to_rval(vm: &mut Vm, doc: &RdsDocument, env_id: u32) -> FlowResult<RVal> {
    let mut importer = RdsImportCtx::new(None, env_id);
    importer
        .hydrate_env_arena(vm, &doc.envs)
        .and_then(|()| importer.import_val(vm, &doc.root))
}

/// Returns `true` when `name` is an `RDS` or `RData` serialization builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when `name` is handled by [`eval_rds_io_builtin`].
#[must_use]
pub(super) fn is_rds_io_name(name: &str) -> bool {
    matches!(
        name,
        "serialize" | "unserialize" | "saveRDS" | "readRDS" | "save" | "load"
    )
}

/// Dispatches `serialize`, `unserialize`, `saveRDS`, `readRDS`, `save`, and `load`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1304` corrupt stream, `E1305` unsupported version, or VFS/connection I/O errors.
pub(super) fn eval_rds_io_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "serialize" => eval_serialize_builtin(vm, args, env_id),
        "unserialize" => eval_unserialize_builtin(vm, args, env_id),
        "saveRDS" => eval_save_rds_builtin(vm, args, env_id),
        "readRDS" => eval_read_rds_builtin(vm, args, env_id),
        "save" => eval_save_evaluated(vm, args, &[], env_id),
        _ => eval_load_builtin(vm, args, env_id),
    }
}

/// Evaluates `serialize(object, connection, ascii = FALSE, xdr = TRUE, version = 3L, refhook = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID for `refhook` invocation.
///
/// # Returns
/// `raw` vector when `connection = NULL`, else `invisible(NULL)`.
///
/// # Errors
/// Propagates `E1305` unsupported version, `refhook`, or connection write errors.
pub fn eval_serialize_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let con_opt = Vm::arg_by_tag_or_pos(args, "connection", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();
    let ascii = parse_ascii_flag(vm, Vm::arg_by_tag_or_pos(args, "ascii", 2))?;
    let xdr = opt_bool_arg(vm, args, "xdr", 3, true)?;
    let version = parse_rds_version_arg(Vm::arg_by_tag_or_pos(args, "version", 4))?;
    let refhook = Vm::arg_by_tag_or_pos(args, "refhook", 5)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();

    let format = if ascii {
        RdsWireFormat::Ascii
    } else if xdr {
        RdsWireFormat::Xdr
    } else {
        RdsWireFormat::NativeBinary
    };
    let mut exporter = RdsExportCtx::new(refhook, env_id);
    let root = exporter.export_val(vm, &obj)?;
    let doc = RdsDocument {
        root,
        envs: exporter.into_envs(),
    };
    let bytes = encode_rds(&doc, format, version, CompressionKind::None);

    let Some(con_val) = con_opt else {
        return Ok(EvalOutput::vis(RVal::raw_vec(bytes)));
    };
    let scoped = vm.acquire_scoped_conn(&con_val, "wb")?;
    let res = vm
        .connections
        .require_writable(scoped.id)
        .and_then(|wc| vm.connections.write_bytes(wc, &bytes, &mut vm.io_host));
    vm.release_scoped_conn(scoped);
    res?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `unserialize(connection, refhook = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID for `refhook` invocation.
///
/// # Returns
/// Reconstructed [`FlowResult`].
///
/// # Errors
/// Propagates `E1304` corrupt stream, `E1305` unsupported version, or connection errors.
pub fn eval_unserialize_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let con_val = Vm::arg_by_tag_or_pos(args, "connection", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"connection\" is missing, with no default"))?;
    let refhook = Vm::arg_by_tag_or_pos(args, "refhook", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();
    let mut warns = Vec::new();
    let bytes = if con_val.typeof_str() == "raw" {
        to_raw_vec(&con_val, &mut warns).unwrap_or_default()
    } else {
        read_all_binary_from_conn_arg(vm, &con_val)?
    };
    let doc = decode_rds(&bytes)?;
    let mut importer = RdsImportCtx::new(refhook, env_id);
    importer.hydrate_env_arena(vm, &doc.envs)?;
    Ok(EvalOutput::vis(importer.import_val(vm, &doc.root)?))
}

/// Evaluates `saveRDS(object, file = "", ascii = FALSE, version = 3L, compress = TRUE, refhook = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates empty `'file'`, `E1305`, or write errors.
pub fn eval_save_rds_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let file_val = Vm::arg_by_tag_or_pos(args, "file", 1)
        .cloned()
        .ok_or_else(|| rt_err("'file' must be specified in saveRDS"))?;
    reject_empty_file_path(&file_val, "saveRDS")?;
    let ascii = parse_ascii_flag(vm, Vm::arg_by_tag_or_pos(args, "ascii", 2))?;
    let version = parse_rds_version_arg(Vm::arg_by_tag_or_pos(args, "version", 3))?;
    let comp = parse_rds_compression_arg(vm, Vm::arg_by_tag_or_pos(args, "compress", 4), true)?;
    let refhook = Vm::arg_by_tag_or_pos(args, "refhook", 5)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();

    let format = if ascii {
        RdsWireFormat::Ascii
    } else {
        RdsWireFormat::Xdr
    };
    let mut exporter = RdsExportCtx::new(refhook, env_id);
    let root = exporter.export_val(vm, &obj)?;
    let doc = RdsDocument {
        root,
        envs: exporter.into_envs(),
    };
    let bytes = encode_rds(&doc, format, version, comp);
    write_raw_rds_to_target(vm, &file_val, &bytes)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `readRDS(file, refhook = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Reconstructed [`FlowResult`].
///
/// # Errors
/// Propagates file read, `E1304` corrupt stream, or `E1305` unsupported version errors.
pub fn eval_read_rds_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let file_val = Vm::arg_by_tag_or_pos(args, "file", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
    reject_empty_file_path(&file_val, "readRDS")?;
    let refhook = Vm::arg_by_tag_or_pos(args, "refhook", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();
    let bytes = read_all_binary_from_conn_arg(vm, &file_val)?;
    let doc = decode_rds(&bytes)?;
    let mut importer = RdsImportCtx::new(refhook, env_id);
    importer.hydrate_env_arena(vm, &doc.envs)?;
    Ok(EvalOutput::vis(importer.import_val(vm, &doc.root)?))
}

/// NSE special-form entrypoint for `save(..., list = character(), file, ascii = FALSE, version = 3L, envir = parent.frame(), compress = !ascii)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates missing binding, missing `file`, or `RData` encoding errors.
pub fn eval_save_special(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let reserved = [
        "list",
        "file",
        "ascii",
        "version",
        "envir",
        "compress",
        "compression_level",
        "eval.promises",
        "precheck",
    ];
    let mut nse_names: Vec<String> = Vec::new();
    let mut eval_opts: Vec<(Option<String>, RVal)> = Vec::new();
    for (tag, expr) in raw_args {
        if let Some(t) = tag.as_deref()
            && reserved.contains(&t)
        {
            let v = vm.eval_expr(expr, env_id)?.value;
            eval_opts.push((Some(t.to_owned()), v));
        } else if let RVal::Symbol(sym) = expr {
            nse_names.push(sym.clone());
        } else {
            let v = vm.eval_expr(expr, env_id)?.value;
            nse_names.extend(to_chr_vec(&v)?.into_iter().flatten());
        }
    }
    eval_save_evaluated(vm, &eval_opts, &nse_names, env_id)
}

/// Evaluates `save(...)` once unquoted `...` symbol names and option arguments have been separated.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `opt_args` - Evaluated option arguments (`list`, `file`, `ascii`, `version`, `envir`, `compress`).
/// * `nse_names` - Unquoted binding names captured from `...`.
/// * `env_id` - Default `parent.frame()` environment ID.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates missing `'file'`, unbound object names, or I/O errors.
pub fn eval_save_evaluated(
    vm: &mut Vm,
    opt_args: &[(Option<String>, RVal)],
    nse_names: &[String],
    env_id: u32,
) -> FlowResult {
    let mut all_names: Vec<String> = nse_names.to_vec();
    if let Some(lv) = Vm::arg_by_tag_or_pos(opt_args, "list", usize::MAX)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        all_names.extend(to_chr_vec(lv)?.into_iter().flatten());
    }
    let file_val = Vm::arg_by_tag_or_pos(opt_args, "file", usize::MAX)
        .or_else(|| {
            nse_names
                .is_empty()
                .then(|| Vm::arg_by_tag_or_pos(opt_args, "file", 1))
                .flatten()
        })
        .cloned()
        .ok_or_else(|| rt_err("'file' must be specified in save()"))?;
    reject_empty_file_path(&file_val, "save")?;

    let ascii = parse_ascii_flag(vm, Vm::arg_by_tag_or_pos(opt_args, "ascii", usize::MAX))?;
    let version = parse_rds_version_arg(Vm::arg_by_tag_or_pos(opt_args, "version", usize::MAX))?;
    let src_env = match Vm::arg_by_tag_or_pos(opt_args, "envir", usize::MAX) {
        Some(RVal::Env(eid)) => *eid,
        None | Some(RVal::MissingArg) => env_id,
        Some(_) => return Err(rt_err("invalid 'envir' argument in save()").into()),
    };
    let comp = parse_rds_compression_arg(
        vm,
        Vm::arg_by_tag_or_pos(opt_args, "compress", usize::MAX),
        !ascii,
    )?;
    let format = if ascii {
        RdsWireFormat::Ascii
    } else {
        RdsWireFormat::Xdr
    };

    let mut exporter = RdsExportCtx::new(None, env_id);
    let mut named_objects: Vec<(String, RdsValue)> = Vec::with_capacity(all_names.len());
    for nm in &all_names {
        let Ok(val) = vm.lookup_var(src_env, nm, false) else {
            return Err(rt_err(format!("object '{nm}' not found")).into());
        };
        named_objects.push((nm.clone(), exporter.export_val(vm, &val)?));
    }

    let bytes = encode_rdata(&named_objects, exporter.into_envs(), format, version, comp);
    write_raw_rds_to_target(vm, &file_val, &bytes)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `load(file, envir = parent.frame(), verbose = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// `invisible(character)` vector of restored object names.
///
/// # Errors
/// Propagates file read, `E1304` corrupt `RData`, or `E1305` unsupported version errors.
pub fn eval_load_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let file_val = Vm::arg_by_tag_or_pos(args, "file", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
    reject_empty_file_path(&file_val, "load")?;
    let target_env = match Vm::arg_by_tag_or_pos(args, "envir", 1) {
        None | Some(RVal::MissingArg) => env_id,
        Some(RVal::Env(eid)) => *eid,
        Some(_) => return Err(rt_err("invalid 'envir' argument in load()").into()),
    };
    let verbose = opt_bool_arg(vm, args, "verbose", 2, false)?;

    let bytes = read_all_binary_from_conn_arg(vm, &file_val)?;
    let (pairs, envs) = decode_rdata(&bytes)?;
    let mut importer = RdsImportCtx::new(None, env_id);
    importer.hydrate_env_arena(vm, &envs)?;

    if verbose {
        vm.emit_stdout_str("Loading objects:\n");
    }
    let mut loaded_names = Vec::with_capacity(pairs.len());
    for (nm, rds_val) in &pairs {
        let val = importer.import_val(vm, rds_val)?;
        if verbose {
            vm.emit_stdout_str(&format!("  {nm}\n"));
        }
        vm.set_var(target_env, nm.clone(), val);
        loaded_names.push(Some(nm.clone()));
    }
    Ok(EvalOutput::invis(RVal::chr_vec(loaded_names)))
}

/// Stateful graph importer reconstructing [`RVal`]s and cyclic [`Vm::envs`] frames from [`RdsDocument`].
pub struct RdsImportCtx {
    /// Pre-allocated `Vm::envs` IDs corresponding `1:1` with `RdsDocument::envs`.
    allocated_envs: Vec<u32>,
    /// Memoized values returned by `refhook(key)` keyed by `hook_id`.
    restored_hooks: BTreeMap<u32, RVal>,
    /// Optional R `refhook` restoration callable (`function(key) -> env`).
    refhook: Option<RVal>,
    /// Caller environment ID used when invoking `refhook`.
    caller_env: u32,
}

impl RdsImportCtx {
    /// Creates an [`RdsImportCtx`].
    ///
    /// # Arguments
    /// * `refhook` - Optional `refhook` callable.
    /// * `caller_env` - Caller environment ID.
    ///
    /// # Returns
    /// Initialized [`RdsImportCtx`].
    #[must_use]
    pub const fn new(refhook: Option<RVal>, caller_env: u32) -> Self {
        Self {
            allocated_envs: Vec::new(),
            restored_hooks: BTreeMap::new(),
            refhook,
            caller_env,
        }
    }

    /// Pre-allocates and populates all user environments in `defs` so cyclic references resolve cleanly.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `defs` - Decoded [`RdsEnvDef`] slice.
    ///
    /// # Returns
    /// `Ok(())` once all decoded environments and bindings are hydrated.
    ///
    /// # Errors
    /// Propagates `refhook` errors.
    pub fn hydrate_env_arena(&mut self, vm: &mut Vm, defs: &[RdsEnvDef]) -> FlowResult<()> {
        self.allocated_envs.clear();
        for _ in defs {
            self.allocated_envs.push(vm.alloc_env(Some(Vm::GLOBAL_ENV)));
        }
        let ids = self.allocated_envs.clone();
        for (vm_eid, def) in ids.into_iter().zip(defs) {
            let parent_eid = self.resolve_env_id(vm, &def.parent)?;
            let restored_attrs = self.import_attrs(vm, &def.attrs)?;
            for (sym, rval_def) in &def.bindings {
                let imported = self.import_val(vm, rval_def)?;
                vm.set_var(vm_eid, sym.clone(), imported);
            }
            let _ = vm
                .envs
                .get_mut(usize::try_from(vm_eid).unwrap_or(usize::MAX))
                .map(|slot| {
                    slot.parent = Some(parent_eid);
                    slot.is_locked = def.locked;
                    slot.env_attrs = restored_attrs;
                });
        }
        Ok(())
    }

    /// Resolves an [`RdsEnvRef`] into a `Vm::envs` slot ID.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `eref` - Serialized environment reference.
    ///
    /// # Returns
    /// Environment ID in `Vm::envs`.
    ///
    /// # Errors
    /// Returns error if a `PersistentHook` lacks a `refhook` or `refhook` does not return an environment.
    fn resolve_env_id(&mut self, vm: &mut Vm, eref: &RdsEnvRef) -> FlowResult<u32> {
        match eref {
            RdsEnvRef::EmptyEnv => Ok(Vm::EMPTY_ENV),
            RdsEnvRef::BaseEnv => Ok(Vm::BASE_ENV),
            RdsEnvRef::GlobalEnv => Ok(Vm::GLOBAL_ENV),
            RdsEnvRef::UserEnv(idx) => Ok(self
                .allocated_envs
                .get(usize::try_from(*idx).unwrap_or(usize::MAX))
                .copied()
                .unwrap_or(Vm::EMPTY_ENV)),
            RdsEnvRef::PersistentHook { hook_id, key } => {
                if let RVal::Env(eid) = self.resolve_hook_val(vm, *hook_id, key)? {
                    Ok(eid)
                } else {
                    Err(rt_err("refhook did not return an environment during unserialize").into())
                }
            }
        }
    }

    /// Invokes (and memoizes by `hook_id`) `self.refhook` on `key`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `hook_id` - Deduplication slot ID.
    /// * `key` - External reference string.
    ///
    /// # Returns
    /// Restored [`RVal`].
    ///
    /// # Errors
    /// Returns error if `self.refhook` is `None` or invocation fails.
    fn resolve_hook_val(&mut self, vm: &mut Vm, hook_id: u32, key: &str) -> FlowResult<RVal> {
        if let Some(existing) = self.restored_hooks.get(&hook_id) {
            return Ok(existing.clone());
        }
        let Some(hook_fn) = self.refhook.clone() else {
            return Err(
                rt_err("cannot restore persistent reference without 'refhook' function").into(),
            );
        };
        let val = vm
            .invoke_evaluated_callable(
                hook_fn,
                vec![(None, RVal::scalar_str(key))],
                self.caller_env,
            )?
            .value;
        self.restored_hooks.insert(hook_id, val.clone());
        Ok(val)
    }

    /// Reconstructs an [`RVal`] from a decoded [`RdsValue`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `rv` - Decoded [`RdsValue`].
    ///
    /// # Returns
    /// Runtime [`RVal`].
    ///
    /// # Errors
    /// Propagates `refhook`, `AltRep`, or nested conversion errors.
    pub fn import_val(&mut self, vm: &mut Vm, rv: &RdsValue) -> FlowResult<RVal> {
        let imported_attrs = match rds_val_attrs(rv) {
            Some(a) => self.import_attrs(vm, a)?,
            None => RAttrs::default(),
        };
        match rv {
            RdsValue::Null => Ok(RVal::Null),
            RdsValue::MissingArg => Ok(RVal::MissingArg),
            RdsValue::Symbol(s) => Ok(RVal::Symbol(s.clone())),
            RdsValue::Builtin(b) => Ok(RVal::Builtin(b.clone())),
            RdsValue::Env(eref) => self.import_env_rval(vm, eref),
            RdsValue::Raw(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Raw(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Logical(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Logical(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Integer(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Double(v, _) => {
                let no_na = v.iter().all(|d| !d.is_na_real());
                Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(v.clone()),
                    imported_attrs,
                    no_na,
                ))))
            }
            RdsValue::Complex(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Character(items, _) => Ok(import_encoded_character(items, imported_attrs)),
            RdsValue::List {
                elems,
                is_pairlist,
                is_expr_vec,
                ..
            } => self.import_list_val(vm, elems, (*is_pairlist, *is_expr_vec), imported_attrs),
            RdsValue::Call { head, args, .. } => {
                self.import_call_val(vm, head, args, imported_attrs)
            }
            RdsValue::Closure {
                formals, body, env, ..
            } => self.import_closure_val(vm, formals, body, env, imported_attrs),
            RdsValue::S4 {
                class_name, slots, ..
            } => self.import_s4_val(vm, class_name, slots),
            RdsValue::CompactSeq {
                desc, is_double, ..
            } => {
                let mode = if *is_double {
                    CompactSeqMode::Double
                } else {
                    CompactSeqMode::Integer
                };
                Ok(RVal::CompactSeq(*desc, mode, Rc::new(imported_attrs)))
            }
            RdsValue::AltRepState {
                package_name,
                class_name,
                state,
                ..
            } => import_altrep_val(vm, package_name, class_name, state, imported_attrs),
        }
    }

    /// Reconstructs an [`RVal::List`] (generic vector, pairlist, or expression vector) from `elems`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `elems` - Serialized list element nodes.
    /// * `flags` - `(is_pairlist, is_expr_vec)` flags.
    /// * `attrs` - Pre-imported [`RAttrs`].
    ///
    /// # Returns
    /// Reconstructed [`RVal::List`].
    ///
    /// # Errors
    /// Propagates nested value import errors.
    fn import_list_val(
        &mut self,
        vm: &mut Vm,
        elems: &[RdsValue],
        flags: (bool, bool),
        attrs: RAttrs,
    ) -> FlowResult<RVal> {
        let mut out_elems = Vec::with_capacity(elems.len());
        for el in elems {
            out_elems.push(self.import_val(vm, el)?);
        }
        Ok(RVal::List(Rc::new(ListBox {
            elems: out_elems,
            is_pairlist: flags.0,
            is_expr_vec: flags.1,
            attrs,
        })))
    }

    /// Reconstructs a homoiconic [`RVal::Call`] from `head` and tagged `args`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `head` - Serialized call head node.
    /// * `args` - Serialized `(optional_tag, expr)` argument nodes.
    /// * `attrs` - Pre-imported [`RAttrs`].
    ///
    /// # Returns
    /// Reconstructed [`RVal::Call`].
    ///
    /// # Errors
    /// Propagates nested value import errors.
    fn import_call_val(
        &mut self,
        vm: &mut Vm,
        head: &RdsValue,
        args: &[(Option<String>, RdsValue)],
        attrs: RAttrs,
    ) -> FlowResult<RVal> {
        let h = self.import_val(vm, head)?;
        let mut out_args = Vec::with_capacity(args.len());
        for (tag, expr) in args {
            out_args.push((tag.clone(), self.import_val(vm, expr)?));
        }
        Ok(RVal::Call(Rc::new(LangCall {
            head: h,
            args: out_args,
            attrs,
        })))
    }

    /// Reconstructs an [`RVal::S4`] instance from `class_name` and `slots`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `class_name` - S4 class identifier.
    /// * `slots` - Serialized `(slot_name, RdsValue)` pairs.
    ///
    /// # Returns
    /// Reconstructed [`RVal::S4`].
    ///
    /// # Errors
    /// Propagates nested slot import errors.
    fn import_s4_val(
        &mut self,
        vm: &mut Vm,
        class_name: &str,
        slots: &[(String, RdsValue)],
    ) -> FlowResult<RVal> {
        let mut map = BTreeMap::new();
        for (k, v) in slots {
            map.insert(k.clone(), self.import_val(vm, v)?);
        }
        Ok(RVal::S4(Rc::new(S4Box {
            class_name: class_name.to_owned(),
            slots: map,
        })))
    }

    /// Reconstructs an environment or `PersistentHook` [`RVal`] from `eref`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `eref` - Serialized [`RdsEnvRef`].
    ///
    /// # Returns
    /// Restored [`RVal::Env`] (or hook value).
    ///
    /// # Errors
    /// Propagates `refhook` errors.
    fn import_env_rval(&mut self, vm: &mut Vm, eref: &RdsEnvRef) -> FlowResult<RVal> {
        match eref {
            RdsEnvRef::PersistentHook { hook_id, key } => self.resolve_hook_val(vm, *hook_id, key),
            RdsEnvRef::EmptyEnv => Ok(RVal::Env(Vm::EMPTY_ENV)),
            RdsEnvRef::BaseEnv => Ok(RVal::Env(Vm::BASE_ENV)),
            RdsEnvRef::GlobalEnv => Ok(RVal::Env(Vm::GLOBAL_ENV)),
            RdsEnvRef::UserEnv(idx) => Ok(RVal::Env(
                self.allocated_envs
                    .get(usize::try_from(*idx).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(Vm::EMPTY_ENV),
            )),
        }
    }

    /// Reconstructs an [`RVal::Closure`] from serialized formals, body, enclosing [`RdsEnvRef`], and [`RAttrs`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `formals` - Serialized formal parameter specifications.
    /// * `body` - Serialized closure body expression.
    /// * `env` - Serialized lexical enclosing environment reference.
    /// * `attrs` - Reconstructed [`RAttrs`].
    ///
    /// # Returns
    /// [`RVal::Closure`].
    ///
    /// # Errors
    /// Propagates default-expression or environment resolution errors.
    fn import_closure_val(
        &mut self,
        vm: &mut Vm,
        formals: &[RdsFormal],
        body: &RdsValue,
        env: &RdsEnvRef,
        attrs: RAttrs,
    ) -> FlowResult<RVal> {
        let mut params = Vec::with_capacity(formals.len());
        for f in formals {
            let def_expr = match &f.default_expr {
                Some(e) => Some(self.import_val(vm, e)?),
                None => None,
            };
            params.push(FormalSpec {
                name: f.name.clone(),
                default_expr: def_expr,
                is_dots: f.is_dots,
            });
        }
        let body_val = self.import_val(vm, body)?;
        let env_id = self.resolve_env_id(vm, env)?;
        let cid = vm.next_id;
        vm.next_id = vm.next_id.saturating_add(1);
        let env_gen = vm
            .env_generations
            .get(usize::try_from(env_id).unwrap_or(usize::MAX))
            .copied()
            .unwrap_or(0);
        let mut cl = ClosureVal::new_with_upvalues(
            cid,
            params,
            body_val,
            EnvGenId::new(env_id, env_gen),
            vm.base_guard_epoch,
            &[],
        );
        if vm.base_guard_epoch != BaseGuardEpoch::INITIAL {
            cl.fast_plan = None;
        }
        cl.attrs = attrs;
        Ok(RVal::Closure(Rc::new(cl)))
    }

    /// Reconstructs [`RAttrs`] from [`RdsAttrs`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `a` - Serialized [`RdsAttrs`].
    ///
    /// # Returns
    /// Runtime [`RAttrs`].
    ///
    /// # Errors
    /// Propagates custom attribute value import errors.
    fn import_attrs(&mut self, vm: &mut Vm, a: &RdsAttrs) -> FlowResult<RAttrs> {
        let mut custom = BTreeMap::new();
        for (k, v) in &a.custom {
            custom.insert(k.clone(), self.import_val(vm, v)?);
        }
        Ok(RAttrs {
            names: a.names.clone(),
            dim: a.dim.clone(),
            dimnames: a.dimnames.clone(),
            class: a.class.clone(),
            custom,
        })
    }
}

/// Reconstructs an [`RVal::AltRep`] instance by invoking `vm.altrep_registry.try_deserialize`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `package_name` - Owning package name.
/// * `class_name` - Registered `AltRep` class name.
/// * `state` - Serialized `AltRep` payload bytes.
/// * `attrs` - Reconstructed [`RAttrs`].
///
/// # Returns
/// Reconstructed [`RVal::AltRep`].
///
/// # Errors
/// Returns runtime error if `(package_name, class_name)` is unregistered or `state` fails decoding.
fn import_altrep_val(
    vm: &mut Vm,
    package_name: &str,
    class_name: &str,
    state: &[u8],
    attrs: RAttrs,
) -> FlowResult<RVal> {
    let vec = vm
        .altrep_registry
        .try_deserialize(package_name, class_name, state)?
        .ok_or_else(|| {
            rt_err(format!(
                "unregistered AltRep class '{package_name}::{class_name}' during RDS unserialize"
            ))
        })?;
    Ok(RVal::AltRep(Rc::new(AltRepBox { vec, attrs })))
}

/// Rebuilds an [`RVal`] character vector from serialized `(text, EncodingTag)` elements.
///
/// # Arguments
/// * `items` - Per-element optional `(text, EncodingTag)` pairs.
/// * `attrs` - Reconstructed [`RAttrs`].
///
/// # Returns
/// Encoded character [`RVal`].
fn import_encoded_character(items: &[Option<(String, EncodingTag)>], attrs: RAttrs) -> RVal {
    let enc_elems: Vec<Option<EncodedStringElem>> = items
        .iter()
        .map(|opt| {
            opt.as_ref().map(|(txt, tag)| {
                if *tag == EncodingTag::NativeUtf8 || *tag == EncodingTag::Utf8 {
                    EncodedStringElem::from_utf8_str(txt)
                } else {
                    EncodedStringElem::from_bytes_and_tag(txt.as_bytes().to_vec(), *tag)
                }
            })
        })
        .collect();
    build_encoded_chr_rval(enc_elems, attrs)
}
