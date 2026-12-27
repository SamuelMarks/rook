// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed Cargo workspace dependency-graph resolver (`rook-quality::affected`).
//!
//! Maps staged file paths (`git diff --cached --name-only --diff-filter=ACMR`) to their owning
//! workspace crates and computes the transitive reverse-dependency closure with zero
//! `serde_json::Value` dynamic trees.

use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Root configuration files whose modification escalates verification to `--workspace`.
const ROOT_ESCALATION_FILES: [&str; 6] = [
    "Cargo.toml",
    "Cargo.lock",
    "clippy.toml",
    "deny.toml",
    "rust-toolchain.toml",
    ".cargo/config.toml",
];

/// Strongly-typed identifier for a Cargo workspace member crate.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct WorkspaceCrateId(
    /// Canonical Cargo package name string.
    pub String,
);

impl WorkspaceCrateId {
    /// Borrows the underlying Cargo package name slice.
    ///
    /// # Returns
    /// Package name `&str` (e.g. `"rook-error"`).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Validated manifest & dependency summary for a single workspace member crate.
#[derive(Debug, PartialEq, Eq)]
pub struct CrateManifestMeta {
    /// Canonical Cargo package identifier.
    pub id: WorkspaceCrateId,
    /// Workspace-relative POSIX directory prefix (e.g. `"crates/rook-error"`).
    pub rel_dir: String,
    /// Direct dependency package names declared by this crate.
    pub dep_names: Vec<WorkspaceCrateId>,
}

/// Scope of Rust Cargo verification required for a staged commit diff.
#[derive(Debug, PartialEq, Eq)]
pub enum AffectedScope {
    /// No Rust crates affected (e.g. `.md`, `.py`, or `.sh`-only changes).
    ZeroRustCrates,
    /// Sorted transitive reverse-dependency closure of affected workspace crates.
    SelectedCrates(
        /// Affected workspace crate identifiers.
        Vec<WorkspaceCrateId>,
    ),
    /// Root Cargo/toolchain/shared-conformance change requiring `--workspace`.
    FullWorkspace,
}

/// Language and policy gate triggers derived from a staged file list.
#[derive(Debug, PartialEq, Eq)]
pub struct StagedGateTriggers {
    /// `true` when `Cargo.toml`, `Cargo.lock`, or `deny.toml` is staged.
    pub run_cargo_deny: bool,
    /// `true` when any `*.py` file or `pyproject.toml` is staged.
    pub run_python_gates: bool,
    /// `true` when any `*.sh` file is staged.
    pub run_shell_gates: bool,
    /// Normalized workspace-relative paths of staged `*.rs` files.
    pub rust_files: Vec<String>,
}

/// Raw `cargo metadata --no-deps --format-version 1` root JSON payload.
#[derive(Deserialize)]
struct RawCargoMetadata {
    /// Canonical workspace root directory path.
    workspace_root: String,
    /// Workspace member package descriptors.
    packages: Vec<RawCargoPackage>,
}

/// Raw package object inside `cargo metadata` `packages[]`.
#[derive(Deserialize)]
struct RawCargoPackage {
    /// Cargo package name.
    name: String,
    /// Absolute path to package `Cargo.toml`.
    manifest_path: String,
    /// Direct dependencies (`[dependencies]`, `[dev-dependencies]`, `[build-dependencies]`).
    #[serde(default)]
    dependencies: Vec<RawCargoDep>,
}

/// Raw dependency edge inside `package.dependencies[]`.
#[derive(Deserialize)]
struct RawCargoDep {
    /// Dependency Cargo package name.
    name: String,
}

/// Precomputed reverse-dependency DAG over all Cargo workspace crates.
pub struct ReverseDepGraph {
    /// Workspace crate descriptors ordered longest-`rel_dir`-first for prefix matching.
    pub packages: Vec<CrateManifestMeta>,
    /// Map from crate `X` -> set of workspace crates depending directly on `X`.
    pub reverse_edges: BTreeMap<WorkspaceCrateId, BTreeSet<WorkspaceCrateId>>,
}

impl ReverseDepGraph {
    /// Parses `cargo metadata --no-deps --format-version 1` JSON into a [`ReverseDepGraph`].
    ///
    /// # Arguments
    /// * `json_text` - Raw UTF-8 JSON output emitted by `cargo metadata`.
    ///
    /// # Returns
    /// Validated [`ReverseDepGraph`] covering every workspace member.
    ///
    /// # Errors
    /// Returns [`RookError::WorkspaceMetadataParse`] if JSON is malformed or `packages` is empty.
    pub fn from_cargo_metadata_json(json_text: &str) -> RookResult<Self> {
        let raw: RawCargoMetadata =
            serde_json::from_str(json_text).map_err(|err| RookError::WorkspaceMetadataParse {
                context: "cargo metadata".to_owned(),
                detail: err.to_string(),
            })?;
        if raw.packages.is_empty() {
            return Err(RookError::WorkspaceMetadataParse {
                context: "packages".to_owned(),
                detail: "workspace metadata contains 0 packages".to_owned(),
            });
        }

        let norm_root = normalize_rel_path(&raw.workspace_root)
            .trim_end_matches('/')
            .to_owned();
        let mut packages = Vec::with_capacity(raw.packages.len());
        let mut reverse_edges: BTreeMap<WorkspaceCrateId, BTreeSet<WorkspaceCrateId>> =
            BTreeMap::new();

        for pkg in raw.packages {
            let id = WorkspaceCrateId(pkg.name);
            let _ = reverse_edges.entry(id.clone()).or_default();
            let rel_dir = extract_rel_package_dir(&pkg.manifest_path, &norm_root);
            let mut dep_set = BTreeSet::new();
            for dep in pkg.dependencies {
                dep_set.insert(WorkspaceCrateId(dep.name));
            }
            packages.push(CrateManifestMeta {
                id,
                rel_dir,
                dep_names: dep_set.into_iter().collect(),
            });
        }

        for pkg in &packages {
            for dep in &pkg.dep_names {
                if let Some(dependents) = reverse_edges.get_mut(dep) {
                    dependents.insert(pkg.id.clone());
                }
            }
        }

        packages.sort_by(|a, b| {
            b.rel_dir
                .len()
                .cmp(&a.rel_dir.len())
                .then_with(|| a.id.cmp(&b.id))
        });

        Ok(Self {
            packages,
            reverse_edges,
        })
    }

    /// Resolves the [`AffectedScope`] for `staged_paths` using transitive reverse-DAG traversal.
    ///
    /// # Arguments
    /// * `staged_paths` - Staged file paths relative to workspace root.
    ///
    /// # Returns
    /// [`AffectedScope`] (`ZeroRustCrates`, `SelectedCrates`, or `FullWorkspace`).
    #[must_use]
    pub fn resolve_scope(&self, staged_paths: &[String]) -> AffectedScope {
        let mut direct: BTreeSet<WorkspaceCrateId> = BTreeSet::new();

        for raw_path in staged_paths {
            let norm_buf = normalize_rel_path(raw_path);
            let norm = strip_dot_slash(&norm_buf);
            if norm.is_empty() {
                continue;
            }
            if is_workspace_escalation_path(norm) {
                return AffectedScope::FullWorkspace;
            }
            for pkg in &self.packages {
                if path_belongs_to_dir(norm, &pkg.rel_dir) {
                    direct.insert(pkg.id.clone());
                    break;
                }
            }
        }

        if direct.is_empty() {
            return AffectedScope::ZeroRustCrates;
        }

        let closure = self.expand_reverse_closure(&direct);
        if closure.len() == self.packages.len() {
            AffectedScope::FullWorkspace
        } else {
            AffectedScope::SelectedCrates(closure)
        }
    }

    /// Expands `direct` crates across `self.reverse_edges` into a sorted transitive closure.
    ///
    /// # Arguments
    /// * `direct` - Directly modified crate identifiers.
    ///
    /// # Returns
    /// Sorted `Vec<WorkspaceCrateId>` of all directly or transitively affected crates.
    fn expand_reverse_closure(&self, direct: &BTreeSet<WorkspaceCrateId>) -> Vec<WorkspaceCrateId> {
        let mut visited: BTreeSet<WorkspaceCrateId> = direct.clone();
        let mut frontier: Vec<WorkspaceCrateId> = direct.iter().cloned().collect();
        while let Some(cur) = frontier.pop() {
            for dep_pkg in self.reverse_edges.get(&cur).into_iter().flatten() {
                if visited.insert(dep_pkg.clone()) {
                    frontier.push(dep_pkg.clone());
                }
            }
        }
        visited.into_iter().collect()
    }
}

/// Classifies `staged_paths` into `cargo-deny`, Python, Shell, and Rust doc triggers.
///
/// # Arguments
/// * `staged_paths` - Staged file paths relative to workspace root.
///
/// # Returns
/// Populated [`StagedGateTriggers`].
#[must_use]
pub fn classify_staged_triggers(staged_paths: &[String]) -> StagedGateTriggers {
    let mut run_cargo_deny = false;
    let mut run_python_gates = false;
    let mut run_shell_gates = false;
    let mut rust_files = Vec::new();

    for raw in staged_paths {
        let norm_buf = normalize_rel_path(raw);
        let norm = strip_dot_slash(&norm_buf);
        if norm.is_empty() {
            continue;
        }
        let base = norm.rsplit('/').next().unwrap_or(norm);
        if matches!(base, "Cargo.toml" | "Cargo.lock" | "deny.toml") {
            run_cargo_deny = true;
        }
        if base == "pyproject.toml" || has_ext(base, "py") {
            run_python_gates = true;
        }
        if has_ext(base, "sh") {
            run_shell_gates = true;
        }
        if has_ext(base, "rs") {
            rust_files.push(norm.to_owned());
        }
    }

    StagedGateTriggers {
        run_cargo_deny,
        run_python_gates,
        run_shell_gates,
        rust_files,
    }
}

/// Determines whether any staged path modifies a `.github/workflows/*.{yml,yaml}` workflow file.
///
/// # Arguments
/// * `staged_paths` - Staged file paths relative to workspace root.
///
/// # Returns
/// `true` when at least one `.github/workflows/*.yml` or `.github/workflows/*.yaml` file is staged.
#[must_use]
pub fn staged_has_workflow_yaml(staged_paths: &[String]) -> bool {
    for raw in staged_paths {
        let norm_buf = normalize_rel_path(raw);
        let norm = strip_dot_slash(&norm_buf);
        let base = norm.rsplit('/').next().unwrap_or(norm);
        if norm.starts_with(".github/workflows/") && (has_ext(base, "yml") || has_ext(base, "yaml"))
        {
            return true;
        }
    }
    false
}

/// Determines whether any staged `.rs` file contains doc comments (`///` / `//!`) or `pub ` items.
///
/// # Arguments
/// * `workspace_root` - Root workspace directory.
/// * `rust_rel_paths` - Normalized workspace-relative `.rs` paths.
///
/// # Returns
/// `true` when `cargo test --doc` and `cargo doc --no-deps` should run for affected crates.
#[must_use]
pub fn staged_rust_docs_or_pub_changed(workspace_root: &Path, rust_rel_paths: &[String]) -> bool {
    rust_rel_paths.iter().any(|rel| {
        fs::read_to_string(workspace_root.join(rel))
            .is_ok_and(|src| src.contains("///") || src.contains("//!") || src.contains("pub "))
    })
}

/// Checks whether `filename` ends with `.{ext}` (case-sensitive).
///
/// # Arguments
/// * `filename` - Basename of a path.
/// * `ext` - Extension without leading dot.
///
/// # Returns
/// `true` when `filename` has extension `ext`.
fn has_ext(filename: &str, ext: &str) -> bool {
    Path::new(filename).extension().is_some_and(|e| e == ext)
}

/// Converts Windows `\` separators into POSIX `/` separators and trims surrounding whitespace.
///
/// # Arguments
/// * `raw` - Raw path string.
///
/// # Returns
/// Forward-slash-normalized path string.
fn normalize_rel_path(raw: &str) -> String {
    raw.trim().replace('\\', "/")
}

/// Strips any leading `./` prefix from `norm`.
///
/// # Arguments
/// * `norm` - Forward-slash-normalized path slice.
///
/// # Returns
/// Path slice without leading `./`.
fn strip_dot_slash(norm: &str) -> &str {
    norm.strip_prefix("./").unwrap_or(norm)
}

/// Extracts the workspace-relative directory containing `manifest_path`.
///
/// # Arguments
/// * `manifest_path` - Package `Cargo.toml` path from `cargo metadata`.
/// * `norm_workspace_root` - Normalized workspace root without trailing `/`.
///
/// # Returns
/// Workspace-relative package directory (e.g. `"crates/rook-core"`, or `""` for root package).
fn extract_rel_package_dir(manifest_path: &str, norm_workspace_root: &str) -> String {
    let norm_manifest = normalize_rel_path(manifest_path);
    let pkg_dir = norm_manifest
        .rsplit_once('/')
        .map_or(norm_manifest.as_str(), |(dir, _)| dir);
    if pkg_dir == norm_workspace_root {
        return String::new();
    }
    let prefix = format!("{norm_workspace_root}/");
    pkg_dir.strip_prefix(&prefix).unwrap_or(pkg_dir).to_owned()
}

/// Checks whether normalized path `norm` triggers full-workspace `--workspace` escalation.
///
/// # Arguments
/// * `norm` - Workspace-relative POSIX file path.
///
/// # Returns
/// `true` if `norm` is a root Cargo/lint config or shared cross-crate test/asset tree.
fn is_workspace_escalation_path(norm: &str) -> bool {
    ROOT_ESCALATION_FILES.contains(&norm)
        || norm.starts_with("tests/conformance/")
        || norm.starts_with("tests/lit/")
        || norm.starts_with("specs/")
        || norm.starts_with("share/")
}

/// Checks whether `norm_path` resides inside `pkg_rel_dir`.
///
/// # Arguments
/// * `norm_path` - Workspace-relative POSIX file path.
/// * `pkg_rel_dir` - Workspace-relative package directory (`""` matches workspace root).
///
/// # Returns
/// `true` if `norm_path` belongs to `pkg_rel_dir`.
fn path_belongs_to_dir(norm_path: &str, pkg_rel_dir: &str) -> bool {
    if pkg_rel_dir.is_empty() {
        return true;
    }
    norm_path == pkg_rel_dir
        || norm_path
            .strip_prefix(pkg_rel_dir)
            .is_some_and(|rest| rest.starts_with('/'))
}
