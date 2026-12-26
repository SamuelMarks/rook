// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Namespace statement hydration, `PkgImportsEnv` population, S3 registration, and `.onLoad`.

use super::loader::{
    DiscoveredDataPayload, DiscoveredPackageSource, alloc_named_env, bind_lazy_std_datasets,
    ensure_base_namespace_env, load_namespace_by_name,
};
use super::search_exports::get_exported_namespace_value;
use super::{lookup_var_direct_in_env, update_env_slot};
use crate::pkg_manifest::{NamespaceSpec, PackageManifest, PackageVersion, RookPkgArchive};
use crate::std_packages::{DatasetKind, StdPackageKind};
use rook_core::{ExportTableId, FileId, NamespaceId};
use rook_error::RookError;
use rook_eval_core::core_types::{LoadingNamespaceInput, VIRTUAL_SYSTEM_LIB};
use rook_eval_core::lower_ast::parse_and_lower_r;
use rook_eval_core::value::{EvalFlow, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{EnvGenId, Vm};
use rook_eval_fast::bundle::{AotBundle, OptLevelTag};
use rook_rt_text::{RegexEngineMode, RegexMatchFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Prepared namespace hydration payload consumed by [`instantiate_user_namespace`].
struct PreparedUserNamespace {
    /// Target package name.
    pkg_name: String,
    /// Validated `DESCRIPTION` manifest.
    manifest: PackageManifest,
    /// Parsed `NAMESPACE` directives.
    spec: NamespaceSpec,
    /// Pre-lowered / precompiled top-level statements.
    stmts: Vec<RVal>,
    /// Optional standard package tag when hydrating a bundled standard package.
    std_opt: Option<StdPackageKind>,
    /// Discovered lazy dataset payloads.
    datasets: Vec<(String, DiscoveredDataPayload)>,
    /// Embedded `.rookpkg` package files.
    embedded_files: BTreeMap<String, Vec<u8>>,
    /// Library root directory.
    lib_dir: String,
    /// Full package directory path.
    pkg_dir: String,
    /// `.BaseNamespaceEnv` arena id.
    base_ns_env: u32,
}

/// Instantiates a [`DiscoveredPackageSource`] into `NamespaceArena`, running `.onLoad` and sealing.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Package name.
/// * `source` - Discovered package source variant.
///
/// # Returns
/// Sealed [`NamespaceId`].
///
/// # Errors
/// Propagates dependency load, cycle, missing export, or `.onLoad` errors.
pub(super) fn instantiate_discovered_namespace(
    vm: &mut Vm,
    pkg_name: &str,
    source: DiscoveredPackageSource,
) -> FlowResult<NamespaceId> {
    let base_ns_env = ensure_base_namespace_env(vm);
    if matches!(
        source,
        DiscoveredPackageSource::BundledStd(StdPackageKind::Base)
    ) {
        let exports: BTreeSet<String> = vm
            .envs
            .get(usize::try_from(Vm::BASE_ENV).unwrap_or(1))
            .map_or_default(|e| e.bindings.keys().cloned().collect());
        let ns_id = vm.namespaces.insert_loading(LoadingNamespaceInput {
            manifest: StdPackageKind::Base.manifest(),
            spec: NamespaceSpec::default(),
            exports,
            ns_env_id: base_ns_env,
            imports_env_id: base_ns_env,
            lib_path: VIRTUAL_SYSTEM_LIB.to_owned(),
            pkg_dir: StdPackageKind::Base.virtual_lib_dir(),
            lazy_data_names: BTreeSet::new(),
            embedded_files: BTreeMap::new(),
        });
        vm.namespaces.seal_namespace(ns_id);
        return Ok(ns_id);
    }

    let prepared = prepare_user_namespace_input(pkg_name, source, base_ns_env)?;
    instantiate_user_namespace(vm, prepared)
}

/// Unpacks and compiles R scripts from `source` into a [`PreparedUserNamespace`].
///
/// # Arguments
/// Intermediate unpacked fields from a [`DiscoveredPackageSource`] prior to script compilation.
struct UnpackedPackageSource {
    /// Validated `DESCRIPTION` manifest.
    manifest: PackageManifest,
    /// Parsed `NAMESPACE` directives.
    spec: NamespaceSpec,
    /// Precompiled top-level statements (non-empty for `.rookpkg`).
    stmts: Vec<RVal>,
    /// Uncompiled `(rel_path, r_source)` scripts to compile via `AotBundle::compile_source`.
    raw_scripts: Vec<(String, String)>,
    /// Optional bundled standard package tag.
    std_opt: Option<StdPackageKind>,
    /// Discovered lazy dataset payloads.
    datasets: Vec<(String, DiscoveredDataPayload)>,
    /// Embedded `.rookpkg` package files.
    embedded_files: BTreeMap<String, Vec<u8>>,
    /// Library parent directory.
    lib_dir: String,
    /// Full package directory path.
    pkg_dir: String,
}

/// Unpacks `source` into its manifest, `NAMESPACE` spec, raw R scripts, datasets, and paths.
///
/// # Arguments
/// * `source` - Non-`base` [`DiscoveredPackageSource`].
///
/// # Returns
/// [`UnpackedPackageSource`].
#[must_use]
fn unpack_discovered_source(source: DiscoveredPackageSource) -> UnpackedPackageSource {
    match source {
        DiscoveredPackageSource::BundledStd(std_kind) => {
            let mut sp = NamespaceSpec::default();
            sp.exports.extend(
                std_kind
                    .intrinsic_exports()
                    .iter()
                    .copied()
                    .map(str::to_owned),
            );
            sp.exports.extend(
                std_kind
                    .bundled_extra_exports()
                    .iter()
                    .copied()
                    .map(str::to_owned),
            );
            let r_src = std_kind.bundled_r_source();
            let raw_scripts = if r_src.is_empty() {
                Vec::new()
            } else {
                vec![("bundled.R".to_owned(), r_src.to_owned())]
            };
            UnpackedPackageSource {
                manifest: std_kind.manifest(),
                spec: sp,
                stmts: Vec::new(),
                raw_scripts,
                std_opt: Some(std_kind),
                datasets: Vec::new(),
                embedded_files: BTreeMap::new(),
                lib_dir: VIRTUAL_SYSTEM_LIB.to_owned(),
                pkg_dir: std_kind.virtual_lib_dir(),
            }
        }
        DiscoveredPackageSource::PrecompiledArchive {
            archive,
            lib_dir,
            pkg_dir,
        } => {
            let RookPkgArchive {
                manifest,
                namespace_spec,
                code_bundle,
                lazy_datasets,
                package_files,
            } = *archive;
            let datasets = lazy_datasets
                .into_iter()
                .map(|(n, b)| (n, DiscoveredDataPayload::RdsBytes(b)))
                .collect();
            UnpackedPackageSource {
                manifest,
                spec: namespace_spec,
                stmts: code_bundle.statements,
                raw_scripts: Vec::new(),
                std_opt: None,
                datasets,
                embedded_files: package_files.into_iter().collect(),
                lib_dir,
                pkg_dir,
            }
        }
        DiscoveredPackageSource::SourceDirectory {
            manifest,
            spec,
            r_scripts,
            datasets,
            lib_dir,
            pkg_dir,
        } => UnpackedPackageSource {
            manifest: *manifest,
            spec: *spec,
            stmts: Vec::new(),
            raw_scripts: r_scripts,
            std_opt: None,
            datasets,
            embedded_files: BTreeMap::new(),
            lib_dir,
            pkg_dir,
        },
    }
}

/// Compiles `source` scripts and packages a [`PreparedUserNamespace`] ready for [`instantiate_user_namespace`].
///
/// # Arguments
/// * `pkg_name` - Target package name.
/// * `source` - Non-`base` [`DiscoveredPackageSource`].
/// * `base_ns_env` - `.BaseNamespaceEnv` id.
///
/// # Returns
/// Ready [`PreparedUserNamespace`].
///
/// # Errors
/// Propagates syntax errors when compiling source package scripts.
fn prepare_user_namespace_input(
    pkg_name: &str,
    source: DiscoveredPackageSource,
    base_ns_env: u32,
) -> FlowResult<PreparedUserNamespace> {
    let mut parts = unpack_discovered_source(source);
    for (idx, (_rel, r_src)) in parts.raw_scripts.iter().enumerate() {
        let raw_fid = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
        let fid = FileId::from_raw(raw_fid).unwrap_or(FileId::MIN);
        let compiled = AotBundle::compile_source(fid, r_src, OptLevelTag::O2)?;
        parts.stmts.extend(compiled.statements);
    }
    Ok(PreparedUserNamespace {
        pkg_name: pkg_name.to_owned(),
        manifest: parts.manifest,
        spec: parts.spec,
        stmts: parts.stmts,
        std_opt: parts.std_opt,
        datasets: parts.datasets,
        embedded_files: parts.embedded_files,
        lib_dir: parts.lib_dir,
        pkg_dir: parts.pkg_dir,
        base_ns_env,
    })
}

/// Populates a default-attached startup `package:<std>` shell on `search()` once hydrated.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Standard package name.
/// * `ns_env` - Hydrated `PkgNamespaceEnv` id.
/// * `exports` - Exported symbol set.
fn sync_default_attached_std_shell(
    vm: &mut Vm,
    pkg_name: &str,
    ns_env: u32,
    exports: &BTreeSet<String>,
) {
    let Some(attached_eid) = vm
        .namespaces
        .search_entries
        .iter()
        .find(|e| e.package_name.as_deref() == Some(pkg_name) && e.included_only.is_none())
        .map(|e| e.env_id)
    else {
        return;
    };
    let ns_bindings = vm
        .envs
        .get(usize::try_from(ns_env).unwrap_or(usize::MAX))
        .map_or_default(|e| e.bindings.clone());
    update_env_slot(vm, attached_eid, |att_slot| {
        for exp in exports {
            let _ = ns_bindings
                .get(exp)
                .map(|vslot| att_slot.bindings.insert(exp.clone(), vslot.clone()));
        }
    });
}

/// Instantiates a package namespace, evaluates its code, runs `.onLoad`, and seals it.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `prep` - [`PreparedUserNamespace`] input bundle.
///
/// # Returns
/// Sealed [`NamespaceId`].
///
/// # Errors
/// Propagates version, dependency, missing export (`E1402`), or `.onLoad` errors.
fn instantiate_user_namespace(vm: &mut Vm, prep: PreparedUserNamespace) -> FlowResult<NamespaceId> {
    verify_manifest_dependencies(vm, &prep.manifest)?;
    let imports_env = alloc_named_env(
        vm,
        Some(prep.base_ns_env),
        &format!("imports:{}", prep.pkg_name),
        false,
    );
    populate_imports_env(vm, imports_env, &prep.spec)?;

    let ns_env = alloc_named_env(vm, Some(imports_env), &prep.pkg_name, false);
    let lazy_data_names = populate_initial_ns_bindings(vm, ns_env, prep.std_opt, prep.datasets)?;

    let ns_id = vm.namespaces.insert_loading(LoadingNamespaceInput {
        manifest: prep.manifest.clone(),
        spec: prep.spec.clone(),
        exports: BTreeSet::new(),
        ns_env_id: ns_env,
        imports_env_id: imports_env,
        lib_path: prep.lib_dir,
        pkg_dir: prep.pkg_dir,
        lazy_data_names,
        embedded_files: prep.embedded_files,
    });

    let finalized_exports = match eval_and_finalize_loading_ns(
        vm,
        ns_id,
        ns_env,
        &prep.stmts,
        &prep.spec,
        &prep.manifest,
    ) {
        Ok(exps) => exps,
        Err(err) => {
            vm.namespaces.by_name.remove(&prep.pkg_name);
            vm.namespaces.clear_record(ns_id);
            return Err(err);
        }
    };

    update_env_slot(vm, imports_env, |imp_slot| imp_slot.is_sealed = true);
    update_env_slot(vm, ns_env, |ns_slot| ns_slot.is_sealed = true);
    vm.namespaces.seal_namespace(ns_id);
    if prep.std_opt.is_some() {
        sync_default_attached_std_shell(vm, &prep.pkg_name, ns_env, &finalized_exports);
    }
    Ok(ns_id)
}

/// Binds standard package intrinsics and discovered dataset payloads into `ns_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - Target `PkgNamespaceEnv` id.
/// * `std_opt` - Optional [`StdPackageKind`].
/// * `datasets` - Discovered lazy dataset payloads.
///
/// # Returns
/// Set of bound lazy dataset names.
///
/// # Errors
/// Propagates RDS, CSV, or R dataset script errors.
fn populate_initial_ns_bindings(
    vm: &mut Vm,
    ns_env: u32,
    std_opt: Option<StdPackageKind>,
    datasets: Vec<(String, DiscoveredDataPayload)>,
) -> FlowResult<BTreeSet<String>> {
    let mut lazy_data_names = BTreeSet::new();
    if let Some(std_kind) = std_opt {
        for &builtin_sym in std_kind.intrinsic_exports() {
            vm.set_var(
                ns_env,
                builtin_sym.to_owned(),
                RVal::Builtin(builtin_sym.to_owned()),
            );
        }
        if std_kind == StdPackageKind::Datasets {
            bind_lazy_std_datasets(vm, ns_env);
            for &ds in DatasetKind::ALL_NAMES {
                lazy_data_names.insert(ds.to_owned());
            }
        }
    }
    for (ds_name, payload) in datasets {
        let ds_val = materialize_discovered_dataset(vm, &ds_name, payload)?;
        vm.set_var(ns_env, ds_name.clone(), ds_val);
        lazy_data_names.insert(ds_name);
    }
    Ok(lazy_data_names)
}

/// Evaluates `stmts` in `ns_env`, computes exports, registers S3 methods, and runs `.onLoad`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_id` - Loading [`NamespaceId`].
/// * `ns_env` - `PkgNamespaceEnv` arena id.
/// * `stmts` - Pre-lowered package statements.
/// * `spec` - Parsed [`NamespaceSpec`].
/// * `manifest` - Package [`PackageManifest`].
///
/// # Returns
/// Finalized export symbol set.
///
/// # Errors
/// Propagates evaluation, export validation, S3 method lookup, or `.onLoad` errors.
fn eval_and_finalize_loading_ns(
    vm: &mut Vm,
    ns_id: NamespaceId,
    ns_env: u32,
    stmts: &[RVal],
    spec: &NamespaceSpec,
    manifest: &PackageManifest,
) -> FlowResult<BTreeSet<String>> {
    for stmt in stmts {
        let bound_stmt = retarget_precompiled_stmt(vm, stmt, ns_env);
        let _ = vm.eval_expr(&bound_stmt, ns_env)?;
    }
    let (lib_dir, lazy_data_names) = vm
        .namespaces
        .get(ns_id)
        .map_or_default(|n| (n.lib_path.clone(), n.lazy_data_names.clone()));
    let exports = compute_namespace_exports(
        vm,
        &manifest.package,
        ns_env,
        spec,
        manifest,
        &lazy_data_names,
    )?;
    let exp_id = vm
        .namespaces
        .get(ns_id)
        .map_or(ExportTableId::MIN, |n| n.lifecycle.exports_id());
    vm.namespaces.set_exports(exp_id, exports.clone());
    register_namespace_s3_methods(vm, ns_env, spec)?;
    run_namespace_hook(vm, ns_env, ".onLoad", &lib_dir, &manifest.package)?;
    Ok(exports)
}

/// Rebinds pre-compiled [`RVal::Closure`] literals inside `stmt` from `.GlobalEnv` to `ns_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `stmt` - Pre-lowered statement from a `.rookpkg` bundle or source lowering.
/// * `ns_env` - Target `PkgNamespaceEnv` arena id.
///
/// # Returns
/// Statement [`RVal`] with embedded closures anchored to `ns_env`.
fn retarget_precompiled_stmt(vm: &mut Vm, stmt: &RVal, ns_env: u32) -> RVal {
    match stmt {
        RVal::Closure(cl) => {
            let mut cloned = (**cl).clone();
            cloned.id = vm.fresh_id();
            cloned.env_id = ns_env;
            let fallback_gen = EnvGenId::new(ns_env, 0);
            let ns_gen = vm.env_gen_id(ns_env).unwrap_or(fallback_gen);
            if let Some(ref mut plan_rc) = cloned.fast_plan {
                let mut plan = (**plan_rc).clone();
                plan.enclosing_env = ns_gen;
                *plan_rc = Rc::new(plan);
            }
            RVal::Closure(Rc::new(cloned))
        }
        RVal::Call(lc)
            if lc
                .args
                .iter()
                .any(|(_, a)| matches!(a, RVal::Closure(_) | RVal::Call(_))) =>
        {
            let mut new_lc = (**lc).clone();
            for (_, arg) in &mut new_lc.args {
                *arg = retarget_precompiled_stmt(vm, arg, ns_env);
            }
            RVal::Call(Rc::new(new_lc))
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => stmt.clone(),
    }
}

/// Loads and verifies version constraints on all `Depends` and `Imports` entries of `manifest`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `manifest` - Package [`PackageManifest`].
///
/// # Returns
/// `Ok(())` when all required packages and version bounds are satisfied.
///
/// # Errors
/// Propagates [`RookError::PackageNotFound`] (`E1401`), cycle (`E1403`), or version errors.
fn verify_manifest_dependencies(vm: &mut Vm, manifest: &PackageManifest) -> FlowResult<()> {
    let r_ver = PackageVersion::r_current();
    for dep in manifest.depends.iter().chain(manifest.imports.iter()) {
        if dep.package == "R" {
            if let Some((op, ref req)) = dep.constraint
                && !op.matches(&r_ver, req)
            {
                return Err(rt_err(format!(
                    "package '{}' requires R ({req}), current R version is {r_ver}",
                    manifest.package
                ))
                .into());
            }
            continue;
        }
        let dep_ns_id = load_namespace_by_name(vm, &dep.package, None)?;
        let dep_ver = vm
            .namespaces
            .get(dep_ns_id)
            .map_or_else(PackageVersion::r_current, |l| l.manifest.version.clone());
        if let Some((op, ref req)) = dep.constraint
            && !op.matches(&dep_ver, req)
        {
            return Err(rt_err(format!(
                "namespace '{}' {} is loaded, but '{}' requires ({req})",
                dep.package, dep_ver, manifest.package
            ))
            .into());
        }
    }
    Ok(())
}

/// Populates `imports_env` from `spec`'s `import(...)` and `importFrom(...)` directives.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `imports_env` - `PkgImportsEnv` arena slot.
/// * `spec` - Parsed [`NamespaceSpec`].
///
/// # Returns
/// `Ok(())` once all imported bindings are populated.
///
/// # Errors
/// Propagates missing package, cycle, or [`RookError::NamespaceExportMissing`] (`E1402`).
fn populate_imports_env(vm: &mut Vm, imports_env: u32, spec: &NamespaceSpec) -> FlowResult<()> {
    for imp in &spec.imports {
        let dep_id = load_namespace_by_name(vm, &imp.package, None)?;
        let dep_exports: Vec<String> = vm
            .namespaces
            .get(dep_id)
            .and_then(|ns| vm.namespaces.exports_of(ns.lifecycle.exports_id()))
            .map_or_default(|s| {
                s.iter()
                    .filter(|sym| !imp.except.contains(sym))
                    .cloned()
                    .collect()
            });
        for sym in dep_exports {
            let val = get_exported_namespace_value(vm, dep_id, &imp.package, &sym)?;
            vm.set_var(imports_env, sym, val);
        }
    }
    for (pkg, items) in &spec.import_from {
        let dep_id = load_namespace_by_name(vm, pkg, None)?;
        for item in items {
            let val = get_exported_namespace_value(vm, dep_id, pkg, &item.exported_name)?;
            vm.set_var(imports_env, item.local_name.clone(), val);
        }
    }
    Ok(())
}

/// Materializes a [`DiscoveredDataPayload`] into an [`RVal`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ds_name` - Dataset object name.
/// * `payload` - Discovered `.rds`, `.csv`, or `.R` dataset payload.
///
/// # Returns
/// Materialized dataset [`RVal`].
///
/// # Errors
/// Propagates RDS, CSV, or R script evaluation errors.
fn materialize_discovered_dataset(
    vm: &mut Vm,
    ds_name: &str,
    payload: DiscoveredDataPayload,
) -> FlowResult<RVal> {
    match payload {
        DiscoveredDataPayload::RdsBytes(bytes) => vm
            .domain_ports
            .io
            .eval_io_builtin(
                vm,
                "unserialize",
                &[(None, RVal::raw_vec(bytes))],
                Vm::GLOBAL_ENV,
            )
            .map(|out| out.value),
        DiscoveredDataPayload::CsvPath(path) => vm
            .domain_ports
            .io
            .eval_io_builtin(
                vm,
                "read.csv",
                &[(None, RVal::scalar_str(path))],
                Vm::GLOBAL_ENV,
            )
            .map(|out| out.value),
        DiscoveredDataPayload::RScript(src) => {
            let tmp_env = vm.alloc_env(Some(Vm::BASE_ENV));
            parse_and_lower_r(FileId::MIN, &src)
                .map_err(EvalFlow::from)
                .and_then(|stmts| {
                    let mut last_val = RVal::Null;
                    for stmt in &stmts {
                        last_val = vm.eval_expr(stmt, tmp_env)?.value;
                    }
                    Ok(lookup_var_direct_in_env(vm, tmp_env, ds_name).unwrap_or(last_val))
                })
        }
    }
}

/// Computes and validates the final exported symbol set for a loaded package namespace.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Package name for error messages.
/// * `ns_env` - Populated `PkgNamespaceEnv` id.
/// * `spec` - Parsed [`NamespaceSpec`].
/// * `manifest` - Package [`PackageManifest`].
/// * `lazy_data_names` - Dataset names bound in `ns_env`.
///
/// # Returns
/// Validated `BTreeSet<String>` of exported symbols.
///
/// # Errors
/// Returns [`RookError::NamespaceExportMissing`] (`E1402`) or regex compile errors.
fn compute_namespace_exports(
    vm: &mut Vm,
    pkg_name: &str,
    ns_env: u32,
    spec: &NamespaceSpec,
    manifest: &PackageManifest,
    lazy_data_names: &BTreeSet<String>,
) -> FlowResult<BTreeSet<String>> {
    let defined_keys: Vec<String> = vm
        .envs
        .get(usize::try_from(ns_env).unwrap_or(usize::MAX))
        .map_or_default(|e| e.bindings.keys().cloned().collect());
    let mut exports = BTreeSet::new();

    for exp in &spec.exports {
        if !defined_keys.contains(exp) {
            return Err(RookError::NamespaceExportMissing {
                package: pkg_name.to_owned(),
                symbol: exp.clone(),
            }
            .into());
        }
        exports.insert(exp.clone());
    }

    let flags = RegexMatchFlags::new(false, false, false);
    for pat in &spec.export_patterns {
        let compiled = vm
            .regex_cache
            .get_or_compile(pat, RegexEngineMode::PosixExtended, flags)?;
        for key in &defined_keys {
            if !matches!(
                key.as_str(),
                ".onLoad" | ".onAttach" | ".onUnload" | ".onDetach"
            ) && compiled.is_match(key)
            {
                exports.insert(key.clone());
            }
        }
    }
    if manifest.lazy_data {
        exports.extend(lazy_data_names.iter().cloned());
    }
    Ok(exports)
}

/// Registers `S3method(generic, class, [method])` directives from `spec` into `vm.s3_registry`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - `PkgNamespaceEnv` id containing the method definitions.
/// * `spec` - Parsed [`NamespaceSpec`].
///
/// # Returns
/// `Ok(())` when all declared S3 methods resolve to callables.
///
/// # Errors
/// Returns [`EvalFlow::Error`] if a declared `S3method` implementation is missing.
fn register_namespace_s3_methods(vm: &mut Vm, ns_env: u32, spec: &NamespaceSpec) -> FlowResult<()> {
    if spec.s3_methods.is_empty() {
        return Ok(());
    }
    for dir in &spec.s3_methods {
        let fn_sym = dir
            .explicit_method
            .clone()
            .unwrap_or_else(|| format!("{}.{}", dir.generic, dir.class));
        let mfn = lookup_var_direct_in_env(vm, ns_env, &fn_sym)?;
        vm.s3_registry
            .insert((dir.generic.clone(), dir.class.clone()), mfn);
    }
    vm.s3_dispatch_epoch.bump();
    Ok(())
}

/// Invokes `.onLoad(libname, pkgname)` or `.onAttach(libname, pkgname)` if bound in `ns_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - `PkgNamespaceEnv` id.
/// * `hook_name` - `".onLoad"` or `".onAttach"`.
/// * `lib_dir` - Library path string.
/// * `pkg_name` - Package name string.
///
/// # Returns
/// `Ok(())` after hook execution (or no-op if hook is absent).
///
/// # Errors
/// Propagates errors signaled inside the hook function.
pub(super) fn run_namespace_hook(
    vm: &mut Vm,
    ns_env: u32,
    hook_name: &str,
    lib_dir: &str,
    pkg_name: &str,
) -> FlowResult<()> {
    run_namespace_hook_args(
        vm,
        ns_env,
        hook_name,
        vec![
            (None, RVal::scalar_str(lib_dir)),
            (None, RVal::scalar_str(pkg_name)),
        ],
    )
}

/// Invokes `.onDetach(libpath)` or `.onUnload(libpath)` if bound in `ns_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - `PkgNamespaceEnv` id.
/// * `hook_name` - `".onDetach"` or `".onUnload"`.
/// * `pkg_dir` - Full package installation directory path.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates hook errors.
pub(super) fn run_namespace_teardown_hook(
    vm: &mut Vm,
    ns_env: u32,
    hook_name: &str,
    pkg_dir: &str,
) -> FlowResult<()> {
    run_namespace_hook_args(
        vm,
        ns_env,
        hook_name,
        vec![(None, RVal::scalar_str(pkg_dir))],
    )
}

/// Invokes `hook_name` in `ns_env` with `hook_args` when bound to a callable.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ns_env` - `PkgNamespaceEnv` id.
/// * `hook_name` - Lifecycle hook symbol.
/// * `hook_args` - Evaluated positional arguments.
///
/// # Returns
/// `Ok(())` on completion or when absent.
///
/// # Errors
/// Propagates callable errors.
fn run_namespace_hook_args(
    vm: &mut Vm,
    ns_env: u32,
    hook_name: &str,
    hook_args: Vec<(Option<String>, RVal)>,
) -> FlowResult<()> {
    let Ok(hook_fn) = lookup_var_direct_in_env(vm, ns_env, hook_name) else {
        return Ok(());
    };
    if matches!(hook_fn, RVal::Closure(_) | RVal::Builtin(_)) {
        let _ = vm.invoke_evaluated_callable(hook_fn, hook_args, ns_env)?;
    }
    Ok(())
}
