// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! AST-level documentation and SPDX license header verifier (`rook-doc-check`).
//!
//! Parses every `.rs` source file in a directory tree with `syn` to guarantee:
//! 1. Mandatory `Apache-2.0 WITH LLVM-exception` SPDX line-1 headers on `.rs`, `.toml`,
//!    `.R`, `.hlrir`, and `.rir` files.
//! 2. Non-empty file-level `//!` documentation on every `.rs` file.
//! 3. Non-empty `///` documentation on every module, struct, enum, variant, field, trait,
//!    type alias, const, static, function, and method.
//! 4. Explicit `# Arguments` documentation naming every non-`self` parameter in backticks.
//! 5. Explicit `# Returns` and `# Errors` sections on every non-`#[test]` function or
//!    method returning a `Result` / `RookResult`.

/// Pure-Rust WIT, WAT, and ESM/TypeScript documentation verifiers.
pub mod multi_lang;

use multi_lang::{
    check_c_header_file, check_jsts_file, check_r_stdlib_file, check_rd_file, check_wat_file,
    check_wit_file,
};
use rook_error::{RookError, RookResult};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use syn::{
    Attribute, Field, FnArg, ImplItem, Item, Lit, Meta, Pat, ReturnType, Signature, TraitItem, Type,
};

/// UTF-8 byte-order mark (`U+FEFF`) forbidden before line-1 SPDX headers.
const UTF8_BOM: char = '\u{feff}';

/// Expected line-1 SPDX header prefix for Rust `.rs` files.
const RUST_SPDX_HEADER: &str = "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Expected line-1 SPDX header prefix for `.toml`, `.R`, `.hlrir`, and `.rir` files.
const HASH_SPDX_HEADER: &str = "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// File category determining which SPDX and documentation checks apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileCheckKind {
    /// Rust source file requiring `// SPDX-...` header + full AST documentation coverage.
    Rust,
    /// Config, R, or IR file requiring `# SPDX-...` header on line 1.
    HashSpdx,
    /// WASI Preview 2 `.wit` contract requiring `// SPDX-...` + 100% `///` WIT item/parameter docs.
    SlashSpdxWit,
    /// WebAssembly Text Format `.wat` requiring `;; SPDX-...` + module-level `;;!` summary.
    SemicolonSpdxWat,
    /// ESM `.mjs` or TypeScript `.d.ts`/`.ts` requiring `// SPDX-...` + `@file` + 100% JSDoc/TSDoc.
    JsTsAstDoc,
    /// Public `C23` extension header `.h` requiring `/* SPDX-... */` + `@file` + 100% Doxygen docs.
    CHeaderAstDoc,
    /// Bundled clean-room stdlib `.R` module under `library/` requiring `# SPDX-...` + `#' @module` + 100% `#' @param`/`@returns`.
    RStdlibDoc,
    /// R documentation `.Rd` manual page requiring `% SPDX-...` + `\name`, `\title`, `\description`, and balanced braces.
    RdDoc,
    /// Markdown, license text, or asset file exempt from SPDX header checks.
    Ignored,
}

/// Classifies `path` by extension into a [`FileCheckKind`].
///
/// # Arguments
/// * `path` - Filesystem path to classify.
///
/// # Returns
/// [`FileCheckKind`] governing verification rules for `path`.
#[must_use]
pub fn classify_path(path: &Path) -> FileCheckKind {
    match path.extension().and_then(OsStr::to_str) {
        Some("rs") => FileCheckKind::Rust,
        Some("h") => FileCheckKind::CHeaderAstDoc,
        Some("R") if path.components().any(|c| c.as_os_str() == "library") => {
            FileCheckKind::RStdlibDoc
        }
        Some("toml" | "R" | "hlrir" | "rir" | "spec") => FileCheckKind::HashSpdx,
        Some("wit") => FileCheckKind::SlashSpdxWit,
        Some("wat") => FileCheckKind::SemicolonSpdxWat,
        Some("mjs" | "ts") => FileCheckKind::JsTsAstDoc,
        Some("Rd") => FileCheckKind::RdDoc,
        _ => FileCheckKind::Ignored,
    }
}

/// Hexagonal filesystem port enabling deterministic cross-platform fault injection in tests.
pub trait DocFs {
    /// Lists sorted `(entry_path, is_dir)` pairs inside `dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to scan.
    ///
    /// # Returns
    /// Sorted list of `(PathBuf, bool)` child entries.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `dir` fails.
    fn read_dir_sorted(&self, dir: &Path) -> RookResult<Vec<(PathBuf, bool)>>;

    /// Reads the UTF-8 contents of `path`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading or UTF-8 decoding fails.
    fn read_to_string(&self, path: &Path) -> RookResult<String>;
}

/// Production [`DocFs`] backed by portable `std::fs` operations.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdDocFs;

impl DocFs for StdDocFs {
    /// Lists sorted `(entry_path, is_dir)` pairs inside `dir` via `std::fs::read_dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to scan.
    ///
    /// # Returns
    /// Sorted list of `(PathBuf, bool)` child entries.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `dir` on failure.
    fn read_dir_sorted(&self, dir: &Path) -> RookResult<Vec<(PathBuf, bool)>> {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|e| RookError::io_with_path(dir, e))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        Ok(paths
            .into_iter()
            .map(|path| {
                let is_dir = path.is_dir();
                (path, is_dir)
            })
            .collect())
    }

    /// Reads UTF-8 text from `path` via `std::fs::read_to_string`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))
    }
}

/// Recursively verifies SPDX headers and 100% documentation coverage under `root` via `fs`.
///
/// # Arguments
/// * `root` - Root workspace or crate directory to scan.
/// * `fs` - [`DocFs`] filesystem implementation.
///
/// # Returns
/// `Ok(usize)` with the count of checked non-ignored files when zero violations are found.
///
/// # Errors
/// Returns [`RookError::Io`] if reading directories/files fails, or
/// [`RookError::ToolQualityGate`] listing all violations if any check fails.
pub fn check_directory_with_fs(root: &Path, fs: &dyn DocFs) -> RookResult<usize> {
    let mut violations = Vec::new();
    let checked_count = walk_dir_recursive(root, fs, &mut violations)?;
    if violations.is_empty() {
        Ok(checked_count)
    } else {
        let joined = violations.join("; ");
        Err(RookError::ToolQualityGate {
            tool: "rook-doc-check",
            message: format!("{} violation(s): {joined}", violations.len()),
        })
    }
}

/// Recursively verifies SPDX headers and 100% documentation coverage under `root`.
///
/// # Arguments
/// * `root` - Root workspace or crate directory to scan.
///
/// # Returns
/// `Ok(usize)` with the count of checked non-ignored files when zero violations are found.
///
/// # Errors
/// Returns [`RookError::Io`] if reading directories/files fails, or
/// [`RookError::ToolQualityGate`] listing all violations if any check fails.
pub fn check_directory(root: &Path) -> RookResult<usize> {
    check_directory_with_fs(root, &StdDocFs)
}

/// Recursively walks `dir`, skipping `.git` and `target`, collecting violations into `violations`.
///
/// # Arguments
/// * `dir` - Directory to traverse.
/// * `fs` - [`DocFs`] filesystem implementation.
/// * `violations` - Mutable accumulator for human-readable violation strings.
///
/// # Returns
/// Count of checked files beneath `dir`.
///
/// # Errors
/// Returns [`RookError::Io`] if directory listing or file reading fails.
fn walk_dir_recursive(
    dir: &Path,
    fs: &dyn DocFs,
    violations: &mut Vec<String>,
) -> RookResult<usize> {
    let entries = fs.read_dir_sorted(dir)?;

    let mut count: usize = 0;
    for (path, is_dir) in entries {
        if is_dir {
            if !is_skipped_dir(&path) {
                count = count.saturating_add(walk_dir_recursive(&path, fs, violations)?);
            }
        } else {
            let kind = classify_path(&path);
            if kind != FileCheckKind::Ignored {
                let content = fs.read_to_string(&path)?;
                let display = path.to_string_lossy();
                check_file_content(&display, kind, &content, violations);
                count = count.saturating_add(1);
            }
        }
    }
    Ok(count)
}

/// Determines whether directory `path` should be skipped during traversal (`.git` or `target`).
///
/// # Arguments
/// * `path` - Directory path to inspect.
///
/// # Returns
/// `true` if the final component is `.git` or `target`, otherwise `false`.
fn is_skipped_dir(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(OsStr::to_str),
        Some(".git" | "target")
    )
}

/// Checks an in-memory file buffer according to its [`FileCheckKind`].
///
/// # Arguments
/// * `display_path` - Human-readable path string for diagnostics.
/// * `kind` - Verification mode (`Rust`, `HashSpdx`, or `Ignored`).
/// * `content` - Full UTF-8 text of the file.
/// * `violations` - Mutable accumulator receiving any discovered violations.
pub fn check_file_content(
    display_path: &str,
    kind: FileCheckKind,
    content: &str,
    violations: &mut Vec<String>,
) {
    match kind {
        FileCheckKind::Rust => {
            let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
                violations.push(format!(
                    "{display_path}: unexpected UTF-8 BOM before line-1 SPDX header"
                ));
                stripped
            });
            if !clean.starts_with(RUST_SPDX_HEADER) {
                violations.push(format!(
                    "{display_path}: missing line-1 `{RUST_SPDX_HEADER}`"
                ));
            }
            check_rust_ast(display_path, clean, violations);
        }
        FileCheckKind::HashSpdx => {
            let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
                violations.push(format!(
                    "{display_path}: unexpected UTF-8 BOM before line-1 SPDX header"
                ));
                stripped
            });
            if !clean.starts_with(HASH_SPDX_HEADER) {
                violations.push(format!(
                    "{display_path}: missing line-1 `{HASH_SPDX_HEADER}`"
                ));
            }
        }
        FileCheckKind::SlashSpdxWit => check_wit_file(display_path, content, violations),
        FileCheckKind::SemicolonSpdxWat => check_wat_file(display_path, content, violations),
        FileCheckKind::JsTsAstDoc => check_jsts_file(display_path, content, violations),
        FileCheckKind::CHeaderAstDoc => check_c_header_file(display_path, content, violations),
        FileCheckKind::RStdlibDoc => check_r_stdlib_file(display_path, content, violations),
        FileCheckKind::RdDoc => check_rd_file(display_path, content, violations),
        FileCheckKind::Ignored => {}
    }
}

/// Parses Rust `content` with `syn` and verifies file, module, type, field, fn, and arg docs.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `content` - Full Rust source code.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_rust_ast(display_path: &str, content: &str, violations: &mut Vec<String>) {
    let Ok(parsed) = syn::parse_file(content) else {
        violations.push(format!("{display_path}: failed to parse Rust syntax"));
        return;
    };

    if collect_doc_text(&parsed.attrs).trim().is_empty() {
        violations.push(format!(
            "{display_path}: missing file-level `//!` documentation"
        ));
    }

    check_items(display_path, &parsed.items, violations);
}

/// Recursively verifies documentation invariants on a slice of `syn::Item` nodes.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `items` - AST items inside a file or inline module.
/// * `violations` - Mutable list receiving violation descriptions.
#[allow(clippy::wildcard_enum_match_arm)]
fn check_items(display_path: &str, items: &[Item], violations: &mut Vec<String>) {
    for item in items {
        match item {
            Item::Mod(item_mod) => {
                let name = item_mod.ident.to_string();
                require_doc(display_path, "module", &name, &item_mod.attrs, violations);
                if let Some((_, inner_items)) = &item_mod.content {
                    check_items(display_path, inner_items, violations);
                }
            }
            Item::Struct(item_struct) => {
                let name = item_struct.ident.to_string();
                require_doc(
                    display_path,
                    "struct",
                    &name,
                    &item_struct.attrs,
                    violations,
                );
                check_fields(display_path, &name, item_struct.fields.iter(), violations);
            }
            Item::Enum(item_enum) => {
                let enum_name = item_enum.ident.to_string();
                require_doc(
                    display_path,
                    "enum",
                    &enum_name,
                    &item_enum.attrs,
                    violations,
                );
                for variant in &item_enum.variants {
                    let vname = format!("{enum_name}::{}", variant.ident);
                    require_doc(display_path, "variant", &vname, &variant.attrs, violations);
                    check_fields(display_path, &vname, variant.fields.iter(), violations);
                }
            }
            Item::Trait(item_trait) => {
                let trait_name = item_trait.ident.to_string();
                require_doc(
                    display_path,
                    "trait",
                    &trait_name,
                    &item_trait.attrs,
                    violations,
                );
                check_trait_items(display_path, &trait_name, &item_trait.items, violations);
            }
            Item::Type(item_ty) => {
                require_doc(
                    display_path,
                    "type alias",
                    &item_ty.ident.to_string(),
                    &item_ty.attrs,
                    violations,
                );
            }
            Item::Const(item_const) => {
                require_doc(
                    display_path,
                    "const",
                    &item_const.ident.to_string(),
                    &item_const.attrs,
                    violations,
                );
            }
            Item::Static(item_static) => {
                require_doc(
                    display_path,
                    "static",
                    &item_static.ident.to_string(),
                    &item_static.attrs,
                    violations,
                );
            }
            Item::Fn(item_fn) => {
                check_callable(display_path, &item_fn.sig, &item_fn.attrs, violations);
            }
            Item::Impl(item_impl) => {
                check_impl_items(display_path, &item_impl.items, violations);
            }
            _ => {}
        }
    }
}

/// Checks associated items inside a `trait` definition.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `trait_name` - Enclosing trait identifier.
/// * `items` - Slice of [`TraitItem`] nodes.
/// * `violations` - Mutable list receiving violation descriptions.
#[allow(clippy::wildcard_enum_match_arm)]
fn check_trait_items(
    display_path: &str,
    trait_name: &str,
    items: &[TraitItem],
    violations: &mut Vec<String>,
) {
    for item in items {
        match item {
            TraitItem::Fn(method) => {
                check_callable(display_path, &method.sig, &method.attrs, violations);
            }
            TraitItem::Const(assoc_const) => {
                let label = format!("{trait_name}::{}", assoc_const.ident);
                require_doc(
                    display_path,
                    "trait const",
                    &label,
                    &assoc_const.attrs,
                    violations,
                );
            }
            _ => {}
        }
    }
}

/// Checks associated items inside an inherent or trait `impl` block.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `items` - Slice of [`ImplItem`] nodes.
/// * `violations` - Mutable list receiving violation descriptions.
#[allow(clippy::wildcard_enum_match_arm)]
fn check_impl_items(display_path: &str, items: &[ImplItem], violations: &mut Vec<String>) {
    for item in items {
        match item {
            ImplItem::Fn(method) => {
                check_callable(display_path, &method.sig, &method.attrs, violations);
            }
            ImplItem::Const(assoc_const) => {
                require_doc(
                    display_path,
                    "associated const",
                    &assoc_const.ident.to_string(),
                    &assoc_const.attrs,
                    violations,
                );
            }
            _ => {}
        }
    }
}

/// Verifies that every struct or enum-variant field has a non-empty `///` doc comment.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `owner` - Name of the enclosing struct or enum variant.
/// * `fields` - Iterator over [`Field`] nodes.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_fields<'a>(
    display_path: &str,
    owner: &str,
    fields: impl Iterator<Item = &'a Field>,
    violations: &mut Vec<String>,
) {
    for (idx, field) in fields.enumerate() {
        let field_name = field
            .ident
            .as_ref()
            .map_or_else(|| idx.to_string(), ToString::to_string);
        let qualified = format!("{owner}.{field_name}");
        require_doc(display_path, "field", &qualified, &field.attrs, violations);
    }
}

/// Verifies summary, `# Arguments`, `# Returns`, and `# Errors` documentation on a function/method.
///
/// # Arguments
/// * `display_path` - File path label for violation messages.
/// * `sig` - Parsed function [`Signature`].
/// * `attrs` - Outer attributes attached to the function/method.
/// * `violations` - Mutable list receiving violation descriptions.
fn check_callable(
    display_path: &str,
    sig: &Signature,
    attrs: &[Attribute],
    violations: &mut Vec<String>,
) {
    let fn_name = sig.ident.to_string();
    let doc = collect_doc_text(attrs);
    if doc.trim().is_empty() {
        violations.push(format!("{display_path}: fn `{fn_name}` is missing docs"));
        return;
    }

    let params = extract_param_names(sig);
    if !params.is_empty() {
        if !doc.contains("# Arguments") {
            violations.push(format!(
                "{display_path}: fn `{fn_name}` is missing `# Arguments` section"
            ));
        }
        for param in &params {
            let needle = format!("`{param}`");
            if !doc.contains(&needle) {
                violations.push(format!(
                    "{display_path}: fn `{fn_name}` does not document argument `{param}`"
                ));
            }
        }
    }

    if !has_test_attribute(attrs) && is_result_return(&sig.output) {
        if !doc.contains("# Returns") {
            violations.push(format!(
                "{display_path}: fallible fn `{fn_name}` is missing `# Returns` section"
            ));
        }
        if !doc.contains("# Errors") {
            violations.push(format!(
                "{display_path}: fallible fn `{fn_name}` is missing `# Errors` section"
            ));
        }
    }
}

/// Extracts identifier names of all non-receiver typed parameters in `sig`.
///
/// # Arguments
/// * `sig` - Function signature to inspect.
///
/// # Returns
/// Ordered list of parameter identifier strings.
fn extract_param_names(sig: &Signature) -> Vec<String> {
    let mut names = Vec::new();
    for input in &sig.inputs {
        if let FnArg::Typed(pat_ty) = input
            && let Pat::Ident(pat_ident) = &*pat_ty.pat
        {
            names.push(pat_ident.ident.to_string());
        }
    }
    names
}

/// Determines whether `attrs` includes a `#[test]` attribute.
///
/// # Arguments
/// * `attrs` - Attribute slice on a function item.
///
/// # Returns
/// `true` if any attribute path ends with `test`, otherwise `false`.
fn has_test_attribute(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        attr.path()
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "test")
    })
}

/// Determines whether a [`ReturnType`] refers to `Result` or `RookResult`.
///
/// # Arguments
/// * `output` - Function return type AST node.
///
/// # Returns
/// `true` when the return type is a path ending in `Result` or `RookResult`.
fn is_result_return(output: &ReturnType) -> bool {
    match output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => {
            if let Type::Path(type_path) = &**ty {
                type_path.path.segments.last().is_some_and(|seg| {
                    let name = seg.ident.to_string();
                    name == "Result" || name == "RookResult"
                })
            } else {
                false
            }
        }
    }
}

/// Asserts that `attrs` contains non-empty `#[doc = "..."]` text, recording a violation otherwise.
///
/// # Arguments
/// * `display_path` - File path label.
/// * `kind` - Human-readable item kind (`"struct"`, `"field"`, etc.).
/// * `name` - Item identifier label.
/// * `attrs` - Attributes attached to the item.
/// * `violations` - Mutable list receiving violation descriptions.
fn require_doc(
    display_path: &str,
    kind: &str,
    name: &str,
    attrs: &[Attribute],
    violations: &mut Vec<String>,
) {
    if collect_doc_text(attrs).trim().is_empty() {
        violations.push(format!("{display_path}: {kind} `{name}` is missing docs"));
    }
}

/// Concatenates all `#[doc = "..."]` string literals present in `attrs`.
///
/// # Arguments
/// * `attrs` - Slice of `syn::Attribute` nodes.
///
/// # Returns
/// Newline-joined documentation text.
fn collect_doc_text(attrs: &[Attribute]) -> String {
    let mut buf = String::new();
    for attr in attrs {
        if attr.path().is_ident("doc")
            && let Meta::NameValue(nv) = &attr.meta
            && let syn::Expr::Lit(expr_lit) = &nv.value
            && let Lit::Str(lit_str) = &expr_lit.lit
        {
            buf.push_str(&lit_str.value());
            buf.push(char::from(0x0A));
        }
    }
    buf
}
