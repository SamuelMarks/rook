// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `NamespaceArena`, dual lexical/attached search-path graph, `library()`, and `use()`.
//!
//! Implements R 4.6's dual environment architecture:
//! 1. **Lexical Namespace Graph**: `PkgNamespaceEnv(pkg) -> PkgImportsEnv(pkg) -> BaseNamespaceEnv -> .GlobalEnv`.
//! 2. **Dynamic Attached Search Path (`search()`)**: `.GlobalEnv -> package:<pkg_k> -> ... -> package:base -> emptyenv()`.

/// Namespace statement hydration, `PkgImportsEnv` population, S3 registration, and `.onLoad`.
///
pub mod hydrate;
/// `loadNamespace`, `library`, `require`, `use`, `attach`, and `detach` builtin handlers.
///
pub mod lifecycle_builtins;
/// Package source discovery, `.libPaths()`, `.rookpkg` loading, and startup `search()` shells.
///
pub mod loader;
/// `package_version`, `packageDescription`, `system.file`, `stopifnot`, and environment helpers.
///
pub mod pkg_versions;
/// `library()`, `require()`, `use()`, `attach()`, `detach()`, `search()`, and `::` / `:::`.
///
pub mod search_exports;

pub use loader::{
    DiscoveredDataPayload, DiscoveredPackageSource, alloc_named_env, ensure_attached_std_hydrated,
    ensure_base_namespace_env, init_default_namespaces, load_namespace_by_name, locate_package_dir,
    sync_search_path_parents,
};
pub use pkg_versions::build_numeric_version_rval;
pub use rook_eval_core::core_types::{
    LoadedNamespace, LoadingNamespaceInput, NamespaceArena, NamespaceLifecycle, SearchPathEntry,
    VIRTUAL_SYSTEM_LIB,
};
pub use search_exports::{
    AttachPackageReq, ExistingAttachmentPolicy, attach_package_to_search_path,
    current_search_names, current_search_paths, eval_namespace_access, eval_nse_package_call,
    get_exported_namespace_value, unload_namespace_by_name,
};

use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{to_chr_vec, to_int_vec};
use rook_eval_core::value::{FlowResult, RVal, rt_err};
use rook_eval_core::vm::{EnvSlot, Vm};

/// Built-in package, namespace, search-path, and environment introspection callables.
pub const NAMESPACE_BUILTIN_NAMES: &[&str] = &[
    "loadNamespace",
    "unloadNamespace",
    "isNamespaceLoaded",
    "loadedNamespaces",
    "asNamespace",
    "getNamespace",
    "isNamespace",
    "getNamespaceName",
    "getNamespaceVersion",
    "getNamespaceExports",
    "getNamespaceImports",
    "getExportedValue",
    "attachNamespace",
    "library",
    "require",
    "requireNamespace",
    "use",
    "attach",
    "detach",
    "search",
    "searchpaths",
    ".libPaths",
    "find.package",
    "path.package",
    "system.file",
    "packageVersion",
    "packageDescription",
    "package_version",
    "numeric_version",
    "as.character.numeric_version",
    "print.numeric_version",
    "Ops.numeric_version",
    "[[.numeric_version",
    "print.packageDescription",
    "data",
    "assign",
    "environmentName",
    "parent.env",
    "parent.env<-",
    "list2env",
    "as.list.environment",
    "stopifnot",
    ".rook_load_dataset",
    ".rook_cmrg_step",
];

/// Returns `true` when `name` is handled by [`eval_namespace_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` belongs to [`NAMESPACE_BUILTIN_NAMES`].
#[must_use]
pub fn is_namespace_builtin(name: &str) -> bool {
    NAMESPACE_BUILTIN_NAMES.contains(&name)
}

/// Dispatches all package, namespace, search-path, and environment introspection builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name from [`NAMESPACE_BUILTIN_NAMES`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1401`–`E1404` and runtime argument validation errors.
pub fn eval_namespace_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    if let Some(res) =
        lifecycle_builtins::eval_ns_search_or_lifecycle_builtin(vm, name, args, env_id)
    {
        return res;
    }
    pkg_versions::eval_ns_pkg_or_env_builtin(vm, name, args, env_id)
}

/// Verifies that `env_id` is not sealed (`E1404` [`RookError::NamespaceSealedMutation`]).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Target environment id.
/// * `sym_hint` - Symbol name being mutated or removed.
///
/// # Returns
/// `Ok(())` when mutable.
///
/// # Errors
/// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if `env_id` is sealed.
pub fn check_env_mutable(vm: &Vm, env_id: u32, sym_hint: &str) -> RookResult<()> {
    let is_sealed = usize::try_from(env_id)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .is_some_and(|e| e.is_sealed);
    if is_sealed {
        let env_lbl = environment_display_name(vm, env_id);
        let target = format!("{env_lbl}:{sym_hint}");
        return Err(RookError::NamespaceSealedMutation { target });
    }
    Ok(())
}

/// Returns the R `environmentName(env)` string for `env_id`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Inspected environment id.
///
/// # Returns
/// Canonical environment name (`""` for anonymous `new.env()` frames).
#[must_use]
pub fn environment_display_name(vm: &Vm, env_id: u32) -> String {
    usize::try_from(env_id)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .and_then(|e| e.label.clone())
        .unwrap_or_default()
}

/// Resolves an environment specifier (`RVal::Env`, 1-based `search()` pos, or `"package:<name>"`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `spec` - Environment, integer index, or character search-path label.
///
/// # Returns
/// Resolved `env_id`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on out-of-range index or unknown name.
pub fn resolve_env_or_search_arg(vm: &Vm, spec: &RVal) -> FlowResult<u32> {
    if let RVal::Env(eid) = spec {
        return Ok(*eid);
    }
    if matches!(spec.typeof_str(), "integer" | "double") {
        let mut warns = Vec::new();
        let pos = to_int_vec(spec, &mut warns)
            .unwrap_or_default()
            .first()
            .and_then(|i| i.to_finite_i32())
            .unwrap_or(0);
        return search_pos_to_env_id(vm, pos);
    }
    if spec.typeof_str() == "character" {
        let name = to_chr_vec(spec)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        return search_name_to_env_id(vm, &name);
    }
    Err(rt_err("invalid environment argument").into())
}

/// Maps a 1-based `search()` position (`1 == .GlobalEnv`, `N == package:base`) to its `env_id`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pos_1based` - 1-based index into `search()`.
///
/// # Returns
/// Matching `env_id`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `pos_1based` is outside `1..=N`.
pub fn search_pos_to_env_id(vm: &Vm, pos_1based: i32) -> FlowResult<u32> {
    if pos_1based == 1 {
        return Ok(Vm::GLOBAL_ENV);
    }
    let total =
        i32::try_from(vm.namespaces.search_entries.len().saturating_add(2)).unwrap_or(i32::MAX);
    if pos_1based < 1 || pos_1based > total {
        return Err(rt_err(format!("invalid 'pos' argument ({pos_1based})")).into());
    }
    if pos_1based == total {
        return Ok(Vm::BASE_ENV);
    }
    let idx = usize::try_from(pos_1based.saturating_sub(2)).unwrap_or(0);
    Ok(vm
        .namespaces
        .search_entries
        .get(idx)
        .map_or(Vm::BASE_ENV, |e| e.env_id))
}

/// Maps a `search()` entry name (`".GlobalEnv"`, `"package:stats"`, `"package:base"`) to `env_id`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Search-path entry name.
///
/// # Returns
/// Matching `env_id`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `name` is not on `search()`.
pub fn search_name_to_env_id(vm: &Vm, name: &str) -> FlowResult<u32> {
    if name == ".GlobalEnv" || name == "R_GlobalEnv" {
        return Ok(Vm::GLOBAL_ENV);
    }
    if name == "package:base" || name == "base" {
        return Ok(Vm::BASE_ENV);
    }
    if let Some(entry) = vm
        .namespaces
        .search_entries
        .iter()
        .find(|e| e.entry_name == name)
    {
        return Ok(entry.env_id);
    }
    Err(rt_err(format!("no item called \"{name}\" on the search list")).into())
}

/// Walks lexical parents from `start_env` for `<<-` or `assign(..., inherits = TRUE)`.
///
/// Stops before sealed `search()` `package:*` environments and falls back to `.GlobalEnv`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `start_env` - Starting environment id.
/// * `name` - Target binding name.
///
/// # Returns
/// Destination environment id.
#[must_use]
pub fn find_binding_env_for_super_or_inherits(vm: &Vm, start_env: u32, name: &str) -> u32 {
    let mut cur = Some(start_env);
    while let Some(eid) = cur {
        if eid == Vm::BASE_ENV || eid == Vm::EMPTY_ENV || Some(eid) == vm.namespaces.base_ns_env_id
        {
            break;
        }
        let is_sealed_search_pkg = vm.namespaces.is_attached_search_env(eid)
            && usize::try_from(eid)
                .ok()
                .and_then(|i| vm.envs.get(i))
                .is_some_and(|e| e.is_sealed);
        if is_sealed_search_pkg {
            break;
        }
        let Some(env) = usize::try_from(eid).ok().and_then(|i| vm.envs.get(i)) else {
            break;
        };
        if env.bindings.contains_key(name) {
            return eid;
        }
        cur = env.parent;
    }
    Vm::GLOBAL_ENV
}

/// Mutates a live [`EnvSlot`] at `eid` in place.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `eid` - Target arena environment id.
/// * `f` - Mutation callback.
pub(super) fn update_env_slot(vm: &mut Vm, eid: u32, f: impl FnOnce(&mut EnvSlot)) {
    let _ = usize::try_from(eid)
        .ok()
        .and_then(|i| vm.envs.get_mut(i))
        .map(f);
}

/// Evaluates an optional scalar logical flag argument, returning `default` when omitted.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `val` - Optional argument [`RVal`].
/// * `default` - Default boolean value when omitted.
///
/// # Returns
/// Coerced boolean flag.
///
/// # Errors
/// Propagates logical coercion or `NA` condition errors.
pub(super) fn opt_bool_val(vm: &Vm, val: Option<&RVal>, default: bool) -> FlowResult<bool> {
    match val {
        None | Some(RVal::MissingArg) => Ok(default),
        Some(v) => vm.eval_scalar_cond(v),
    }
}

/// Extracts a required argument by tag or 0-based position, raising `msg` if missing.
///
/// # Arguments
/// * `args` - Evaluated `(tag, RVal)` argument slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional fallback index.
/// * `msg` - Diagnostic message when absent.
///
/// # Returns
/// Borrowed argument [`RVal`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when the argument is omitted.
pub(super) fn req_arg<'a>(
    args: &'a [(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    msg: &str,
) -> FlowResult<&'a RVal> {
    Vm::arg_by_tag_or_pos(args, tag, pos).ok_or_else(|| rt_err(msg).into())
}

/// Resolves `sym` strictly inside `target_env` without walking parent environments.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `target_env` - Target environment id.
/// * `sym` - Symbol name.
///
/// # Returns
/// Forced [`RVal`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `sym` is not bound in `target_env`.
pub(super) fn lookup_var_direct_in_env(
    vm: &mut Vm,
    target_env: u32,
    sym: &str,
) -> FlowResult<RVal> {
    let has_direct = usize::try_from(target_env)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .is_some_and(|e| e.bindings.contains_key(sym));
    if !has_direct {
        return Err(rt_err(format!("object '{sym}' not found")).into());
    }
    vm.lookup_var(target_env, sym, false)
}

/// Extracts a single non-empty symbol or character string from an argument [`RVal`].
///
/// # Arguments
/// * `arg` - Optional argument reference.
///
/// # Returns
/// Extracted string.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `arg` is missing, `NA`, or empty.
pub(super) fn extract_sym_or_str_arg(arg: Option<&RVal>) -> FlowResult<String> {
    match arg {
        Some(RVal::Symbol(s)) => Ok(s.clone()),
        Some(v) => to_chr_vec(v)?
            .first()
            .cloned()
            .flatten()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("invalid empty or NA package/symbol name").into()),
        None => Err(rt_err("missing package or symbol argument").into()),
    }
}

/// Parses an optional character vector argument (`NULL` / `MissingArg` -> `Ok(None)`).
///
/// # Arguments
/// * `arg` - Optional argument [`RVal`].
///
/// # Returns
/// `Ok(Some(Vec<String>))` when non-null, `Ok(None)` when `NULL` or omitted.
///
/// # Errors
/// Propagates character coercion errors.
pub(super) fn parse_optional_str_vec(arg: Option<&RVal>) -> FlowResult<Option<Vec<String>>> {
    match arg {
        None | Some(RVal::Null | RVal::MissingArg) => Ok(None),
        Some(v) => Ok(Some(to_chr_vec(v)?.into_iter().flatten().collect())),
    }
}
