// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `loadNamespace`, `library`, `require`, `use`, `attach`, and `detach` builtin handlers.

use super::loader::{
    alloc_named_env, ensure_base_namespace_env, eval_lib_paths_builtin, load_namespace_by_name,
    sync_search_path_parents,
};
use super::search_exports::{
    AttachPackageReq, ExistingAttachmentPolicy, attach_package_to_search_path,
    current_search_names, current_search_paths, detach_search_entry_at,
    get_exported_namespace_value, unload_namespace_by_name,
};
use super::{
    extract_sym_or_str_arg, lookup_var_direct_in_env, opt_bool_val, parse_optional_str_vec,
    req_arg, search_name_to_env_id, update_env_slot,
};
use rook_core::{BytePos, FileId, RLanguageVersion, Span};
use rook_error::RookError;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::core_types::SearchPathEntry;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use std::rc::Rc;

/// Routes search-path and namespace lifecycle builtins, returning `None` for other builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// `Some(FlowResult)` when handled here, `None` otherwise.
pub(super) fn eval_ns_search_or_lifecycle_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> Option<FlowResult> {
    match name {
        "search" => Some(Ok(EvalOutput::vis(RVal::chr_vec(
            current_search_names(vm).into_iter().map(Some).collect(),
        )))),
        "searchpaths" => Some(Ok(EvalOutput::vis(RVal::chr_vec(
            current_search_paths(vm).into_iter().map(Some).collect(),
        )))),
        ".libPaths" => Some(eval_lib_paths_builtin(vm, args)),
        "loadedNamespaces" | "isNamespaceLoaded" | "loadNamespace" | "requireNamespace"
        | "unloadNamespace" | "asNamespace" | "getNamespace" | "isNamespace" => {
            Some(eval_ns_core_lifecycle(vm, name, args, env_id))
        }
        "getNamespaceName"
        | "getNamespaceVersion"
        | "getNamespaceExports"
        | "getNamespaceImports"
        | "getExportedValue"
        | "attachNamespace" => Some(eval_ns_query_or_attach(vm, name, args, env_id)),
        "library" | "require" => Some(eval_library_or_require(vm, name == "require", args, env_id)),
        "use" => Some(eval_r46_use_checked(vm, args, env_id)),
        "attach" => Some(eval_attach_builtin(vm, args, env_id)),
        "detach" => Some(eval_detach_builtin(vm, args)),
        _ => None,
    }
}

/// Evaluates `loadedNamespaces`, `isNamespaceLoaded`, `loadNamespace`, `requireNamespace`, etc.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Lifecycle builtin name.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Lifecycle [`FlowResult`].
///
/// # Errors
/// Propagates `E1401`–`E1403` and argument validation errors.
fn eval_ns_core_lifecycle(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "loadedNamespaces" => {
            let mut names: Vec<String> = vm.namespaces.by_name.keys().cloned().collect();
            if !names.iter().any(|s| s == "base") {
                names.insert(0, "base".to_owned());
            }
            names.sort();
            Ok(EvalOutput::vis(RVal::chr_vec(
                names.into_iter().map(Some).collect(),
            )))
        }
        "isNamespaceLoaded" => {
            let pkg = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "name", 0))?;
            let loaded = pkg == "base" || vm.namespaces.by_name.contains_key(&pkg);
            Ok(EvalOutput::vis(RVal::scalar_bool(loaded)))
        }
        "loadNamespace" => {
            let pkg = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "package", 0))?;
            let lib_loc = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "lib.loc", 1))?;
            let ns_id = load_namespace_by_name(vm, &pkg, lib_loc.as_deref())?;
            let target_env = vm
                .namespaces
                .get(ns_id)
                .map_or(Vm::BASE_ENV, |n| n.ns_env_id);
            Ok(EvalOutput::vis(RVal::Env(target_env)))
        }
        "requireNamespace" => {
            let pkg = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "package", 0))?;
            let quietly = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "quietly", 1), false)?;
            if load_namespace_by_name(vm, &pkg, None).is_ok() {
                Ok(EvalOutput::vis(RVal::scalar_bool(true)))
            } else {
                if !quietly {
                    vm.signal_message(
                        &format!("Loading required namespace: {pkg} failed"),
                        env_id,
                    )?;
                }
                Ok(EvalOutput::vis(RVal::scalar_bool(false)))
            }
        }
        "unloadNamespace" => {
            let target = req_arg(args, "ns", 0, "argument \"ns\" is missing")?;
            let pkg = resolve_ns_name_from_arg(vm, target)?;
            unload_namespace_by_name(vm, &pkg)?;
            Ok(EvalOutput::invis(RVal::Null))
        }
        "isNamespace" => {
            let target = args.first().map_or(&RVal::Null, |(_, v)| v);
            let is_ns = matches!(target, RVal::Env(eid)
                if Some(*eid) == vm.namespaces.base_ns_env_id
                    || vm.namespaces.find_by_ns_env(*eid).is_some());
            Ok(EvalOutput::vis(RVal::scalar_bool(is_ns)))
        }
        _ => eval_as_or_get_namespace(vm, args),
    }
}

/// Evaluates `asNamespace(ns, base.OK = TRUE)` and `getNamespace(name)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Namespace [`RVal::Env`] [`FlowResult`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] when `base.OK = FALSE` on `base` or `ns` is not a namespace.
fn eval_as_or_get_namespace(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let target = match Vm::arg_by_tag_or_pos(args, "ns", 0) {
        Some(v) => v,
        None => req_arg(args, "name", 0, "missing namespace argument")?,
    };
    let base_ok = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "base.OK", 1), true)?;
    if let RVal::Env(eid) = target {
        let is_base_ns = Some(*eid) == vm.namespaces.base_ns_env_id || *eid == Vm::BASE_ENV;
        if is_base_ns {
            if !base_ok {
                return Err(rt_err("operation not allowed on base namespace").into());
            }
            return Ok(EvalOutput::vis(RVal::Env(ensure_base_namespace_env(vm))));
        }
        if vm.namespaces.find_by_ns_env(*eid).is_some() {
            return Ok(EvalOutput::vis(RVal::Env(*eid)));
        }
        return Err(rt_err("not a namespace").into());
    }
    let pkg = extract_sym_or_str_arg(Some(target))?;
    if pkg == "base" && !base_ok {
        return Err(rt_err("operation not allowed on base namespace").into());
    }
    let ns_id = load_namespace_by_name(vm, &pkg, None)?;
    let target_env = vm
        .namespaces
        .get(ns_id)
        .map_or(Vm::BASE_ENV, |n| n.ns_env_id);
    Ok(EvalOutput::vis(RVal::Env(target_env)))
}

/// Evaluates `getNamespaceName`, `getNamespaceVersion`, `getNamespaceExports`, `getNamespaceImports`,
/// `getExportedValue`, and `attachNamespace`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Introspection [`FlowResult`].
///
/// # Errors
/// Propagates missing export (`E1402`) or invalid namespace argument errors.
fn eval_ns_query_or_attach(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let target = req_arg(args, "ns", 0, "missing 'ns' argument")?;
    let pkg = resolve_ns_name_from_arg(vm, target)?;
    match name {
        "getNamespaceName" | "getNamespaceVersion" => {
            let ns_id = load_namespace_by_name(vm, &pkg, None)?;
            let out_str = vm.namespaces.get(ns_id).map_or_default(|ns| {
                if name == "getNamespaceName" {
                    ns.manifest.package.clone()
                } else {
                    ns.manifest.version.canonical_dot_str()
                }
            });
            let named_vec = RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(vec![Some(out_str)]),
                RAttrs {
                    names: (name == "getNamespaceVersion")
                        .then(|| vec![Some("version".to_owned())]),
                    ..RAttrs::default()
                },
            )));
            Ok(EvalOutput::vis(named_vec))
        }
        "getNamespaceExports" => {
            let ns_id = load_namespace_by_name(vm, &pkg, None)?;
            let exps: Vec<Option<String>> = vm
                .namespaces
                .get(ns_id)
                .and_then(|ns| vm.namespaces.exports_of(ns.lifecycle.exports_id()))
                .map_or_default(|s| s.iter().cloned().map(Some).collect());
            Ok(EvalOutput::vis(RVal::chr_vec(exps)))
        }
        "getNamespaceImports" => {
            let ns_id = load_namespace_by_name(vm, &pkg, None)?;
            let mut elems = Vec::new();
            let mut names = Vec::new();
            if pkg != "base" {
                elems.push(RVal::scalar_bool(true));
                names.push(Some("base".to_owned()));
            }
            let _ = vm.namespaces.get(ns_id).map(|ns| {
                for imp in &ns.spec.imports {
                    elems.push(RVal::scalar_bool(true));
                    names.push(Some(imp.package.clone()));
                }
                for (ipkg, syms) in &ns.spec.import_from {
                    let v =
                        RVal::chr_vec(syms.iter().map(|s| Some(s.exported_name.clone())).collect());
                    elems.push(v);
                    names.push(Some(ipkg.clone()));
                }
            });
            Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
        }
        "getExportedValue" => {
            let sym = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "name", 1))?;
            if pkg == "base" {
                return Ok(EvalOutput::vis(lookup_var_direct_in_env(
                    vm,
                    Vm::BASE_ENV,
                    &sym,
                )?));
            }
            let ns_id = load_namespace_by_name(vm, &pkg, None)?;
            Ok(EvalOutput::vis(get_exported_namespace_value(
                vm, ns_id, &pkg, &sym,
            )?))
        }
        _ => {
            let pos = vm
                .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "pos", 1), env_id)?
                .unwrap_or(2)
                .max(2);
            let exclude = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "exclude", 3))?;
            let include_only =
                parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "include.only", 4))?;
            let eid = attach_package_to_search_path(
                vm,
                AttachPackageReq {
                    pkg_name: &pkg,
                    pos_1based: pos,
                    lib_loc: None,
                    include_only: include_only.as_deref(),
                    exclude: exclude.as_deref(),
                    warn_conflicts: true,
                    attach_required: false,
                    existing_policy: ExistingAttachmentPolicy::Skip,
                    caller_env: env_id,
                },
            )
            .and_then(|()| search_name_to_env_id(vm, &format!("package:{pkg}")))?;
            Ok(EvalOutput::invis(RVal::Env(eid)))
        }
    }
}

/// Resolves a namespace argument (`RVal::Env` or package name string) into its package name.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `target` - Environment or character string [`RVal`].
///
/// # Returns
/// Canonical package name string.
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `target` is neither a namespace environment nor a string.
fn resolve_ns_name_from_arg(vm: &Vm, target: &RVal) -> FlowResult<String> {
    if let RVal::Env(eid) = target {
        if Some(*eid) == vm.namespaces.base_ns_env_id || *eid == Vm::BASE_ENV {
            return Ok("base".to_owned());
        }
        if let Some(ns) = vm.namespaces.find_by_ns_env(*eid) {
            return Ok(ns.manifest.package.clone());
        }
        return Err(rt_err("argument is not a namespace environment").into());
    }
    extract_sym_or_str_arg(Some(target))
}

/// Evaluates `library(...)` and `require(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_require` - `true` for `require()`, `false` for `library()`.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Attached package list (`library`) or `invisible(TRUE/FALSE)` (`require`).
///
/// # Errors
/// Propagates `E1401`–`E1404` (or converts `E1401` to warning + `FALSE` on `logical.return`).
fn eval_library_or_require(
    vm: &mut Vm,
    is_require: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let Some(pkg_arg) = Vm::arg_by_tag_or_pos(args, "package", 0)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        if is_require {
            return Err(rt_err("argument \"package\" is missing, with no default").into());
        }
        let attached: Vec<Option<String>> = current_search_names(vm)
            .into_iter()
            .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
            .map(Some)
            .collect();
        return Ok(EvalOutput::vis(RVal::chr_vec(attached)));
    };

    let pkg = extract_sym_or_str_arg(Some(pkg_arg))?;
    let pos = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "pos", 2), env_id)?
        .unwrap_or(2)
        .max(2);
    let lib_loc = parse_optional_str_vec(Vm::arg_by_tag_or_pos(
        args,
        "lib.loc",
        if is_require { 1 } else { 3 },
    ))?;
    let logical_return =
        is_require || opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "logical.return", 5), false)?;
    let quietly = opt_bool_val(
        vm,
        Vm::arg_by_tag_or_pos(args, "quietly", if is_require { 2 } else { 7 }),
        false,
    )?;
    let warn_conflicts = opt_bool_val(
        vm,
        Vm::arg_by_tag_or_pos(args, "warn.conflicts", if is_require { 3 } else { 6 }),
        true,
    )? && !quietly;
    let exclude = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "exclude", 10))?;
    let include_only = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "include.only", 11))?;
    let attach_required =
        opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "attach.required", 12), true)?;

    let res = attach_package_to_search_path(
        vm,
        AttachPackageReq {
            pkg_name: &pkg,
            pos_1based: pos,
            lib_loc: lib_loc.as_deref(),
            include_only: include_only.as_deref(),
            exclude: exclude.as_deref(),
            warn_conflicts,
            attach_required,
            existing_policy: ExistingAttachmentPolicy::Skip,
            caller_env: env_id,
        },
    );
    match res {
        Ok(()) => {
            if logical_return {
                Ok(EvalOutput::invis(RVal::scalar_bool(true)))
            } else {
                let attached: Vec<Option<String>> = current_search_names(vm)
                    .into_iter()
                    .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
                    .map(Some)
                    .collect();
                Ok(EvalOutput::invis(RVal::chr_vec(attached)))
            }
        }
        Err(EvalFlow::Error(RookError::PackageNotFound { package })) if logical_return => {
            if !quietly {
                vm.signal_warning(&format!("there is no package called '{package}'"), env_id)?;
            }
            Ok(EvalOutput::invis(RVal::scalar_bool(false)))
        }
        Err(err) => Err(err),
    }
}

/// Checks R 4.5+ language version gating and evaluates `use(package, include.only)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[package, include.only]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `EvalOutput::invis(RVal::scalar_bool(true))`.
///
/// # Errors
/// Returns [`RookError::FeatureRequiresNewerRVersion`] below R 4.5 or propagates `E1401`–`E1403`.
fn eval_r46_use_checked(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    if !vm.lang_version.supports(RLanguageVersion::R4_5) {
        return Err(EvalFlow::Error(RookError::FeatureRequiresNewerRVersion {
            feature: "base 'use()' fine-grained package import",
            required: RLanguageVersion::R4_5,
            selected: vm.lang_version,
            span: Span::point(FileId::MIN, BytePos::ZERO),
        }));
    }
    let pkg_val = req_arg(
        args,
        "package",
        0,
        "argument \"package\" is missing, with no default",
    )?;
    if pkg_val.typeof_str() != "character" || pkg_val.r_len_u64() != 1 {
        return Err(rt_err("'package' must be a character string of length 1").into());
    }
    let pkg = extract_sym_or_str_arg(Some(pkg_val))?;
    let include_only = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "include.only", 1))?;
    attach_package_to_search_path(
        vm,
        AttachPackageReq {
            pkg_name: &pkg,
            pos_1based: 2,
            lib_loc: None,
            include_only: include_only.as_deref(),
            exclude: None,
            warn_conflicts: true,
            attach_required: false,
            existing_policy: ExistingAttachmentPolicy::Augment,
            caller_env: env_id,
        },
    )?;
    Ok(EvalOutput::invis(RVal::scalar_bool(true)))
}

/// Evaluates `attach(what, pos = 2L, name = ..., warn.conflicts = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[what, pos, name, warn.conflicts]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Newly attached `RVal::Env` (invisible).
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `what` is not a list, data.frame, environment, or `.RData` file.
fn eval_attach_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let what = req_arg(args, "what", 0, "argument \"what\" is missing")?;
    let pos = vm
        .opt_usize_arg(Vm::arg_by_tag_or_pos(args, "pos", 1), env_id)?
        .unwrap_or(2)
        .max(2);
    let label = Vm::arg_by_tag_or_pos(args, "name", 2)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "attached_env".to_owned());
    let att_eid = alloc_named_env(vm, Some(Vm::BASE_ENV), &label, false);

    match what {
        RVal::List(lb) => {
            if let Some(ref nms) = lb.attrs.names {
                for (i, el) in lb.elems.iter().enumerate() {
                    if let Some(Some(k)) = nms.get(i)
                        && !k.is_empty()
                    {
                        vm.set_var(att_eid, k.clone(), el.clone());
                    }
                }
            }
        }
        RVal::Env(src_eid) => {
            let pairs: Vec<(String, VarSlot)> = usize::try_from(*src_eid)
                .ok()
                .and_then(|i| vm.envs.get(i))
                .map_or_default(|e| {
                    e.bindings
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect()
                });
            update_env_slot(vm, att_eid, |slot| {
                for (k, v) in pairs {
                    slot.bindings.insert(k, v);
                }
            });
        }
        _ if what.typeof_str() == "character" => {
            let path = extract_sym_or_str_arg(Some(what))?;
            let _ = vm.domain_ports.io.eval_io_builtin(
                vm,
                "load",
                &[
                    (Some("file".to_owned()), RVal::scalar_str(path)),
                    (Some("envir".to_owned()), RVal::Env(att_eid)),
                ],
                env_id,
            )?;
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            return Err(rt_err(
                "'attach' only works for lists, data frames, environments, and R data files",
            )
            .into());
        }
    }

    let insert_idx = pos
        .saturating_sub(2)
        .min(vm.namespaces.search_entries.len());
    vm.namespaces.search_entries.insert(
        insert_idx,
        SearchPathEntry {
            entry_name: label.clone(),
            package_name: None,
            env_id: att_eid,
            path: label,
            included_only: None,
        },
    );
    sync_search_path_parents(vm);
    vm.base_guard_epoch.bump();
    vm.s3_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::Env(att_eid)))
}

/// Evaluates `detach(name, pos = 2L, unload = FALSE, character.only = FALSE, force = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Detached `RVal::Env` (invisible).
///
/// # Errors
/// Rejects detaching `.GlobalEnv` (`pos = 1`) or `package:base`.
fn eval_detach_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let unload = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "unload", 2), false)?;
    let name_opt = Vm::arg_by_tag_or_pos(args, "name", 0)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));

    let entry_idx = if let Some(nv) = name_opt {
        if matches!(nv.typeof_str(), "integer" | "double") {
            let mut warns = Vec::new();
            let pos = to_int_vec(nv, &mut warns)
                .unwrap_or_default()
                .first()
                .and_then(|i| i.to_finite_i32())
                .unwrap_or(0);
            validate_detachable_pos(vm, pos)?
        } else {
            let lbl = extract_sym_or_str_arg(Some(nv))?;
            if lbl == ".GlobalEnv" || lbl == "package:base" {
                return Err(
                    rt_err("detaching \"package:base\" or \".GlobalEnv\" is not allowed").into(),
                );
            }
            vm.namespaces
                .search_entries
                .iter()
                .position(|e| e.entry_name == lbl)
                .ok_or_else(|| rt_err(format!("invalid 'name' argument (\"{lbl}\")")))?
        }
    } else {
        let pos = match Vm::arg_by_tag_or_pos(args, "pos", 1) {
            None | Some(RVal::MissingArg | RVal::Null) => 2,
            Some(v) => {
                let mut warns = Vec::new();
                to_int_vec(v, &mut warns)?
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(0)
            }
        };
        validate_detachable_pos(vm, pos)?
    };

    let env_val = detach_search_entry_at(vm, entry_idx, unload)?;
    Ok(EvalOutput::invis(env_val))
}

/// Validates a 1-based `detach(pos = ...)` argument and maps it to a 0-based `search_entries` index.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pos` - 1-based `search()` position.
///
/// # Returns
/// 0-based index into `vm.namespaces.search_entries`.
///
/// # Errors
/// Rejects `pos == 1` (`.GlobalEnv`), `pos == N` (`package:base`), or out-of-bounds indices.
fn validate_detachable_pos(vm: &Vm, pos: i32) -> FlowResult<usize> {
    let total =
        i32::try_from(vm.namespaces.search_entries.len().saturating_add(2)).unwrap_or(i32::MAX);
    if pos == 1 || pos == total {
        return Err(rt_err("detaching \"package:base\" or \".GlobalEnv\" is not allowed").into());
    }
    if pos < 2 || pos >= total {
        return Err(rt_err(format!("invalid 'pos' argument ({pos})")).into());
    }
    Ok(usize::try_from(pos.saturating_sub(2)).unwrap_or(0))
}
