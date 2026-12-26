// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Package manifest, `NAMESPACE` directives, and [`NamespaceArena`] schemas (`rook-eval-core`).

use core::cmp::Ordering;
use core::fmt;
use rook_core::{
    EncodingTag, ExportTableId, NamespaceId, NamespaceUnit, PackageId, SealedNamespace,
    UnsealedNamespace,
};
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};

/// Virtual system library root containing the 11 bundled R 4.6 standard packages.
pub const VIRTUAL_SYSTEM_LIB: &str = "/rook/library";

/// Strongly-typed R package version (`"4.6.0"`, `"1.2-3"`) supporting numerical comparison.
#[derive(Debug, Clone, Eq)]
pub struct PackageVersion {
    /// Parsed non-negative integer version components (`[4, 6, 0]`).
    pub components: Vec<u32>,
    /// Original normalized version text (`"4.6.0"` or `"1.2-3"`).
    pub raw: String,
}

impl PackageVersion {
    /// Parses an R version string separated by `.` or `-` (`>= 1` numeric components).
    ///
    /// # Arguments
    /// * `text` - Raw version string (e.g. `"4.6.0"` or `"0.1-12"`).
    ///
    /// # Returns
    /// Validated [`PackageVersion`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `text` is empty or contains non-numeric components.
    pub fn parse(text: &str) -> RookResult<Self> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err(RookError::Runtime {
                message: "invalid empty package version specification".to_owned(),
                span: None,
            });
        }
        let mut components = Vec::new();
        for seg in trimmed.split(['.', '-']) {
            if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
                return Err(RookError::Runtime {
                    message: format!("invalid package version specification '{trimmed}'"),
                    span: None,
                });
            }
            let num = seg.parse::<u32>().map_err(|_| RookError::Runtime {
                message: format!("package version component overflow in '{trimmed}'"),
                span: None,
            })?;
            components.push(num);
        }
        Ok(Self {
            components,
            raw: trimmed.replace('-', "."),
        })
    }

    /// Returns the built-in R 4.6.0 engine version (`[4, 6, 0]`).
    ///
    /// # Returns
    /// [`PackageVersion`] representing `4.6.0`.
    #[must_use]
    pub fn r_current() -> Self {
        Self {
            components: vec![4, 6, 0],
            raw: "4.6.0".to_owned(),
        }
    }

    /// Formats the canonical dot-separated version string (`"4.6.0"`).
    ///
    /// # Returns
    /// Canonical dot-separated string.
    #[must_use]
    pub fn canonical_dot_str(&self) -> String {
        self.components
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }
}

impl PartialEq for PackageVersion {
    /// Compares two [`PackageVersion`] values treating trailing `.0` components as equal.
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// `true` when numerically equivalent.
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl PartialOrd for PackageVersion {
    /// Delegates partial ordering to [`Ord::cmp`].
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// `Some(Ordering)`.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PackageVersion {
    /// Compares [`PackageVersion`] component-wise, padding shorter versions with `0`.
    ///
    /// # Arguments
    /// * `other` - Right-hand version.
    ///
    /// # Returns
    /// Component-wise [`Ordering`].
    fn cmp(&self, other: &Self) -> Ordering {
        let max_len = self.components.len().max(other.components.len());
        for idx in 0..max_len {
            let lhs = self.components.get(idx).copied().unwrap_or(0);
            let rhs = other.components.get(idx).copied().unwrap_or(0);
            match lhs.cmp(&rhs) {
                Ordering::Equal => {}
                non_eq @ (Ordering::Less | Ordering::Greater) => return non_eq,
            }
        }
        Ordering::Equal
    }
}

impl fmt::Display for PackageVersion {
    /// Formats [`PackageVersion`] as its canonical dot-separated string.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical_dot_str())
    }
}

/// Relational operator inside a `DESCRIPTION` version constraint (`pkg (>= 1.2.0)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepVersionOp {
    /// `<` strict less-than constraint.
    Lt,
    /// `<=` less-than-or-equal constraint.
    Le,
    /// `==` exact equality constraint.
    Eq,
    /// `>=` greater-than-or-equal constraint.
    Ge,
    /// `>` strict greater-than constraint.
    Gt,
}

impl DepVersionOp {
    /// Parses a `DESCRIPTION` constraint comparator token.
    ///
    /// # Arguments
    /// * `tok` - Operator token (`"<"`, `"<="`, `"=="`, `">="`, `">"`).
    ///
    /// # Returns
    /// Parsed [`DepVersionOp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized operator token.
    pub fn parse(tok: &str) -> RookResult<Self> {
        match tok {
            "<" => Ok(Self::Lt),
            "<=" => Ok(Self::Le),
            "==" => Ok(Self::Eq),
            ">=" => Ok(Self::Ge),
            ">" => Ok(Self::Gt),
            _ => Err(RookError::Runtime {
                message: format!("invalid DESCRIPTION version comparator '{tok}'"),
                span: None,
            }),
        }
    }

    /// Evaluates whether `actual` satisfies `actual <op> required`.
    ///
    /// # Arguments
    /// * `actual` - Installed package version.
    /// * `required` - Constraint threshold version.
    ///
    /// # Returns
    /// `true` when satisfied.
    #[must_use]
    pub fn matches(self, actual: &PackageVersion, required: &PackageVersion) -> bool {
        match self {
            Self::Lt => actual < required,
            Self::Le => actual <= required,
            Self::Eq => actual == required,
            Self::Ge => actual >= required,
            Self::Gt => actual > required,
        }
    }
}

/// Single dependency specification parsed from `Depends`, `Imports`, `Suggests`, or `LinkingTo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageDepSpec {
    /// Target package name (or `"R"` for an R engine version requirement).
    pub package: String,
    /// Optional `(comparator, version)` constraint.
    pub constraint: Option<(DepVersionOp, PackageVersion)>,
}

/// Validated R 4.6 package metadata parsed from a `DESCRIPTION` Debian Control Format file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageManifest {
    /// Canonical `Package` identifier.
    pub package: String,
    /// Parsed `Version` field.
    pub version: PackageVersion,
    /// Short `Title` summary (`""` if omitted).
    pub title: String,
    /// Full `Description` paragraph (`""` if omitted).
    pub description: String,
    /// SPDX or CRAN `License` expression.
    pub license: String,
    /// `Depends` entries.
    pub depends: Vec<PackageDepSpec>,
    /// `Imports` entries.
    pub imports: Vec<PackageDepSpec>,
    /// `Suggests` entries.
    pub suggests: Vec<PackageDepSpec>,
    /// `LinkingTo` entries.
    pub linking_to: Vec<PackageDepSpec>,
    /// Explicit `Collate` `R/*.R` file load order.
    pub collate: Vec<String>,
    /// Declared source file [`EncodingTag`] (defaults to `UTF-8`).
    pub encoding: EncodingTag,
    /// Whether `LazyData: true` / `yes` is enabled.
    pub lazy_data: bool,
    /// Complete ordered DCF key-value table for `packageDescription()`.
    pub raw_fields: BTreeMap<String, String>,
    /// Original DCF text preserved for `.rookpkg` serialization.
    pub raw_dcf: String,
}

/// Single `S3method(generic, class, [method_fn])` registration directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3MethodDirective {
    /// S3 generic name.
    pub generic: String,
    /// Target S3 class name.
    pub class: String,
    /// Explicit implementation function symbol (`None` defaults to `"<generic>.<class>"`).
    pub explicit_method: Option<String>,
}

/// Whole-namespace `import(pkg, except = c(...))` directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportDirective {
    /// Upstream package name to import all exports from.
    pub package: String,
    /// Symbols excluded via `except = c(...)`.
    pub except: Vec<String>,
}

/// Single symbol imported via `importFrom(pkg, local_name = exported_name)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportFromSymbol {
    /// Local binding alias in `PkgImportsEnv`.
    pub local_name: String,
    /// Upstream exported symbol name in `package`.
    pub exported_name: String,
}

/// `useDynLib(dll, .registration = TRUE, .fixes = "C_")` directive in `NAMESPACE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynLibDirective {
    /// Shared library base name.
    pub dll_name: String,
    /// Whether `.registration = TRUE` was specified.
    pub registration: bool,
    /// Optional C symbol prefix (`.fixes = "C_"`).
    pub prefix: String,
    /// Explicitly named foreign routine symbols.
    pub symbols: Vec<String>,
}

/// Complete parsed `NAMESPACE` specification for an R 4.6 package.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamespaceSpec {
    /// Explicit `export(...)` symbol names.
    pub exports: Vec<String>,
    /// `exportPattern(...)` regular expression patterns.
    pub export_patterns: Vec<String>,
    /// `exportClasses(...)` S4 class names.
    pub export_classes: Vec<String>,
    /// `exportMethods(...)` S4 generic method names.
    pub export_methods: Vec<String>,
    /// `S3method(generic, class, [method])` registrations.
    pub s3_methods: Vec<S3MethodDirective>,
    /// Whole-package `import(pkg, except = ...)` directives.
    pub imports: Vec<ImportDirective>,
    /// Selective `importFrom(pkg, ...)` directives keyed as `(pkg, items)`.
    pub import_from: Vec<(String, Vec<ImportFromSymbol>)>,
    /// `importClassesFrom(pkg, ...)` directives.
    pub import_classes_from: Vec<(String, Vec<String>)>,
    /// `importMethodsFrom(pkg, ...)` directives.
    pub import_methods_from: Vec<(String, Vec<String>)>,
    /// `useDynLib(...)` native extension directives.
    pub dynlibs: Vec<DynLibDirective>,
    /// Raw UTF-8 `NAMESPACE` source text.
    pub raw_text: String,
}

/// Compile-time-backed runtime lifecycle state of a [`LoadedNamespace`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamespaceLifecycle {
    /// Namespace is actively loading; bindings are mutable.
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
    /// Library parent directory from which the package was loaded.
    pub lib_path: String,
    /// Full package installation directory (`"<lib_path>/<pkg>"`).
    pub pkg_dir: String,
    /// Names of lazy datasets available in this package.
    pub lazy_data_names: BTreeSet<String>,
    /// Embedded `(relative_path, raw_bytes)` assets from `.rookpkg` archives.
    pub embedded_files: BTreeMap<String, Vec<u8>>,
}

/// Construction payload passed to [`NamespaceArena::insert_loading`].
#[derive(Debug, Clone)]
pub struct LoadingNamespaceInput {
    /// Validated `DESCRIPTION` manifest.
    pub manifest: PackageManifest,
    /// Parsed `NAMESPACE` directives.
    pub spec: NamespaceSpec,
    /// Initial export symbol set.
    pub exports: BTreeSet<String>,
    /// `PkgNamespaceEnv` arena id.
    pub ns_env_id: u32,
    /// `PkgImportsEnv` arena id.
    pub imports_env_id: u32,
    /// Library root directory.
    pub lib_path: String,
    /// Package directory path.
    pub pkg_dir: String,
    /// Dataset names.
    pub lazy_data_names: BTreeSet<String>,
    /// Embedded `.rookpkg` files.
    pub embedded_files: BTreeMap<String, Vec<u8>>,
}

/// Attached environment entry along R's dynamic `search()` chain.
#[derive(Debug, Clone)]
pub struct SearchPathEntry {
    /// Entry display name (`"package:stats"`, `"Autoloads"`, etc.).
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

/// Strongly-typed arena managing loaded R 4.6 namespaces, manifests, export tables, and `search()`.
#[derive(Debug, Clone)]
pub struct NamespaceArena {
    /// Arena of [`PackageManifest`] records indexed by [`PackageId`].
    pub manifests: Vec<PackageManifest>,
    /// Arena of exported symbol sets indexed by [`ExportTableId`].
    pub export_tables: Vec<BTreeSet<String>>,
    /// Arena of active [`LoadedNamespace`] slots indexed by [`NamespaceId`].
    pub records: Vec<Option<LoadedNamespace>>,
    /// Lookup map from package name to active [`NamespaceId`].
    pub by_name: BTreeMap<String, NamespaceId>,
    /// Active recursive `loadNamespace` stack for cycle detection (`E1403`).
    pub loading_stack: Vec<String>,
    /// Dedicated sealed `.BaseNamespaceEnv` (`parent = Some(Vm::GLOBAL_ENV)`).
    pub base_ns_env_id: Option<u32>,
    /// Ordered attached environments positioned between `.GlobalEnv` and `package:base`.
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
    /// * `input` - Populated [`LoadingNamespaceInput`].
    ///
    /// # Returns
    /// Newly assigned [`NamespaceId`].
    pub fn insert_loading(&mut self, input: LoadingNamespaceInput) -> NamespaceId {
        let pkg_name = input.manifest.package.clone();
        let pkg_id = PackageId::from_zero_index(self.manifests.len()).unwrap_or(PackageId::MIN);
        self.manifests.push(input.manifest.clone());

        let exp_id =
            ExportTableId::from_zero_index(self.export_tables.len()).unwrap_or(ExportTableId::MIN);
        self.export_tables.push(input.exports);

        let ns_id = NamespaceId::from_zero_index(self.records.len()).unwrap_or(NamespaceId::MIN);
        let unit = NamespaceUnit::new_unsealed(ns_id, pkg_id, exp_id);
        self.records.push(Some(LoadedNamespace {
            lifecycle: NamespaceLifecycle::Loading(unit),
            manifest: input.manifest,
            spec: input.spec,
            ns_env_id: input.ns_env_id,
            imports_env_id: input.imports_env_id,
            lib_path: input.lib_path,
            pkg_dir: input.pkg_dir,
            lazy_data_names: input.lazy_data_names,
            embedded_files: input.embedded_files,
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

    /// Returns `true` when `env_id` is currently attached along `search()`.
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
