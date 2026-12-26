// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Package source discovery, `.libPaths()`, `.rookpkg` loading, and startup `search()` shells.

use super::hydrate::instantiate_discovered_namespace;
use super::update_env_slot;
use crate::pkg_manifest::{NamespaceSpec, PackageManifest, RookPkgArchive};
use crate::std_packages::{DatasetKind, StdPackageKind};
use rook_core::NamespaceId;
use rook_error::RookError;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::core_types::{SearchPathEntry, VIRTUAL_SYSTEM_LIB};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{VarSlot, Vm};

/// Discovered package payload ready to load into `NamespaceArena`.
#[derive(Debug, Clone)]
pub enum DiscoveredPackageSource {
    /// Built-in core R 4.6 virtual standard package.
    BundledStd(
        /// Standard package enum discriminant.
        StdPackageKind,
    ),
    /// Pre-compiled `.rookpkg` (`ROOKPKG\x01`) archive loaded from `VfsPort`.
    PrecompiledArchive {
        /// Decoded archive.
        archive: Box<RookPkgArchive>,
        /// Library root directory.
        lib_dir: String,
        /// Full package directory path.
        pkg_dir: String,
    },
    /// Uncompiled source package directory (`DESCRIPTION` + `NAMESPACE` + `R/*.R`) in `VfsPort`.
    SourceDirectory {
        /// Parsed `DESCRIPTION`.
        manifest: Box<PackageManifest>,
        /// Parsed `NAMESPACE`.
        spec: Box<NamespaceSpec>,
        /// Collate-ordered `(rel_path, utf8_source)` scripts.
        r_scripts: Vec<(String, String)>,
        /// Discovered `(dataset_name, DiscoveredDataPayload)` datasets under `data/`.
        datasets: Vec<(String, DiscoveredDataPayload)>,
        /// Library root directory.
        lib_dir: String,
        /// Full package directory path.
        pkg_dir: String,
    },
}

/// Lazy dataset payload discovered inside `<pkg>/data/`.
#[derive(Debug, Clone)]
pub enum DiscoveredDataPayload {
    /// `.rds` serialized R value.
    RdsBytes(
        /// Raw `.rds` file bytes.
        Vec<u8>,
    ),
    /// `.csv` delimited table.
    CsvPath(
        /// Resolved VFS path to `.csv`.
        String,
    ),
    /// `.R` script defining dataset object(s).
    RScript(
        /// UTF-8 R source text.
        String,
    ),
}

/// Initializes the default R 4.6 attached `search()` graph and lazy `datasets::` bindings.
///
/// # Arguments
/// * `vm` - Target [`Vm`].
pub fn init_default_namespaces(vm: &mut Vm) {
    let mut entries = Vec::with_capacity(7);
    for std_pkg in StdPackageKind::DEFAULT_ATTACHED {
        let pkg_name = std_pkg.as_str();
        let entry_name = format!("package:{pkg_name}");
        let eid = alloc_named_env(vm, Some(Vm::BASE_ENV), &entry_name, false);
        if std_pkg == StdPackageKind::Datasets {
            bind_lazy_std_datasets(vm, eid);
        }
        update_env_slot(vm, eid, |slot| slot.is_sealed = true);
        entries.push(SearchPathEntry {
            entry_name,
            package_name: Some(pkg_name.to_owned()),
            env_id: eid,
            path: std_pkg.virtual_lib_dir(),
            included_only: None,
        });
    }
    let autoloads_eid = alloc_named_env(vm, Some(Vm::BASE_ENV), "Autoloads", true);
    entries.push(SearchPathEntry {
        entry_name: "Autoloads".to_owned(),
        package_name: None,
        env_id: autoloads_eid,
        path: "Autoloads".to_owned(),
        included_only: None,
    });
    vm.namespaces.search_entries = entries;
    sync_search_path_parents(vm);
}

/// Allocates a new `EnvSlot` carrying an explicit `label` and `is_sealed` flag.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `parent` - Enclosing parent environment id.
/// * `label` - Canonical `environmentName()` string.
/// * `is_sealed` - Whether user mutations are immediately blocked.
///
/// # Returns
/// Allocated environment id.
pub fn alloc_named_env(vm: &mut Vm, parent: Option<u32>, label: &str, is_sealed: bool) -> u32 {
    let eid = vm.alloc_env(parent);
    let owned_lbl = label.to_owned();
    update_env_slot(vm, eid, |slot| {
        slot.label = Some(owned_lbl);
        slot.is_sealed = is_sealed;
    });
    eid
}

/// Binds lazy `VarSlot::Promise` thunks for all 8 clean-room `datasets::` objects into `target_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `target_env` - Target `package:datasets` or `namespace:datasets` environment id.
pub(super) fn bind_lazy_std_datasets(vm: &mut Vm, target_env: u32) {
    for &ds_name in DatasetKind::ALL_NAMES {
        let call_expr = RVal::make_call(
            RVal::Symbol(".rook_load_dataset".to_owned()),
            vec![(None, RVal::scalar_str(ds_name))],
        );
        let pid = vm.alloc_promise(call_expr, Vm::BASE_ENV);
        update_env_slot(vm, target_env, |slot| {
            slot.bindings.insert(
                ds_name.to_owned(),
                VarSlot::Promise {
                    pid,
                    is_default: false,
                },
            );
        });
    }
}

/// Re-links `.GlobalEnv -> search_entries[0] -> ... -> BASE_ENV -> EMPTY_ENV`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
pub fn sync_search_path_parents(vm: &mut Vm) {
    let chain_ids: Vec<u32> = vm
        .namespaces
        .search_entries
        .iter()
        .map(|e| e.env_id)
        .collect();
    let mut prev_id = Vm::GLOBAL_ENV;
    for next_id in chain_ids {
        update_env_slot(vm, prev_id, |slot| slot.parent = Some(next_id));
        prev_id = next_id;
    }
    update_env_slot(vm, prev_id, |slot| slot.parent = Some(Vm::BASE_ENV));
    update_env_slot(vm, Vm::BASE_ENV, |base_slot| {
        base_slot.parent = Some(Vm::EMPTY_ENV);
    });
}

/// Lazily materializes `.BaseNamespaceEnv` (`parent = Some(Vm::GLOBAL_ENV)`, `is_sealed = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Arena `env_id` of `.BaseNamespaceEnv`.
pub fn ensure_base_namespace_env(vm: &mut Vm) -> u32 {
    if let Some(existing) = vm.namespaces.base_ns_env_id {
        return existing;
    }
    let base_bindings = vm
        .envs
        .get(usize::try_from(Vm::BASE_ENV).unwrap_or(1))
        .map_or_default(|e| e.bindings.clone());
    let eid = alloc_named_env(vm, Some(Vm::GLOBAL_ENV), "base", true);
    update_env_slot(vm, eid, |slot| slot.bindings = base_bindings);
    vm.namespaces.base_ns_env_id = Some(eid);
    eid
}

/// Hydrates a default-attached standard package shell if `env_id` belongs to an unhydrated entry.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Target environment id about to be inspected.
pub fn ensure_attached_std_hydrated(vm: &mut Vm, env_id: u32) {
    let pkg_opt = vm
        .namespaces
        .search_entries
        .iter()
        .find(|e| e.env_id == env_id)
        .and_then(|e| e.package_name.clone());
    if let Some(pkg) = pkg_opt
        && !vm.namespaces.by_name.contains_key(&pkg)
    {
        let _ = load_namespace_by_name(vm, &pkg, None);
    }
}

/// Loads (or returns if already loaded) `pkg_name`, detecting cycles (`E1403`) and sealing!
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Target package name.
/// * `lib_loc` - Optional explicit library search directories (`None` uses `.libPaths()`).
///
/// # Returns
/// Active [`NamespaceId`].
///
/// # Errors
/// Returns [`RookError::PackageNotFound`] (`E1401`), [`RookError::NamespaceExportMissing`] (`E1402`),
/// [`RookError::NamespaceCycleDetected`] (`E1403`), or `.onLoad` runtime errors.
pub fn load_namespace_by_name(
    vm: &mut Vm,
    pkg_name: &str,
    lib_loc: Option<&[String]>,
) -> FlowResult<NamespaceId> {
    if let Some(&existing_id) = vm.namespaces.by_name.get(pkg_name) {
        return Ok(existing_id);
    }
    if let Some(cycle_pos) = vm
        .namespaces
        .loading_stack
        .iter()
        .position(|p| p == pkg_name)
    {
        let mut chain: Vec<String> = vm
            .namespaces
            .loading_stack
            .get(cycle_pos..)
            .unwrap_or_default()
            .to_vec();
        chain.push(pkg_name.to_owned());
        return Err(RookError::NamespaceCycleDetected {
            cycle_path: chain.join(" -> "),
        }
        .into());
    }

    let search_libs: Vec<String> =
        lib_loc.map_or_else(|| vm.namespaces.lib_paths.clone(), <[String]>::to_vec);
    let discovered = discover_package_source(vm, pkg_name, &search_libs)?;

    vm.namespaces.loading_stack.push(pkg_name.to_owned());
    let load_res = instantiate_discovered_namespace(vm, pkg_name, discovered);
    let _ = vm.namespaces.loading_stack.pop();
    load_res
}

/// Searches `search_libs` via `VfsPort` and bundled [`StdPackageKind`]s for `pkg_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Package identifier.
/// * `search_libs` - Ordered library root paths.
///
/// # Returns
/// [`DiscoveredPackageSource`].
///
/// # Errors
/// Returns [`RookError::PackageNotFound`] (`E1401`) if not found, or manifest/archive parse errors.
pub(super) fn discover_package_source(
    vm: &Vm,
    pkg_name: &str,
    search_libs: &[String],
) -> FlowResult<DiscoveredPackageSource> {
    for lib in search_libs {
        let pkg_dir = format!("{lib}/{pkg_name}");
        for archive_path in [
            format!("{lib}/{pkg_name}.rookpkg"),
            format!("{pkg_dir}/R/{pkg_name}.rookpkg"),
        ] {
            if vm
                .io_host
                .vfs
                .metadata(&archive_path)
                .is_some_and(|m| !m.is_dir)
            {
                let archive = vm
                    .io_host
                    .vfs
                    .read_file(&archive_path)
                    .and_then(|bytes| RookPkgArchive::decode(&bytes))?;
                return Ok(DiscoveredPackageSource::PrecompiledArchive {
                    archive: Box::new(archive),
                    lib_dir: lib.clone(),
                    pkg_dir,
                });
            }
        }
        let desc_path = format!("{pkg_dir}/DESCRIPTION");
        if vm
            .io_host
            .vfs
            .metadata(&desc_path)
            .is_some_and(|m| !m.is_dir)
        {
            return discover_vfs_source_dir(vm, pkg_name, lib, &pkg_dir, &desc_path);
        }
        if lib == VIRTUAL_SYSTEM_LIB
            && let Some(std_kind) = StdPackageKind::from_name(pkg_name)
        {
            return Ok(DiscoveredPackageSource::BundledStd(std_kind));
        }
    }
    Err(RookError::PackageNotFound {
        package: pkg_name.to_owned(),
    }
    .into())
}

/// Reads a source package directory (`DESCRIPTION`, `NAMESPACE`, `R/*.R`, `data/*`) from `VfsPort`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_name` - Expected package name.
/// * `lib` - Library root directory.
/// * `pkg_dir` - Package directory path.
/// * `desc_path` - Path to `DESCRIPTION`.
///
/// # Returns
/// [`DiscoveredPackageSource::SourceDirectory`].
///
/// # Errors
/// Propagates DCF, `NAMESPACE`, missing `Collate` file, or I/O errors.
fn discover_vfs_source_dir(
    vm: &Vm,
    pkg_name: &str,
    lib: &str,
    pkg_dir: &str,
    desc_path: &str,
) -> FlowResult<DiscoveredPackageSource> {
    let manifest = vm
        .io_host
        .vfs
        .read_file(desc_path)
        .and_then(|b| PackageManifest::parse_description_dcf(&String::from_utf8_lossy(&b)))?;
    if manifest.package != pkg_name {
        return Err(rt_err(format!(
            "DESCRIPTION package name '{}' does not match directory '{pkg_name}'",
            manifest.package
        ))
        .into());
    }
    let ns_path = format!("{pkg_dir}/NAMESPACE");
    let spec = if vm.io_host.vfs.metadata(&ns_path).is_some_and(|m| !m.is_dir) {
        vm.io_host
            .vfs
            .read_file(&ns_path)
            .and_then(|b| NamespaceSpec::parse_namespace_source(&String::from_utf8_lossy(&b)))?
    } else {
        NamespaceSpec::default_export_non_dot()
    };

    let r_scripts = read_package_r_scripts(vm, pkg_dir, &manifest.collate)?;
    let datasets = read_package_data_dir(vm, pkg_dir);

    Ok(DiscoveredPackageSource::SourceDirectory {
        manifest: Box::new(manifest),
        spec: Box::new(spec),
        r_scripts,
        datasets,
        lib_dir: lib.to_owned(),
        pkg_dir: pkg_dir.to_owned(),
    })
}

/// Reads Collate-ordered (or alphabetical) `R/*.R` files from `pkg_dir` via `VfsPort`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_dir` - Package root directory.
/// * `collate` - Optional `Collate` filename list from `DESCRIPTION`.
///
/// # Returns
/// Ordered `(relative_name, utf8_source)` script pairs.
///
/// # Errors
/// Propagates VFS file read errors.
fn read_package_r_scripts(
    vm: &Vm,
    pkg_dir: &str,
    collate: &[String],
) -> FlowResult<Vec<(String, String)>> {
    let r_dir = format!("{pkg_dir}/R");
    let mut to_read = Vec::new();
    if collate.is_empty() {
        for (fname, is_dir) in vm.io_host.vfs.list_dir(&r_dir) {
            let is_r_ext = std::path::Path::new(&fname)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("r"));
            if !is_dir && is_r_ext {
                to_read.push((fname.clone(), format!("{r_dir}/{fname}")));
            }
        }
    } else {
        for rel in collate {
            to_read.push((rel.clone(), format!("{r_dir}/{rel}")));
        }
    }
    let mut r_scripts = Vec::with_capacity(to_read.len());
    for (rel_name, fpath) in to_read {
        let bytes = vm.io_host.vfs.read_file(&fpath)?;
        r_scripts.push((rel_name, String::from_utf8_lossy(&bytes).into_owned()));
    }
    Ok(r_scripts)
}

/// Scans `<pkg_dir>/data` for `.rds`, `.csv`, and `.R` dataset payloads.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg_dir` - Package root directory.
///
/// # Returns
/// Discovered `(dataset_name, DiscoveredDataPayload)` vector.
fn read_package_data_dir(vm: &Vm, pkg_dir: &str) -> Vec<(String, DiscoveredDataPayload)> {
    let data_dir = format!("{pkg_dir}/data");
    let mut datasets = Vec::new();
    for (fname, is_dir) in vm.io_host.vfs.list_dir(&data_dir) {
        if is_dir {
            continue;
        }
        let fpath = format!("{data_dir}/{fname}");
        if let Some(stem) = fname.strip_suffix(".rds") {
            let bytes = vm.io_host.vfs.read_file(&fpath).unwrap_or_default();
            datasets.push((stem.to_owned(), DiscoveredDataPayload::RdsBytes(bytes)));
        } else if let Some(stem) = fname.strip_suffix(".csv") {
            datasets.push((stem.to_owned(), DiscoveredDataPayload::CsvPath(fpath)));
        } else if let Some(stem) = fname
            .strip_suffix(".R")
            .or_else(|| fname.strip_suffix(".r"))
        {
            let bytes = vm.io_host.vfs.read_file(&fpath).unwrap_or_default();
            datasets.push((
                stem.to_owned(),
                DiscoveredDataPayload::RScript(String::from_utf8_lossy(&bytes).into_owned()),
            ));
        }
    }
    datasets
}

/// Evaluates `.libPaths(new, include.site = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Optional `new` character vector of directories.
///
/// # Returns
/// Character vector of active `.libPaths()` (invisible when updated, visible otherwise).
///
/// # Errors
/// Propagates character coercion errors.
pub(super) fn eval_lib_paths_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let new_opt = Vm::arg_by_tag_or_pos(args, "new", 0).filter(|v| !matches!(v, RVal::MissingArg));
    let updated = new_opt.is_some();
    if let Some(nv) = new_opt {
        let mut next_paths = Vec::new();
        for dir in to_chr_vec(nv)?.into_iter().flatten() {
            let resolved = vm.io_host.vfs.resolve_path(&dir);
            if (resolved == VIRTUAL_SYSTEM_LIB
                || vm.io_host.vfs.metadata(&resolved).is_some_and(|m| m.is_dir))
                && !next_paths.contains(&resolved)
            {
                next_paths.push(resolved);
            }
        }
        if !next_paths.iter().any(|p| p == VIRTUAL_SYSTEM_LIB) {
            next_paths.push(VIRTUAL_SYSTEM_LIB.to_owned());
        }
        vm.namespaces.lib_paths = next_paths;
    }
    let res = RVal::chr_vec(vm.namespaces.lib_paths.iter().cloned().map(Some).collect());
    Ok(if updated {
        EvalOutput::invis(res)
    } else {
        EvalOutput::vis(res)
    })
}

/// Locates the installation directory of `pkg` across `search_libs` without loading its namespace.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg` - Package name.
/// * `search_libs` - Library roots.
///
/// # Returns
/// `Some(pkg_dir)` if found, `None` otherwise.
#[must_use]
pub fn locate_package_dir(vm: &Vm, pkg: &str, search_libs: &[String]) -> Option<String> {
    if let Some(ns) = vm.namespaces.get_by_name(pkg)
        && search_libs.contains(&ns.lib_path)
    {
        return Some(ns.pkg_dir.clone());
    }
    for lib in search_libs {
        let candidate = format!("{lib}/{pkg}");
        let desc = format!("{candidate}/DESCRIPTION");
        let rk = format!("{candidate}/R/{pkg}.rookpkg");
        let direct_rk = format!("{lib}/{pkg}.rookpkg");
        if vm.io_host.vfs.metadata(&desc).is_some()
            || vm.io_host.vfs.metadata(&rk).is_some()
            || vm.io_host.vfs.metadata(&direct_rk).is_some()
        {
            return Some(candidate);
        }
        if lib == VIRTUAL_SYSTEM_LIB
            && let Some(std_k) = StdPackageKind::from_name(pkg)
        {
            return Some(std_k.virtual_lib_dir());
        }
    }
    None
}

/// Reads [`PackageManifest`] for `pkg` without requiring the namespace to be attached.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pkg` - Package name.
/// * `lib_loc` - Optional `.libPaths()` override.
///
/// # Returns
/// Parsed [`PackageManifest`].
///
/// # Errors
/// Returns [`RookError::PackageNotFound`] (`E1401`) if not installed.
pub(super) fn read_package_manifest_only(
    vm: &Vm,
    pkg: &str,
    lib_loc: Option<&[String]>,
) -> FlowResult<PackageManifest> {
    if lib_loc.is_none()
        && let Some(ns) = vm.namespaces.get_by_name(pkg)
    {
        return Ok(ns.manifest.clone());
    }
    let search_libs = lib_loc.map_or_else(|| vm.namespaces.lib_paths.clone(), <[String]>::to_vec);
    discover_package_source(vm, pkg, &search_libs).map(|src| match src {
        DiscoveredPackageSource::BundledStd(std_k) => std_k.manifest(),
        DiscoveredPackageSource::PrecompiledArchive { archive, .. } => archive.manifest,
        DiscoveredPackageSource::SourceDirectory { manifest, .. } => *manifest,
    })
}
