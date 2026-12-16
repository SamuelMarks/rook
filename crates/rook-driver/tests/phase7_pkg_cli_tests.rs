// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 7.4 tests for `rook pkg build`, `install`, `check`, and `lock`.
#![allow(clippy::too_many_lines)]

use rook_codegen::{ClangToolDriver, OptLevel};
use rook_core::{FileId, RLogical};
use rook_driver::{PkgCommand, RookCommand, parse_rook_args, run_rook_cli};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};

/// Converts `&[&str]` tokens into a `Vec<String>` CLI `argv`.
///
/// # Arguments
/// * `tokens` - CLI tokens.
///
/// # Returns
/// Owned `Vec<String>`.
fn argv(tokens: &[&str]) -> Vec<String> {
    tokens.iter().map(|s| (*s).to_owned()).collect()
}

/// Executes `run_rook_cli` with `tokens` and returns captured UTF-8 stdout.
///
/// # Arguments
/// * `tokens` - Full CLI arguments starting with `"rook"`.
///
/// # Returns
/// Captured stdout text.
///
/// # Errors
/// Propagates driver or command execution [`RookError`]s.
fn exec_cli(tokens: &[&str]) -> RookResult<String> {
    let mut stdin = Cursor::new(Vec::<u8>::new());
    let mut stdout = Vec::<u8>::new();
    let args = argv(tokens);
    let clang = ClangToolDriver::default();
    run_rook_cli(&args, &clang, None, &mut stdin, &mut stdout)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Writes UTF-8 `content` to `path`, creating parent directories automatically.
///
/// # Arguments
/// * `path` - Target file path.
/// * `content` - UTF-8 text.
///
/// # Returns
/// `Ok(())`.
///
/// # Errors
/// Propagates filesystem errors.
fn write_disk_text(path: &Path, content: &str) -> RookResult<()> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| RookError::io_with_path(p, e))?;
    }
    fs::write(path, content.as_bytes()).map_err(|e| RookError::io_with_path(path, e))
}

/// Creates a unique scratch directory under `std::env::temp_dir()` for isolated package CLI tests.
///
/// # Arguments
/// * `tag` - Unique directory suffix.
///
/// # Returns
/// Created directory [`PathBuf`].
///
/// # Errors
/// Propagates filesystem creation errors.
fn make_scratch_dir(tag: &str) -> RookResult<PathBuf> {
    let dir = std::env::temp_dir().join(format!("rook_phase7_pkg_{}_{}", std::process::id(), tag));
    if dir.exists() {
        let _ = fs::remove_dir_all(&dir);
    }
    fs::create_dir_all(&dir).map_err(|e| RookError::io_with_path(&dir, e))?;
    Ok(dir)
}

/// Exercises every CLI flag and error path for `rook pkg <build|install|check|lock>`.
#[test]
fn rook_pkg_cli_parser_covers_all_subcommands_flags_and_errors() -> RookResult<()> {
    for (tokens, expected) in [
        (
            &["rook", "pkg", "build", "my_pkg", "-O1", "-o", "out.rookpkg"][..],
            RookCommand::Pkg(PkgCommand::Build {
                pkg_dir: PathBuf::from("my_pkg"),
                output: Some(PathBuf::from("out.rookpkg")),
                opt_level: OptLevel::O1,
            }),
        ),
        (
            &["rook", "pkg", "build", "my_pkg", "-O0"][..],
            RookCommand::Pkg(PkgCommand::Build {
                pkg_dir: PathBuf::from("my_pkg"),
                output: None,
                opt_level: OptLevel::O0,
            }),
        ),
        (
            &["rook", "pkg", "install", "my_pkg", "--lib", "/tmp/lib"][..],
            RookCommand::Pkg(PkgCommand::Install {
                source: PathBuf::from("my_pkg"),
                lib_dir: Some(PathBuf::from("/tmp/lib")),
            }),
        ),
        (
            &[
                "rook",
                "pkg",
                "check",
                "my_pkg",
                "--strict-r46",
                "--lib",
                "/tmp/lib",
            ][..],
            RookCommand::Pkg(PkgCommand::Check {
                pkg_dir: PathBuf::from("my_pkg"),
                strict_r46: true,
                lib_dir: Some(PathBuf::from("/tmp/lib")),
            }),
        ),
        (
            &[
                "rook",
                "pkg",
                "lock",
                "my_pkg",
                "-o",
                "custom.lock",
                "--lib",
                "/tmp/lib",
            ][..],
            RookCommand::Pkg(PkgCommand::Lock {
                pkg_dir: PathBuf::from("my_pkg"),
                output: Some(PathBuf::from("custom.lock")),
                lib_dir: Some(PathBuf::from("/tmp/lib")),
            }),
        ),
    ] {
        ensure(
            parse_rook_args(&argv(tokens))? == expected,
            "rook pkg CLI parse match",
        )?;
    }

    for bad in [
        &["rook", "pkg"][..],
        &["rook", "pkg", "unknown_sub"][..],
        &["rook", "pkg", "build"][..],
        &["rook", "pkg", "build", "d", "-o"][..],
        &["rook", "pkg", "build", "d", "--bad"][..],
        &["rook", "pkg", "build", "d1", "d2"][..],
        &["rook", "pkg", "install"][..],
        &["rook", "pkg", "install", "d", "--lib"][..],
        &["rook", "pkg", "install", "d", "--bad"][..],
        &["rook", "pkg", "install", "d1", "d2"][..],
        &["rook", "pkg", "check"][..],
        &["rook", "pkg", "check", "d", "--lib"][..],
        &["rook", "pkg", "check", "d", "--bad"][..],
        &["rook", "pkg", "check", "d1", "d2"][..],
        &["rook", "pkg", "lock"][..],
        &["rook", "pkg", "lock", "d", "-o"][..],
        &["rook", "pkg", "lock", "d", "--lib"][..],
        &["rook", "pkg", "lock", "d", "--bad"][..],
        &["rook", "pkg", "lock", "d1", "d2"][..],
    ] {
        ensure(
            parse_rook_args(&argv(bad)).is_err(),
            "invalid rook pkg CLI args rejected",
        )?;
    }
    Ok(())
}

/// Verifies end-to-end `rook pkg build`, `install` (from dir & `.rookpkg`), `check`, and `lock`.
#[test]
fn rook_pkg_build_install_check_and_lock_end_to_end() -> RookResult<()> {
    let ws = make_scratch_dir("e2e")?;
    let lib_dir = ws.join("lib");
    let up_dir = ws.join("upmath");
    let dn_dir = ws.join("downstat");

    // 1. Upstream package `upmath` (no explicit Collate, documented via inline `#'` Roxygen blocks + CSV/RDS/R data + inst)
    write_disk_text(
        &up_dir.join("DESCRIPTION"),
        "Package: upmath\nVersion: 1.1.0\nTitle: Upstream Math\nDescription: Clean-room upstream math helpers.\nLicense: Apache-2.0 WITH LLVM-exception\nLazyData: true\n",
    )?;
    write_disk_text(&up_dir.join("NAMESPACE"), "export(double_it, sum_dots)\n")?;
    write_disk_text(
        &up_dir.join("R/ops.R"),
        r"
#' Doubles a numeric input.
#' @param x Numeric vector.
#' @returns Doubled numeric vector.
double_it <- function(x) {
    x * 2
}

#' Sums variadic numeric inputs.
#' @param ... Numeric vectors.
#' @return Scalar sum.
sum_dots <- function(...) {
    sum(...)
}
",
    )?;
    write_disk_text(&up_dir.join("data/grid_csv.csv"), "u,v\n10,20\n")?;
    write_disk_text(&up_dir.join("data/seq_r.R"), "seq_r <- c(5L, 6L, 7L)\n")?;
    let mut rds_sess = RSession::default();
    let rds_val = rds_sess
        .eval_source(FileId::MIN, "serialize(c(11L, 22L), NULL)")?
        .value;
    if let rook_eval::value::RVal::Atomic(vb) = rds_val
        && let rook_eval::value::AtomicStorage::Raw(raw) = &vb.storage
    {
        fs::write(up_dir.join("data/bin_rds.rds"), raw)
            .map_err(|e| RookError::io_with_path(up_dir.join("data/bin_rds.rds"), e))?;
    }
    write_disk_text(&up_dir.join("inst/config/spec.txt"), "v1")?;

    let up_archive = ws.join("upmath_1.1.0.rookpkg");
    let build_out = exec_cli(&[
        "rook",
        "pkg",
        "build",
        &up_dir.to_string_lossy(),
        "-O2",
        "-o",
        &up_archive.to_string_lossy(),
    ])?;
    ensure(
        build_out.contains("rook pkg build ok: upmath 1.1.0") && up_archive.is_file(),
        "upmath build ok",
    )?;
    let check_up = exec_cli(&[
        "rook",
        "pkg",
        "check",
        &up_dir.to_string_lossy(),
        "--strict-r46",
    ])?;
    ensure(
        check_up.contains("rook pkg check ok: upmath 1.1.0"),
        "upmath check ok",
    )?;

    // Install `upmath` from pre-built `.rookpkg` archive into `lib_dir`
    let inst_up = exec_cli(&[
        "rook",
        "pkg",
        "install",
        &up_archive.to_string_lossy(),
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
    ensure(
        inst_up.contains("rook pkg install ok: upmath 1.1.0"),
        "upmath archive install ok",
    )?;

    // 2. Downstream package `downstat` with `Collate`, `.Rd` docs + `\examples{}`, `tests/*.R`, rightward `->` assign, and `importFrom`
    write_disk_text(
        &dn_dir.join("DESCRIPTION"),
        "Package: downstat\nVersion: 0.5.0\nTitle: Downstream Stats\nDescription: Uses upmath and stats.\nLicense: MIT\nDepends: R (>= 4.4.0), stats\nImports: upmath (>= 1.0.0)\nCollate: 'a_helper.R' 'b_api.R'\n",
    )?;
    write_disk_text(
        &dn_dir.join("NAMESPACE"),
        "import(stats, except = c(\"filter\"))\nimportFrom(upmath, dbl = double_it)\nexport(centered_double, tag_right)\n",
    )?;
    write_disk_text(
        &dn_dir.join("R/a_helper.R"),
        ".shift <- function(v) v - median(v)\n",
    )?;
    write_disk_text(
        &dn_dir.join("R/b_api.R"),
        r#"
centered_double <- function(x, scale = 1) {
    dbl(.shift(x)) * scale
}
(function(label = "ok") {
    paste0("[", label, "]")
}) -> tag_right
"#,
    )?;
    write_disk_text(
        &dn_dir.join("man/centered_double.Rd"),
        r#"\name{centered_double}
\alias{centered_double}
\alias{tag_right}
\title{Centered Double Scaling}
\description{Centers by median and doubles via upmath.}
\usage{
centered_double(x, scale = 1)
tag_right(label = "ok")
}
\arguments{
  \item{x, scale}{Numeric input vector and multiplier.}
  \item{label}{Tag label \{escaped\}.}
}
% trailing comment with {ignored brace
\examples{
stopifnot(identical(centered_double(c(1, 2, 3)), c(-2, 0, 2)))
stopifnot(tag_right("r46") == "[r46]")
}
"#,
    )?;
    write_disk_text(
        &dn_dir.join("tests/test_all.R"),
        "stopifnot(centered_double(c(10, 20, 30), scale = 2)[3L] == 40)\n",
    )?;

    let chk_dn = exec_cli(&[
        "rook",
        "pkg",
        "check",
        &dn_dir.to_string_lossy(),
        "--strict-r46",
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
    ensure(
        chk_dn.contains("rook pkg check ok: downstat 0.5.0 (2 exports, 1 test files)"),
        "downstat full check ok",
    )?;

    // Install `downstat` directly from source directory into `lib_dir`
    let inst_dn = exec_cli(&[
        "rook",
        "pkg",
        "install",
        &dn_dir.to_string_lossy(),
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
    ensure(
        inst_dn.contains("rook pkg install ok: downstat 0.5.0"),
        "downstat dir install ok",
    )?;

    // Generate `rook.lock` resolving `downstat` -> `upmath` + `stats`
    let lock_out = exec_cli(&[
        "rook",
        "pkg",
        "lock",
        &dn_dir.to_string_lossy(),
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
    let lock_text = fs::read_to_string(dn_dir.join("rook.lock"))
        .map_err(|e| RookError::io_with_path(dn_dir.join("rook.lock"), e))?;
    ensure(
        lock_out.contains("rook pkg lock ok: downstat")
            && lock_text.contains("\"package\": \"upmath\"")
            && lock_text.contains("\"package\": \"stats\""),
        "rook.lock contains transitive local & builtin packages",
    )?;

    // Load installed `downstat` inside a fresh `RSession` and verify execution!
    let mut run_sess = RSession::default();
    let esc_lib = lib_dir.to_string_lossy().replace('\\', "/");
    let eval_out = run_sess.eval_source(
        FileId::MIN,
        &format!(
            ".libPaths(c(\"{esc_lib}\", .libPaths())); use(\"downstat\", \"centered_double\"); identical(centered_double(c(2, 4, 6)), c(-4, 0, 4)) && nzchar(system.file(\"config/spec.txt\", package = \"upmath\", mustWork = TRUE))"
        ),
    )?;
    ensure(
        rook_eval::coerce::to_lgl_vec(&eval_out.value)? == vec![RLogical::True],
        "installed package runs cleanly via R 4.5+ use()",
    )?;

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Exercises every negative QA failure branch in `rook pkg check` and `rook pkg lock`.
#[test]
fn rook_pkg_check_and_lock_qa_failure_branches_are_covered() -> RookResult<()> {
    let ws = make_scratch_dir("qa_neg")?;

    // 1. Missing Title/License in DESCRIPTION
    let p_notitle = ws.join("notitle");
    write_disk_text(
        &p_notitle.join("DESCRIPTION"),
        "Package: notitle\nVersion: 1.0.0\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_notitle.to_string_lossy()]).is_err(),
        "missing Title/License rejected",
    )?;

    // 2. NAMESPACE exports non-existent symbol (`E1402`)
    let p_badexp = ws.join("badexp");
    write_disk_text(
        &p_badexp.join("DESCRIPTION"),
        "Package: badexp\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_badexp.join("NAMESPACE"), "export(ghost_fn)\n")?;
    write_disk_text(&p_badexp.join("R/a.R"), "real_fn <- function() 1L\n")?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "check", &p_badexp.to_string_lossy()]),
            Err(RookError::NamespaceExportMissing { .. })
        ),
        "E1402 on missing export",
    )?;

    // 3. NAMESPACE `importFrom` non-exported symbol (`E1402`)
    let p_badimp = ws.join("badimp");
    write_disk_text(
        &p_badimp.join("DESCRIPTION"),
        "Package: badimp\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(
        &p_badimp.join("NAMESPACE"),
        "importFrom(stats, not_in_stats_xyz)\n",
    )?;
    write_disk_text(&p_badimp.join("R/a.R"), "f <- function() 1L\n")?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "check", &p_badimp.to_string_lossy()]),
            Err(RookError::NamespaceExportMissing { .. })
        ),
        "E1402 on invalid importFrom",
    )?;

    // 4. Undefined global variable/function inside package closure (`codetools` check -> `Sema`)
    let p_undef = ws.join("undefglob");
    write_disk_text(
        &p_undef.join("DESCRIPTION"),
        "Package: undefglob\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_undef.join("NAMESPACE"), "export(bad_fn)\n")?;
    write_disk_text(
        &p_undef.join("R/a.R"),
        "bad_fn <- function(x) x + mystery_unbound_global_var + pi\n",
    )?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "check", &p_undef.to_string_lossy()]),
            Err(RookError::Sema { .. })
        ),
        "undefined global inside package function rejected",
    )?;

    // 5. `--strict-r46` anti-pattern (`1:length(x)` -> `E1003`)
    let p_r46 = ws.join("antipat");
    write_disk_text(
        &p_r46.join("DESCRIPTION"),
        "Package: antipat\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_r46.join("NAMESPACE"), "export(bad_seq)\n")?;
    write_disk_text(&p_r46.join("R/a.R"), "bad_seq <- function(x) 1:length(x)\n")?;
    ensure(
        matches!(
            exec_cli(&[
                "rook",
                "pkg",
                "check",
                &p_r46.to_string_lossy(),
                "--strict-r46"
            ]),
            Err(RookError::StrictR46AntiPattern { .. })
        ),
        "E1003 on --strict-r46 anti-pattern",
    )?;

    // 6. Missing function documentation & missing `@param` documentation
    let p_nodoc = ws.join("nodoc");
    write_disk_text(
        &p_nodoc.join("DESCRIPTION"),
        "Package: nodoc\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_nodoc.join("NAMESPACE"), "export(undoc_fn)\n")?;
    write_disk_text(&p_nodoc.join("R/a.R"), "undoc_fn <- function(a, b) a + b\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nodoc.to_string_lossy()]).is_err(),
        "missing function doc rejected",
    )?;
    write_disk_text(
        &p_nodoc.join("R/a.R"),
        "#' Summary.\n#' @param a First.\n#' @returns Sum.\nundoc_fn <- function(a, b) a + b\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nodoc.to_string_lossy()]).is_err(),
        "missing @param b rejected",
    )?;

    // 7. Malformed `.Rd` braces (`E1603` unmatched `}` and unclosed `{`)
    let p_badrd = ws.join("badrd");
    write_disk_text(
        &p_badrd.join("DESCRIPTION"),
        "Package: badrd\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_badrd.join("NAMESPACE"), "export(f)\n")?;
    write_disk_text(&p_badrd.join("R/a.R"), "f <- function() 1L\n")?;
    write_disk_text(&p_badrd.join("man/f.Rd"), "\\name{f}}\n")?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "check", &p_badrd.to_string_lossy()]),
            Err(RookError::RdSyntaxInvalid { .. })
        ),
        "E1603 on unmatched '}'",
    )?;
    write_disk_text(&p_badrd.join("man/f.Rd"), "\\name{f\n")?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "check", &p_badrd.to_string_lossy()]),
            Err(RookError::RdSyntaxInvalid { .. })
        ),
        "E1603 on unclosed '{'",
    )?;

    // 8. `rook pkg lock` errors: cycle (`E1403`), missing dep (`E1401`), R version mismatch, pkg version mismatch
    let cyc_dir = ws.join("cycles");
    write_disk_text(
        &cyc_dir.join("lka/DESCRIPTION"),
        "Package: lka\nVersion: 1.0.0\nImports: lkb\n",
    )?;
    write_disk_text(
        &cyc_dir.join("lkb/DESCRIPTION"),
        "Package: lkb\nVersion: 1.0.0\nImports: lka\n",
    )?;
    ensure(
        matches!(
            exec_cli(&[
                "rook",
                "pkg",
                "lock",
                &cyc_dir.join("lka").to_string_lossy()
            ]),
            Err(RookError::NamespaceCycleDetected { .. })
        ),
        "E1403 on lock cycle",
    )?;

    let miss_dep = ws.join("missdep");
    write_disk_text(
        &miss_dep.join("DESCRIPTION"),
        "Package: missdep\nVersion: 1.0.0\nImports: nonexistentpkg\n",
    )?;
    ensure(
        matches!(
            exec_cli(&["rook", "pkg", "lock", &miss_dep.to_string_lossy()]),
            Err(RookError::PackageNotFound { .. })
        ),
        "E1401 on lock missing dep",
    )?;

    let rver_bad = ws.join("rverbad");
    write_disk_text(
        &rver_bad.join("DESCRIPTION"),
        "Package: rverbad\nVersion: 1.0.0\nDepends: R (>= 9.9.0)\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "lock", &rver_bad.to_string_lossy()]).is_err(),
        "R version constraint mismatch in lock",
    )?;

    let pver_bad = ws.join("pverbad");
    write_disk_text(
        &pver_bad.join("DESCRIPTION"),
        "Package: pverbad\nVersion: 1.0.0\nImports: stats (>= 9.9.0)\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "lock", &pver_bad.to_string_lossy()]).is_err(),
        "package version constraint mismatch in lock",
    )?;

    // 9. Exhaust remaining pkg_cmd.rs branches:
    //    - Missing Description vs missing License short-circuits
    let p_nodesc = ws.join("nodesc");
    write_disk_text(
        &p_nodesc.join("DESCRIPTION"),
        "Package: nodesc\nVersion: 1.0.0\nTitle: Has Title\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nodesc.to_string_lossy()]).is_err(),
        "missing Description rejected",
    )?;
    let p_nolic = ws.join("nolic");
    write_disk_text(
        &p_nolic.join("DESCRIPTION"),
        "Package: nolic\nVersion: 1.0.0\nTitle: Has Title\nDescription: Has Desc.\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nolic.to_string_lossy()]).is_err(),
        "missing License rejected",
    )?;

    //    - Minimal package without NAMESPACE / R / data / inst / man / tests + build -O1 without -o + install without --lib
    let p_bare = ws.join("barepkg");
    write_disk_text(
        &p_bare.join("DESCRIPTION"),
        "Package: barepkg\nVersion: 0.1.0\nTitle: Bare\nDescription: Bare pkg.\nLicense: MIT\nDepends: R, base\n",
    )?;
    let bare_build = exec_cli(&["rook", "pkg", "build", &p_bare.to_string_lossy(), "-O1"])?;
    ensure(
        bare_build.contains("barepkg_0.1.0.rookpkg") && ws.join("barepkg_0.1.0.rookpkg").is_file(),
        "default -o output & -O1 build ok",
    )?;
    let bare_inst = exec_cli(&["rook", "pkg", "install", &p_bare.to_string_lossy()])?;
    ensure(
        bare_inst.contains("rook pkg install ok: barepkg"),
        "default --lib install ok",
    )?;
    let _ = fs::remove_dir_all(std::env::temp_dir().join("rook_user_lib"));
    let bare_chk = exec_cli(&["rook", "pkg", "check", &p_bare.to_string_lossy()])?;
    ensure(
        bare_chk.contains("rook pkg check ok: barepkg"),
        "barepkg check ok",
    )?;

    //    - Rich edge-case package: subdirs/non-R files in R/, data/ (with anon.R + rich_ds.csv), man/ (with sub, \dots, empty \examples{}, prefix tags, title-without-desc), tests/ (with sub), string-LHS & member-LHS top-level forms
    let p_rich = ws.join("richpkg");
    write_disk_text(
        &p_rich.join("DESCRIPTION"),
        "Package: richpkg\nVersion: 1.2.0\nTitle: Rich\nDescription: Rich edge cases.\nLicense: MIT\nLazyData: true\n",
    )?;
    let _ = fs::create_dir_all(p_rich.join("R/sub"));
    write_disk_text(&p_rich.join("R/ignore.txt"), "txt")?;
    write_disk_text(
        &p_rich.join("R/defs.R"),
        r#"
        42L
        TOP_CONST <- 123L
        invisible(1L)
        if (FALSE) top_unbound_sym
        box_env <- new.env(parent = emptyenv())
        box_env$k <- 1L
        #' Orphan doc before non-assign
        invisible(2L)
        "str_fn" <- function(a, ...) {
            a + length(LETTERS) + nrow(rich_ds) + box_env$k
        }
        dot3_fn <- function(...) list(...)
        "#,
    )?;
    let _ = fs::create_dir_all(p_rich.join("data/sub"));
    write_disk_text(&p_rich.join("data/ignore.txt"), "txt")?;
    write_disk_text(&p_rich.join("data/anon.R"), "c(1L, 2L)\n")?;
    write_disk_text(&p_rich.join("data/rich_ds.csv"), "c1\n9\n")?;
    let _ = fs::create_dir_all(p_rich.join("man/sub"));
    write_disk_text(&p_rich.join("man/ignore.txt"), "txt")?;
    write_disk_text(
        &p_rich.join("man/only_title.Rd"),
        "\\name{rich_ds}\n\\title{Only Title}\n",
    )?;
    write_disk_text(
        &p_rich.join("man/only_desc.Rd"),
        "\\name{only_desc}\n\\description{Only Desc}\n",
    )?;
    write_disk_text(
        &p_rich.join("man/rich.Rd"),
        r"\name{str_fn}
\alias{str_fn}
\alias{dot3_fn}
\titlex{ignored_prefix_tag}
\title no_brace_ignored
\title{String and Dots Functions}
\description{Exercises \{escaped\} and \dots arguments.}
\arguments{
  \item{a, \dots}{First and variadic args.}
  \item{...}{Explicit dots.}
  \item{}{Empty item.}
}
\examples{
}
",
    )?;
    let _ = fs::create_dir_all(p_rich.join("tests/sub"));
    write_disk_text(&p_rich.join("tests/ignore.txt"), "txt")?;
    write_disk_text(&p_rich.join("tests/t1.R"), "stopifnot(str_fn(2) > 5)\n")?;
    let rich_chk = exec_cli(&["rook", "pkg", "check", &p_rich.to_string_lossy()])?;
    ensure(
        rich_chk.contains("rook pkg check ok: richpkg"),
        "richpkg check ok",
    )?;

    //    - Malformed DESCRIPTION / NAMESPACE / failing \examples{} / failing tests/*.R in check/build/install
    let p_baddcf = ws.join("baddcf");
    write_disk_text(&p_baddcf.join("DESCRIPTION"), "NoColonDcf\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_baddcf.to_string_lossy()]).is_err(),
        "bad DCF check err",
    )?;

    let p_badns = ws.join("badns");
    write_disk_text(
        &p_badns.join("DESCRIPTION"),
        "Package: badns\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_badns.join("NAMESPACE"), "unknownDir(x)\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_badns.to_string_lossy()]).is_err(),
        "bad NS check err",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "install", &p_badns.to_string_lossy()]).is_err(),
        "bad dir install err",
    )?;

    let bad_rk = ws.join("bad_magic.rookpkg");
    write_disk_text(&bad_rk, "NOT_A_ROOKPKG_ARCHIVE_HEADER")?;
    ensure(
        exec_cli(&["rook", "pkg", "install", &bad_rk.to_string_lossy()]).is_err(),
        "bad archive install err",
    )?;

    let p_failex = ws.join("failex");
    write_disk_text(
        &p_failex.join("DESCRIPTION"),
        "Package: failex\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_failex.join("NAMESPACE"), "export(f)\n")?;
    write_disk_text(&p_failex.join("R/f.R"), "f <- function() 1L\n")?;
    write_disk_text(
        &p_failex.join("man/f.Rd"),
        "\\name{f}\n\\title{T}\n\\description{D}\n\\examples{stop('ex_fail')}\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_failex.to_string_lossy()]).is_err(),
        "failing \\examples rejected",
    )?;

    let p_failtst = ws.join("failtst");
    write_disk_text(
        &p_failtst.join("DESCRIPTION"),
        "Package: failtst\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_failtst.join("NAMESPACE"), "export(f)\n")?;
    write_disk_text(
        &p_failtst.join("R/f.R"),
        "#' @returns Int\nf <- function() 1L\n",
    )?;
    write_disk_text(&p_failtst.join("tests/fail.R"), "stop('test_fail')\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_failtst.to_string_lossy()]).is_err(),
        "failing tests/*.R rejected",
    )?;

    //    - Diamond dependency graph in `rook pkg lock` (uninstalled source-dir deps + `resolved.contains_key` hit + custom `-o`)
    let dm = ws.join("diamond");
    write_disk_text(
        &dm.join("leaf/DESCRIPTION"),
        "Package: leaf\nVersion: 1.0.0\nLicense: MIT\n",
    )?;
    write_disk_text(
        &dm.join("mid1/DESCRIPTION"),
        "Package: mid1\nVersion: 1.0.0\nLicense: MIT\nImports: leaf\n",
    )?;
    write_disk_text(
        &dm.join("mid2/DESCRIPTION"),
        "Package: mid2\nVersion: 1.0.0\nLicense: MIT\nImports: leaf\n",
    )?;
    write_disk_text(
        &dm.join("topd/DESCRIPTION"),
        "Package: topd\nVersion: 1.0.0\nLicense: MIT\nDepends: R\nImports: mid1, mid2\n",
    )?;
    let custom_lock = dm.join("out.lock");
    let dm_out = exec_cli(&[
        "rook",
        "pkg",
        "lock",
        &dm.join("topd").to_string_lossy(),
        "-o",
        &custom_lock.to_string_lossy(),
    ])?;
    ensure(
        dm_out.contains("4 packages locked") && custom_lock.is_file(),
        "diamond lock graph ok",
    )?;

    //    - Filesystem error helpers (`read_utf8_file`, `read_bin_file`, `write_bin_file`, `ensure_dir_all`, `list_sorted_dir_paths`)
    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "build",
            &ws.join("missing_pkg").to_string_lossy(),
        ])
        .is_err(),
        "read_utf8_file error on missing DESCRIPTION",
    )?;
    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "build",
            &p_bare.to_string_lossy(),
            "-o",
            &ws.join("no_such_parent/out.rookpkg").to_string_lossy(),
        ])
        .is_err(),
        "write_bin_file error on missing parent dir",
    )?;
    let blocker_file = ws.join("blocker_file");
    write_disk_text(&blocker_file, "not_a_dir")?;
    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "install",
            &ws.join("barepkg_0.1.0.rookpkg").to_string_lossy(),
            "--lib",
            &blocker_file.to_string_lossy(),
        ])
        .is_err(),
        "ensure_dir_all error when --lib is a regular file",
    )?;
    // Missing Collate file, failing data/bad.R, missing lock dir & bad lock output, missing Depends/import/importFrom in check, and corrupt dep in lock
    let p_badcol = ws.join("badcol");
    write_disk_text(
        &p_badcol.join("DESCRIPTION"),
        "Package: badcol\nVersion: 1.0\nCollate: 'missing.R'\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "build", &p_badcol.to_string_lossy()]).is_err(),
        "missing Collate file rejected",
    )?;

    let p_baddata = ws.join("baddata");
    write_disk_text(
        &p_baddata.join("DESCRIPTION"),
        "Package: baddata\nVersion: 1.0\n",
    )?;
    write_disk_text(&p_baddata.join("data/bad.R"), "stop('bad_data')\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "build", &p_baddata.to_string_lossy()]).is_err(),
        "failing data/bad.R rejected",
    )?;

    let p_mdep = ws.join("mdep");
    write_disk_text(
        &p_mdep.join("DESCRIPTION"),
        "Package: mdep\nVersion: 1.0\nTitle: T\nDescription: D\nLicense: MIT\nDepends: no_dep_xyz\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_mdep.to_string_lossy()]).is_err(),
        "missing Depends in check",
    )?;

    let p_mimp = ws.join("mimp");
    write_disk_text(
        &p_mimp.join("DESCRIPTION"),
        "Package: mimp\nVersion: 1.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_mimp.join("NAMESPACE"), "import(no_imp_xyz)\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_mimp.to_string_lossy()]).is_err(),
        "missing import in check",
    )?;

    let p_mimpf = ws.join("mimpf");
    write_disk_text(
        &p_mimpf.join("DESCRIPTION"),
        "Package: mimpf\nVersion: 1.0\nTitle: T\nDescription: D\nLicense: MIT\n",
    )?;
    write_disk_text(&p_mimpf.join("NAMESPACE"), "importFrom(no_impf_xyz, x)\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_mimpf.to_string_lossy()]).is_err(),
        "missing importFrom pkg in check",
    )?;

    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "lock",
            &ws.join("no_lock_pkg").to_string_lossy(),
        ])
        .is_err(),
        "missing lock pkg",
    )?;
    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "lock",
            &p_bare.to_string_lossy(),
            "-o",
            &ws.join("no_parent/rook.lock").to_string_lossy(),
        ])
        .is_err(),
        "bad lock output path",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let unrd_file = ws.join("unreadable.rookpkg");
        write_disk_text(&unrd_file, "ROOKPKG")?;
        let _ = fs::set_permissions(&unrd_file, fs::Permissions::from_mode(0o000));
        let _ = exec_cli(&["rook", "pkg", "install", &unrd_file.to_string_lossy()]);
        let _ = fs::set_permissions(&unrd_file, fs::Permissions::from_mode(0o644));

        let unrd_r = p_bare.join("R");
        let _ = fs::create_dir_all(&unrd_r);
        let _ = fs::set_permissions(&unrd_r, fs::Permissions::from_mode(0o000));
        let _ = exec_cli(&["rook", "pkg", "build", &p_bare.to_string_lossy()]);
        let _ = fs::set_permissions(&unrd_r, fs::Permissions::from_mode(0o755));
    }

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}
