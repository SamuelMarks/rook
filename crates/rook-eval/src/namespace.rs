// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 `NamespaceArena`, dual lexical/attached search-path graph, `library()`, and `use()` (`rook-eval::namespace`).
//!
//! Implements R 4.6's dual environment architecture:
//! 1. **Lexical Namespace Graph**: `PkgNamespaceEnv(pkg) -> PkgImportsEnv(pkg) -> BaseNamespaceEnv -> .GlobalEnv`
//!    ensuring internal package closures always resolve their own package bindings, declared `NAMESPACE`
//!    imports, and `base` primitives regardless of user `search()` attachments.
//! 2. **Dynamic Attached Search Path (`search()`)**: `.GlobalEnv -> package:<pkg_k> -> ... -> package:stats ->
//!    package:utils -> package:grDevices -> package:graphics -> package:datasets -> package:methods ->
//!    Autoloads -> package:base -> emptyenv()`.

use crate::bundle::OptLevelTag;
use crate::coerce::{to_chr_vec, to_int_vec};
use crate::fast_plan::is_guarded_base_primitive;
use crate::lower_ast::parse_and_lower_r;
use crate::oop::is_s3_dotted_binding;
use crate::pkg_manifest::{NamespaceSpec, PackageManifest, PackageVersion, RookPkgArchive};
use crate::std_packages::{DatasetKind, StdPackageKind};
use crate::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err,
};
use crate::vm::{VarSlot, Vm};
use rook_core::{
    ExportTableId, FileId, NamespaceId, NamespaceUnit, PackageId, RInteger, RLogical,
    SealedNamespace, UnsealedNamespace,
};
use rook_error::{RookError, RookResult};
use rook_rt::{RegexEngineMode, RegexMatchFlags};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Virtual system library root containing the 11 bundled R 4.6 standard packages.
pub const VIRTUAL_SYSTEM_LIB: &str = "/rook/library";

/// Built-in Phase 7 package, namespace, search-path, and environment introspection callables.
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

/// Returns `true` when `name` is handled by [`Vm::eval_namespace_builtin`].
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

/// Compile-time-backed runtime lifecycle state of a [`LoadedNamespace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamespaceLifecycle {
    /// Namespace is actively loading (`R/*.R` evaluation and `.onLoad` hook); bindings are mutable.
    Loading(
        /// Typestate-unsealed namespace handle tuple.
        NamespaceUnit<UnsealedNamespace>,
    ),
    /// Namespace has completed `.onLoad` and is permanently locked against mutation (`E1404`).
    Sealed(
        /// Typestate-sealed namespace handle tuple.
        NamespaceUnit<SealedNamespace>,
    ),
}

impl NamespaceLifecycle {
    /// Returns `true` once the namespace has transitioned to [`Self::Sealed`].
    ///
    /// # Returns
    /// `true` when sealed, `false` while loading.
    #[must_use]
    pub const fn is_sealed(self) -> bool {
        match self {
            Self::Loading(_) => false,
            Self::Sealed(_) => true,
        }
    }

    /// Returns the arena [`NamespaceId`] regardless of lifecycle phase.
    ///
    /// # Returns
    /// [`NamespaceId`].
    #[must_use]
    pub const fn namespace_id(self) -> NamespaceId {
        match self {
            Self::Loading(u) => u.namespace_id(),
            Self::Sealed(u) => u.namespace_id(),
        }
    }

    /// Returns the arena [`PackageId`] regardless of lifecycle phase.
    ///
    /// # Returns
    /// [`PackageId`].
    #[must_use]
    pub const fn package_id(self) -> PackageId {
        match self {
            Self::Loading(u) => u.package_id(),
            Self::Sealed(u) => u.package_id(),
        }
    }

    /// Returns the arena [`ExportTableId`] regardless of lifecycle phase.
    ///
    /// # Returns
    /// [`ExportTableId`].
    #[must_use]
    pub const fn exports_id(self) -> ExportTableId {
        match self {
            Self::Loading(u) => u.exports_id(),
            Self::Sealed(u) => u.exports_id(),
        }
    }

    /// Transitions `self` from [`Self::Loading`] into [`Self::Sealed`] in place.
    pub const fn seal_in_place(&mut self) {
        *self = match *self {
            Self::Loading(u) => Self::Sealed(u.seal()),
            Self::Sealed(s) => Self::Sealed(s),
        };
    }
}

/// Complete runtime record for a loaded R 4.6 package namespace inside [`NamespaceArena`].
#[derive(Debug, Clone)]
pub struct LoadedNamespace {
    /// Current [`NamespaceLifecycle`] (`Loading` -> `Sealed`).
    pub lifecycle: NamespaceLifecycle,
    /// Validated `DESCRIPTION` manifest.
    pub manifest: PackageManifest,
    /// Validated `NAMESPACE` directives.
    pub spec: NamespaceSpec,
    /// `PkgNamespaceEnv(pkg)` environment slot in `Vm::envs`.
    pub ns_env_id: u32,
    /// `PkgImportsEnv(pkg)` environment slot in `Vm::envs`.
    pub imports_env_id: u32,
    /// Library parent directory from which the package was loaded (`"/rook/library"`, etc.).
    pub lib_path: String,
    /// Full package installation directory (`"<lib_path>/<pkg>"`).
    pub pkg_dir: String,
    /// Names of lazy datasets available in this package.
    pub lazy_data_names: BTreeSet<String>,
    /// Embedded `(relative_path, raw_bytes)` assets from `.rookpkg` archives for `system.file()`.
    pub embedded_files: BTreeMap<String, Vec<u8>>,
}

/// Attached environment entry along R's dynamic `search()` chain between `.GlobalEnv` and `package:base`.
#[derive(Debug, Clone)]
pub struct SearchPathEntry {
    /// Entry display name (`"package:stats"`, `"Autoloads"`, `"my_list"`, etc.).
    pub entry_name: String,
    /// Package name when this entry represents an attached `"package:<pkg>"` namespace.
    pub package_name: Option<String>,
    /// Environment slot id in `Vm::envs`.
    pub env_id: u32,
    /// Filesystem or logical path reported by `searchpaths()`.
    pub path: String,
    /// Optional export subset filter (`Some` when attached with `include.only` or `use()`).
    pub included_only: Option<BTreeSet<String>>,
}

/// Strongly-typed arena managing loaded R 4.6 namespaces, package manifests, export tables,
/// `.libPaths()`, and the dynamic `search()` graph.
#[derive(Debug, Clone)]
pub struct NamespaceArena {
    /// Arena of [`PackageManifest`] records indexed by [`PackageId`].
    pub manifests: Vec<PackageManifest>,
    /// Arena of exported symbol sets indexed by [`ExportTableId`].
    pub export_tables: Vec<BTreeSet<String>>,
    /// Arena of active [`LoadedNamespace`] slots indexed by [`NamespaceId`] (`None` after `unloadNamespace`).
    pub records: Vec<Option<LoadedNamespace>>,
    /// Lookup map from package name to active [`NamespaceId`].
    pub by_name: BTreeMap<String, NamespaceId>,
    /// Active recursive `loadNamespace` stack for cycle detection (`E1403`).
    pub loading_stack: Vec<String>,
    /// Dedicated sealed `.BaseNamespaceEnv` (`parent = Some(Vm::GLOBAL_ENV)`).
    pub base_ns_env_id: Option<u32>,
    /// Ordered attached environments positioned between `.GlobalEnv` (`pos = 1`) and `package:base` (`pos = N`).
    pub search_entries: Vec<SearchPathEntry>,
    /// Active `.libPaths()` library directories (always ending with [`VIRTUAL_SYSTEM_LIB`]).
    pub lib_paths: Vec<String>,
}

impl Default for NamespaceArena {
    /// Constructs an empty [`NamespaceArena`] with [`VIRTUAL_SYSTEM_LIB`] in `.libPaths()`.
    ///
    /// # Returns
    /// Initialized [`NamespaceArena`].
    fn default() -> Self {
        Self::new()
    }
}

impl NamespaceArena {
    /// Constructs a fresh [`NamespaceArena`].
    ///
    /// # Returns
    /// Initialized [`NamespaceArena`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            manifests: Vec::new(),
            export_tables: Vec::new(),
            records: Vec::new(),
            by_name: BTreeMap::new(),
            loading_stack: Vec::new(),
            base_ns_env_id: None,
            search_entries: Vec::new(),
            lib_paths: vec![VIRTUAL_SYSTEM_LIB.to_owned()],
        }
    }

    /// Allocates and inserts a new [`LoadedNamespace`] in [`NamespaceLifecycle::Loading`].
    ///
    /// # Arguments
    /// * `manifest` - Validated [`PackageManifest`].
    /// * `spec` - Parsed [`NamespaceSpec`].
    /// * `exports` - Initial export symbol set.
    /// * `ns_env_id` - `PkgNamespaceEnv` arena id.
    /// * `imports_env_id` - `PkgImportsEnv` arena id.
    /// * `lib_path` - Library root directory.
    /// * `pkg_dir` - Package directory path.
    /// * `lazy_data_names` - Dataset names.
    /// * `embedded_files` - Embedded `.rookpkg` files.
    ///
    /// # Returns
    /// Newly assigned [`NamespaceId`].
    #[allow(clippy::too_many_arguments)]
    pub fn insert_loading(
        &mut self,
        manifest: PackageManifest,
        spec: NamespaceSpec,
        exports: BTreeSet<String>,
        ns_env_id: u32,
        imports_env_id: u32,
        lib_path: String,
        pkg_dir: String,
        lazy_data_names: BTreeSet<String>,
        embedded_files: BTreeMap<String, Vec<u8>>,
    ) -> NamespaceId {
        let pkg_name = manifest.package.clone();
        let pkg_id = PackageId::from_zero_index(self.manifests.len()).unwrap_or(PackageId::MIN);
        self.manifests.push(manifest.clone());

        let exp_id =
            ExportTableId::from_zero_index(self.export_tables.len()).unwrap_or(ExportTableId::MIN);
        self.export_tables.push(exports);

        let ns_id = NamespaceId::from_zero_index(self.records.len()).unwrap_or(NamespaceId::MIN);
        let unit = NamespaceUnit::new_unsealed(ns_id, pkg_id, exp_id);
        self.records.push(Some(LoadedNamespace {
            lifecycle: NamespaceLifecycle::Loading(unit),
            manifest,
            spec,
            ns_env_id,
            imports_env_id,
            lib_path,
            pkg_dir,
            lazy_data_names,
            embedded_files,
        }));
        self.by_name.insert(pkg_name, ns_id);
        ns_id
    }

    /// Looks up a loaded [`LoadedNamespace`] by [`NamespaceId`].
    ///
    /// # Arguments
    /// * `id` - Target [`NamespaceId`].
    ///
    /// # Returns
    /// `Some(&LoadedNamespace)` if active, `None` if unloaded.
    #[must_use]
    pub fn get(&self, id: NamespaceId) -> Option<&LoadedNamespace> {
        self.records.get(id.zero_index()).and_then(Option::as_ref)
    }

    /// Mutably borrows a loaded [`LoadedNamespace`] by [`NamespaceId`].
    ///
    /// # Arguments
    /// * `id` - Target [`NamespaceId`].
    ///
    /// # Returns
    /// `Some(&mut LoadedNamespace)` if active, `None` if unloaded.
    pub fn get_mut(&mut self, id: NamespaceId) -> Option<&mut LoadedNamespace> {
        self.records
            .get_mut(id.zero_index())
            .and_then(Option::as_mut)
    }

    /// Looks up a loaded [`LoadedNamespace`] by package name.
    ///
    /// # Arguments
    /// * `name` - Package identifier.
    ///
    /// # Returns
    /// `Some(&LoadedNamespace)` if currently loaded.
    #[must_use]
    pub fn get_by_name(&self, name: &str) -> Option<&LoadedNamespace> {
        let id = *self.by_name.get(name)?;
        self.get(id)
    }

    /// Finds a loaded [`LoadedNamespace`] whose `ns_env_id` matches `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Candidate namespace environment id.
    ///
    /// # Returns
    /// `Some(&LoadedNamespace)` when `env_id` is a `PkgNamespaceEnv`.
    #[must_use]
    pub fn find_by_ns_env(&self, env_id: u32) -> Option<&LoadedNamespace> {
        self.records
            .iter()
            .flatten()
            .find(|ns| ns.ns_env_id == env_id)
    }

    /// Borrows the export symbol set for `exp_id`.
    ///
    /// # Arguments
    /// * `exp_id` - [`ExportTableId`].
    ///
    /// # Returns
    /// Borrowed export symbol set (or `None` if out of range).
    #[must_use]
    pub fn exports_of(&self, exp_id: ExportTableId) -> Option<&BTreeSet<String>> {
        self.export_tables.get(exp_id.zero_index())
    }

    /// Replaces the export symbol set for `exp_id`.
    ///
    /// # Arguments
    /// * `exp_id` - [`ExportTableId`].
    /// * `exports` - Finalized export set.
    pub fn set_exports(&mut self, exp_id: ExportTableId, exports: BTreeSet<String>) {
        let _ = self
            .export_tables
            .get_mut(exp_id.zero_index())
            .map(|slot| *slot = exports);
    }

    /// Transitions the [`LoadedNamespace`] at `id` to [`NamespaceLifecycle::Sealed`].
    ///
    /// # Arguments
    /// * `id` - Target [`NamespaceId`].
    pub fn seal_namespace(&mut self, id: NamespaceId) {
        let _ = self.get_mut(id).map(|rec| rec.lifecycle.seal_in_place());
    }

    /// Clears the [`LoadedNamespace`] record slot at `id` during rollback or `unloadNamespace`.
    ///
    /// # Arguments
    /// * `id` - Target [`NamespaceId`].
    pub fn clear_record(&mut self, id: NamespaceId) {
        let _ = self
            .records
            .get_mut(id.zero_index())
            .map(|slot| *slot = None);
    }

    /// Returns `true` when `env_id` is currently attached along `search()` (between `.GlobalEnv` and `package:base`).
    ///
    /// # Arguments
    /// * `env_id` - Candidate environment id.
    ///
    /// # Returns
    /// `true` if `env_id` is an attached search-path environment.
    #[must_use]
    pub fn is_attached_search_env(&self, env_id: u32) -> bool {
        self.search_entries.iter().any(|e| e.env_id == env_id)
    }

    /// Marks all environment roots owned by this [`NamespaceArena`] during garbage collection.
    ///
    /// # Arguments
    /// * `mark_env` - Callback marking an `env_id` live in `GcMarker`.
    pub fn mark_gc_roots(&self, mut mark_env: impl FnMut(u32)) {
        if let Some(base_ns) = self.base_ns_env_id {
            mark_env(base_ns);
        }
        for entry in &self.search_entries {
            mark_env(entry.env_id);
        }
        for ns in self.records.iter().flatten() {
            mark_env(ns.ns_env_id);
            mark_env(ns.imports_env_id);
        }
    }
}

/// Discovered package payload ready to load into [`NamespaceArena`].
enum DiscoveredPackageSource {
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
        /// Discovered `(dataset_name, DataFilePayload)` datasets under `data/`.
        datasets: Vec<(String, DiscoveredDataPayload)>,
        /// Library root directory.
        lib_dir: String,
        /// Full package directory path.
        pkg_dir: String,
    },
}

/// Lazy dataset payload discovered inside `<pkg>/data/`.
enum DiscoveredDataPayload {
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

impl Vm {
    /// Mutates a live [`crate::vm::EnvSlot`] at `eid` in place.
    ///
    /// # Arguments
    /// * `eid` - Target arena environment id.
    /// * `f` - Mutation callback.
    fn update_env_slot(&mut self, eid: u32, f: impl FnOnce(&mut crate::vm::EnvSlot)) {
        let _ = usize::try_from(eid)
            .ok()
            .and_then(|i| self.envs.get_mut(i))
            .map(f);
    }

    /// Evaluates an optional scalar logical flag argument, returning `default` when omitted or `MissingArg`.
    ///
    /// # Arguments
    /// * `val` - Optional argument [`RVal`].
    /// * `default` - Default boolean value when omitted.
    ///
    /// # Returns
    /// Coerced boolean flag.
    ///
    /// # Errors
    /// Propagates logical coercion or `NA` condition errors from [`Self::eval_scalar_cond`].
    fn opt_bool_arg(&self, val: Option<&RVal>, default: bool) -> FlowResult<bool> {
        match val {
            None | Some(RVal::MissingArg) => Ok(default),
            Some(v) => self.eval_scalar_cond(v),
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
    /// Returns [`EvalFlow::Error`] when the argument is omitted.
    fn req_arg<'a>(
        args: &'a [(Option<String>, RVal)],
        tag: &str,
        pos: usize,
        msg: &str,
    ) -> FlowResult<&'a RVal> {
        let Some(v) = Self::arg_by_tag_or_pos(args, tag, pos) else {
            return Err(rt_err(msg).into());
        };
        Ok(v)
    }

    /// Initializes the default R 4.6 attached `search()` graph and lazy `datasets::` bindings on startup.
    ///
    /// Keeps cold startup `< 1 ms` by allocating lightweight search-path shells and deferring
    /// full namespace hydration until first `::`, `:::`, `loadNamespace()`, `library()`, or `use()`.
    pub fn init_default_namespaces(&mut self) {
        let mut entries = Vec::with_capacity(7);
        for std_pkg in StdPackageKind::DEFAULT_ATTACHED {
            let pkg_name = std_pkg.as_str();
            let entry_name = format!("package:{pkg_name}");
            let eid = self.alloc_named_env(Some(Self::BASE_ENV), &entry_name, false);
            if std_pkg == StdPackageKind::Datasets {
                self.bind_lazy_std_datasets(eid);
            }
            self.update_env_slot(eid, |slot| slot.is_sealed = true);
            entries.push(SearchPathEntry {
                entry_name,
                package_name: Some(pkg_name.to_owned()),
                env_id: eid,
                path: std_pkg.virtual_lib_dir(),
                included_only: None,
            });
        }
        let autoloads_eid = self.alloc_named_env(Some(Self::BASE_ENV), "Autoloads", true);
        entries.push(SearchPathEntry {
            entry_name: "Autoloads".to_owned(),
            package_name: None,
            env_id: autoloads_eid,
            path: "Autoloads".to_owned(),
            included_only: None,
        });
        self.namespaces.search_entries = entries;
        self.sync_search_path_parents();
    }

    /// Allocates a new [`crate::vm::EnvSlot`] carrying an explicit `label` and `is_sealed` flag.
    ///
    /// # Arguments
    /// * `parent` - Enclosing parent environment id.
    /// * `label` - Canonical `environmentName()` string.
    /// * `is_sealed` - Whether user mutations are immediately blocked.
    ///
    /// # Returns
    /// Allocated environment id.
    pub fn alloc_named_env(&mut self, parent: Option<u32>, label: &str, is_sealed: bool) -> u32 {
        let eid = self.alloc_env(parent);
        let owned_lbl = label.to_owned();
        self.update_env_slot(eid, |slot| {
            slot.label = Some(owned_lbl);
            slot.is_sealed = is_sealed;
        });
        eid
    }

    /// Binds lazy `VarSlot::Promise` thunks for all 8 clean-room `datasets::` objects into `target_env`.
    ///
    /// # Arguments
    /// * `target_env` - Target `package:datasets` or `namespace:datasets` environment id.
    fn bind_lazy_std_datasets(&mut self, target_env: u32) {
        for &ds_name in DatasetKind::ALL_NAMES {
            let call_expr = RVal::make_call(
                RVal::Symbol(".rook_load_dataset".to_owned()),
                vec![(None, RVal::scalar_str(ds_name))],
            );
            let pid = self.alloc_promise(call_expr, Self::BASE_ENV);
            self.update_env_slot(target_env, |slot| {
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

    /// Re-links `.GlobalEnv -> search_entries[0] -> ... -> search_entries[k] -> BASE_ENV -> EMPTY_ENV`.
    pub fn sync_search_path_parents(&mut self) {
        let chain_ids: Vec<u32> = self
            .namespaces
            .search_entries
            .iter()
            .map(|e| e.env_id)
            .collect();
        let mut prev_id = Self::GLOBAL_ENV;
        for next_id in chain_ids {
            self.update_env_slot(prev_id, |slot| slot.parent = Some(next_id));
            prev_id = next_id;
        }
        self.update_env_slot(prev_id, |slot| slot.parent = Some(Self::BASE_ENV));
        self.update_env_slot(Self::BASE_ENV, |base_slot| {
            base_slot.parent = Some(Self::EMPTY_ENV);
        });
    }

    /// Lazily materializes `.BaseNamespaceEnv` (`parent = Some(Self::GLOBAL_ENV)`, `is_sealed = true`)
    /// mirroring `baseenv()` bindings so package lexical chains resolve `base` before `.GlobalEnv`
    /// without forming a parent cycle!
    ///
    /// # Returns
    /// Arena `env_id` of `.BaseNamespaceEnv`.
    pub fn ensure_base_namespace_env(&mut self) -> u32 {
        if let Some(existing) = self.namespaces.base_ns_env_id {
            return existing;
        }
        let base_bindings = self
            .envs
            .get(usize::try_from(Self::BASE_ENV).unwrap_or(1))
            .map_or_default(|e| e.bindings.clone());
        let eid = self.alloc_named_env(Some(Self::GLOBAL_ENV), "base", true);
        self.update_env_slot(eid, |slot| slot.bindings = base_bindings);
        self.namespaces.base_ns_env_id = Some(eid);
        eid
    }

    /// Verifies that `env_id` is not sealed (`E1404` [`RookError::NamespaceSealedMutation`]).
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `sym_hint` - Symbol name being mutated or removed.
    ///
    /// # Returns
    /// `Ok(())` when mutable.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if `env_id` is sealed.
    pub fn check_env_mutable(&self, env_id: u32, sym_hint: &str) -> RookResult<()> {
        let is_sealed = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .is_some_and(|e| e.is_sealed);
        if is_sealed {
            let env_lbl = self.environment_display_name(env_id);
            let target = format!("{env_lbl}:{sym_hint}");
            return Err(RookError::NamespaceSealedMutation { target });
        }
        Ok(())
    }

    /// Returns the R `environmentName(env)` string for `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Inspected environment id.
    ///
    /// # Returns
    /// Canonical environment name (`""` for anonymous `new.env()` frames).
    #[must_use]
    pub fn environment_display_name(&self, env_id: u32) -> String {
        usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.label.clone())
            .unwrap_or_default()
    }

    /// Evaluates `pkg::member` (`is_triple = false`) and `pkg:::member` (`is_triple = true`).
    ///
    /// Loads `pkg` on demand via [`Self::load_namespace_by_name`], enforces `ExportTable` membership
    /// for `::` (`E1402` [`RookError::NamespaceExportMissing`]), and resolves internal bindings in
    /// `PkgNamespaceEnv(pkg)` for `:::`.
    ///
    /// # Arguments
    /// * `is_triple` - `true` for `:::` internal access, `false` for `::` exported access.
    /// * `args` - `[pkg_sym_or_str, member_sym_or_str]`.
    ///
    /// # Returns
    /// Resolved [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`RookError::PackageNotFound`] (`E1401`), [`RookError::NamespaceExportMissing`] (`E1402`),
    /// [`RookError::NamespaceCycleDetected`] (`E1403`), or missing internal binding errors.
    pub fn eval_namespace_access(
        &mut self,
        is_triple: bool,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let pkg = extract_sym_or_str_arg(args.first().map(|(_, v)| v))?;
        let mem = extract_sym_or_str_arg(args.get(1).map(|(_, v)| v))?;
        if pkg == "base" {
            let val = self.lookup_var_direct_in_env(Self::BASE_ENV, &mem)?;
            return Ok(EvalOutput::vis(val));
        }
        let ns_id = self.load_namespace_by_name(&pkg, None)?;
        if is_triple {
            let ns_env = self
                .namespaces
                .get(ns_id)
                .map_or(Self::BASE_ENV, |n| n.ns_env_id);
            let val = self.lookup_var_direct_in_env(ns_env, &mem)?;
            Ok(EvalOutput::vis(val))
        } else {
            let val = self.get_exported_namespace_value(ns_id, &pkg, &mem)?;
            Ok(EvalOutput::vis(val))
        }
    }

    /// Resolves `sym` strictly inside `target_env` without walking parent environments (`inherits = FALSE`).
    ///
    /// # Arguments
    /// * `target_env` - Target environment id.
    /// * `sym` - Symbol name.
    ///
    /// # Returns
    /// Forced [`RVal`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `sym` is not bound in `target_env`.
    fn lookup_var_direct_in_env(&mut self, target_env: u32, sym: &str) -> FlowResult<RVal> {
        let has_direct = usize::try_from(target_env)
            .ok()
            .and_then(|i| self.envs.get(i))
            .is_some_and(|e| e.bindings.contains_key(sym));
        if !has_direct {
            return Err(rt_err(format!("object '{sym}' not found")).into());
        }
        self.lookup_var(target_env, sym, false)
    }

    /// Verifies `sym` is exported by `ns_id` (`E1402` if not) and resolves its value.
    ///
    /// # Arguments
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
        &mut self,
        ns_id: NamespaceId,
        pkg_name: &str,
        sym: &str,
    ) -> FlowResult<RVal> {
        let (is_exported, ns_env) = self.namespaces.get(ns_id).map_or((false, 0), |ns| {
            let exp_ok = self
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
        self.lookup_var_direct_in_env(ns_env, sym)
    }

    /// Loads (or returns if already loaded) the namespace `pkg_name`, detecting import cycles (`E1403`),
    /// hydrating imports into `PkgImportsEnv`, running `.onLoad`, and sealing the namespace!
    ///
    /// # Arguments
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
        &mut self,
        pkg_name: &str,
        lib_loc: Option<&[String]>,
    ) -> FlowResult<NamespaceId> {
        if let Some(&existing_id) = self.namespaces.by_name.get(pkg_name) {
            return Ok(existing_id);
        }
        if let Some(cycle_pos) = self
            .namespaces
            .loading_stack
            .iter()
            .position(|p| p == pkg_name)
        {
            let mut chain: Vec<String> = self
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
            lib_loc.map_or_else(|| self.namespaces.lib_paths.clone(), <[String]>::to_vec);
        let discovered = self.discover_package_source(pkg_name, &search_libs)?;

        self.namespaces.loading_stack.push(pkg_name.to_owned());
        let load_res = self.instantiate_discovered_namespace(pkg_name, discovered);
        let _ = self.namespaces.loading_stack.pop();
        load_res
    }

    /// Searches `search_libs` via `VfsPort` and bundled [`StdPackageKind`]s for `pkg_name`.
    ///
    /// # Arguments
    /// * `pkg_name` - Package identifier.
    /// * `search_libs` - Ordered library root paths.
    ///
    /// # Returns
    /// [`DiscoveredPackageSource`].
    ///
    /// # Errors
    /// Returns [`RookError::PackageNotFound`] (`E1401`) if not found, or manifest/archive parse errors.
    fn discover_package_source(
        &self,
        pkg_name: &str,
        search_libs: &[String],
    ) -> FlowResult<DiscoveredPackageSource> {
        for lib in search_libs {
            let pkg_dir = format!("{lib}/{pkg_name}");
            for archive_path in [
                format!("{lib}/{pkg_name}.rookpkg"),
                format!("{pkg_dir}/R/{pkg_name}.rookpkg"),
            ] {
                if self
                    .io_host
                    .vfs
                    .metadata(&archive_path)
                    .is_some_and(|m| !m.is_dir)
                {
                    let archive = self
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
            if self
                .io_host
                .vfs
                .metadata(&desc_path)
                .is_some_and(|m| !m.is_dir)
            {
                return self.discover_vfs_source_dir(pkg_name, lib, &pkg_dir, &desc_path);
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
        &self,
        pkg_name: &str,
        lib: &str,
        pkg_dir: &str,
        desc_path: &str,
    ) -> FlowResult<DiscoveredPackageSource> {
        let manifest =
            self.io_host.vfs.read_file(desc_path).and_then(|b| {
                PackageManifest::parse_description_dcf(&String::from_utf8_lossy(&b))
            })?;
        if manifest.package != pkg_name {
            return Err(rt_err(format!(
                "DESCRIPTION package name '{}' does not match directory '{pkg_name}'",
                manifest.package
            ))
            .into());
        }
        let ns_path = format!("{pkg_dir}/NAMESPACE");
        let spec = if self
            .io_host
            .vfs
            .metadata(&ns_path)
            .is_some_and(|m| !m.is_dir)
        {
            self.io_host
                .vfs
                .read_file(&ns_path)
                .and_then(|b| NamespaceSpec::parse_namespace_source(&String::from_utf8_lossy(&b)))?
        } else {
            NamespaceSpec::default_export_non_dot()
        };

        let r_dir = format!("{pkg_dir}/R");
        let mut to_read = Vec::new();
        if manifest.collate.is_empty() {
            for (fname, is_dir) in self.io_host.vfs.list_dir(&r_dir) {
                let is_r_ext = std::path::Path::new(&fname)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("r"));
                if !is_dir && is_r_ext {
                    let fpath = format!("{r_dir}/{fname}");
                    to_read.push((fname, fpath));
                }
            }
        } else {
            for rel in &manifest.collate {
                to_read.push((rel.clone(), format!("{r_dir}/{rel}")));
            }
        }
        let mut r_scripts = Vec::with_capacity(to_read.len());
        for (rel_name, fpath) in to_read {
            let bytes = self.io_host.vfs.read_file(&fpath)?;
            r_scripts.push((rel_name, String::from_utf8_lossy(&bytes).into_owned()));
        }

        let data_dir = format!("{pkg_dir}/data");
        let mut datasets = Vec::new();
        for (fname, is_dir) in self.io_host.vfs.list_dir(&data_dir) {
            if is_dir {
                continue;
            }
            let fpath = format!("{data_dir}/{fname}");
            if let Some(stem) = fname.strip_suffix(".rds") {
                let bytes = self.io_host.vfs.read_file(&fpath).unwrap_or_default();
                datasets.push((stem.to_owned(), DiscoveredDataPayload::RdsBytes(bytes)));
            } else if let Some(stem) = fname.strip_suffix(".csv") {
                datasets.push((stem.to_owned(), DiscoveredDataPayload::CsvPath(fpath)));
            } else if let Some(stem) = fname
                .strip_suffix(".R")
                .or_else(|| fname.strip_suffix(".r"))
            {
                let bytes = self.io_host.vfs.read_file(&fpath).unwrap_or_default();
                datasets.push((
                    stem.to_owned(),
                    DiscoveredDataPayload::RScript(String::from_utf8_lossy(&bytes).into_owned()),
                ));
            }
        }

        Ok(DiscoveredPackageSource::SourceDirectory {
            manifest: Box::new(manifest),
            spec: Box::new(spec),
            r_scripts,
            datasets,
            lib_dir: lib.to_owned(),
            pkg_dir: pkg_dir.to_owned(),
        })
    }

    /// Instantiates a [`DiscoveredPackageSource`] into [`NamespaceArena`], wiring `PkgImportsEnv`,
    /// evaluating code, computing `ExportTable`, registering `S3method`s, running `.onLoad`, and sealing!
    ///
    /// # Arguments
    /// * `pkg_name` - Package name.
    /// * `source` - Discovered package source variant.
    ///
    /// # Returns
    /// Sealed [`NamespaceId`].
    ///
    /// # Errors
    /// Propagates dependency load, cycle, missing export, or `.onLoad` errors.
    #[allow(clippy::too_many_lines)]
    fn instantiate_discovered_namespace(
        &mut self,
        pkg_name: &str,
        source: DiscoveredPackageSource,
    ) -> FlowResult<NamespaceId> {
        let base_ns_env = self.ensure_base_namespace_env();
        if matches!(
            source,
            DiscoveredPackageSource::BundledStd(StdPackageKind::Base)
        ) {
            let manifest = StdPackageKind::Base.manifest();
            let spec = NamespaceSpec::default();
            let exports: BTreeSet<String> = self
                .envs
                .get(usize::try_from(Self::BASE_ENV).unwrap_or(1))
                .map_or_default(|e| e.bindings.keys().cloned().collect());
            let ns_id = self.namespaces.insert_loading(
                manifest,
                spec,
                exports,
                base_ns_env,
                base_ns_env,
                VIRTUAL_SYSTEM_LIB.to_owned(),
                StdPackageKind::Base.virtual_lib_dir(),
                BTreeSet::new(),
                BTreeMap::new(),
            );
            self.namespaces.seal_namespace(ns_id);
            return Ok(ns_id);
        }

        let (manifest, spec, mut stmts, raw_scripts, std_opt, datasets, embedded, lib_dir, pkg_dir) =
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
                    let scripts = if r_src.is_empty() {
                        Vec::new()
                    } else {
                        vec![("bundled.R".to_owned(), r_src.to_owned())]
                    };
                    (
                        std_kind.manifest(),
                        sp,
                        Vec::new(),
                        scripts,
                        Some(std_kind),
                        Vec::new(),
                        BTreeMap::new(),
                        VIRTUAL_SYSTEM_LIB.to_owned(),
                        std_kind.virtual_lib_dir(),
                    )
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
                    let ds_payloads: Vec<(String, DiscoveredDataPayload)> = lazy_datasets
                        .into_iter()
                        .map(|(n, b)| (n, DiscoveredDataPayload::RdsBytes(b)))
                        .collect();
                    let embedded: BTreeMap<String, Vec<u8>> = package_files.into_iter().collect();
                    (
                        manifest,
                        namespace_spec,
                        code_bundle.statements,
                        Vec::new(),
                        None,
                        ds_payloads,
                        embedded,
                        lib_dir,
                        pkg_dir,
                    )
                }
                DiscoveredPackageSource::SourceDirectory {
                    manifest,
                    spec,
                    r_scripts,
                    datasets,
                    lib_dir,
                    pkg_dir,
                } => (
                    *manifest,
                    *spec,
                    Vec::new(),
                    r_scripts,
                    None,
                    datasets,
                    BTreeMap::new(),
                    lib_dir,
                    pkg_dir,
                ),
            };

        for (idx, (_rel, r_src)) in raw_scripts.iter().enumerate() {
            let raw_fid = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
            let fid = FileId::from_raw(raw_fid).unwrap_or(FileId::MIN);
            let compiled = crate::bundle::AotBundle::compile_source(fid, r_src, OptLevelTag::O2)?;
            stmts.extend(compiled.statements);
        }

        self.instantiate_user_namespace(
            pkg_name,
            &manifest,
            &spec,
            &stmts,
            std_opt,
            datasets,
            embedded,
            &lib_dir,
            pkg_dir,
            base_ns_env,
        )
    }

    /// Populates a default-attached startup `package:<std>` shell on `search()` once hydrated.
    ///
    /// # Arguments
    /// * `pkg_name` - Standard package name.
    /// * `ns_env` - Hydrated `PkgNamespaceEnv` id.
    /// * `exports` - Exported symbol set.
    fn sync_default_attached_std_shell(
        &mut self,
        pkg_name: &str,
        ns_env: u32,
        exports: &BTreeSet<String>,
    ) {
        let Some(attached_eid) = self
            .namespaces
            .search_entries
            .iter()
            .find(|e| e.package_name.as_deref() == Some(pkg_name) && e.included_only.is_none())
            .map(|e| e.env_id)
        else {
            return;
        };
        let ns_bindings = self
            .envs
            .get(usize::try_from(ns_env).unwrap_or(usize::MAX))
            .map_or_default(|e| e.bindings.clone());
        self.update_env_slot(attached_eid, |att_slot| {
            for exp in exports {
                let _ = ns_bindings
                    .get(exp)
                    .map(|vslot| att_slot.bindings.insert(exp.clone(), vslot.clone()));
            }
        });
    }

    /// Instantiates a package namespace (`PkgImportsEnv -> BaseNamespaceEnv -> GlobalEnv`),
    /// checks version constraints, binds imports, evaluates statements, registers `S3method`s,
    /// invokes `.onLoad(libname, pkgname)`, and seals both `PkgImportsEnv` and `PkgNamespaceEnv`!
    ///
    /// # Arguments
    /// * `pkg_name` - Package name.
    /// * `manifest` - Validated [`PackageManifest`].
    /// * `spec` - Validated [`NamespaceSpec`].
    /// * `stmts` - Lowered/precompiled top-level statements.
    /// * `std_opt` - Optional [`StdPackageKind`] when hydrating a built-in standard package.
    /// * `datasets` - Discovered datasets.
    /// * `embedded_files` - Embedded `.rookpkg` files.
    /// * `lib_dir` - Library root directory.
    /// * `pkg_dir` - Package installation directory.
    /// * `base_ns_env` - `.BaseNamespaceEnv` id.
    ///
    /// # Returns
    /// Sealed [`NamespaceId`].
    ///
    /// # Errors
    /// Propagates version, dependency, missing export (`E1402`), or `.onLoad` errors.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn instantiate_user_namespace(
        &mut self,
        pkg_name: &str,
        manifest: &PackageManifest,
        spec: &NamespaceSpec,
        stmts: &[RVal],
        std_opt: Option<StdPackageKind>,
        datasets: Vec<(String, DiscoveredDataPayload)>,
        embedded_files: BTreeMap<String, Vec<u8>>,
        lib_dir: &str,
        pkg_dir: String,
        base_ns_env: u32,
    ) -> FlowResult<NamespaceId> {
        self.verify_manifest_dependencies(manifest)?;
        let imports_env =
            self.alloc_named_env(Some(base_ns_env), &format!("imports:{pkg_name}"), false);
        self.populate_imports_env(imports_env, spec)?;

        let ns_env = self.alloc_named_env(Some(imports_env), pkg_name, false);
        let mut lazy_data_names = BTreeSet::new();
        if let Some(std_kind) = std_opt {
            for &builtin_sym in std_kind.intrinsic_exports() {
                self.set_var(
                    ns_env,
                    builtin_sym.to_owned(),
                    RVal::Builtin(builtin_sym.to_owned()),
                );
            }
            if std_kind == StdPackageKind::Datasets {
                self.bind_lazy_std_datasets(ns_env);
                for &ds in DatasetKind::ALL_NAMES {
                    lazy_data_names.insert(ds.to_owned());
                }
            }
        }
        for (ds_name, payload) in datasets {
            let ds_val = self.materialize_discovered_dataset(&ds_name, payload)?;
            self.set_var(ns_env, ds_name.clone(), ds_val);
            lazy_data_names.insert(ds_name);
        }

        let ns_id = self.namespaces.insert_loading(
            manifest.clone(),
            spec.clone(),
            BTreeSet::new(),
            ns_env,
            imports_env,
            lib_dir.to_owned(),
            pkg_dir,
            lazy_data_names.clone(),
            embedded_files,
        );

        let mut finalized_exports = BTreeSet::new();
        let eval_res = (|| -> FlowResult<()> {
            for stmt in stmts {
                let bound_stmt = self.retarget_precompiled_stmt(stmt, ns_env);
                let _ = self.eval_expr(&bound_stmt, ns_env)?;
            }
            let exports =
                self.compute_namespace_exports(pkg_name, ns_env, spec, manifest, &lazy_data_names)?;
            finalized_exports.clone_from(&exports);
            let exp_id = self
                .namespaces
                .get(ns_id)
                .map_or(ExportTableId::MIN, |n| n.lifecycle.exports_id());
            self.namespaces.set_exports(exp_id, exports);
            self.register_namespace_s3_methods(ns_env, spec)?;
            self.run_namespace_hook(ns_env, ".onLoad", lib_dir, pkg_name)?;
            Ok(())
        })();

        if let Err(err) = eval_res {
            self.namespaces.by_name.remove(pkg_name);
            self.namespaces.clear_record(ns_id);
            return Err(err);
        }

        self.update_env_slot(imports_env, |imp_slot| imp_slot.is_sealed = true);
        self.update_env_slot(ns_env, |ns_slot| ns_slot.is_sealed = true);
        self.namespaces.seal_namespace(ns_id);
        if std_opt.is_some() {
            self.sync_default_attached_std_shell(pkg_name, ns_env, &finalized_exports);
        }
        Ok(ns_id)
    }

    /// Rebinds any pre-compiled `ROOKAOT\x02` [`RVal::Closure`] literals inside `stmt` from
    /// `.GlobalEnv` to `ns_env` with a fresh session-unique `ClosureVal::id` and [`crate::vm::EnvGenId`].
    ///
    /// # Arguments
    /// * `stmt` - Pre-lowered statement from a `.rookpkg` bundle or source lowering.
    /// * `ns_env` - Target `PkgNamespaceEnv` arena id.
    ///
    /// # Returns
    /// Statement [`RVal`] with any embedded closures anchored to `ns_env`.
    fn retarget_precompiled_stmt(&mut self, stmt: &RVal, ns_env: u32) -> RVal {
        match stmt {
            RVal::Closure(cl) => {
                let mut cloned = (**cl).clone();
                cloned.id = self.fresh_id();
                cloned.env_id = ns_env;
                let fallback_gen = crate::vm::EnvGenId::new(ns_env, 0);
                let ns_gen = self.env_gen_id(ns_env).unwrap_or(fallback_gen);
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
                    *arg = self.retarget_precompiled_stmt(arg, ns_env);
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
    /// * `manifest` - Package [`PackageManifest`].
    ///
    /// # Returns
    /// `Ok(())` when all required packages and version bounds are satisfied.
    ///
    /// # Errors
    /// Propagates [`RookError::PackageNotFound`] (`E1401`), cycle (`E1403`), or version mismatch errors.
    fn verify_manifest_dependencies(&mut self, manifest: &PackageManifest) -> FlowResult<()> {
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
            let dep_ns_id = self.load_namespace_by_name(&dep.package, None)?;
            let dep_ver = self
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
    /// * `imports_env` - `PkgImportsEnv` arena slot.
    /// * `spec` - Parsed [`NamespaceSpec`].
    ///
    /// # Returns
    /// `Ok(())` once all imported bindings are populated.
    ///
    /// # Errors
    /// Propagates [`RookError::PackageNotFound`], [`RookError::NamespaceCycleDetected`], or
    /// [`RookError::NamespaceExportMissing`] (`E1402`).
    fn populate_imports_env(&mut self, imports_env: u32, spec: &NamespaceSpec) -> FlowResult<()> {
        for imp in &spec.imports {
            let dep_id = self.load_namespace_by_name(&imp.package, None)?;
            let dep_exports: Vec<String> = self
                .namespaces
                .get(dep_id)
                .and_then(|ns| self.namespaces.exports_of(ns.lifecycle.exports_id()))
                .map_or_default(|s| {
                    s.iter()
                        .filter(|sym| !imp.except.contains(sym))
                        .cloned()
                        .collect()
                });
            for sym in dep_exports {
                let val = self.get_exported_namespace_value(dep_id, &imp.package, &sym)?;
                self.set_var(imports_env, sym, val);
            }
        }
        for (pkg, items) in &spec.import_from {
            let dep_id = self.load_namespace_by_name(pkg, None)?;
            for item in items {
                let val = self.get_exported_namespace_value(dep_id, pkg, &item.exported_name)?;
                self.set_var(imports_env, item.local_name.clone(), val);
            }
        }
        Ok(())
    }

    /// Materializes a [`DiscoveredDataPayload`] into an [`RVal`].
    ///
    /// # Arguments
    /// * `ds_name` - Dataset object name.
    /// * `payload` - Discovered `.rds`, `.csv`, or `.R` dataset payload.
    ///
    /// # Returns
    /// Materialized dataset [`RVal`].
    ///
    /// # Errors
    /// Propagates RDS, CSV, or R script evaluation errors.
    fn materialize_discovered_dataset(
        &mut self,
        ds_name: &str,
        payload: DiscoveredDataPayload,
    ) -> FlowResult<RVal> {
        match payload {
            DiscoveredDataPayload::RdsBytes(bytes) => self
                .eval_sys_or_rds_builtin(
                    "unserialize",
                    &[(None, RVal::raw_vec(bytes))],
                    Self::GLOBAL_ENV,
                )
                .map(|out| out.value),
            DiscoveredDataPayload::CsvPath(path) => self
                .eval_io_stream_builtin(
                    "read.csv",
                    &[(None, RVal::scalar_str(path))],
                    Self::GLOBAL_ENV,
                )
                .map(|out| out.value),
            DiscoveredDataPayload::RScript(src) => {
                let tmp_env = self.alloc_env(Some(Self::BASE_ENV));
                parse_and_lower_r(FileId::MIN, &src)
                    .map_err(EvalFlow::from)
                    .and_then(|stmts| {
                        let mut last_val = RVal::Null;
                        for stmt in &stmts {
                            last_val = self.eval_expr(stmt, tmp_env)?.value;
                        }
                        Ok(self
                            .lookup_var_direct_in_env(tmp_env, ds_name)
                            .unwrap_or(last_val))
                    })
            }
        }
    }

    /// Computes and validates the final exported symbol set for a loaded package namespace.
    ///
    /// # Arguments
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
    /// Returns [`RookError::NamespaceExportMissing`] (`E1402`) if an explicit `export(sym)` does not exist in `ns_env`,
    /// or [`RookError::RegexPatternInvalid`] on invalid `exportPattern(...)`.
    fn compute_namespace_exports(
        &mut self,
        pkg_name: &str,
        ns_env: u32,
        spec: &NamespaceSpec,
        manifest: &PackageManifest,
        lazy_data_names: &BTreeSet<String>,
    ) -> FlowResult<BTreeSet<String>> {
        let defined_keys: Vec<String> = self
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

        let flags = RegexMatchFlags {
            ignore_case: false,
            use_bytes: false,
            invert: false,
        };
        for pat in &spec.export_patterns {
            let compiled =
                self.regex_cache
                    .get_or_compile(pat, RegexEngineMode::PosixExtended, flags)?;
            for key in &defined_keys {
                if key != ".onLoad"
                    && key != ".onAttach"
                    && key != ".onUnload"
                    && key != ".onDetach"
                    && compiled.is_match(key)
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

    /// Registers `S3method(generic, class, [method])` directives from `spec` into `self.s3_registry`.
    ///
    /// # Arguments
    /// * `ns_env` - `PkgNamespaceEnv` id containing the method definitions.
    /// * `spec` - Parsed [`NamespaceSpec`].
    ///
    /// # Returns
    /// `Ok(())` when all declared S3 methods resolve to callables.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if a declared `S3method` implementation is missing.
    fn register_namespace_s3_methods(
        &mut self,
        ns_env: u32,
        spec: &NamespaceSpec,
    ) -> FlowResult<()> {
        if spec.s3_methods.is_empty() {
            return Ok(());
        }
        for dir in &spec.s3_methods {
            let fn_sym = dir
                .explicit_method
                .clone()
                .unwrap_or_else(|| format!("{}.{}", dir.generic, dir.class));
            let mfn = self.lookup_var_direct_in_env(ns_env, &fn_sym)?;
            self.s3_registry
                .insert((dir.generic.clone(), dir.class.clone()), mfn);
        }
        self.s3_dispatch_epoch.bump();
        Ok(())
    }

    /// Invokes a 2-argument package lifecycle hook (`.onLoad(libname, pkgname)` or `.onAttach(libname, pkgname)`)
    /// if bound in `ns_env`.
    ///
    /// # Arguments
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
    fn run_namespace_hook(
        &mut self,
        ns_env: u32,
        hook_name: &str,
        lib_dir: &str,
        pkg_name: &str,
    ) -> FlowResult<()> {
        self.run_namespace_hook_args(
            ns_env,
            hook_name,
            vec![
                (None, RVal::scalar_str(lib_dir)),
                (None, RVal::scalar_str(pkg_name)),
            ],
        )
    }

    /// Invokes a 1-argument teardown hook (`.onDetach(libpath)` or `.onUnload(libpath)`) if bound in `ns_env`.
    ///
    /// # Arguments
    /// * `ns_env` - `PkgNamespaceEnv` id.
    /// * `hook_name` - `".onDetach"` or `".onUnload"`.
    /// * `pkg_dir` - Full package installation directory path.
    ///
    /// # Returns
    /// `Ok(())` on completion.
    ///
    /// # Errors
    /// Propagates hook errors.
    fn run_namespace_teardown_hook(
        &mut self,
        ns_env: u32,
        hook_name: &str,
        pkg_dir: &str,
    ) -> FlowResult<()> {
        self.run_namespace_hook_args(ns_env, hook_name, vec![(None, RVal::scalar_str(pkg_dir))])
    }

    /// Invokes `hook_name` in `ns_env` with `hook_args` when bound to a callable.
    ///
    /// # Arguments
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
        &mut self,
        ns_env: u32,
        hook_name: &str,
        hook_args: Vec<(Option<String>, RVal)>,
    ) -> FlowResult<()> {
        let Ok(hook_fn) = self.lookup_var_direct_in_env(ns_env, hook_name) else {
            return Ok(());
        };
        if matches!(hook_fn, RVal::Closure(_) | RVal::Builtin(_)) {
            let _ = self.invoke_evaluated_callable(hook_fn, hook_args, ns_env)?;
        }
        Ok(())
    }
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
/// Returns [`EvalFlow::Error`] if `arg` is missing, `NA`, or empty.
fn extract_sym_or_str_arg(arg: Option<&RVal>) -> FlowResult<String> {
    match arg {
        Some(RVal::Symbol(s)) => Ok(s.clone()),
        Some(v) => {
            let Some(found) = to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
            else {
                return Err(rt_err("invalid empty or NA package/symbol name").into());
            };
            Ok(found)
        }
        None => Err(rt_err("missing package or symbol argument").into()),
    }
}

/// Constructs an R `"package_version"` / `"numeric_version"` classed list of integer vectors.
///
/// # Arguments
/// * `versions` - Parsed [`PackageVersion`] values.
/// * `is_pkg_ver` - When `true`, attaches `c("package_version", "numeric_version")`, else `c("numeric_version")`.
///
/// # Returns
/// Classed `RVal::List`.
#[must_use]
pub fn build_numeric_version_rval(versions: &[PackageVersion], is_pkg_ver: bool) -> RVal {
    let elems: Vec<RVal> = versions
        .iter()
        .map(|pv| {
            let ints: Vec<RInteger> = pv
                .components
                .iter()
                .map(|&c| {
                    let i = i32::try_from(c).unwrap_or(i32::MAX);
                    RInteger::from_finite_i32(i).unwrap_or(RInteger::ZERO)
                })
                .collect();
            RVal::int_vec(ints)
        })
        .collect();
    let cls = if is_pkg_ver {
        vec!["package_version".to_owned(), "numeric_version".to_owned()]
    } else {
        vec!["numeric_version".to_owned()]
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            class: Some(cls),
            ..RAttrs::default()
        },
    }))
}

/// Coerces an [`RVal`] (either `"numeric_version"` list or character vector) into [`PackageVersion`] items.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Vector of `Option<PackageVersion>` (`None` for `NA`).
///
/// # Errors
/// Propagates version parse errors on non-`NA` malformed strings.
fn coerce_to_package_versions(val: &RVal) -> FlowResult<Vec<Option<PackageVersion>>> {
    if let RVal::List(lb) = val
        && lb
            .attrs
            .class
            .as_ref()
            .is_some_and(|c| c.iter().any(|s| s == "numeric_version"))
    {
        let mut out = Vec::with_capacity(lb.elems.len());
        for el in &lb.elems {
            let mut warns = Vec::new();
            let ints = to_int_vec(el, &mut warns)?;
            if ints.is_empty() || ints.iter().any(|i| i.is_na()) {
                out.push(None);
            } else {
                let comps: Vec<u32> = ints
                    .iter()
                    .map(|i| u32::try_from(i.to_finite_i32().unwrap_or(0)).unwrap_or(0))
                    .collect();
                let raw = comps
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(".");
                out.push(Some(PackageVersion {
                    components: comps,
                    raw,
                }));
            }
        }
        return Ok(out);
    }
    let chrs = to_chr_vec(val)?;
    let mut out = Vec::with_capacity(chrs.len());
    for opt_s in chrs {
        match opt_s {
            Some(s) => out.push(Some(PackageVersion::parse(&s)?)),
            None => out.push(None),
        }
    }
    Ok(out)
}

impl Vm {
    /// Resolves an environment specifier (`RVal::Env`, 1-based `search()` integer position, or
    /// `"package:<name>"` / `".GlobalEnv"` string) into its arena `env_id`.
    ///
    /// # Arguments
    /// * `spec` - Environment, integer index, or character search-path label.
    ///
    /// # Returns
    /// Resolved `env_id`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on out-of-range search index or unknown search-path name.
    pub fn resolve_env_or_search_arg(&self, spec: &RVal) -> FlowResult<u32> {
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
            return self.search_pos_to_env_id(pos);
        }
        if spec.typeof_str() == "character" {
            let name = to_chr_vec(spec)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            return self.search_name_to_env_id(&name);
        }
        Err(rt_err("invalid environment argument").into())
    }

    /// Maps a 1-based `search()` position (`1 == .GlobalEnv`, `N == package:base`) to its `env_id`.
    ///
    /// # Arguments
    /// * `pos_1based` - 1-based index into `search()`.
    ///
    /// # Returns
    /// Matching `env_id`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `pos_1based` is outside `1..=search().len()`.
    pub fn search_pos_to_env_id(&self, pos_1based: i32) -> FlowResult<u32> {
        if pos_1based == 1 {
            return Ok(Self::GLOBAL_ENV);
        }
        let total = i32::try_from(self.namespaces.search_entries.len().saturating_add(2))
            .unwrap_or(i32::MAX);
        if pos_1based < 1 || pos_1based > total {
            return Err(rt_err(format!("invalid 'pos' argument ({pos_1based})")).into());
        }
        if pos_1based == total {
            return Ok(Self::BASE_ENV);
        }
        let idx = usize::try_from(pos_1based.saturating_sub(2)).unwrap_or(0);
        Ok(self
            .namespaces
            .search_entries
            .get(idx)
            .map_or(Self::BASE_ENV, |e| e.env_id))
    }

    /// Maps a `search()` entry name (`".GlobalEnv"`, `"package:stats"`, `"package:base"`) to its `env_id`.
    ///
    /// Hydrates lazy default-attached standard packages on first `as.environment("package:<std>")` lookup
    /// so `ls("package:stats")` and `get("rnorm", "package:stats")` see the full export set!
    ///
    /// # Arguments
    /// * `name` - Search-path entry name.
    ///
    /// # Returns
    /// Matching `env_id`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `name` is not on `search()`.
    pub fn search_name_to_env_id(&self, name: &str) -> FlowResult<u32> {
        if name == ".GlobalEnv" || name == "R_GlobalEnv" {
            return Ok(Self::GLOBAL_ENV);
        }
        if name == "package:base" || name == "base" {
            return Ok(Self::BASE_ENV);
        }
        if let Some(entry) = self
            .namespaces
            .search_entries
            .iter()
            .find(|e| e.entry_name == name)
        {
            return Ok(entry.env_id);
        }
        Err(rt_err(format!("no item called \"{name}\" on the search list")).into())
    }

    /// Hydrates a default-attached standard package shell if `env_id` belongs to an unhydrated `package:<std>` entry.
    ///
    /// # Arguments
    /// * `env_id` - Target environment id about to be inspected by `ls` / `get` / `exists` / `as.environment`.
    pub fn ensure_attached_std_hydrated(&mut self, env_id: u32) {
        let pkg_opt = self
            .namespaces
            .search_entries
            .iter()
            .find(|e| e.env_id == env_id)
            .and_then(|e| e.package_name.clone());
        if let Some(pkg) = pkg_opt
            && !self.namespaces.by_name.contains_key(&pkg)
        {
            let _ = self.load_namespace_by_name(&pkg, None);
        }
    }

    /// Returns the ordered `search()` entry names (`c(".GlobalEnv", ..., "package:base")`).
    ///
    /// # Returns
    /// Vector of search-path entry labels.
    #[must_use]
    pub fn current_search_names(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.namespaces.search_entries.len().saturating_add(2));
        out.push(".GlobalEnv".to_owned());
        for entry in &self.namespaces.search_entries {
            out.push(entry.entry_name.clone());
        }
        out.push("package:base".to_owned());
        out
    }

    /// Returns the ordered `searchpaths()` vector parallel to [`Self::current_search_names`].
    ///
    /// # Returns
    /// Vector of filesystem/virtual paths.
    #[must_use]
    pub fn current_search_paths(&self) -> Vec<String> {
        let mut out = Vec::with_capacity(self.namespaces.search_entries.len().saturating_add(2));
        out.push(".GlobalEnv".to_owned());
        for entry in &self.namespaces.search_entries {
            out.push(entry.path.clone());
        }
        out.push(StdPackageKind::Base.virtual_lib_dir());
        out
    }

    /// Attaches a loaded package namespace onto `search()` at 1-based `pos` (`>= 2`), supporting
    /// `include.only`, `exclude`, conflict warnings, `Depends` auto-attachment, and `.onAttach`.
    ///
    /// # Arguments
    /// * `pkg_name` - Package identifier.
    /// * `pos_1based` - Target 1-based search position (`2` inserts right after `.GlobalEnv`).
    /// * `lib_loc` - Optional `.libPaths()` override.
    /// * `include_only` - Optional whitelist of exported symbols (`E1402` if any is not exported!).
    /// * `exclude` - Optional blacklist of exported symbols.
    /// * `warn_conflicts` - Whether to signal masking message/warnings.
    /// * `attach_required` - Whether `Depends` packages should also be attached.
    /// * `augment_existing` - When `true` (R 4.5+ `use()`), augments an existing partial attachment cleanly.
    /// * `caller_env` - Active environment id for warning/message signaling.
    ///
    /// # Returns
    /// `Ok(())` once attached (or augmented).
    ///
    /// # Errors
    /// Propagates [`RookError::PackageNotFound`] (`E1401`), [`RookError::NamespaceExportMissing`] (`E1402`),
    /// [`RookError::NamespaceCycleDetected`] (`E1403`), or `.onAttach` errors.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn attach_package_to_search_path(
        &mut self,
        pkg_name: &str,
        pos_1based: usize,
        lib_loc: Option<&[String]>,
        include_only: Option<&[String]>,
        exclude: Option<&[String]>,
        warn_conflicts: bool,
        attach_required: bool,
        augment_existing: bool,
        caller_env: u32,
    ) -> FlowResult<()> {
        if pkg_name == "base" {
            return Ok(());
        }
        let ns_id = self.load_namespace_by_name(pkg_name, lib_loc)?;
        let (all_exports, ns_env, lib_dir, pkg_dir, depends_pkgs) =
            self.namespaces.get(ns_id).map_or_default(|ns| {
                let exps = self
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

        if let Some(inc) = include_only {
            for sym in inc {
                if !all_exports.contains(sym) {
                    return Err(RookError::NamespaceExportMissing {
                        package: pkg_name.to_owned(),
                        symbol: sym.clone(),
                    }
                    .into());
                }
            }
        }

        if attach_required {
            for dep_pkg in depends_pkgs {
                let already_attached = dep_pkg == "base"
                    || self
                        .namespaces
                        .search_entries
                        .iter()
                        .any(|e| e.package_name.as_deref() == Some(dep_pkg.as_str()));
                if !already_attached {
                    self.attach_package_to_search_path(
                        &dep_pkg,
                        pos_1based,
                        lib_loc,
                        None,
                        None,
                        warn_conflicts,
                        true,
                        false,
                        caller_env,
                    )?;
                }
            }
        }

        let selected: BTreeSet<String> = include_only.map_or_else(
            || {
                let mut set = all_exports;
                if let Some(exc) = exclude {
                    for s in exc {
                        set.remove(s);
                    }
                }
                set
            },
            |inc| inc.iter().cloned().collect(),
        );

        let entry_label = format!("package:{pkg_name}");
        if let Some(existing_idx) = self
            .namespaces
            .search_entries
            .iter()
            .position(|e| e.entry_name == entry_label)
        {
            if augment_existing {
                let att_eid = self
                    .namespaces
                    .search_entries
                    .get(existing_idx)
                    .map_or(0, |e| e.env_id);
                self.copy_exports_to_attached_env(ns_env, att_eid, &selected);
                let _ = self
                    .namespaces
                    .search_entries
                    .get_mut(existing_idx)
                    .map(|entry| {
                        if include_only.is_none() {
                            entry.included_only = None;
                        } else if let Some(ref mut cur_inc) = entry.included_only {
                            cur_inc.extend(selected);
                        }
                    });
            }
            return Ok(());
        }

        if warn_conflicts {
            let mut masked = Vec::new();
            for sym in &selected {
                let exists_earlier = self
                    .envs
                    .get(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
                    .is_some_and(|e| e.bindings.contains_key(sym))
                    || self.namespaces.search_entries.iter().any(|e| {
                        usize::try_from(e.env_id)
                            .ok()
                            .and_then(|i| self.envs.get(i))
                            .is_some_and(|env| env.bindings.contains_key(sym))
                    });
                if exists_earlier {
                    masked.push(sym.clone());
                }
            }
            if !masked.is_empty() {
                self.signal_message(
                    &format!(
                        "The following objects are masked by 'package:{pkg_name}': {}",
                        masked.join(", ")
                    ),
                    caller_env,
                )?;
            }
        }

        self.run_namespace_hook(ns_env, ".onAttach", &lib_dir, pkg_name)?;

        let att_eid = self.alloc_named_env(Some(Self::BASE_ENV), &entry_label, false);
        self.copy_exports_to_attached_env(ns_env, att_eid, &selected);
        self.update_env_slot(att_eid, |slot| slot.is_sealed = true);

        let insert_idx = pos_1based
            .saturating_sub(2)
            .min(self.namespaces.search_entries.len());
        self.namespaces.search_entries.insert(
            insert_idx,
            SearchPathEntry {
                entry_name: entry_label,
                package_name: Some(pkg_name.to_owned()),
                env_id: att_eid,
                path: pkg_dir,
                included_only: include_only.map(|_| selected),
            },
        );
        self.sync_search_path_parents();
        Ok(())
    }

    /// Copies `selected` bindings from `ns_env` into `att_eid`, bumping `base_guard_epoch` and
    /// `s3_dispatch_epoch` if any attached callable shadows a guarded primitive or dotted S3 method.
    ///
    /// # Arguments
    /// * `ns_env` - Source `PkgNamespaceEnv` id.
    /// * `att_eid` - Target attached `package:<pkg>` environment id.
    /// * `selected` - Symbols to copy.
    fn copy_exports_to_attached_env(
        &mut self,
        ns_env: u32,
        att_eid: u32,
        selected: &BTreeSet<String>,
    ) {
        let mut bump_base = false;
        let mut bump_s3 = false;
        let pairs: Vec<(String, VarSlot)> = self
            .envs
            .get(usize::try_from(ns_env).unwrap_or(usize::MAX))
            .map_or_default(|env| {
                selected
                    .iter()
                    .filter_map(|k| env.bindings.get(k).map(|v| (k.clone(), v.clone())))
                    .collect()
            });
        self.update_env_slot(att_eid, |att_slot| {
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
            self.base_guard_epoch.bump();
        }
        if bump_s3 {
            self.s3_dispatch_epoch.bump();
        }
    }

    /// Detaches an entry at 0-based `entry_idx` in `self.namespaces.search_entries`, running `.onDetach`
    /// (and optionally `unloadNamespace` when `unload == true`).
    ///
    /// # Arguments
    /// * `entry_idx` - 0-based index into `self.namespaces.search_entries`.
    /// * `unload` - Whether to also unload the backing namespace.
    ///
    /// # Returns
    /// Detached `RVal::Env`.
    ///
    /// # Errors
    /// Propagates `.onDetach` or `unloadNamespace` errors.
    fn detach_search_entry_at(&mut self, entry_idx: usize, unload: bool) -> FlowResult<RVal> {
        let pkg_opt = self
            .namespaces
            .search_entries
            .get(entry_idx)
            .and_then(|e| e.package_name.clone());
        if let Some(ref pkg) = pkg_opt
            && let Some(ns) = self.namespaces.get_by_name(pkg)
        {
            let ns_env = ns.ns_env_id;
            let pkg_dir = ns.pkg_dir.clone();
            self.run_namespace_teardown_hook(ns_env, ".onDetach", &pkg_dir)?;
        }
        let removed = self.namespaces.search_entries.remove(entry_idx);
        self.sync_search_path_parents();
        self.base_guard_epoch.bump();
        self.s3_dispatch_epoch.bump();
        if let Some(ref pkg) = pkg_opt
            && unload
        {
            self.unload_namespace_by_name(pkg)?;
        }
        Ok(RVal::Env(removed.env_id))
    }

    /// Unloads `pkg_name` from [`NamespaceArena`], detaching `package:<pkg>` if currently attached
    /// and running `.onUnload(libpath)`.
    ///
    /// # Arguments
    /// * `pkg_name` - Package name to unload.
    ///
    /// # Returns
    /// `Ok(())` on success (no-op if `pkg_name` is not currently loaded; refuses `"base"`).
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if attempting to unload `"base"` or if a loaded dependent imports `pkg_name`.
    pub fn unload_namespace_by_name(&mut self, pkg_name: &str) -> FlowResult<()> {
        if pkg_name == "base" {
            return Err(rt_err("namespace 'base' cannot be unloaded").into());
        }
        let Some(&ns_id) = self.namespaces.by_name.get(pkg_name) else {
            return Ok(());
        };
        if let Some(dep_user) = self.namespaces.records.iter().flatten().find(|other| {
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
        if let Some(att_idx) = self
            .namespaces
            .search_entries
            .iter()
            .position(|e| e.entry_name == att_label)
        {
            let _ = self.detach_search_entry_at(att_idx, false)?;
        }
        let (ns_env, pkg_dir) = self
            .namespaces
            .get(ns_id)
            .map_or_default(|ns| (ns.ns_env_id, ns.pkg_dir.clone()));
        self.run_namespace_teardown_hook(ns_env, ".onUnload", &pkg_dir)?;
        self.namespaces.by_name.remove(pkg_name);
        self.namespaces.clear_record(ns_id);
        Ok(())
    }

    /// Evaluates NSE special forms `library(...)`, `require(...)`, and `detach(...)` before argument
    /// evaluation so bare symbols (`library(stats)`, `detach(package:stats)`) work identically to R 4.6!
    ///
    /// # Arguments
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
        &mut self,
        op: &str,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut char_only = false;
        let mut eval_args: Vec<(Option<String>, RVal)> = Vec::with_capacity(raw_args.len());

        for (tag, expr) in raw_args {
            if tag.as_deref() == Some("character.only") {
                let v = self.eval_expr(expr, env_id)?.value;
                char_only = self.eval_scalar_cond(&v)?;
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
                    if first_untagged_seen {
                        false
                    } else {
                        first_untagged_seen = true;
                        true
                    }
                },
                |t| t == target_tag,
            );

            if is_target_arg && !char_only {
                let coerced = match &expr {
                    RVal::Symbol(sym) => RVal::scalar_str(sym.clone()),
                    RVal::Call(lc)
                        if op == "detach" && matches!(&lc.head, RVal::Symbol(h) if h == ":") =>
                    {
                        let (lhs, rhs) = extract_sym_or_str_arg(lc.args.first().map(|(_, v)| v))
                            .and_then(|l| {
                                extract_sym_or_str_arg(lc.args.get(1).map(|(_, v)| v))
                                    .map(|r| (l, r))
                            })?;
                        RVal::scalar_str(format!("{lhs}:{rhs}"))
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
                    | RVal::WeakRef(_) => self.eval_expr(&expr, env_id)?.value,
                };
                final_args.push((Some(target_tag.to_owned()), coerced));
            } else {
                let v = self.eval_expr(&expr, env_id)?.value;
                final_args.push((tag, v));
            }
        }
        self.eval_namespace_builtin(op, &final_args, env_id)
    }

    /// Dispatches all Phase 7 package, namespace, search-path, and environment introspection builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name from [`NAMESPACE_BUILTIN_NAMES`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1401`–`E1404` and runtime argument validation errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_namespace_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "search" => {
                let names = self.current_search_names().into_iter().map(Some).collect();
                Ok(EvalOutput::vis(RVal::chr_vec(names)))
            }
            "searchpaths" => {
                let paths = self.current_search_paths().into_iter().map(Some).collect();
                Ok(EvalOutput::vis(RVal::chr_vec(paths)))
            }
            ".libPaths" => self.eval_lib_paths_builtin(args),
            "loadedNamespaces" => {
                let mut names: Vec<String> = self.namespaces.by_name.keys().cloned().collect();
                if !names.iter().any(|s| s == "base") {
                    names.insert(0, "base".to_owned());
                }
                names.sort();
                Ok(EvalOutput::vis(RVal::chr_vec(
                    names.into_iter().map(Some).collect(),
                )))
            }
            "isNamespaceLoaded" => {
                let pkg = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "name", 0))?;
                let loaded = pkg == "base" || self.namespaces.by_name.contains_key(&pkg);
                Ok(EvalOutput::vis(RVal::scalar_bool(loaded)))
            }
            "loadNamespace" => {
                let pkg = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "package", 0))?;
                let lib_loc = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "lib.loc", 1))?;
                let ns_id = self.load_namespace_by_name(&pkg, lib_loc.as_deref())?;
                let target_env = self
                    .namespaces
                    .get(ns_id)
                    .map_or(Self::BASE_ENV, |n| n.ns_env_id);
                Ok(EvalOutput::vis(RVal::Env(target_env)))
            }
            "requireNamespace" => {
                let pkg = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "package", 0))?;
                let quietly =
                    self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "quietly", 1), false)?;
                if self.load_namespace_by_name(&pkg, None).is_ok() {
                    Ok(EvalOutput::vis(RVal::scalar_bool(true)))
                } else {
                    if !quietly {
                        self.signal_message(
                            &format!("Loading required namespace: {pkg} failed"),
                            env_id,
                        )?;
                    }
                    Ok(EvalOutput::vis(RVal::scalar_bool(false)))
                }
            }
            "unloadNamespace" => {
                let target = Self::req_arg(args, "ns", 0, "argument \"ns\" is missing")?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                self.unload_namespace_by_name(&pkg)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            "asNamespace" | "getNamespace" => {
                let target = match Self::arg_by_tag_or_pos(args, "ns", 0) {
                    Some(v) => v,
                    None => Self::req_arg(args, "name", 0, "missing namespace argument")?,
                };
                let base_ok =
                    self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "base.OK", 1), true)?;
                if let RVal::Env(eid) = target {
                    let is_base_ns =
                        Some(*eid) == self.namespaces.base_ns_env_id || *eid == Self::BASE_ENV;
                    if is_base_ns {
                        if !base_ok {
                            return Err(rt_err("operation not allowed on base namespace").into());
                        }
                        return Ok(EvalOutput::vis(RVal::Env(self.ensure_base_namespace_env())));
                    }
                    if self.namespaces.find_by_ns_env(*eid).is_some() {
                        return Ok(EvalOutput::vis(RVal::Env(*eid)));
                    }
                    return Err(rt_err("not a namespace").into());
                }
                let pkg = extract_sym_or_str_arg(Some(target))?;
                if pkg == "base" && !base_ok {
                    return Err(rt_err("operation not allowed on base namespace").into());
                }
                let ns_id = self.load_namespace_by_name(&pkg, None)?;
                let target_env = self
                    .namespaces
                    .get(ns_id)
                    .map_or(Self::BASE_ENV, |n| n.ns_env_id);
                Ok(EvalOutput::vis(RVal::Env(target_env)))
            }
            "isNamespace" => {
                let target = args.first().map_or(&RVal::Null, |(_, v)| v);
                let is_ns = if let RVal::Env(eid) = target {
                    Some(*eid) == self.namespaces.base_ns_env_id
                        || self.namespaces.find_by_ns_env(*eid).is_some()
                } else {
                    false
                };
                Ok(EvalOutput::vis(RVal::scalar_bool(is_ns)))
            }
            "getNamespaceName" | "getNamespaceVersion" => {
                let target = Self::req_arg(args, "ns", 0, "missing 'ns' argument")?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                let ns_id = self.load_namespace_by_name(&pkg, None)?;
                let out_str = self.namespaces.get(ns_id).map_or_default(|ns| {
                    if name == "getNamespaceName" {
                        ns.manifest.package.clone()
                    } else {
                        ns.manifest.version.canonical_dot_str()
                    }
                });
                let named_vec = RVal::Atomic(Rc::new(crate::value::VecBox::new(
                    AtomicStorage::Character(vec![Some(out_str)]),
                    RAttrs {
                        names: if name == "getNamespaceVersion" {
                            Some(vec![Some("version".to_owned())])
                        } else {
                            None
                        },
                        ..RAttrs::default()
                    },
                )));
                Ok(EvalOutput::vis(named_vec))
            }
            "getNamespaceExports" => {
                let target = Self::req_arg(args, "ns", 0, "missing 'ns' argument")?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                let ns_id = self.load_namespace_by_name(&pkg, None)?;
                let exps: Vec<Option<String>> = self
                    .namespaces
                    .get(ns_id)
                    .and_then(|ns| self.namespaces.exports_of(ns.lifecycle.exports_id()))
                    .map_or_default(|s| s.iter().cloned().map(Some).collect());
                Ok(EvalOutput::vis(RVal::chr_vec(exps)))
            }
            "getNamespaceImports" => {
                let target = Self::req_arg(args, "ns", 0, "missing 'ns' argument")?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                let ns_id = self.load_namespace_by_name(&pkg, None)?;
                let mut elems = Vec::new();
                let mut names = Vec::new();
                if pkg != "base" {
                    elems.push(RVal::scalar_bool(true));
                    names.push(Some("base".to_owned()));
                }
                let _ = self.namespaces.get(ns_id).map(|ns| {
                    for imp in &ns.spec.imports {
                        elems.push(RVal::scalar_bool(true));
                        names.push(Some(imp.package.clone()));
                    }
                    for (ipkg, syms) in &ns.spec.import_from {
                        let v = RVal::chr_vec(
                            syms.iter().map(|s| Some(s.exported_name.clone())).collect(),
                        );
                        elems.push(v);
                        names.push(Some(ipkg.clone()));
                    }
                });
                Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
            }
            "getExportedValue" => {
                let target = Self::req_arg(args, "ns", 0, "missing 'ns' argument")?;
                let sym = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "name", 1))?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                if pkg == "base" {
                    return Ok(EvalOutput::vis(
                        self.lookup_var_direct_in_env(Self::BASE_ENV, &sym)?,
                    ));
                }
                let ns_id = self.load_namespace_by_name(&pkg, None)?;
                Ok(EvalOutput::vis(
                    self.get_exported_namespace_value(ns_id, &pkg, &sym)?,
                ))
            }
            "attachNamespace" => {
                let target = Self::req_arg(args, "ns", 0, "missing 'ns' argument")?;
                let pkg = self.resolve_ns_name_from_arg(target)?;
                let pos = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "pos", 1), env_id)?
                    .unwrap_or(2)
                    .max(2);
                let exclude = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "exclude", 3))?;
                let include_only =
                    parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "include.only", 4))?;
                let eid = self
                    .attach_package_to_search_path(
                        &pkg,
                        pos,
                        None,
                        include_only.as_deref(),
                        exclude.as_deref(),
                        true,
                        false,
                        false,
                        env_id,
                    )
                    .and_then(|()| self.search_name_to_env_id(&format!("package:{pkg}")))?;
                Ok(EvalOutput::invis(RVal::Env(eid)))
            }
            "library" | "require" => self.eval_library_or_require(name == "require", args, env_id),
            "use" => {
                if !self
                    .lang_version
                    .supports(rook_core::RLanguageVersion::R4_5)
                {
                    return Err(crate::value::EvalFlow::Error(
                        rook_error::RookError::FeatureRequiresNewerRVersion {
                            feature: "base 'use()' fine-grained package import",
                            required: rook_core::RLanguageVersion::R4_5,
                            selected: self.lang_version,
                            span: rook_core::Span::point(
                                rook_core::FileId::MIN,
                                rook_core::BytePos::ZERO,
                            ),
                        },
                    ));
                }
                self.eval_r46_use_builtin(args, env_id)
            }
            "attach" => self.eval_attach_builtin(args, env_id),
            "detach" => self.eval_detach_builtin(args),
            "find.package" | "path.package" => {
                self.eval_find_or_path_package(name == "path.package", args, env_id)
            }
            "system.file" => self.eval_system_file_builtin(args),
            "packageVersion" => {
                let pkg = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "pkg", 0))?;
                let lib_loc = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "lib.loc", 1))?;
                let manifest = self.read_package_manifest_only(&pkg, lib_loc.as_deref())?;
                Ok(EvalOutput::vis(build_numeric_version_rval(
                    &[manifest.version],
                    true,
                )))
            }
            "package_version" | "numeric_version" => {
                let x = Self::req_arg(args, "x", 0, "argument \"x\" is missing")?;
                let strict = self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "strict", 1), true)?;
                let chrs = to_chr_vec(x)?;
                let mut parsed = Vec::with_capacity(chrs.len());
                for opt_s in chrs {
                    if let Some(s) = opt_s {
                        match PackageVersion::parse(&s) {
                            Ok(pv) => parsed.push(pv),
                            Err(e) if strict => return Err(e.into()),
                            Err(_) => parsed.push(PackageVersion {
                                components: Vec::new(),
                                raw: String::new(),
                            }),
                        }
                    } else if strict {
                        return Err(rt_err("invalid version specification 'NA'").into());
                    } else {
                        parsed.push(PackageVersion {
                            components: Vec::new(),
                            raw: String::new(),
                        });
                    }
                }
                Ok(EvalOutput::vis(build_numeric_version_rval(
                    &parsed,
                    name == "package_version",
                )))
            }
            "as.character.numeric_version" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let vers = coerce_to_package_versions(x)?;
                let out: Vec<Option<String>> = vers
                    .into_iter()
                    .map(|opt| {
                        opt.filter(|p| !p.components.is_empty())
                            .map(|p| p.canonical_dot_str())
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::chr_vec(out)))
            }
            "print.numeric_version" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let vers = coerce_to_package_versions(&x)?;
                let strs: Vec<String> = vers
                    .into_iter()
                    .map(|opt| {
                        opt.filter(|p| !p.components.is_empty()).map_or_else(
                            || "<NA>".to_owned(),
                            |p| format!("'{}'", p.canonical_dot_str()),
                        )
                    })
                    .collect();
                if !strs.is_empty() {
                    self.emit_stdout_str(&format!("[1] {}\n", strs.join(" ")));
                }
                Ok(EvalOutput::invis(x))
            }
            "[[.numeric_version" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let idx = self
                    .opt_usize_arg(args.get(1).map(|(_, v)| v), env_id)?
                    .unwrap_or(1);
                let RVal::List(lb) = x else {
                    return Err(rt_err("invalid numeric_version object").into());
                };
                let Some(elem) = lb.elems.get(idx.saturating_sub(1)).cloned() else {
                    return Err(rt_err("subscript out of bounds").into());
                };
                let cls = lb.attrs.class.clone();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems: vec![elem],
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        class: cls,
                        ..RAttrs::default()
                    },
                }))))
            }
            "Ops.numeric_version" => self.eval_ops_numeric_version(args),
            "packageDescription" => self.eval_package_description_builtin(args, env_id),
            "print.packageDescription" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::List(lb) = &x
                    && let Some(ref nms) = lb.attrs.names
                {
                    for (i, el) in lb.elems.iter().enumerate() {
                        let k = nms.get(i).and_then(Option::as_deref).unwrap_or("");
                        let v = to_chr_vec(el)
                            .ok()
                            .and_then(|c| c.first().cloned().flatten())
                            .unwrap_or_else(|| "NA".to_owned());
                        self.emit_stdout_str(&format!("{k}: {v}\n"));
                    }
                }
                Ok(EvalOutput::invis(x))
            }
            "data" => self.eval_data_builtin(args, env_id),
            "assign" => self.eval_assign_builtin(args, env_id),
            "environmentName" => {
                let target = args.first().map_or(&RVal::Null, |(_, v)| v);
                let RVal::Env(eid) = target else {
                    return Ok(EvalOutput::vis(RVal::scalar_str("")));
                };
                Ok(EvalOutput::vis(RVal::scalar_str(
                    self.environment_display_name(*eid),
                )))
            }
            "parent.env" => {
                let target = args.first().map_or(&RVal::Null, |(_, v)| v);
                let RVal::Env(eid) = target else {
                    return Err(rt_err("argument is not an environment").into());
                };
                if *eid == Self::EMPTY_ENV {
                    return Err(rt_err("the empty environment has no parent").into());
                }
                let parent_id = usize::try_from(*eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .and_then(|e| e.parent)
                    .unwrap_or(Self::EMPTY_ENV);
                Ok(EvalOutput::vis(RVal::Env(parent_id)))
            }
            "parent.env<-" => {
                let target = Self::arg_by_tag_or_pos(args, "env", 0).unwrap_or(&RVal::Null);
                let val = Self::arg_by_tag_or_pos(args, "value", 1).unwrap_or(&RVal::Null);
                let RVal::Env(eid) = target else {
                    return Err(rt_err("argument is not an environment").into());
                };
                let RVal::Env(new_parent) = val else {
                    return Err(rt_err("parent must be an environment").into());
                };
                if *eid == Self::EMPTY_ENV || *eid == Self::BASE_ENV {
                    return Err(rt_err("cannot set parent of empty or base environment").into());
                }
                self.check_env_mutable(*eid, "<parent.env>")?;
                let mut check = Some(*new_parent);
                while let Some(cur) = check {
                    if cur == *eid {
                        return Err(rt_err("cycles in parent.env chain are not allowed").into());
                    }
                    check = usize::try_from(cur)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .and_then(|e| e.parent);
                }
                self.update_env_slot(*eid, |slot| slot.parent = Some(*new_parent));
                Ok(EvalOutput::vis(RVal::Env(*eid)))
            }
            "list2env" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let RVal::List(lb) = x else {
                    return Err(rt_err("first argument must be a named list").into());
                };
                let target_eid = match Self::arg_by_tag_or_pos(args, "envir", 1) {
                    None | Some(RVal::Null | RVal::MissingArg) => {
                        let p_eid = match Self::arg_by_tag_or_pos(args, "parent", 2) {
                            None | Some(RVal::Null | RVal::MissingArg) => env_id,
                            Some(pv) => self.resolve_env_or_search_arg(pv)?,
                        };
                        self.alloc_env(Some(p_eid))
                    }
                    Some(ev) => self.resolve_env_or_search_arg(ev)?,
                };
                self.check_env_mutable(target_eid, "<list2env>")?;
                if let Some(ref nms) = lb.attrs.names {
                    for (i, elem) in lb.elems.iter().enumerate() {
                        if let Some(Some(k)) = nms.get(i)
                            && !k.is_empty()
                        {
                            self.set_var(target_eid, k.clone(), elem.clone());
                        }
                    }
                }
                Ok(EvalOutput::vis(RVal::Env(target_eid)))
            }
            "as.list.environment" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let RVal::Env(eid) = x else {
                    return Err(rt_err("argument is not an environment").into());
                };
                let all_names =
                    self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "all.names", 1), false)?;
                self.ensure_attached_std_hydrated(*eid);
                let keys: Vec<String> = usize::try_from(*eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .map_or_default(|e| {
                        e.bindings
                            .keys()
                            .filter(|k| all_names || !k.starts_with('.'))
                            .cloned()
                            .collect()
                    });
                let mut elems = Vec::with_capacity(keys.len());
                let mut names = Vec::with_capacity(keys.len());
                for k in keys {
                    elems.push(self.lookup_var_direct_in_env(*eid, &k)?);
                    names.push(Some(k));
                }
                Ok(EvalOutput::vis(RVal::list_with_names(
                    elems,
                    (!names.is_empty()).then_some(names),
                )))
            }
            "stopifnot" => {
                for (tag, val) in args {
                    if tag.as_deref() == Some("local") {
                        continue;
                    }
                    let lgls = crate::coerce::to_lgl_vec(val)?;
                    if lgls.is_empty() || lgls.iter().any(|l| *l != RLogical::True) {
                        return Err(rt_err("stopifnot() assertion is not all TRUE").into());
                    }
                }
                Ok(EvalOutput::invis(RVal::Null))
            }
            ".rook_load_dataset" => {
                let ds_name = extract_sym_or_str_arg(args.first().map(|(_, v)| v))?;
                let Some(kind) = DatasetKind::from_name(&ds_name) else {
                    return Err(rt_err(format!("unknown clean-room dataset '{ds_name}'")).into());
                };
                Ok(EvalOutput::vis(kind.materialize()))
            }
            _ => self.eval_cmrg_step_builtin(args, env_id),
        }
    }

    /// Evaluates `.rook_cmrg_step(seed, is_substream)` for `parallel::nextRNGStream` / `nextRNGSubStream`.
    ///
    /// # Arguments
    /// * `args` - `[seed_int_vec, is_substream_bool]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Stepped `.Random.seed` integer vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::InvalidRngSeedState`] (`E1201`) if `seed` is not a valid `L'Ecuyer-CMRG` seed vector.
    fn eval_cmrg_step_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let seed_val = args.first().map_or(&RVal::Null, |(_, v)| v);
        let is_sub = self.opt_bool_arg(args.get(1).map(|(_, v)| v), false)?;
        let mut warns = Vec::new();
        let ints = to_int_vec(seed_val, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let mut rng_state = rook_rt::SessionRng::from_random_seed_ints(&ints)?;
        let rook_rt::RngCoreState::LEcuyerCmrg(ref cmrg) = rng_state.core else {
            return Err(RookError::InvalidRngSeedState {
                reason: "nextRNGStream/nextRNGSubStream requires an \"L'Ecuyer-CMRG\" .Random.seed"
                    .to_owned(),
            }
            .into());
        };
        let next_cmrg = if is_sub {
            cmrg.next_substream()
        } else {
            cmrg.next_stream()
        };
        rng_state.core = rook_rt::RngCoreState::LEcuyerCmrg(next_cmrg);
        Ok(EvalOutput::vis(RVal::int_vec(
            rng_state.to_random_seed_ints(),
        )))
    }

    /// Resolves a namespace argument (`RVal::Env` or package name string) into its canonical package name.
    ///
    /// # Arguments
    /// * `target` - Environment or character string [`RVal`].
    ///
    /// # Returns
    /// Canonical package name string.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `target` is neither a namespace environment nor a character name.
    fn resolve_ns_name_from_arg(&self, target: &RVal) -> FlowResult<String> {
        if let RVal::Env(eid) = target {
            if Some(*eid) == self.namespaces.base_ns_env_id || *eid == Self::BASE_ENV {
                return Ok("base".to_owned());
            }
            if let Some(ns) = self.namespaces.find_by_ns_env(*eid) {
                return Ok(ns.manifest.package.clone());
            }
            return Err(rt_err("argument is not a namespace environment").into());
        }
        extract_sym_or_str_arg(Some(target))
    }

    /// Evaluates `.libPaths(new, include.site = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Optional `new` character vector of directories.
    ///
    /// # Returns
    /// Character vector of active `.libPaths()` (invisible when `new` is supplied, visible otherwise).
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_lib_paths_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let new_opt =
            Self::arg_by_tag_or_pos(args, "new", 0).filter(|v| !matches!(v, RVal::MissingArg));
        let updated = new_opt.is_some();
        if let Some(nv) = new_opt {
            let mut next_paths = Vec::new();
            for dir in to_chr_vec(nv)?.into_iter().flatten() {
                let resolved = self.io_host.vfs.resolve_path(&dir);
                if (resolved == VIRTUAL_SYSTEM_LIB
                    || self
                        .io_host
                        .vfs
                        .metadata(&resolved)
                        .is_some_and(|m| m.is_dir))
                    && !next_paths.contains(&resolved)
                {
                    next_paths.push(resolved);
                }
            }
            if !next_paths.iter().any(|p| p == VIRTUAL_SYSTEM_LIB) {
                next_paths.push(VIRTUAL_SYSTEM_LIB.to_owned());
            }
            self.namespaces.lib_paths = next_paths;
        }
        let res = RVal::chr_vec(
            self.namespaces
                .lib_paths
                .iter()
                .cloned()
                .map(Some)
                .collect(),
        );
        Ok(if updated {
            EvalOutput::invis(res)
        } else {
            EvalOutput::vis(res)
        })
    }

    /// Evaluates `library(...)` and `require(...)`.
    ///
    /// # Arguments
    /// * `is_require` - `true` for `require()`, `false` for `library()`.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Attached package list (`library`) or `invisible(TRUE/FALSE)` (`require` / `logical.return = TRUE`).
    ///
    /// # Errors
    /// Propagates `E1401`–`E1404` (or converts `E1401` to warning + `FALSE` when `logical_return` is enabled).
    fn eval_library_or_require(
        &mut self,
        is_require: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some(pkg_arg) = Self::arg_by_tag_or_pos(args, "package", 0)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        else {
            if is_require {
                return Err(rt_err("argument \"package\" is missing, with no default").into());
            }
            let attached: Vec<Option<String>> = self
                .current_search_names()
                .into_iter()
                .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
                .map(Some)
                .collect();
            return Ok(EvalOutput::vis(RVal::chr_vec(attached)));
        };

        let pkg = extract_sym_or_str_arg(Some(pkg_arg))?;
        let pos = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "pos", 2), env_id)?
            .unwrap_or(2)
            .max(2);
        let lib_loc = parse_optional_str_vec(Self::arg_by_tag_or_pos(
            args,
            "lib.loc",
            if is_require { 1 } else { 3 },
        ))?;
        let logical_return = is_require
            || self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "logical.return", 5), false)?;
        let quietly = self.opt_bool_arg(
            Self::arg_by_tag_or_pos(args, "quietly", if is_require { 2 } else { 7 }),
            false,
        )?;
        let warn_conflicts = self.opt_bool_arg(
            Self::arg_by_tag_or_pos(args, "warn.conflicts", if is_require { 3 } else { 6 }),
            true,
        )? && !quietly;
        let exclude = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "exclude", 10))?;
        let include_only =
            parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "include.only", 11))?;
        let attach_required =
            self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "attach.required", 12), true)?;

        let res = self.attach_package_to_search_path(
            &pkg,
            pos,
            lib_loc.as_deref(),
            include_only.as_deref(),
            exclude.as_deref(),
            warn_conflicts,
            attach_required,
            false,
            env_id,
        );
        match res {
            Ok(()) => {
                if logical_return {
                    Ok(EvalOutput::invis(RVal::scalar_bool(true)))
                } else {
                    let attached: Vec<Option<String>> = self
                        .current_search_names()
                        .into_iter()
                        .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
                        .map(Some)
                        .collect();
                    Ok(EvalOutput::invis(RVal::chr_vec(attached)))
                }
            }
            Err(EvalFlow::Error(RookError::PackageNotFound { package })) if logical_return => {
                if !quietly {
                    self.signal_warning(
                        &format!("there is no package called '{package}'"),
                        env_id,
                    )?;
                }
                Ok(EvalOutput::invis(RVal::scalar_bool(false)))
            }
            Err(err) => Err(err),
        }
    }

    /// Evaluates R 4.5–4.6 `use(package, include.only)` fine-grained conflict-safe package import!
    ///
    /// Requires `package` to be a `character(1)` string (`is.character(package) && length(package) == 1L`),
    /// verifies every symbol in `include.only` is exported (`E1402`), attaches or augments `package:<pkg>`
    /// at `pos = 2L`, and returns `invisible(TRUE)`.
    ///
    /// # Arguments
    /// * `args` - `[package, include.only]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::scalar_bool(true))`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `package` is not `character(1)`, or propagates `E1401`–`E1403`.
    fn eval_r46_use_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let pkg_val = Self::req_arg(
            args,
            "package",
            0,
            "argument \"package\" is missing, with no default",
        )?;
        if pkg_val.typeof_str() != "character" || pkg_val.r_len_u64() != 1 {
            return Err(rt_err("'package' must be a character string of length 1").into());
        }
        let pkg = extract_sym_or_str_arg(Some(pkg_val))?;
        let include_only =
            parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "include.only", 1))?;
        self.attach_package_to_search_path(
            &pkg,
            2,
            None,
            include_only.as_deref(),
            None,
            true,
            false,
            true,
            env_id,
        )?;
        Ok(EvalOutput::invis(RVal::scalar_bool(true)))
    }

    /// Evaluates `attach(what, pos = 2L, name = ..., warn.conflicts = TRUE)` for `list`, `data.frame`, or `environment`.
    ///
    /// # Arguments
    /// * `args` - `[what, pos, name, warn.conflicts]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Newly attached `RVal::Env` (invisible).
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `what` is not a list, data.frame, environment, or `.RData` file.
    fn eval_attach_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let what = Self::req_arg(args, "what", 0, "argument \"what\" is missing")?;
        let pos = self
            .opt_usize_arg(Self::arg_by_tag_or_pos(args, "pos", 1), env_id)?
            .unwrap_or(2)
            .max(2);
        let label = Self::arg_by_tag_or_pos(args, "name", 2)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_else(|| "attached_env".to_owned());
        let att_eid = self.alloc_named_env(Some(Self::BASE_ENV), &label, false);

        match what {
            RVal::List(lb) => {
                if let Some(ref nms) = lb.attrs.names {
                    for (i, el) in lb.elems.iter().enumerate() {
                        if let Some(Some(k)) = nms.get(i)
                            && !k.is_empty()
                        {
                            self.set_var(att_eid, k.clone(), el.clone());
                        }
                    }
                }
            }
            RVal::Env(src_eid) => {
                let pairs: Vec<(String, VarSlot)> = usize::try_from(*src_eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .map_or_default(|e| {
                        e.bindings
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect()
                    });
                self.update_env_slot(att_eid, |slot| {
                    for (k, v) in pairs {
                        slot.bindings.insert(k, v);
                    }
                });
            }
            _ if what.typeof_str() == "character" => {
                let path = extract_sym_or_str_arg(Some(what))?;
                let _ = self.eval_sys_or_rds_builtin(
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
            .min(self.namespaces.search_entries.len());
        self.namespaces.search_entries.insert(
            insert_idx,
            SearchPathEntry {
                entry_name: label.clone(),
                package_name: None,
                env_id: att_eid,
                path: label,
                included_only: None,
            },
        );
        self.sync_search_path_parents();
        self.base_guard_epoch.bump();
        self.s3_dispatch_epoch.bump();
        Ok(EvalOutput::invis(RVal::Env(att_eid)))
    }

    /// Evaluates `detach(name, pos = 2L, unload = FALSE, character.only = FALSE, force = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    ///
    /// # Returns
    /// Detached `RVal::Env` (invisible).
    ///
    /// # Errors
    /// Rejects detaching `.GlobalEnv` (`pos = 1`) or `package:base`.
    fn eval_detach_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let unload = self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "unload", 2), false)?;
        let name_opt = Self::arg_by_tag_or_pos(args, "name", 0)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));

        let entry_idx = if let Some(nv) = name_opt {
            if matches!(nv.typeof_str(), "integer" | "double") {
                let mut warns = Vec::new();
                let pos = to_int_vec(nv, &mut warns)
                    .unwrap_or_default()
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(0);
                self.validate_detachable_pos(pos)?
            } else {
                let lbl = extract_sym_or_str_arg(Some(nv))?;
                if lbl == ".GlobalEnv" || lbl == "package:base" {
                    return Err(rt_err(
                        "detaching \"package:base\" or \".GlobalEnv\" is not allowed",
                    )
                    .into());
                }
                let Some(idx) = self
                    .namespaces
                    .search_entries
                    .iter()
                    .position(|e| e.entry_name == lbl)
                else {
                    return Err(rt_err(format!("invalid 'name' argument (\"{lbl}\")")).into());
                };
                idx
            }
        } else {
            let pos = match Self::arg_by_tag_or_pos(args, "pos", 1) {
                None | Some(RVal::MissingArg | RVal::Null) => 2,
                Some(v) => {
                    let mut warns = Vec::new();
                    to_int_vec(v, &mut warns)?
                        .first()
                        .and_then(|i| i.to_finite_i32())
                        .unwrap_or(0)
                }
            };
            self.validate_detachable_pos(pos)?
        };

        let env_val = self.detach_search_entry_at(entry_idx, unload)?;
        Ok(EvalOutput::invis(env_val))
    }

    /// Validates a 1-based `detach(pos = ...)` argument and maps it to a 0-based `search_entries` index.
    ///
    /// # Arguments
    /// * `pos` - 1-based `search()` position.
    ///
    /// # Returns
    /// 0-based index into `self.namespaces.search_entries`.
    ///
    /// # Errors
    /// Rejects `pos == 1` (`.GlobalEnv`), `pos == N` (`package:base`), or out-of-bounds indices.
    fn validate_detachable_pos(&self, pos: i32) -> FlowResult<usize> {
        let total = i32::try_from(self.namespaces.search_entries.len().saturating_add(2))
            .unwrap_or(i32::MAX);
        if pos == 1 || pos == total {
            return Err(
                rt_err("detaching \"package:base\" or \".GlobalEnv\" is not allowed").into(),
            );
        }
        if pos < 2 || pos >= total {
            return Err(rt_err(format!("invalid 'pos' argument ({pos})")).into());
        }
        Ok(usize::try_from(pos.saturating_sub(2)).unwrap_or(0))
    }

    /// Evaluates `find.package(package, lib.loc = NULL, quiet = FALSE)` and `path.package(package, quiet = FALSE)`.
    ///
    /// # Arguments
    /// * `loaded_only` - `true` for `path.package` (searches loaded/attached packages), `false` for `find.package`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Character vector of resolved package directory paths.
    ///
    /// # Errors
    /// Returns [`RookError::PackageNotFound`] (`E1401`) when `quiet == FALSE` and a package is not found.
    fn eval_find_or_path_package(
        &self,
        loaded_only: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let quiet = self.opt_bool_arg(
            Self::arg_by_tag_or_pos(args, "quiet", if loaded_only { 1 } else { 2 }),
            false,
        )?;
        let pkgs: Vec<String> = match Self::arg_by_tag_or_pos(args, "package", 0) {
            None | Some(RVal::Null | RVal::MissingArg) => self
                .current_search_names()
                .into_iter()
                .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
                .collect(),
            Some(v) => to_chr_vec(v)?.into_iter().flatten().collect(),
        };
        let lib_loc = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "lib.loc", 1))?;
        let search_libs = lib_loc.unwrap_or_else(|| self.namespaces.lib_paths.clone());

        let mut found = Vec::new();
        let _ = env_id;
        for pkg in pkgs {
            if loaded_only {
                if let Some(ns) = self.namespaces.get_by_name(&pkg) {
                    found.push(Some(ns.pkg_dir.clone()));
                } else if let Some(std_k) = StdPackageKind::from_name(&pkg)
                    && self
                        .namespaces
                        .search_entries
                        .iter()
                        .any(|e| e.package_name.as_deref() == Some(pkg.as_str()))
                {
                    found.push(Some(std_k.virtual_lib_dir()));
                } else if pkg == "base" {
                    found.push(Some(StdPackageKind::Base.virtual_lib_dir()));
                } else if !quiet {
                    return Err(rt_err(format!("none of the packages ('{pkg}') are loaded")).into());
                }
            } else if let Some(dir) = self.locate_package_dir(&pkg, &search_libs) {
                found.push(Some(dir));
            } else if !quiet {
                return Err(RookError::PackageNotFound { package: pkg }.into());
            }
        }
        Ok(EvalOutput::vis(RVal::chr_vec(found)))
    }

    /// Locates the installation directory of `pkg` across `search_libs` without loading its namespace.
    ///
    /// # Arguments
    /// * `pkg` - Package name.
    /// * `search_libs` - Library roots.
    ///
    /// # Returns
    /// `Some(pkg_dir)` if found, `None` otherwise.
    #[must_use]
    pub fn locate_package_dir(&self, pkg: &str, search_libs: &[String]) -> Option<String> {
        if let Some(ns) = self.namespaces.get_by_name(pkg)
            && search_libs.contains(&ns.lib_path)
        {
            return Some(ns.pkg_dir.clone());
        }
        for lib in search_libs {
            let candidate = format!("{lib}/{pkg}");
            let desc = format!("{candidate}/DESCRIPTION");
            let rk = format!("{candidate}/R/{pkg}.rookpkg");
            let direct_rk = format!("{lib}/{pkg}.rookpkg");
            if self.io_host.vfs.metadata(&desc).is_some()
                || self.io_host.vfs.metadata(&rk).is_some()
                || self.io_host.vfs.metadata(&direct_rk).is_some()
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
    /// * `pkg` - Package name.
    /// * `lib_loc` - Optional `.libPaths()` override.
    ///
    /// # Returns
    /// Parsed [`PackageManifest`].
    ///
    /// # Errors
    /// Returns [`RookError::PackageNotFound`] (`E1401`) if not installed.
    fn read_package_manifest_only(
        &self,
        pkg: &str,
        lib_loc: Option<&[String]>,
    ) -> FlowResult<PackageManifest> {
        if lib_loc.is_none()
            && let Some(ns) = self.namespaces.get_by_name(pkg)
        {
            return Ok(ns.manifest.clone());
        }
        let search_libs =
            lib_loc.map_or_else(|| self.namespaces.lib_paths.clone(), <[String]>::to_vec);
        self.discover_package_source(pkg, &search_libs)
            .map(|src| match src {
                DiscoveredPackageSource::BundledStd(std_k) => std_k.manifest(),
                DiscoveredPackageSource::PrecompiledArchive { archive, .. } => archive.manifest,
                DiscoveredPackageSource::SourceDirectory { manifest, .. } => *manifest,
            })
    }

    /// Evaluates `system.file(..., package = "base", lib.loc = NULL, mustWork = FALSE)`.
    ///
    /// Resolves files across `<pkg_dir>/<subpath>`, `<pkg_dir>/inst/<subpath>`, and embedded
    /// `.rookpkg` `package_files` (`""` when missing unless `mustWork = TRUE`).
    ///
    /// # Arguments
    /// * `args` - Variadic path components plus `package`, `lib.loc`, `mustWork`.
    ///
    /// # Returns
    /// Resolved path string [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `mustWork = TRUE` and no matching file exists.
    fn eval_system_file_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut pkg = "base".to_owned();
        let mut lib_loc: Option<Vec<String>> = None;
        let mut must_work = false;
        let mut segments: Vec<String> = Vec::new();

        for (tag, val) in args {
            match tag.as_deref() {
                Some("package") => pkg = extract_sym_or_str_arg(Some(val))?,
                Some("lib.loc") => lib_loc = parse_optional_str_vec(Some(val))?,
                Some("mustWork") => must_work = self.eval_scalar_cond(val)?,
                _ => {
                    for s in to_chr_vec(val)?.into_iter().flatten() {
                        if !s.is_empty() {
                            segments.push(s);
                        }
                    }
                }
            }
        }

        let search_libs = lib_loc.unwrap_or_else(|| self.namespaces.lib_paths.clone());
        let Some(pkg_dir) = self.locate_package_dir(&pkg, &search_libs) else {
            if must_work {
                return Err(rt_err(format!("no file found in package '{pkg}'")).into());
            }
            return Ok(EvalOutput::vis(RVal::scalar_str("")));
        };
        if segments.is_empty() {
            return Ok(EvalOutput::vis(RVal::scalar_str(pkg_dir)));
        }

        let rel = segments.join("/");
        let direct = format!("{pkg_dir}/{rel}");
        if self.io_host.vfs.metadata(&direct).is_some() {
            return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
        }
        let inst_candidate = format!("{pkg_dir}/inst/{rel}");
        if self.io_host.vfs.metadata(&inst_candidate).is_some() {
            return Ok(EvalOutput::vis(RVal::scalar_str(inst_candidate)));
        }
        if pkg_dir.starts_with(VIRTUAL_SYSTEM_LIB) && rel == "DESCRIPTION" {
            return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
        }
        let _ = self.load_namespace_by_name(&pkg, Some(&search_libs));
        if let Some(ns) = self.namespaces.get_by_name(&pkg)
            && (ns.embedded_files.contains_key(&rel)
                || ns.embedded_files.contains_key(&format!("inst/{rel}")))
        {
            return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
        }

        if must_work {
            Err(rt_err(format!("no file '{rel}' found in package '{pkg}'")).into())
        } else {
            Ok(EvalOutput::vis(RVal::scalar_str("")))
        }
    }

    /// Evaluates `Ops.numeric_version` (`==`, `!=`, `<`, `<=`, `>`, `>=`) between `"numeric_version"` and strings!
    ///
    /// # Arguments
    /// * `args` - `[lhs, rhs]`.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates version parse errors on malformed RHS strings.
    fn eval_ops_numeric_version(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let op = self
            .builtin_s3_generic_stack
            .last()
            .map_or("==", String::as_str);
        let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let (lv, rv) = coerce_to_package_versions(lhs)
            .and_then(|l| coerce_to_package_versions(rhs).map(|r| (l, r)))?;
        if lv.is_empty() || rv.is_empty() {
            return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
        }
        let n = lv.len().max(rv.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let l_opt = lv
                .get(i.checked_rem(lv.len()).unwrap_or(0))
                .and_then(Option::as_ref);
            let r_opt = rv
                .get(i.checked_rem(rv.len()).unwrap_or(0))
                .and_then(Option::as_ref);
            let (Some(a), Some(b)) = (l_opt, r_opt) else {
                out.push(RLogical::Na);
                continue;
            };
            let res = match op {
                "==" => a == b,
                "!=" => a != b,
                "<" => a < b,
                "<=" => a <= b,
                ">" => a > b,
                ">=" => a >= b,
                _ => {
                    return Err(rt_err(format!(
                        "operator '{op}' not meaningful for package_version"
                    ))
                    .into());
                }
            };
            out.push(RLogical::from_bool(res));
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `packageDescription(pkg, lib.loc = NULL, fields = NULL, drop = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - `[pkg, lib.loc, fields, drop]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `"packageDescription"` named list (or scalar string when `length(fields) == 1 && drop == TRUE`, or `NA` on missing package).
    ///
    /// # Errors
    /// Propagates argument coercion errors.
    fn eval_package_description_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let pkg = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "pkg", 0))?;
        let lib_loc = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "lib.loc", 1))?;
        let fields = parse_optional_str_vec(Self::arg_by_tag_or_pos(args, "fields", 2))?;
        let drop = self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "drop", 3), true)?;

        let Ok(manifest) = self.read_package_manifest_only(&pkg, lib_loc.as_deref()) else {
            self.signal_warning(&format!("no package '{pkg}' was found"), env_id)?;
            return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::Na)));
        };

        if let Some(req_fields) = fields {
            if req_fields.len() == 1 && drop {
                let f0 = req_fields.first().map_or("", String::as_str);
                let val = manifest.raw_fields.get(f0).cloned();
                return Ok(EvalOutput::vis(RVal::chr_vec(vec![val])));
            }
            let mut elems = Vec::with_capacity(req_fields.len());
            let mut names = Vec::with_capacity(req_fields.len());
            for f in req_fields {
                let val = manifest.raw_fields.get(&f).cloned();
                elems.push(RVal::chr_vec(vec![val]));
                names.push(Some(f));
            }
            return Ok(EvalOutput::vis(make_pkg_desc_list(elems, names)));
        }

        let mut elems = Vec::with_capacity(manifest.raw_fields.len());
        let mut names = Vec::with_capacity(manifest.raw_fields.len());
        for (k, v) in &manifest.raw_fields {
            elems.push(RVal::scalar_str(v.clone()));
            names.push(Some(k.clone()));
        }
        Ok(EvalOutput::vis(make_pkg_desc_list(elems, names)))
    }

    /// Evaluates `utils::data(..., list = character(), package = NULL, envir = .GlobalEnv)`.
    ///
    /// # Arguments
    /// * `args` - Dataset names plus optional `list`, `package`, and `envir`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Character vector of loaded dataset names (invisible).
    ///
    /// # Errors
    /// Propagates sealed-environment or missing dataset errors.
    fn eval_data_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let mut ds_names: Vec<String> = Vec::new();
        let mut pkg_opt: Option<String> = None;
        let mut target_env = Self::GLOBAL_ENV;

        for (tag, val) in args {
            match tag.as_deref() {
                Some("list") => ds_names.extend(to_chr_vec(val)?.into_iter().flatten()),
                Some("package") => {
                    if !matches!(val, RVal::Null | RVal::MissingArg) {
                        pkg_opt = Some(extract_sym_or_str_arg(Some(val))?);
                    }
                }
                Some("envir") => target_env = self.resolve_env_or_search_arg(val)?,
                Some("lib.loc" | "verbose" | "overwrite") => {}
                _ => {
                    for s in to_chr_vec(val)?.into_iter().flatten() {
                        ds_names.push(s);
                    }
                }
            }
        }
        self.check_env_mutable(target_env, "<data>")?;

        let mut loaded_names = Vec::new();
        for ds in ds_names {
            if let Some(ref p) = pkg_opt {
                let ns_id = self.load_namespace_by_name(p, None)?;
                let ns_env = self
                    .namespaces
                    .get(ns_id)
                    .map_or(Self::BASE_ENV, |n| n.ns_env_id);
                let val = self.lookup_var_direct_in_env(ns_env, &ds)?;
                self.set_var(target_env, ds.clone(), val);
                loaded_names.push(Some(ds));
            } else if let Some(kind) = DatasetKind::from_name(&ds) {
                self.set_var(target_env, ds.clone(), kind.materialize());
                loaded_names.push(Some(ds));
            } else {
                self.signal_warning(&format!("data set '{ds}' not found"), env_id)?;
            }
        }
        Ok(EvalOutput::invis(RVal::chr_vec(loaded_names)))
    }

    /// Evaluates `assign(x, value, pos = -1, envir = as.environment(pos), inherits = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - `[x, value, pos, envir, inherits]`.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Assigned `value` (invisible).
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if the target environment is sealed.
    fn eval_assign_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let sym = extract_sym_or_str_arg(Self::arg_by_tag_or_pos(args, "x", 0))?;
        let val = Self::req_arg(
            args,
            "value",
            1,
            "argument \"value\" is missing, with no default",
        )?
        .clone();
        let target_eid = if let Some(ev) =
            Self::arg_by_tag_or_pos(args, "envir", 3).filter(|v| !matches!(v, RVal::MissingArg))
        {
            self.resolve_env_or_search_arg(ev)?
        } else if let Some(pv) =
            Self::arg_by_tag_or_pos(args, "pos", 2).filter(|v| !matches!(v, RVal::MissingArg))
        {
            if matches!(pv.typeof_str(), "integer" | "double") {
                let mut warns = Vec::new();
                let pos = to_int_vec(pv, &mut warns)
                    .unwrap_or_default()
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(-1);
                if pos < 0 {
                    env_id
                } else {
                    self.search_pos_to_env_id(pos)?
                }
            } else {
                self.resolve_env_or_search_arg(pv)?
            }
        } else {
            env_id
        };
        let inherits = self.opt_bool_arg(Self::arg_by_tag_or_pos(args, "inherits", 4), false)?;

        let dest_eid = if inherits {
            self.find_binding_env_for_super_or_inherits(target_eid, &sym)
        } else {
            target_eid
        };
        self.write_var_checked(dest_eid, sym, val.clone())?;
        Ok(EvalOutput::invis(val))
    }

    /// Walks lexical parents from `start_env` for `<<-` or `assign(..., inherits = TRUE)`,
    /// returning an owning lexical or `PkgNamespaceEnv` frame (even if sealed, so `E1404` triggers!)
    /// and stopping before sealed `search()` `package:*` environments to fall back to `.GlobalEnv`.
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Target binding name.
    ///
    /// # Returns
    /// Destination environment id.
    #[must_use]
    pub fn find_binding_env_for_super_or_inherits(&self, start_env: u32, name: &str) -> u32 {
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            if eid == Self::BASE_ENV
                || eid == Self::EMPTY_ENV
                || Some(eid) == self.namespaces.base_ns_env_id
            {
                break;
            }
            let is_sealed_search_pkg = self.namespaces.is_attached_search_env(eid)
                && usize::try_from(eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .is_some_and(|e| e.is_sealed);
            if is_sealed_search_pkg {
                break;
            }
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if env.bindings.contains_key(name) {
                return eid;
            }
            cur = env.parent;
        }
        Self::GLOBAL_ENV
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
fn parse_optional_str_vec(arg: Option<&RVal>) -> FlowResult<Option<Vec<String>>> {
    match arg {
        None | Some(RVal::Null | RVal::MissingArg) => Ok(None),
        Some(v) => Ok(Some(to_chr_vec(v)?.into_iter().flatten().collect())),
    }
}

/// Wraps `(elems, names)` into an S3 `"packageDescription"` classed [`RVal::List`].
///
/// # Arguments
/// * `elems` - Field value [`RVal`]s.
/// * `names` - Field name labels.
///
/// # Returns
/// `"packageDescription"` list [`RVal`].
fn make_pkg_desc_list(elems: Vec<RVal>, names: Vec<Option<String>>) -> RVal {
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["packageDescription".to_owned()]),
            ..RAttrs::default()
        },
    }))
}
