// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 package manager commands (`rook pkg build`, `install`, `check`, `lock`) (`rook-driver::pkg_cmd`).
//!
//! Compiles `Collate`-ordered `R/*.R` package trees into pre-verified `ROOKPKG\x01` (`.rookpkg`)
//! archives, installs source and binary packages into `.libPaths()`, performs static + runtime
//! package QA (`DESCRIPTION`, `NAMESPACE`, `rook-sema` undefined global symbol checks, 100% `.Rd`
//! / `#' @param` documentation verification, `\examples{}`, and `tests/*.R`), and emits
//! deterministic `rook.lock` dependency manifests.

use crate::cli::{PkgCommand, driver_err};
use core::fmt::Write as _;
use rook_codegen::OptLevel;
use rook_core::{BytePos, FileId, Span};
use rook_error::{RookError, RookResult};
use rook_eval::lower_ast::lower_ast_module;
use rook_eval::value::RVal;
use rook_eval::{
    NamespaceSpec, OptLevelTag, PackageManifest, PackageVersion, RSession, RookPkgArchive,
    StdPackageKind,
};
use rook_parser::parse_source;
use rook_sema::{SemaModule, SymbolResolution, check_r46_best_practices, resolve_ast_with_imports};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Standard `base` value constants bound in `baseenv()` alongside `DEFAULT_BASE_SYMBOLS`.
const BASE_VALUE_CONSTANTS: &[&str] = &[
    ".GlobalEnv",
    ".Platform",
    ".Random.seed",
    "F",
    "LETTERS",
    "R.version",
    "R.version.string",
    "T",
    "letters",
    "p.adjust.methods",
    "pi",
];

/// Converts a codegen [`OptLevel`] to its [`OptLevelTag`] bundle header counterpart.
///
/// # Arguments
/// * `opt` - Optimization level.
///
/// # Returns
/// [`OptLevelTag`].
const fn to_bundle_opt_tag(opt: OptLevel) -> OptLevelTag {
    match opt {
        OptLevel::O0 => OptLevelTag::O0,
        OptLevel::O1 => OptLevelTag::O1,
        OptLevel::O2 => OptLevelTag::O2,
        OptLevel::O3 => OptLevelTag::O3,
    }
}

/// Reads a UTF-8 text file from `path`, wrapping I/O failures with `path`.
///
/// # Arguments
/// * `path` - Filesystem path to read.
///
/// # Returns
/// File contents as a UTF-8 `String`.
///
/// # Errors
/// Returns [`RookError::Io`] if `path` cannot be opened or decoded as UTF-8.
fn read_utf8_file(path: &Path) -> RookResult<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(err) => Err(RookError::io_with_path(path, err)),
    }
}

/// Reads raw bytes from `path`, wrapping I/O failures with `path`.
///
/// # Arguments
/// * `path` - Filesystem path to read.
///
/// # Returns
/// Raw byte vector.
///
/// # Errors
/// Returns [`RookError::Io`] if `path` cannot be read.
fn read_bin_file(path: &Path) -> RookResult<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(err) => Err(RookError::io_with_path(path, err)),
    }
}

/// Writes `bytes` to `path`, wrapping I/O failures with `path`.
///
/// # Arguments
/// * `path` - Destination filesystem path.
/// * `bytes` - Payload slice to write.
///
/// # Returns
/// `Ok(())` on write completion.
///
/// # Errors
/// Returns [`RookError::Io`] if `path` cannot be created or written.
fn write_bin_file(path: &Path, bytes: &[u8]) -> RookResult<()> {
    match fs::write(path, bytes) {
        Ok(()) => Ok(()),
        Err(err) => Err(RookError::io_with_path(path, err)),
    }
}

/// Creates `dir` and all missing parent directories, wrapping I/O failures with `dir`.
///
/// # Arguments
/// * `dir` - Directory path to ensure exists.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError::Io`] if directory creation fails.
fn ensure_dir_all(dir: &Path) -> RookResult<()> {
    match fs::create_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(err) => Err(RookError::io_with_path(dir, err)),
    }
}

/// Lists sorted filesystem child paths inside `dir` (empty when `dir` is absent or unreadable).
///
/// # Arguments
/// * `dir` - Directory path to enumerate.
///
/// # Returns
/// Lexicographically sorted child [`PathBuf`] entries.
fn list_sorted_dir_paths(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    entries
}

/// Dispatches a parsed [`PkgCommand`] (`build`, `install`, `check`, `lock`) and writes status output.
///
/// # Arguments
/// * `cmd` - Validated [`PkgCommand`].
/// * `out_writer` - Destination stdout stream.
///
/// # Returns
/// `Ok(())` when the package command succeeds.
///
/// # Errors
/// Propagates I/O, manifest/namespace, compilation, QA check, or dependency resolution errors.
pub fn execute_pkg_command(cmd: &PkgCommand, out_writer: &mut dyn Write) -> RookResult<()> {
    match cmd {
        PkgCommand::Build {
            pkg_dir,
            output,
            opt_level,
        } => execute_pkg_build(pkg_dir, output.as_deref(), *opt_level, out_writer),
        PkgCommand::Install { source, lib_dir } => {
            execute_pkg_install(source, lib_dir.as_deref(), out_writer)
        }
        PkgCommand::Check {
            pkg_dir,
            strict_r46,
            lib_dir,
        } => execute_pkg_check(pkg_dir, *strict_r46, lib_dir.as_deref(), out_writer),
        PkgCommand::Lock {
            pkg_dir,
            output,
            lib_dir,
        } => execute_pkg_lock(pkg_dir, output.as_deref(), lib_dir.as_deref(), out_writer),
    }
}

/// Compiles a source package directory `<pkg_dir>` into an in-memory [`RookPkgArchive`].
///
/// # Arguments
/// * `pkg_dir` - Root directory of the R source package containing `DESCRIPTION`.
/// * `opt_level` - Bytecode compilation tier (`-O0`..`-O3`).
///
/// # Returns
/// Verified [`RookPkgArchive`].
///
/// # Errors
/// Propagates missing `DESCRIPTION`, DCF/`NAMESPACE` syntax errors, missing `Collate` scripts, or R syntax errors.
pub fn build_pkg_archive_from_dir(
    pkg_dir: &Path,
    opt_level: OptLevel,
) -> RookResult<RookPkgArchive> {
    let desc_path = pkg_dir.join("DESCRIPTION");
    let manifest = read_utf8_file(&desc_path)
        .and_then(|desc_text| PackageManifest::parse_description_dcf(&desc_text))?;

    let ns_path = pkg_dir.join("NAMESPACE");
    let namespace_spec = if ns_path.is_file() {
        read_utf8_file(&ns_path)
            .and_then(|ns_text| NamespaceSpec::parse_namespace_source(&ns_text))?
    } else {
        NamespaceSpec::default_export_non_dot()
    };

    let (r_sources, lazy_datasets) = load_ordered_r_sources(pkg_dir, &manifest)
        .and_then(|rs| precompile_package_datasets(&pkg_dir.join("data")).map(|ds| (rs, ds)))?;
    let mut package_files = Vec::new();
    collect_relative_files(&pkg_dir.join("inst"), "inst", &mut package_files);
    collect_relative_files(&pkg_dir.join("man"), "man", &mut package_files);

    RookPkgArchive::compile_from_sources(
        manifest,
        namespace_spec,
        &r_sources,
        to_bundle_opt_tag(opt_level),
        lazy_datasets,
        package_files,
    )
}

/// Loads `R/*.R` files from `pkg_dir` in `Collate:` order (or deterministic C-locale alphabetical order).
///
/// # Arguments
/// * `pkg_dir` - Package root directory.
/// * `manifest` - Parsed [`PackageManifest`].
///
/// # Returns
/// Ordered `(relative_filename, utf8_source)` pairs.
///
/// # Errors
/// Returns [`RookError::Io`] if a `Collate`-listed `.R` file does not exist or cannot be read.
fn load_ordered_r_sources(
    pkg_dir: &Path,
    manifest: &PackageManifest,
) -> RookResult<Vec<(String, String)>> {
    let r_dir = pkg_dir.join("R");
    let mut to_read: Vec<(String, PathBuf)> = Vec::new();
    if manifest.collate.is_empty() {
        if !r_dir.is_dir() {
            return Ok(Vec::new());
        }
        for path in list_sorted_dir_paths(&r_dir) {
            let is_r_file = path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("r"));
            if is_r_file {
                let fname = path
                    .file_name()
                    .map_or_default(|n| n.to_string_lossy().into_owned());
                to_read.push((fname, path));
            }
        }
    } else {
        for rel in &manifest.collate {
            to_read.push((rel.clone(), r_dir.join(rel)));
        }
    }
    let mut out = Vec::with_capacity(to_read.len());
    for (rel_name, path) in to_read {
        let text = read_utf8_file(&path)?;
        out.push((rel_name, text));
    }
    Ok(out)
}

/// Pre-serializes `<pkg_dir>/data/*.{rds,csv,R}` datasets into binary RDS v3 payloads.
///
/// # Arguments
/// * `data_dir` - `<pkg_dir>/data` directory path.
///
/// # Returns
/// Sorted `(dataset_symbol, rds_v3_bytes)` vector.
///
/// # Errors
/// Propagates file I/O, CSV parse, or R evaluation errors.
fn precompile_package_datasets(data_dir: &Path) -> RookResult<Vec<(String, Vec<u8>)>> {
    if !data_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for path in list_sorted_dir_paths(data_dir) {
        if !path.is_file() {
            continue;
        }
        let stem = path
            .file_stem()
            .map_or_default(|s| s.to_string_lossy().into_owned());
        let ext = path
            .extension()
            .map_or_default(|s| s.to_string_lossy().into_owned());
        let maybe_res: Option<RookResult<Vec<u8>>> = if ext.eq_ignore_ascii_case("rds") {
            Some(read_bin_file(&path))
        } else if ext.eq_ignore_ascii_case("csv") {
            let mut session = RSession::default();
            let escaped = path.to_string_lossy().replace('\\', "/");
            let code = format!("serialize(read.csv(\"{escaped}\"), NULL)");
            Some(session.eval_source(FileId::MIN, &code).and_then(|res| {
                let mut warns = Vec::new();
                rook_eval::coerce::to_raw_vec(&res.value, &mut warns)
            }))
        } else if ext.eq_ignore_ascii_case("r") {
            let ser_code = format!(
                "if (exists(\"{stem}\", inherits = FALSE)) serialize(`{stem}`, NULL) else raw(0)"
            );
            Some(read_utf8_file(&path).and_then(|src| {
                let mut session = RSession::default();
                session
                    .eval_source(FileId::MIN, &src)
                    .and_then(|_| session.eval_source(FileId::MIN, &ser_code))
                    .and_then(|res| {
                        let mut warns = Vec::new();
                        rook_eval::coerce::to_raw_vec(&res.value, &mut warns)
                    })
            }))
        } else {
            None
        };
        if let Some(res) = maybe_res {
            let raw = res?;
            if !raw.is_empty() {
                out.push((stem, raw));
            }
        }
    }
    Ok(out)
}

/// Recursively collects all regular files under `dir` prefixed with `prefix` (`"inst"` or `"man"`).
///
/// # Arguments
/// * `dir` - Directory to scan.
/// * `prefix` - Relative archive path prefix.
/// * `out` - Destination `(relative_path, raw_bytes)` accumulator.
fn collect_relative_files(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
    if !dir.is_dir() {
        return;
    }
    let mut stack = vec![(dir.to_path_buf(), prefix.to_owned())];
    while let Some((cur_dir, cur_prefix)) = stack.pop() {
        for path in list_sorted_dir_paths(&cur_dir) {
            let name = path
                .file_name()
                .map_or_default(|s| s.to_string_lossy().into_owned());
            let rel = format!("{cur_prefix}/{name}");
            if path.is_dir() {
                stack.push((path, rel));
            } else {
                let bytes = fs::read(&path).unwrap_or_default();
                out.push((rel, bytes));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
}

/// Executes `rook pkg build <dir> [-o <out.rookpkg>]`.
///
/// # Arguments
/// * `pkg_dir` - Source package directory.
/// * `output` - Optional explicit `.rookpkg` output path.
/// * `opt_level` - Optimization tier.
/// * `out_writer` - Status output stream.
///
/// # Returns
/// `Ok(())` once the `.rookpkg` archive is written.
///
/// # Errors
/// Propagates build or file write errors.
fn execute_pkg_build(
    pkg_dir: &Path,
    output: Option<&Path>,
    opt_level: OptLevel,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let archive = build_pkg_archive_from_dir(pkg_dir, opt_level)?;
    let dest = match output {
        Some(p) => p.to_path_buf(),
        None => pkg_dir.with_file_name(format!(
            "{}_{}.rookpkg",
            archive.manifest.package, archive.manifest.version
        )),
    };
    let encoded = archive.encode();
    write_bin_file(&dest, &encoded)?;
    writeln!(
        out_writer,
        "rook pkg build ok: {} {} -> {} ({} bytes)",
        archive.manifest.package,
        archive.manifest.version,
        dest.display(),
        encoded.len()
    )
    .map_err(RookError::from)
}

/// Executes `rook pkg install <path_or_archive> [--lib <dir>]`.
///
/// # Arguments
/// * `source` - Source package directory or `.rookpkg` archive file.
/// * `lib_dir` - Optional target library root directory (`None` uses `.rook_lib`).
/// * `out_writer` - Status output stream.
///
/// # Returns
/// `Ok(())` once installed under `<lib_dir>/<pkg>/`.
///
/// # Errors
/// Propagates archive decoding, compilation, or filesystem write errors.
fn execute_pkg_install(
    source: &Path,
    lib_dir: Option<&Path>,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let archive = if source.is_dir() {
        build_pkg_archive_from_dir(source, OptLevel::O3)?
    } else {
        let bytes = read_bin_file(source)?;
        RookPkgArchive::decode(&bytes)?
    };
    let lib_root = lib_dir.map_or_else(
        || std::env::temp_dir().join("rook_user_lib"),
        Path::to_path_buf,
    );
    install_archive_into_lib(&archive, &lib_root)?;
    writeln!(
        out_writer,
        "rook pkg install ok: {} {} -> {}",
        archive.manifest.package,
        archive.manifest.version,
        lib_root.join(&archive.manifest.package).display()
    )
    .map_err(RookError::from)
}

/// Writes a compiled [`RookPkgArchive`] into `<lib_root>/<pkg>/` (`DESCRIPTION`, `NAMESPACE`,
/// `R/<pkg>.rookpkg`, `man/*.Rd`, and lifted `inst/**` files).
///
/// # Arguments
/// * `archive` - Verified [`RookPkgArchive`].
/// * `lib_root` - Target library root directory.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates directory creation or file write [`RookError::Io`]s.
fn install_archive_into_lib(archive: &RookPkgArchive, lib_root: &Path) -> RookResult<()> {
    let pkg_name = &archive.manifest.package;
    let dest_pkg = lib_root.join(pkg_name);
    let dest_r = dest_pkg.join("R");
    let rk_out = dest_r.join(format!("{pkg_name}.rookpkg"));
    let encoded = archive.encode();
    ensure_dir_all(&dest_r)
        .and_then(|()| {
            write_bin_file(
                &dest_pkg.join("DESCRIPTION"),
                archive.manifest.raw_dcf.as_bytes(),
            )
        })
        .and_then(|()| {
            write_bin_file(
                &dest_pkg.join("NAMESPACE"),
                archive.namespace_spec.raw_text.as_bytes(),
            )
        })
        .and_then(|()| write_bin_file(&rk_out, &encoded))
        .map(|()| {
            for (rel, bytes) in &archive.package_files {
                let lifted = rel.strip_prefix("inst/").unwrap_or(rel.as_str());
                let target = dest_pkg.join(lifted);
                let parent = target.parent().unwrap_or(&dest_pkg);
                let _ = fs::create_dir_all(parent);
                let _ = fs::write(&target, bytes);
            }
        })
}

/// Parsed `.Rd` help file summary used by `rook pkg check` documentation and `\examples{}` QA.
#[derive(Debug, Default)]
struct RdTopicSummary {
    /// Topic aliases (`\name{...}` and `\alias{...}`).
    aliases: BTreeSet<String>,
    /// Whether non-empty `\title{...}` and `\description{...}` sections exist.
    has_title_and_desc: bool,
    /// Documented parameter names inside `\arguments{\item{<param>}{...}}`.
    documented_params: BTreeSet<String>,
    /// Extracted executable R code inside `\examples{...}`.
    examples_code: String,
}

/// Inline `#'` Roxygen-style documentation summary for a top-level R function.
#[derive(Debug, Default)]
struct InlineDocSummary {
    /// Documented `@param <name>` formal parameter names.
    params: BTreeSet<String>,
    /// Whether `@returns` or `@return` is present.
    has_returns: bool,
}

/// Executes `rook pkg check <dir> [--strict-r46] [--lib <dir>]`.
///
/// Validates:
/// 1. `DESCRIPTION` required CRAN/R 4.6 metadata (`Package`, `Version`, `Title`, `Description`, `License`).
/// 2. `NAMESPACE` export completeness (`E1402`) and import availability (`E1401` / `E1403`).
/// 3. `rook-sema` undefined global symbol verification across all package closures + optional `--strict-r46` lints (`E1003`).
/// 4. 100% function and formal-parameter documentation across `man/*.Rd` or inline `#' @param` + `@returns` docblocks.
/// 5. Live execution of `.onLoad`, namespace sealing, `\examples{}` blocks, and `tests/*.R` test scripts!
///
/// # Arguments
/// * `pkg_dir` - Source package directory.
/// * `strict_r46` - Enforce `--strict-r46` static lints when `true`.
/// * `lib_dir` - Optional extra `.libPaths()` directory.
/// * `out_writer` - Status output stream.
///
/// # Returns
/// `Ok(())` when every QA gate passes.
///
/// # Errors
/// Returns [`RookError`] on any manifest, `NAMESPACE`, undefined symbol, `--strict-r46`, doc coverage, example, or test failure.
fn execute_pkg_check(
    pkg_dir: &Path,
    strict_r46: bool,
    lib_dir: Option<&Path>,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let archive = build_pkg_archive_from_dir(pkg_dir, OptLevel::O2)?;
    let manifest = &archive.manifest;
    if manifest.title.trim().is_empty()
        || manifest.description.trim().is_empty()
        || manifest.license.trim().is_empty()
    {
        return Err(driver_err(
            "rook-pkg-check",
            format!(
                "DESCRIPTION in '{}' must define non-empty Title, Description, and License fields",
                manifest.package
            ),
        ));
    }

    let mut session = RSession::default();
    configure_session_libs(&mut session, pkg_dir, lib_dir);

    let (r_sources, sema_imports) = load_ordered_r_sources(pkg_dir, manifest).and_then(|rs| {
        collect_declared_sema_imports(&mut session, manifest, &archive.namespace_spec)
            .map(|imp| (rs, imp))
    })?;
    let fn_formals = verify_pkg_sema_and_exports(&archive, &r_sources, &sema_imports, strict_r46)?;

    let temp_lib = session.vm.io_host.vfs.temp_dir(true);
    let temp_lib_path = PathBuf::from(&temp_lib).join("pkg_check_lib");
    let escaped_lib = temp_lib_path.to_string_lossy().replace('\\', "/");
    let inline_docs = parse_inline_roxygen_docs(&r_sources);
    let (exported_syms, rd_summaries) = install_archive_into_lib(&archive, &temp_lib_path)
        .and_then(|()| {
            session.eval_source(
                FileId::MIN,
                &format!(
                    ".libPaths(c(\"{escaped_lib}\", .libPaths())); library(\"{}\", character.only = TRUE)",
                    manifest.package
                ),
            )
        })
        .and_then(|_| query_loaded_exports(&mut session, &manifest.package))
        .and_then(|exps| {
            parse_man_dir_rd_topics(&pkg_dir.join("man")).and_then(|rds| {
                verify_100_percent_export_docs(
                    &manifest.package,
                    &exps,
                    &fn_formals,
                    &rds,
                    &inline_docs,
                )
                .map(|()| (exps, rds))
            })
        })?;

    for rd in &rd_summaries {
        if !rd.examples_code.trim().is_empty() {
            let _ = session.eval_source(FileId::MIN, &rd.examples_code)?;
        }
    }

    let test_count = run_package_tests_dir(&mut session, &pkg_dir.join("tests"))?;
    writeln!(
        out_writer,
        "rook pkg check ok: {} {} ({} exports, {} test files)",
        manifest.package,
        manifest.version,
        exported_syms.len(),
        test_count
    )
    .map_err(RookError::from)
}

/// Runs `--strict-r46` checks, export completeness, and undefined-global analysis over `r_sources`.
///
/// # Arguments
/// * `archive` - Built [`rook_eval::RookPkgArchive`].
/// * `r_sources` - Ordered `(rel_path, source_text)` pairs under `R/`.
/// * `sema_imports` - Declared `(pkg_name, exported_symbols)` import list.
/// * `strict_r46` - Whether to enforce R 4.6 best-practice lints.
///
/// # Returns
/// Map from top-level function name to its ordered formal parameter names.
///
/// # Errors
/// Propagates parse, `--strict-r46`, missing export, or undefined-global [`RookError`]s.
fn verify_pkg_sema_and_exports(
    archive: &rook_eval::RookPkgArchive,
    r_sources: &[(String, String)],
    sema_imports: &[(String, Vec<String>)],
    strict_r46: bool,
) -> RookResult<BTreeMap<String, Vec<String>>> {
    let import_refs: Vec<(&str, Vec<&str>)> = sema_imports
        .iter()
        .map(|(p, syms)| (p.as_str(), syms.iter().map(String::as_str).collect()))
        .collect();
    let import_slices: Vec<(&str, &[&str])> = import_refs
        .iter()
        .map(|(p, v)| (*p, v.as_slice()))
        .collect();

    if strict_r46 {
        for (_rel, src) in r_sources {
            let mut interner = SymbolInterner::new();
            parse_source(FileId::MIN, src, &mut interner)
                .and_then(|ast| resolve_ast_with_imports(ast, &mut interner, &import_slices))
                .and_then(|sema| {
                    check_r46_best_practices(&sema, &interner)
                        .into_iter()
                        .next()
                        .map_or(Ok(()), |lint| Err(lint.into_rook_error()))
                })?;
        }
    }

    let combined_r = r_sources
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let mut interner = SymbolInterner::new();
    parse_source(FileId::MIN, &combined_r, &mut interner)
        .and_then(|comb_ast| lower_ast_module(&comb_ast, &interner).map(|stmts| (comb_ast, stmts)))
        .and_then(|(comb_ast, lowered_stmts)| {
            let (mut defined_pkg_syms, formals) =
                collect_top_level_defs_and_formals(&lowered_stmts);
            for (ds_name, _) in &archive.lazy_datasets {
                defined_pkg_syms.insert(ds_name.clone());
            }
            for exp in &archive.namespace_spec.exports {
                if !defined_pkg_syms.contains(exp) {
                    return Err(RookError::NamespaceExportMissing {
                        package: archive.manifest.package.clone(),
                        symbol: exp.clone(),
                    });
                }
            }
            resolve_ast_with_imports(comb_ast, &mut interner, &import_slices)
                .map(|sema| (sema, defined_pkg_syms, formals))
        })
        .and_then(|(comb_sema, defined_pkg_syms, formals)| {
            verify_no_undefined_globals_in_functions(&comb_sema, &interner, &defined_pkg_syms)
                .map(|()| formals)
        })
}

/// Registers `--lib <dir>` and `<pkg_dir>/..` in `session`'s `.libPaths()`.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `pkg_dir` - Package directory being checked or locked.
/// * `lib_dir` - Optional explicit `--lib` path.
fn configure_session_libs(session: &mut RSession, pkg_dir: &Path, lib_dir: Option<&Path>) {
    let mut dirs = Vec::new();
    if let Some(ld) = lib_dir {
        dirs.push(ld.to_string_lossy().replace('\\', "/"));
    }
    let _ = pkg_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|parent| dirs.push(parent.to_string_lossy().replace('\\', "/")));
    let quoted: Vec<String> = dirs.into_iter().map(|d| format!("\"{d}\"")).collect();
    let cmd = format!(".libPaths(c({}, .libPaths()))", quoted.join(", "));
    let _ = session.eval_source(FileId::MIN, &cmd);
}

/// Resolves all symbols imported via `Depends` and `NAMESPACE` `import` / `importFrom` for `rook-sema`.
///
/// # Arguments
/// * `session` - Sandbox [`RSession`] with `.libPaths()` configured.
/// * `manifest` - Package [`PackageManifest`].
/// * `spec` - Package [`NamespaceSpec`].
///
/// # Returns
/// Ordered `(pkg_name, exported_symbol_names)` list.
///
/// # Errors
/// Propagates [`RookError::PackageNotFound`] (`E1401`) or [`RookError::NamespaceExportMissing`] (`E1402`).
fn collect_declared_sema_imports(
    session: &mut RSession,
    manifest: &PackageManifest,
    spec: &NamespaceSpec,
) -> RookResult<Vec<(String, Vec<String>)>> {
    let mut map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for dep in &manifest.depends {
        if dep.package == "R" || dep.package == "base" {
            continue;
        }
        let exps = query_loaded_exports(session, &dep.package)?;
        map.entry(dep.package.clone()).or_default().extend(exps);
    }
    for imp in &spec.imports {
        let exps = query_loaded_exports(session, &imp.package)?;
        let filtered = exps.into_iter().filter(|s| !imp.except.contains(s));
        map.entry(imp.package.clone()).or_default().extend(filtered);
    }
    for (pkg, items) in &spec.import_from {
        let exps = query_loaded_exports(session, pkg)?;
        let entry = map.entry(pkg.clone()).or_default();
        for item in items {
            if !exps.contains(&item.exported_name) {
                return Err(RookError::NamespaceExportMissing {
                    package: pkg.clone(),
                    symbol: item.exported_name.clone(),
                });
            }
            entry.insert(item.local_name.clone());
        }
    }
    Ok(map
        .into_iter()
        .map(|(p, set)| (p, set.into_iter().collect()))
        .collect())
}

/// Loads `pkg` in `session` via `loadNamespace` and returns its exported symbol set.
///
/// # Arguments
/// * `session` - Active [`RSession`].
/// * `pkg` - Target package name.
///
/// # Returns
/// Set of exported symbol names.
///
/// # Errors
/// Propagates namespace load errors (`E1401`, `E1403`).
fn query_loaded_exports(session: &mut RSession, pkg: &str) -> RookResult<BTreeSet<String>> {
    session
        .eval_source(
            FileId::MIN,
            &format!("getNamespaceExports(loadNamespace(\"{pkg}\"))"),
        )
        .and_then(|out| rook_eval::coerce::to_chr_vec(&out.value))
        .map(|chrs| chrs.into_iter().flatten().collect())
}

/// Extracts top-level assigned symbol names (`sym <- ...`) and `fn_name -> [formal_params]` from lowered statements.
///
/// # Arguments
/// * `stmts` - Lowered top-level [`RVal`] statements.
///
/// # Returns
/// `(defined_symbol_names, fn_formals_map)`.
fn collect_top_level_defs_and_formals(
    stmts: &[RVal],
) -> (BTreeSet<String>, BTreeMap<String, Vec<String>>) {
    let mut names = BTreeSet::new();
    let mut formals = BTreeMap::new();
    for mut stmt in stmts {
        while let RVal::Call(p_lc) = stmt
            && matches!(&p_lc.head, RVal::Symbol(op) if op == "(")
        {
            stmt = p_lc.args.first().map_or(&RVal::Null, |(_, inner)| inner);
        }
        let RVal::Call(lc) = stmt else {
            continue;
        };
        if !matches!(&lc.head, RVal::Symbol(op) if op == "<-") {
            continue;
        }
        let target_name = lc.args.first().and_then(|(_, lhs_val)| {
            if let RVal::Symbol(s) = lhs_val {
                Some(s.clone())
            } else if matches!(lhs_val, RVal::Atomic(_)) {
                rook_eval::coerce::to_chr_vec(lhs_val)
                    .ok()
                    .and_then(|c| c.first().cloned().flatten())
            } else {
                None
            }
        });
        let Some(sym_name) = target_name else {
            continue;
        };
        names.insert(sym_name.clone());
        if let Some((_, RVal::Call(fn_lc))) = lc.args.get(1)
            && matches!(&fn_lc.head, RVal::Symbol(h) if h == "function")
        {
            let pnames: Vec<String> = fn_lc
                .args
                .first()
                .and_then(|(_, v)| v.attrs())
                .and_then(|a| a.names.as_ref())
                .map_or_default(|nms| nms.iter().flatten().cloned().collect());
            formals.insert(sym_name, pnames);
        }
    }
    (names, formals)
}

/// Checks every expression inside `ScopeKind::Function` scopes of `sema` for unresolved global symbols
/// (`codetools::checkUsagePackage` clean-room counterpart).
///
/// # Arguments
/// * `sema` - Resolved [`SemaModule`].
/// * `interner` - [`SymbolInterner`].
/// * `defined_pkg_syms` - Package-level bindings and datasets.
///
/// # Returns
/// `Ok(())` when every symbol inside package functions resolves cleanly.
///
/// # Errors
/// Returns [`RookError::Sema`] on the first undefined global variable or function reference.
fn verify_no_undefined_globals_in_functions(
    sema: &SemaModule,
    interner: &SymbolInterner,
    defined_pkg_syms: &BTreeSet<String>,
) -> RookResult<()> {
    let global_scope = sema.scopes.global_scope();
    for (&expr_id, res) in &sema.symbol_resolutions {
        let SymbolResolution::UnboundDynamic(sym) = res else {
            continue;
        };
        let scope_id = sema.expr_scope(expr_id).unwrap_or(global_scope);
        if sema.scopes.owning_frame_of(scope_id) == global_scope {
            continue;
        }
        let name = interner.resolve(*sym).unwrap_or("");
        if defined_pkg_syms.contains(name) || BASE_VALUE_CONSTANTS.contains(&name) {
            continue;
        }
        let zero_span = Span::point(FileId::MIN, BytePos::ZERO);
        let span = sema.ast.arena.expr(expr_id).map_or(zero_span, |n| n.span);
        return Err(RookError::Sema {
            message: format!("no visible global function or variable definition for '{name}'"),
            span,
        });
    }
    Ok(())
}

/// Parses all `man/*.Rd` files into [`RdTopicSummary`] records.
///
/// # Arguments
/// * `man_dir` - `<pkg_dir>/man` directory.
///
/// # Returns
/// Vector of parsed [`RdTopicSummary`] entries.
///
/// # Errors
/// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) on unbalanced `.Rd` braces or [`RookError::Io`].
fn parse_man_dir_rd_topics(man_dir: &Path) -> RookResult<Vec<RdTopicSummary>> {
    if !man_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for file in list_sorted_dir_paths(man_dir) {
        let is_rd = file.is_file()
            && file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("rd"));
        if is_rd {
            let label = file.to_string_lossy().into_owned();
            let summary =
                read_utf8_file(&file).and_then(|text| parse_single_rd_summary(&label, &text))?;
            out.push(summary);
        }
    }
    Ok(out)
}

/// Parses `\name`, `\alias`, `\title`, `\description`, `\arguments` (`\item{param}`), and `\examples` from `.Rd` text.
///
/// # Arguments
/// * `source_name` - Filename for diagnostic reporting.
/// * `text` - Raw `.Rd` UTF-8 text.
///
/// # Returns
/// [`RdTopicSummary`].
///
/// # Errors
/// Returns [`RookError::RdSyntaxInvalid`] (`E1603`) on unbalanced `{` / `}` braces.
fn parse_single_rd_summary(source_name: &str, text: &str) -> RookResult<RdTopicSummary> {
    let mut depth: i32 = 0;
    for (line_idx, line) in text.lines().enumerate() {
        let active = line.split('%').next().unwrap_or("");
        let mut prev_esc = false;
        for ch in active.chars() {
            if prev_esc {
                prev_esc = false;
                continue;
            }
            if ch == '\\' {
                prev_esc = true;
            } else if ch == '{' {
                depth = depth.saturating_add(1);
            } else if ch == '}' {
                depth = depth.saturating_sub(1);
                if depth < 0 {
                    return Err(RookError::RdSyntaxInvalid {
                        source_name: source_name.to_owned(),
                        line: u32::try_from(line_idx.saturating_add(1)).unwrap_or(1),
                        reason: "unmatched closing '}'".to_owned(),
                    });
                }
            }
        }
    }
    if depth != 0 {
        return Err(RookError::RdSyntaxInvalid {
            source_name: source_name.to_owned(),
            line: u32::try_from(text.lines().count().max(1)).unwrap_or(1),
            reason: "unclosed '{' brace in .Rd document".to_owned(),
        });
    }

    let mut summary = RdTopicSummary::default();
    for nm in extract_rd_tag_blocks(text, "\\name") {
        summary.aliases.insert(nm.trim().to_owned());
    }
    for al in extract_rd_tag_blocks(text, "\\alias") {
        summary.aliases.insert(al.trim().to_owned());
    }
    let has_title = extract_rd_tag_blocks(text, "\\title")
        .iter()
        .any(|s| !s.trim().is_empty());
    let has_desc = extract_rd_tag_blocks(text, "\\description")
        .iter()
        .any(|s| !s.trim().is_empty());
    summary.has_title_and_desc = has_title && has_desc;

    for args_block in extract_rd_tag_blocks(text, "\\arguments") {
        for raw_param in extract_rd_tag_blocks(&args_block, "\\item") {
            for part in raw_param.split(',') {
                let p = part.trim();
                if p == "\\dots" || p == "..." {
                    summary.documented_params.insert("...".to_owned());
                } else if !p.is_empty() {
                    summary.documented_params.insert(p.to_owned());
                }
            }
        }
    }
    summary.examples_code = extract_rd_tag_blocks(text, "\\examples").join("\n");
    Ok(summary)
}

/// Extracts all balanced `{...}` first-argument blocks following occurrences of `tag` (e.g. `"\\alias"`).
///
/// # Arguments
/// * `text` - `.Rd` source text.
/// * `tag` - Backslash macro tag.
///
/// # Returns
/// Vector of extracted inner strings.
fn extract_rd_tag_blocks(text: &str, tag: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut search_from: usize = 0;
    while let Some(rel_pos) = text.get(search_from..).and_then(|s| s.find(tag)) {
        let after_tag = search_from
            .saturating_add(rel_pos)
            .saturating_add(tag.len());
        let tail = text.get(after_tag..).unwrap_or("");
        if tail.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
            search_from = after_tag;
            continue;
        }
        let ws_skip: usize = tail
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum();
        let brace_pos = after_tag.saturating_add(ws_skip);
        let Some(after_open) = text.get(brace_pos..).and_then(|s| s.strip_prefix('{')) else {
            search_from = brace_pos;
            continue;
        };
        let mut depth: usize = 1;
        let mut prev_esc = false;
        let mut collected = String::new();
        let mut consumed: usize = 1;
        for ch in after_open.chars() {
            consumed = consumed.saturating_add(ch.len_utf8());
            if prev_esc {
                collected.push(ch);
                prev_esc = false;
                continue;
            }
            if ch == '\\' {
                collected.push(ch);
                prev_esc = true;
            } else if ch == '{' {
                depth = depth.saturating_add(1);
                collected.push(ch);
            } else if ch == '}' {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
                collected.push(ch);
            } else {
                collected.push(ch);
            }
        }
        out.push(collected);
        search_from = brace_pos.saturating_add(consumed);
    }
    out
}

/// Scans `R/*.R` files for inline `#'` Roxygen-style `@param <arg>` and `@returns` / `@return` blocks.
///
/// # Arguments
/// * `r_sources` - `(filename, utf8_source)` pairs.
///
/// # Returns
/// Map from function name to [`InlineDocSummary`].
fn parse_inline_roxygen_docs(r_sources: &[(String, String)]) -> BTreeMap<String, InlineDocSummary> {
    let mut out = BTreeMap::new();
    for (_fname, src) in r_sources {
        let mut pending: Option<InlineDocSummary> = None;
        for raw_line in src.lines() {
            let trimmed = raw_line.trim();
            if let Some(doc_body) = trimmed.strip_prefix("#'") {
                let entry = pending.get_or_insert_with(InlineDocSummary::default);
                let dtrim = doc_body.trim();
                if let Some(rest) = dtrim.strip_prefix("@param ") {
                    for p in rest
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        entry.params.insert(p.to_owned());
                    }
                } else if dtrim.starts_with("@returns") || dtrim.starts_with("@return") {
                    entry.has_returns = true;
                }
            } else if trimmed.is_empty() {
                pending = None;
            } else if let Some(doc) = pending.take()
                && let Some(arrow_pos) = trimmed.find("<-")
            {
                let lhs = trimmed
                    .get(..arrow_pos)
                    .unwrap_or("")
                    .trim()
                    .trim_matches('`')
                    .trim_matches('"');
                out.insert(lhs.to_owned(), doc);
            }
        }
    }
    out
}

/// Enforces 100% topic + `@param` / `\item{<param>}` documentation on every exported function.
///
/// # Arguments
/// * `pkg_name` - Package name.
/// * `exports` - Exported symbol names.
/// * `fn_formals` - Map from function name to formal parameter names.
/// * `rd_topics` - Parsed `man/*.Rd` topics.
/// * `inline_docs` - Parsed `#'` docblocks.
///
/// # Returns
/// `Ok(())` when 100% documented.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] detailing missing function or parameter docs.
fn verify_100_percent_export_docs(
    pkg_name: &str,
    exports: &BTreeSet<String>,
    fn_formals: &BTreeMap<String, Vec<String>>,
    rd_topics: &[RdTopicSummary],
    inline_docs: &BTreeMap<String, InlineDocSummary>,
) -> RookResult<()> {
    for exp in exports {
        let rd_match = rd_topics.iter().find(|t| t.aliases.contains(exp));
        let inline_match = inline_docs.get(exp);

        if let Some(formals) = fn_formals.get(exp) {
            let has_topic_doc = rd_match.is_some_and(|t| t.has_title_and_desc)
                || inline_match.is_some_and(|d| d.has_returns);
            if !has_topic_doc {
                return Err(driver_err(
                    "rook-pkg-check",
                    format!(
                        "exported function '{pkg_name}::{exp}' is missing .Rd (\\title + \\description) or inline #' @returns documentation"
                    ),
                ));
            }
            for param in formals {
                let param_ok = rd_match.is_some_and(|t| t.documented_params.contains(param))
                    || inline_match.is_some_and(|d| d.params.contains(param));
                if !param_ok {
                    return Err(driver_err(
                        "rook-pkg-check",
                        format!(
                            "exported function '{pkg_name}::{exp}' is missing documentation for formal parameter '{param}'"
                        ),
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Runs all `tests/*.R` scripts inside `session`, returning the number of executed test scripts.
///
/// # Arguments
/// * `session` - Active [`RSession`] with the checked package attached.
/// * `tests_dir` - `<pkg_dir>/tests` directory.
///
/// # Returns
/// Count of executed `.R` test files.
///
/// # Errors
/// Propagates any test script failure (`stop(...)` / runtime error).
fn run_package_tests_dir(session: &mut RSession, tests_dir: &Path) -> RookResult<usize> {
    if !tests_dir.is_dir() {
        return Ok(0);
    }
    let mut count: usize = 0;
    for file in list_sorted_dir_paths(tests_dir) {
        let is_r = file.is_file()
            && file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("r"));
        if is_r {
            let _ = read_utf8_file(&file).and_then(|src| session.eval_source(FileId::MIN, &src))?;
            count = count.saturating_add(1);
        }
    }
    Ok(count)
}

/// Resolved entry inside a deterministic `rook.lock` dependency graph.
#[derive(Debug, Clone)]
struct LockedPkgEntry {
    /// Package name.
    package: String,
    /// Exact resolved version.
    version: PackageVersion,
    /// License identifier.
    license: String,
    /// Source provenance (`"builtin-r46"` or `"local"`).
    source: &'static str,
    /// Hex FNV-1a64 content digest.
    checksum_fnv1a64: String,
}

/// Executes `rook pkg lock <dir> [-o <rook.lock>] [--lib <dir>]`.
///
/// # Arguments
/// * `pkg_dir` - Source package directory.
/// * `output` - Optional lockfile destination (`None` writes `<pkg_dir>/rook.lock`).
/// * `lib_dir` - Optional extra library search directory.
/// * `out_writer` - Status output stream.
///
/// # Returns
/// `Ok(())` once `rook.lock` is written.
///
/// # Errors
/// Propagates [`RookError::PackageNotFound`] (`E1401`), [`RookError::NamespaceCycleDetected`] (`E1403`),
/// version constraint violations, or write errors.
fn execute_pkg_lock(
    pkg_dir: &Path,
    output: Option<&Path>,
    lib_dir: Option<&Path>,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let root_archive = build_pkg_archive_from_dir(pkg_dir, OptLevel::O0)?;
    let mut search_dirs = Vec::new();
    if let Some(ld) = lib_dir {
        search_dirs.push(ld.to_path_buf());
    }
    let _ = pkg_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|parent| search_dirs.push(parent.to_path_buf()));

    let mut visiting = Vec::new();
    let mut resolved: BTreeMap<String, LockedPkgEntry> = BTreeMap::new();
    resolve_lock_graph(
        &root_archive.manifest,
        Some(&root_archive.encode()),
        &search_dirs,
        &mut visiting,
        &mut resolved,
    )?;

    let dest = output.map_or_else(|| pkg_dir.join("rook.lock"), Path::to_path_buf);
    let json = format_lockfile_json(&root_archive.manifest.package, &resolved);
    write_bin_file(&dest, json.as_bytes())?;
    writeln!(
        out_writer,
        "rook pkg lock ok: {} ({} packages locked -> {})",
        root_archive.manifest.package,
        resolved.len(),
        dest.display()
    )
    .map_err(RookError::from)
}

/// Depth-first dependency resolver populating `resolved` and detecting cycles (`E1403`).
///
/// # Arguments
/// * `manifest` - Current [`PackageManifest`].
/// * `preencoded_bytes` - Optional pre-built archive bytes for FNV-1a64 hashing.
/// * `search_dirs` - Library directories searched for non-standard dependencies.
/// * `visiting` - Active DFS stack.
/// * `resolved` - Output map of locked packages.
///
/// # Returns
/// `Ok(())` when `manifest` and its transitive dependencies resolve cleanly.
///
/// # Errors
/// Returns [`RookError::NamespaceCycleDetected`] (`E1403`), [`RookError::PackageNotFound`] (`E1401`),
/// or version constraint mismatch errors.
fn resolve_lock_graph(
    manifest: &PackageManifest,
    preencoded_bytes: Option<&[u8]>,
    search_dirs: &[PathBuf],
    visiting: &mut Vec<String>,
    resolved: &mut BTreeMap<String, LockedPkgEntry>,
) -> RookResult<()> {
    let pkg = &manifest.package;
    if let Some(pos) = visiting.iter().position(|p| p == pkg) {
        let mut chain = visiting.get(pos..).unwrap_or_default().to_vec();
        chain.push(pkg.clone());
        return Err(RookError::NamespaceCycleDetected {
            cycle_path: chain.join(" -> "),
        });
    }
    if resolved.contains_key(pkg) {
        return Ok(());
    }
    visiting.push(pkg.clone());

    let r_ver = PackageVersion::r_current();
    for dep in manifest.depends.iter().chain(manifest.imports.iter()) {
        if dep.package == "R" {
            if let Some((op, ref req)) = dep.constraint
                && !op.matches(&r_ver, req)
            {
                let _ = visiting.pop();
                return Err(driver_err(
                    "rook-pkg-lock",
                    format!("package '{pkg}' requires R ({req}), current is {r_ver}"),
                ));
            }
            continue;
        }
        let (dep_manifest, dep_bytes, dep_src) = find_dep_for_lock(&dep.package, search_dirs)?;
        if let Some((op, ref req)) = dep.constraint
            && !op.matches(&dep_manifest.version, req)
        {
            let _ = visiting.pop();
            return Err(driver_err(
                "rook-pkg-lock",
                format!(
                    "package '{pkg}' requires '{}' ({req}), found {}",
                    dep.package, dep_manifest.version
                ),
            ));
        }
        resolve_lock_graph(
            &dep_manifest,
            Some(&dep_bytes),
            search_dirs,
            visiting,
            resolved,
        )?;
        let _ = resolved
            .get_mut(&dep.package)
            .map(|entry| entry.source = dep_src);
    }

    let _ = visiting.pop();
    let hash_input = preencoded_bytes.unwrap_or(manifest.raw_dcf.as_bytes());
    let digest = rook_eval::bundle::fnv1a64(hash_input);
    resolved.insert(
        pkg.clone(),
        LockedPkgEntry {
            package: pkg.clone(),
            version: manifest.version.clone(),
            license: manifest.license.clone(),
            source: "local",
            checksum_fnv1a64: format!("{digest:016x}"),
        },
    );
    Ok(())
}

/// Locates a dependency manifest and canonical bytes across `search_dirs` or bundled [`StdPackageKind`]s.
///
/// # Arguments
/// * `dep_name` - Dependency package name.
/// * `search_dirs` - Local library directories.
///
/// # Returns
/// `(PackageManifest, canonical_bytes, source_kind)`.
///
/// # Errors
/// Returns [`RookError::PackageNotFound`] (`E1401`) if not found.
fn find_dep_for_lock(
    dep_name: &str,
    search_dirs: &[PathBuf],
) -> RookResult<(PackageManifest, Vec<u8>, &'static str)> {
    for dir in search_dirs {
        let candidate = dir.join(dep_name);
        let rk_file = candidate.join("R").join(format!("{dep_name}.rookpkg"));
        if rk_file.is_file() {
            return read_bin_file(&rk_file).and_then(|bytes| {
                RookPkgArchive::decode(&bytes).map(|arch| (arch.manifest, bytes, "local"))
            });
        }
        if candidate.join("DESCRIPTION").is_file() {
            return build_pkg_archive_from_dir(&candidate, OptLevel::O0).map(|arch| {
                let bytes = arch.encode();
                (arch.manifest, bytes, "local")
            });
        }
    }
    if let Some(std_k) = StdPackageKind::from_name(dep_name) {
        let manifest = std_k.manifest();
        let dcf_bytes = manifest.raw_dcf.as_bytes().to_vec();
        return Ok((manifest, dcf_bytes, "builtin-r46"));
    }
    Err(RookError::PackageNotFound {
        package: dep_name.to_owned(),
    })
}

/// Serializes `resolved` into deterministic, human-readable `rook.lock` JSON.
///
/// # Arguments
/// * `root_pkg` - Root package name.
/// * `resolved` - Sorted map of locked packages.
///
/// # Returns
/// Formatted UTF-8 JSON lockfile string.
fn format_lockfile_json(root_pkg: &str, resolved: &BTreeMap<String, LockedPkgEntry>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"lockfile_version\": 1,");
    let _ = writeln!(out, "  \"r_version\": \"4.6.0\",");
    let _ = writeln!(out, "  \"root_package\": \"{root_pkg}\",");
    let _ = writeln!(out, "  \"packages\": [");
    let total = resolved.len();
    for (idx, entry) in resolved.values().enumerate() {
        let comma = if idx.saturating_add(1) < total {
            ","
        } else {
            ""
        };
        let esc_lic = entry.license.replace('"', "\\\"");
        let _ = writeln!(
            out,
            "    {{ \"package\": \"{}\", \"version\": \"{}\", \"license\": \"{esc_lic}\", \"source\": \"{}\", \"fnv1a64\": \"{}\" }}{comma}",
            entry.package, entry.version, entry.source, entry.checksum_fnv1a64
        );
    }
    let _ = writeln!(out, "  ]");
    let _ = writeln!(out, "}}");
    out
}
