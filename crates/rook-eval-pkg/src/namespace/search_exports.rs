// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `library()`, `require()`, `use()`, `search()` attachments, `::` / `:::`, and NSE package calls.

pub use super::{
    check_env_mutable, environment_display_name, find_binding_env_for_super_or_inherits,
    resolve_env_or_search_arg, search_name_to_env_id, search_pos_to_env_id,
};

use super::hydrate::{run_namespace_hook, run_namespace_teardown_hook};
use super::loader::{alloc_named_env, load_namespace_by_name, sync_search_path_parents};
use super::{
    eval_namespace_builtin, extract_sym_or_str_arg, lookup_var_direct_in_env, update_env_slot,
};
use crate::std_packages::StdPackageKind;
use rook_core::NamespaceId;
use rook_error::RookError;
use rook_eval_core::core_types::SearchPathEntry;
use rook_eval_core::fast_ir::is_guarded_base_primitive;
use rook_eval_core::oop::is_s3_dotted_binding;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{VarSlot, Vm};
use std::collections::BTreeSet;

/// Behavior when `package:<pkg>` is already present on `search()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExistingAttachmentPolicy {
    /// Leave the existing attachment unchanged (`library` / `require`).
    Skip,
    /// Augment an existing partial attachment with newly requested symbols (R 4.5+ `use()`).
    Augment,
}

/// Configuration bundle passed to [`attach_package_to_search_path`].
#[derive(Clone, Copy)]
pub struct AttachPackageReq<'a> {
    /// Target package identifier.
    pub pkg_name: &'a str,
    /// Target 1-based `search()` insertion position (`>= 2`).
    pub pos_1based: usize,
    /// Optional `.libPaths()` override.
    pub lib_loc: Option<&'a [String]>,
    /// Optional whitelist of exported symbols (`E1402` if any symbol is unexported).
    pub include_only: Option<&'a [String]>,
    /// Optional blacklist of exported symbols.
    pub exclude: Option<&'a [String]>,
    /// Whether to emit masking messages when symbols shadow earlier search entries.
    pub warn_conflicts: bool,
    /// Whether `Depends` packages should also be attached recursively.
    pub attach_required: bool,
    /// Disposition when `package:<pkg>` is already attached.
    pub existing_policy: ExistingAttachmentPolicy,
    /// Active caller environment id for condition signaling.
    pub caller_env: u32,
}

/// Evaluates `pkg::member` (`is_triple = false`) and `pkg:::member` (`is_triple = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_triple` - `true` for `:::` internal access, `false` for `::` exported access.
/// * `args` - `[pkg_sym_or_str, member_sym_or_str]`.
///
/// # Returns
/// Resolved [`EvalOutput`].
///
/// # Errors
/// Propagates `E1401`–`E1403` or missing internal binding errors.
pub fn eval_namespace_access(
    vm: &mut Vm,
    is_triple: bool,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let pkg = extract_sym_or_str_arg(args.first().map(|(_, v)| v))?;
    let mem = extract_sym_or_str_arg(args.get(1).map(|(_, v)| v))?;
    if pkg == "base" {
        let val = lookup_var_direct_in_env(vm, Vm::BASE_ENV, &mem)?;
        return Ok(EvalOutput::vis(val));
    }
    let ns_id = load_namespace_by_name(vm, &pkg, None)?;
    if is_triple {
        let ns_env = vm
            .namespaces
            .get(ns_id)
            .map_or(Vm::BASE_ENV, |n| n.ns_env_id);
        let val = lookup_var_direct_in_env(vm, ns_env, &mem)?;
        Ok(EvalOutput::vis(val))
    } else {
        let val = get_exported_namespace_value(vm, ns_id, &pkg, &mem)?;
        Ok(EvalOutput::vis(val))
    }
}

/// Verifies `sym` is exported by `ns_id` (`E1402` if not) and resolves its value.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_id` - Loaded [`NamespaceId`].
/// * `pkg_name` - Package name for diagnostics.
/// * `sym` - Requested export symbol.
///
/// # Returns
/// Exported [`RVal`].
///
/// # Errors
/// Returns [`RookError::NamespaceExportMissing`] (`E1402`) when `sym` is not exported.
pub fn get_exported_namespace_value(
    vm: &mut Vm,
    ns_id: NamespaceId,
    pkg_name: &str,
    sym: &str,
) -> FlowResult<RVal> {
    let (is_exported, ns_env) = vm.namespaces.get(ns_id).map_or((false, 0), |ns| {
        let exp_ok = vm
            .namespaces
            .exports_of(ns.lifecycle.exports_id())
            .is_some_and(|s| s.contains(sym));
        (exp_ok, ns.ns_env_id)
    });
    if !is_exported {
        return Err(RookError::NamespaceExportMissing {
            package: pkg_name.to_owned(),
            symbol: sym.to_owned(),
        }
        .into());
    }
    lookup_var_direct_in_env(vm, ns_env, sym)
}

/// Returns the ordered `search()` entry names (`c(".GlobalEnv", ..., "package:base")`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Vector of search-path entry labels.
#[must_use]
pub fn current_search_names(vm: &Vm) -> Vec<String> {
    let mut out = Vec::with_capacity(vm.namespaces.search_entries.len().saturating_add(2));
    out.push(".GlobalEnv".to_owned());
    for entry in &vm.namespaces.search_entries {
        out.push(entry.entry_name.clone());
    }
    out.push("package:base".to_owned());
    out
}

/// Returns the ordered `searchpaths()` vector parallel to [`current_search_names`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Vector of filesystem/virtual paths.
#[must_use]
pub fn current_search_paths(vm: &Vm) -> Vec<String> {
    let mut out = Vec::with_capacity(vm.namespaces.search_entries.len().saturating_add(2));
    out.push(".GlobalEnv".to_owned());
    for entry in &vm.namespaces.search_entries {
        out.push(entry.path.clone());
    }
    out.push(StdPackageKind::Base.virtual_lib_dir());
    out
}

/// Attaches a loaded package namespace onto `search()` according to `req`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`AttachPackageReq`] attachment options.
///
/// # Returns
/// `Ok(())` once attached (or augmented).
///
/// # Errors
/// Propagates `E1401`–`E1403` or `.onAttach` errors.
pub fn attach_package_to_search_path(vm: &mut Vm, req: AttachPackageReq<'_>) -> FlowResult<()> {
    if req.pkg_name == "base" {
        return Ok(());
    }
    let ns_id = load_namespace_by_name(vm, req.pkg_name, req.lib_loc)?;
    let (all_exports, ns_env, lib_dir, pkg_dir, depends_pkgs) =
        vm.namespaces.get(ns_id).map_or_default(|ns| {
            let exps = vm
                .namespaces
                .exports_of(ns.lifecycle.exports_id())
                .cloned()
                .unwrap_or_default();
            let deps: Vec<String> = ns
                .manifest
                .depends
                .iter()
                .filter(|d| d.package != "R")
                .map(|d| d.package.clone())
                .collect();
            (
                exps,
                ns.ns_env_id,
                ns.lib_path.clone(),
                ns.pkg_dir.clone(),
                deps,
            )
        });

    if let Some(inc) = req.include_only {
        for sym in inc {
            if !all_exports.contains(sym) {
                return Err(RookError::NamespaceExportMissing {
                    package: req.pkg_name.to_owned(),
                    symbol: sym.clone(),
                }
                .into());
            }
        }
    }

    if req.attach_required {
        attach_required_depends(vm, &depends_pkgs, &req)?;
    }

    let selected: BTreeSet<String> = req.include_only.map_or_else(
        || {
            let mut set = all_exports;
            if let Some(exc) = req.exclude {
                for s in exc {
                    set.remove(s);
                }
            }
            set
        },
        |inc| inc.iter().cloned().collect(),
    );

    let entry_label = format!("package:{}", req.pkg_name);
    if let Some(existing_idx) = vm
        .namespaces
        .search_entries
        .iter()
        .position(|e| e.entry_name == entry_label)
    {
        if req.existing_policy == ExistingAttachmentPolicy::Augment {
            augment_existing_attachment(vm, existing_idx, ns_env, &selected, req.include_only);
        }
        return Ok(());
    }

    if req.warn_conflicts {
        emit_masking_conflict_notice(vm, req.pkg_name, &selected, req.caller_env)?;
    }

    run_namespace_hook(vm, ns_env, ".onAttach", &lib_dir, req.pkg_name)?;

    let att_eid = alloc_named_env(vm, Some(Vm::BASE_ENV), &entry_label, false);
    copy_exports_to_attached_env(vm, ns_env, att_eid, &selected);
    update_env_slot(vm, att_eid, |slot| slot.is_sealed = true);

    let insert_idx = req
        .pos_1based
        .saturating_sub(2)
        .min(vm.namespaces.search_entries.len());
    vm.namespaces.search_entries.insert(
        insert_idx,
        SearchPathEntry {
            entry_name: entry_label,
            package_name: Some(req.pkg_name.to_owned()),
            env_id: att_eid,
            path: pkg_dir,
            included_only: req.include_only.map(|_| selected),
        },
    );
    sync_search_path_parents(vm);
    Ok(())
}

/// Attaches unattached `Depends` packages prior to attaching `req.pkg_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `depends_pkgs` - Non-`R` `Depends` package names.
/// * `req` - Enclosing [`AttachPackageReq`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates dependency load or attachment errors.
fn attach_required_depends(
    vm: &mut Vm,
    depends_pkgs: &[String],
    req: &AttachPackageReq<'_>,
) -> FlowResult<()> {
    for dep_pkg in depends_pkgs {
        let already_attached = dep_pkg == "base"
            || vm
                .namespaces
                .search_entries
                .iter()
                .any(|e| e.package_name.as_deref() == Some(dep_pkg.as_str()));
        if !already_attached {
            attach_package_to_search_path(
                vm,
                AttachPackageReq {
                    pkg_name: dep_pkg,
                    pos_1based: req.pos_1based,
                    lib_loc: req.lib_loc,
                    include_only: None,
                    exclude: None,
                    warn_conflicts: req.warn_conflicts,
                    attach_required: true,
                    existing_policy: ExistingAttachmentPolicy::Skip,
                    caller_env: req.caller_env,
                },
            )?;
        }
    }
    Ok(())
}

/// Augments an already-attached `package:<pkg>` entry with additional `use()` exports.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `existing_idx` - Index in `vm.namespaces.search_entries`.
/// * `ns_env` - Backing `PkgNamespaceEnv` id.
/// * `selected` - Symbols to merge into the attached environment.
/// * `include_only` - Original `include.only` slice (`None` promotes to full attachment).
fn augment_existing_attachment(
    vm: &mut Vm,
    existing_idx: usize,
    ns_env: u32,
    selected: &BTreeSet<String>,
    include_only: Option<&[String]>,
) {
    let att_eid = vm
        .namespaces
        .search_entries
        .get(existing_idx)
        .map_or(0, |e| e.env_id);
    copy_exports_to_attached_env(vm, ns_env, att_eid, selected);
    let _ = vm
        .namespaces
        .search_entries
        .get_mut(existing_idx)
        .map(|entry| {
            if include_only.is_none() {
                entry.included_only = None;
            } else if let Some(ref mut cur_inc) = entry.included_only {
                cur_inc.extend(selected.iter().cloned());
            }
        });
}

/// Signals a diagnostic message if any symbol in `selected` is already bound on `search()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Attaching package name.
/// * `selected` - Symbols being attached.
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `Ok(())` after emitting any masking message.
///
/// # Errors
/// Propagates condition handler errors.
fn emit_masking_conflict_notice(
    vm: &mut Vm,
    pkg_name: &str,
    selected: &BTreeSet<String>,
    caller_env: u32,
) -> FlowResult<()> {
    let mut masked = Vec::new();
    for sym in selected {
        let exists_earlier = vm
            .envs
            .get(usize::try_from(Vm::GLOBAL_ENV).unwrap_or(2))
            .is_some_and(|e| e.bindings.contains_key(sym))
            || vm.namespaces.search_entries.iter().any(|e| {
                usize::try_from(e.env_id)
                    .ok()
                    .and_then(|i| vm.envs.get(i))
                    .is_some_and(|env| env.bindings.contains_key(sym))
            });
        if exists_earlier {
            masked.push(sym.clone());
        }
    }
    if !masked.is_empty() {
        vm.signal_message(
            &format!(
                "The following objects are masked by 'package:{pkg_name}': {}",
                masked.join(", ")
            ),
            caller_env,
        )?;
    }
    Ok(())
}

/// Copies `selected` bindings from `ns_env` into `att_eid`, bumping guard epochs if needed.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - Source `PkgNamespaceEnv` id.
/// * `att_eid` - Target attached `package:<pkg>` environment id.
/// * `selected` - Symbols to copy.
fn copy_exports_to_attached_env(
    vm: &mut Vm,
    ns_env: u32,
    att_eid: u32,
    selected: &BTreeSet<String>,
) {
    let mut bump_base = false;
    let mut bump_s3 = false;
    let pairs: Vec<(String, VarSlot)> = vm
        .envs
        .get(usize::try_from(ns_env).unwrap_or(usize::MAX))
        .map_or_default(|env| {
            selected
                .iter()
                .filter_map(|k| env.bindings.get(k).map(|v| (k.clone(), v.clone())))
                .collect()
        });
    update_env_slot(vm, att_eid, |att_slot| {
        for (k, vslot) in pairs {
            let is_call = matches!(
                vslot,
                VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_)) | VarSlot::Promise { .. }
            );
            if is_call && is_guarded_base_primitive(&k) {
                bump_base = true;
            }
            if is_call && is_s3_dotted_binding(&k) {
                bump_s3 = true;
            }
            att_slot.bindings.insert(k, vslot);
        }
    });
    if bump_base {
        vm.base_guard_epoch.bump();
    }
    if bump_s3 {
        vm.s3_dispatch_epoch.bump();
    }
}

/// Detaches an entry at 0-based `entry_idx` in `vm.namespaces.search_entries`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `entry_idx` - 0-based index into `vm.namespaces.search_entries`.
/// * `unload` - Whether to also unload the backing namespace.
///
/// # Returns
/// Detached `RVal::Env`.
///
/// # Errors
/// Propagates `.onDetach` or `unloadNamespace` errors.
pub(super) fn detach_search_entry_at(
    vm: &mut Vm,
    entry_idx: usize,
    unload: bool,
) -> FlowResult<RVal> {
    let pkg_opt = vm
        .namespaces
        .search_entries
        .get(entry_idx)
        .and_then(|e| e.package_name.clone());
    if let Some(ref pkg) = pkg_opt
        && let Some(ns) = vm.namespaces.get_by_name(pkg)
    {
        let ns_env = ns.ns_env_id;
        let pkg_dir = ns.pkg_dir.clone();
        run_namespace_teardown_hook(vm, ns_env, ".onDetach", &pkg_dir)?;
    }
    let removed = vm.namespaces.search_entries.remove(entry_idx);
    sync_search_path_parents(vm);
    vm.base_guard_epoch.bump();
    vm.s3_dispatch_epoch.bump();
    if let Some(ref pkg) = pkg_opt
        && unload
    {
        unload_namespace_by_name(vm, pkg)?;
    }
    Ok(RVal::Env(removed.env_id))
}

/// Unloads `pkg_name` from `NamespaceArena`, detaching `package:<pkg>` and running `.onUnload`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Package name to unload.
///
/// # Returns
/// `Ok(())` on success (no-op if `pkg_name` is not loaded; refuses `"base"`).
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if unloading `"base"` or imported by others.
pub fn unload_namespace_by_name(vm: &mut Vm, pkg_name: &str) -> FlowResult<()> {
    if pkg_name == "base" {
        return Err(rt_err("namespace 'base' cannot be unloaded").into());
    }
    let Some(&ns_id) = vm.namespaces.by_name.get(pkg_name) else {
        return Ok(());
    };
    if let Some(dep_user) = vm.namespaces.records.iter().flatten().find(|other| {
        other.manifest.package != pkg_name
            && (other.spec.imported_packages().iter().any(|p| p == pkg_name)
                || other.manifest.imports.iter().any(|d| d.package == pkg_name))
    }) {
        return Err(rt_err(format!(
            "namespace '{pkg_name}' is imported by '{}' so cannot be unloaded",
            dep_user.manifest.package
        ))
        .into());
    }
    let att_label = format!("package:{pkg_name}");
    if let Some(att_idx) = vm
        .namespaces
        .search_entries
        .iter()
        .position(|e| e.entry_name == att_label)
    {
        let _ = detach_search_entry_at(vm, att_idx, false)?;
    }
    let (ns_env, pkg_dir) = vm
        .namespaces
        .get(ns_id)
        .map_or_default(|ns| (ns.ns_env_id, ns.pkg_dir.clone()));
    run_namespace_teardown_hook(vm, ns_env, ".onUnload", &pkg_dir)?;
    vm.namespaces.by_name.remove(pkg_name);
    vm.namespaces.clear_record(ns_id);
    Ok(())
}

/// Evaluates NSE special forms `library(...)`, `require(...)`, and `detach(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - `"library"`, `"require"`, or `"detach"`.
/// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates evaluation or package/search-path errors.
pub fn eval_nse_package_call(
    vm: &mut Vm,
    op: &str,
    raw_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let mut char_only = false;
    let mut eval_args: Vec<(Option<String>, RVal)> = Vec::with_capacity(raw_args.len());

    for (tag, expr) in raw_args {
        if tag.as_deref() == Some("character.only") {
            let v = vm.eval_expr(expr, env_id)?.value;
            char_only = vm.eval_scalar_cond(&v)?;
            eval_args.push((tag.clone(), RVal::scalar_bool(char_only)));
        } else {
            eval_args.push((tag.clone(), expr.clone()));
        }
    }

    let target_tag = if op == "detach" { "name" } else { "package" };
    let mut final_args = Vec::with_capacity(eval_args.len());
    let mut first_untagged_seen = false;

    for (tag, expr) in eval_args {
        if tag.as_deref() == Some("character.only") {
            final_args.push((tag, expr));
            continue;
        }
        let is_target_arg = tag.as_ref().map_or_else(
            || {
                let first = !first_untagged_seen;
                first_untagged_seen = true;
                first
            },
            |t| t == target_tag,
        );

        if is_target_arg && !char_only {
            let coerced = coerce_nse_pkg_target(vm, op, &expr, env_id)?;
            final_args.push((Some(target_tag.to_owned()), coerced));
        } else {
            final_args.push((tag, vm.eval_expr(&expr, env_id)?.value));
        }
    }
    eval_namespace_builtin(vm, op, &final_args, env_id)
}

/// Coerces an unevaluated `package` / `name` NSE operand for `library`, `require`, or `detach`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - `"library"`, `"require"`, or `"detach"`.
/// * `expr` - Raw target operand [`RVal`].
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Evaluated or symbol-stringified [`RVal`].
///
/// # Errors
/// Propagates evaluation or malformed `package:pkg` errors.
fn coerce_nse_pkg_target(vm: &mut Vm, op: &str, expr: &RVal, env_id: u32) -> FlowResult<RVal> {
    match expr {
        RVal::Symbol(sym) => Ok(RVal::scalar_str(sym.clone())),
        RVal::Call(lc) if op == "detach" && matches!(&lc.head, RVal::Symbol(h) if h == ":") => {
            let lhs = extract_sym_or_str_arg(lc.args.first().map(|(_, v)| v))?;
            let rhs = extract_sym_or_str_arg(lc.args.get(1).map(|(_, v)| v))?;
            Ok(RVal::scalar_str(format!("{lhs}:{rhs}")))
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Ok(vm.eval_expr(expr, env_id)?.value),
    }
}
