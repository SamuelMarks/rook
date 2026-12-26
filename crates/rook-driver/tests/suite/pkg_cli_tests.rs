// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `rook pkg build | install | check | lock` CLI and package QA tests.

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
        &["rook", "pkg", "unknown_sub"],
        &["rook", "pkg", "build"],
        &["rook", "pkg", "build", "d", "-o"],
        &["rook", "pkg", "build", "d", "--bad"],
        &["rook", "pkg", "build", "d1", "d2"],
        &["rook", "pkg", "install"],
        &["rook", "pkg", "install", "d", "--lib"],
        &["rook", "pkg", "install", "d", "--bad"],
        &["rook", "pkg", "install", "d1", "d2"],
        &["rook", "pkg", "check"],
        &["rook", "pkg", "check", "d", "--lib"],
        &["rook", "pkg", "check", "d", "--bad"],
        &["rook", "pkg", "check", "d1", "d2"],
        &["rook", "pkg", "lock"],
        &["rook", "pkg", "lock", "d", "-o"],
        &["rook", "pkg", "lock", "d", "--lib"],
        &["rook", "pkg", "lock", "d", "--bad"],
        &["rook", "pkg", "lock", "d1", "d2"],
    ] {
        ensure(
            parse_rook_args(&argv(bad)).is_err(),
            "invalid rook pkg CLI args rejected",
        )?;
    }
    Ok(())
}

/// Seeds the `upmath` and `downstat` package directories inside `ws` for end-to-end testing.
///
/// # Arguments
/// * `up_dir` - Upstream `upmath` source package directory.
/// * `dn_dir` - Downstream `downstat` source package directory.
///
/// # Returns
/// `Ok(())`.
///
/// # Errors
/// Propagates filesystem or serialization errors.
fn seed_upmath_and_downstat_packages(up_dir: &Path, dn_dir: &Path) -> RookResult<()> {
    write_disk_text(
        &up_dir.join("DESCRIPTION"),
        "Package: upmath\nVersion: 1.1.0\nTitle: Upstream Math\nDescription: Clean-room upstream math helpers.\nLicense: Apache-2.0 WITH LLVM-exception\nLazyData: true\n",
    )?;
    write_disk_text(&up_dir.join("NAMESPACE"), "export(double_it, sum_dots)\n")?;
    write_disk_text(
        &up_dir.join("R/ops.R"),
        "#' Doubles a numeric input.\n#' @param x Numeric vector.\n#' @returns Doubled vector.\ndouble_it <- function(x) x * 2\n#' Sums variadic inputs.\n#' @param ... Vectors.\n#' @return Sum.\nsum_dots <- function(...) sum(...)\n",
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
        "centered_double <- function(x, scale = 1) dbl(.shift(x)) * scale\n(function(label = \"ok\") paste0(\"[\", label, \"]\")) -> tag_right\n",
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
    )
}

/// Verifies end-to-end `rook pkg build`, `install` (from dir & `.rookpkg`), `check`, `lock`, and `use()`.
#[test]
fn rook_pkg_build_install_check_and_lock_end_to_end() -> RookResult<()> {
    let ws = make_scratch_dir("e2e")?;
    let lib_dir = ws.join("lib");
    let up_dir = ws.join("upmath");
    let dn_dir = ws.join("downstat");
    seed_upmath_and_downstat_packages(&up_dir, &dn_dir)?;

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
    let check_up = exec_cli(&[
        "rook",
        "pkg",
        "check",
        &up_dir.to_string_lossy(),
        "--strict-r46",
    ])?;
    let inst_up = exec_cli(&[
        "rook",
        "pkg",
        "install",
        &up_archive.to_string_lossy(),
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
    ensure(
        build_out.contains("rook pkg build ok: upmath 1.1.0")
            && up_archive.is_file()
            && check_up.contains("rook pkg check ok: upmath 1.1.0")
            && inst_up.contains("rook pkg install ok: upmath 1.1.0"),
        "upmath build, check, and archive install ok",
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
    let inst_dn = exec_cli(&[
        "rook",
        "pkg",
        "install",
        &dn_dir.to_string_lossy(),
        "--lib",
        &lib_dir.to_string_lossy(),
    ])?;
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
        chk_dn.contains("rook pkg check ok: downstat 0.5.0 (2 exports, 1 test files)")
            && inst_dn.contains("rook pkg install ok: downstat 0.5.0")
            && lock_out.contains("rook pkg lock ok: downstat")
            && lock_text.contains("\"package\": \"upmath\"")
            && lock_text.contains("\"package\": \"stats\""),
        "downstat check, dir install, and rook.lock ok",
    )?;

    let mut run_sess = RSession::default();
    let esc_lib = lib_dir.to_string_lossy().replace('\\', "/");
    let eval_out = run_sess.eval_source(
        FileId::MIN,
        &format!(
            ".libPaths(c(\"{esc_lib}\", .libPaths())); use(\"downstat\", \"centered_double\"); identical(centered_double(c(2, 4, 6)), c(-4, 0, 4)) && nzchar(system.file(\"config/spec.txt\", package = \"upmath\", mustWork = TRUE))"
        ),
    )?;
    let _ = fs::remove_dir_all(&ws);
    ensure(
        rook_eval::coerce::to_lgl_vec(&eval_out.value)? == vec![RLogical::True],
        "installed package runs cleanly via R 4.5+ use()",
    )
}

/// Verifies `rook pkg check` negative QA gates across DESCRIPTION, NAMESPACE, Sema, and `--strict-r46`.
#[test]
fn rook_pkg_check_rejects_metadata_namespace_and_sema_errors() -> RookResult<()> {
    let ws = make_scratch_dir("qa_chk_neg")?;
    for (sub, desc) in [
        ("notitle", "Package: notitle\nVersion: 1.0.0\n"),
        (
            "nodesc",
            "Package: nodesc\nVersion: 1.0.0\nTitle: Has Title\n",
        ),
        (
            "nolic",
            "Package: nolic\nVersion: 1.0.0\nTitle: Has Title\nDescription: Has Desc.\n",
        ),
        ("baddcf", "NoColonDcf\n"),
    ] {
        write_disk_text(&ws.join(sub).join("DESCRIPTION"), desc)?;
        ensure(
            exec_cli(&["rook", "pkg", "check", &ws.join(sub).to_string_lossy()]).is_err(),
            sub,
        )?;
    }
    let std_desc = |name: &str| {
        format!("Package: {name}\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n")
    };
    for (name, ns, r_body) in [
        ("badexp", "export(ghost_fn)\n", "real_fn <- function() 1L\n"),
        (
            "badimp",
            "importFrom(stats, not_in_stats_xyz)\n",
            "f <- function() 1L\n",
        ),
    ] {
        let dir = ws.join(name);
        write_disk_text(&dir.join("DESCRIPTION"), &std_desc(name))?;
        write_disk_text(&dir.join("NAMESPACE"), ns)?;
        write_disk_text(&dir.join("R/a.R"), r_body)?;
        ensure(
            matches!(
                exec_cli(&["rook", "pkg", "check", &dir.to_string_lossy()]),
                Err(RookError::NamespaceExportMissing { .. })
            ),
            name,
        )?;
    }
    let p_undef = ws.join("undefglob");
    write_disk_text(&p_undef.join("DESCRIPTION"), &std_desc("undefglob"))?;
    write_disk_text(&p_undef.join("NAMESPACE"), "export(bad_fn)\n")?;
    write_disk_text(
        &p_undef.join("R/a.R"),
        "bad_fn <- function(x) x + mystery_unbound_global_var + pi\n",
    )?;
    let p_r46 = ws.join("antipat");
    write_disk_text(&p_r46.join("DESCRIPTION"), &std_desc("antipat"))?;
    write_disk_text(&p_r46.join("NAMESPACE"), "export(bad_seq)\n")?;
    write_disk_text(&p_r46.join("R/a.R"), "bad_seq <- function(x) 1:length(x)\n")?;
    let res1 = matches!(
        exec_cli(&["rook", "pkg", "check", &p_undef.to_string_lossy()]),
        Err(RookError::Sema { .. })
    );
    let res2 = matches!(
        exec_cli(&[
            "rook",
            "pkg",
            "check",
            &p_r46.to_string_lossy(),
            "--strict-r46"
        ]),
        Err(RookError::StrictR46AntiPattern { .. })
    );
    let _ = fs::remove_dir_all(&ws);
    ensure(res1 && res2, "Sema unbound global and E1003 strict-r46")
}

/// Verifies `rook pkg check` doc-coverage and `.Rd` brace syntax rejection gates.
#[test]
fn rook_pkg_check_rejects_missing_docs_and_malformed_rd() -> RookResult<()> {
    let ws = make_scratch_dir("qa_chk_doc")?;
    let std_desc = |name: &str| {
        format!("Package: {name}\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n")
    };
    let p_nodoc = ws.join("nodoc");
    write_disk_text(&p_nodoc.join("DESCRIPTION"), &std_desc("nodoc"))?;
    write_disk_text(&p_nodoc.join("NAMESPACE"), "export(undoc_fn)\n")?;
    write_disk_text(&p_nodoc.join("R/a.R"), "undoc_fn <- function(a, b) a + b\n")?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nodoc.to_string_lossy()]).is_err(),
        "missing fn doc",
    )?;
    write_disk_text(
        &p_nodoc.join("R/a.R"),
        "#' Summary.\n#' @param a First.\n#' @returns Sum.\nundoc_fn <- function(a, b) a + b\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "check", &p_nodoc.to_string_lossy()]).is_err(),
        "missing @param b",
    )?;

    let p_badrd = ws.join("badrd");
    write_disk_text(&p_badrd.join("DESCRIPTION"), &std_desc("badrd"))?;
    write_disk_text(&p_badrd.join("NAMESPACE"), "export(f)\n")?;
    write_disk_text(&p_badrd.join("R/a.R"), "f <- function() 1L\n")?;
    for bad_rd in ["\\name{f}}\n", "\\name{f\n"] {
        write_disk_text(&p_badrd.join("man/f.Rd"), bad_rd)?;
        ensure(
            matches!(
                exec_cli(&["rook", "pkg", "check", &p_badrd.to_string_lossy()]),
                Err(RookError::RdSyntaxInvalid { .. })
            ),
            "E1603 bad Rd",
        )?;
    }
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Verifies `rook pkg lock` diamond resolution, dependency cycles, missing dependencies, and version constraints.
#[test]
fn rook_pkg_lock_diamond_cycles_and_version_constraints_succeed() -> RookResult<()> {
    let ws = make_scratch_dir("qa_lock")?;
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
    let pver_bad = ws.join("pverbad");
    write_disk_text(
        &pver_bad.join("DESCRIPTION"),
        "Package: pverbad\nVersion: 1.0.0\nImports: stats (>= 9.9.0)\n",
    )?;
    ensure(
        exec_cli(&["rook", "pkg", "lock", &rver_bad.to_string_lossy()]).is_err()
            && exec_cli(&["rook", "pkg", "lock", &pver_bad.to_string_lossy()]).is_err(),
        "R and package version constraint mismatches",
    )?;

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
    let lock_exists = custom_lock.is_file();
    let _ = fs::remove_dir_all(&ws);
    ensure(
        dm_out.contains("4 packages locked") && lock_exists,
        "diamond lock graph ok",
    )
}

/// Seeds and checks the `richpkg` edge-case package (subdirs, `.Rd` `\dots`, `data/anon.R`, string-LHS functions).
///
/// # Arguments
/// * `ws` - Scratch directory root.
///
/// # Returns
/// `Ok(())`.
///
/// # Errors
/// Propagates package check errors.
fn verify_rich_edge_case_package(ws: &Path) -> RookResult<()> {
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
        "\\name{str_fn}\n\\alias{str_fn}\n\\alias{dot3_fn}\n\\titlex{ignored}\n\\title no_brace\n\\title{String and Dots}\n\\description{Exercises \\{escaped\\} and \\dots.}\n\\arguments{\n  \\item{a, \\dots}{Args.}\n  \\item{...}{Dots.}\n  \\item{}{Empty.}\n}\n\\examples{\n}\n",
    )?;
    let _ = fs::create_dir_all(p_rich.join("tests/sub"));
    write_disk_text(&p_rich.join("tests/ignore.txt"), "txt")?;
    write_disk_text(&p_rich.join("tests/t1.R"), "stopifnot(str_fn(2) > 5)\n")?;
    let rich_chk = exec_cli(&["rook", "pkg", "check", &p_rich.to_string_lossy()])?;
    ensure(
        rich_chk.contains("rook pkg check ok: richpkg"),
        "richpkg check ok",
    )
}

/// Verifies bare/rich packages, failing examples/tests, and missing Collate/dependency gates.
#[test]
fn rook_pkg_bare_rich_and_failing_example_test_gates_succeed() -> RookResult<()> {
    let ws = make_scratch_dir("qa_misc")?;
    verify_rich_edge_case_package(&ws)?;
    let p_bare = ws.join("barepkg");
    write_disk_text(
        &p_bare.join("DESCRIPTION"),
        "Package: barepkg\nVersion: 0.1.0\nTitle: Bare\nDescription: Bare pkg.\nLicense: MIT\nDepends: R, base\n",
    )?;
    let bare_build = exec_cli(&["rook", "pkg", "build", &p_bare.to_string_lossy(), "-O1"])?;
    let bare_inst = exec_cli(&["rook", "pkg", "install", &p_bare.to_string_lossy()])?;
    let _ = fs::remove_dir_all(std::env::temp_dir().join("rook_user_lib"));
    let bare_chk = exec_cli(&["rook", "pkg", "check", &p_bare.to_string_lossy()])?;
    ensure(
        bare_build.contains("barepkg_0.1.0.rookpkg")
            && ws.join("barepkg_0.1.0.rookpkg").is_file()
            && bare_inst.contains("rook pkg install ok: barepkg")
            && bare_chk.contains("rook pkg check ok: barepkg"),
        "barepkg build, install, and check ok",
    )?;

    let std_desc = |name: &str| {
        format!("Package: {name}\nVersion: 1.0.0\nTitle: T\nDescription: D\nLicense: MIT\n")
    };
    write_disk_text(&ws.join("badns/DESCRIPTION"), &std_desc("badns"))?;
    write_disk_text(&ws.join("badns/NAMESPACE"), "unknownDir(x)\n")?;
    write_disk_text(&ws.join("failex/DESCRIPTION"), &std_desc("failex"))?;
    write_disk_text(&ws.join("failex/NAMESPACE"), "export(f)\n")?;
    write_disk_text(&ws.join("failex/R/f.R"), "f <- function() 1L\n")?;
    write_disk_text(
        &ws.join("failex/man/f.Rd"),
        "\\name{f}\n\\title{T}\n\\description{D}\n\\examples{stop('ex_fail')}\n",
    )?;
    write_disk_text(&ws.join("failtst/DESCRIPTION"), &std_desc("failtst"))?;
    write_disk_text(&ws.join("failtst/NAMESPACE"), "export(f)\n")?;
    write_disk_text(
        &ws.join("failtst/R/f.R"),
        "#' @returns Int\nf <- function() 1L\n",
    )?;
    write_disk_text(&ws.join("failtst/tests/fail.R"), "stop('test_fail')\n")?;
    write_disk_text(
        &ws.join("mdep/DESCRIPTION"),
        "Package: mdep\nVersion: 1.0\nTitle: T\nDescription: D\nLicense: MIT\nDepends: no_dep_xyz\n",
    )?;
    write_disk_text(&ws.join("mimp/DESCRIPTION"), &std_desc("mimp"))?;
    write_disk_text(&ws.join("mimp/NAMESPACE"), "import(no_imp_xyz)\n")?;
    write_disk_text(&ws.join("mimpf/DESCRIPTION"), &std_desc("mimpf"))?;
    write_disk_text(&ws.join("mimpf/NAMESPACE"), "importFrom(no_impf_xyz, x)\n")?;
    for bad_dir in ["badns", "failex", "failtst", "mdep", "mimp", "mimpf"] {
        ensure(
            exec_cli(&["rook", "pkg", "check", &ws.join(bad_dir).to_string_lossy()]).is_err(),
            bad_dir,
        )?;
    }
    ensure(
        exec_cli(&[
            "rook",
            "pkg",
            "install",
            &ws.join("badns").to_string_lossy(),
        ])
        .is_err(),
        "badns install",
    )?;
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Verifies `rook pkg` Collate, data evaluation, archive magic, and filesystem `I/O` failure branches.
#[test]
fn rook_pkg_collate_data_archive_and_io_faults_cover_all_branches() -> RookResult<()> {
    let ws = make_scratch_dir("qa_io_faults")?;
    let p_bare = ws.join("barepkg");
    write_disk_text(
        &p_bare.join("DESCRIPTION"),
        "Package: barepkg\nVersion: 0.1.0\nTitle: Bare\nDescription: Bare pkg.\nLicense: MIT\n",
    )?;
    let _ = exec_cli(&["rook", "pkg", "build", &p_bare.to_string_lossy()])?;

    write_disk_text(
        &ws.join("badcol/DESCRIPTION"),
        "Package: badcol\nVersion: 1.0\nCollate: 'missing.R'\n",
    )?;
    write_disk_text(
        &ws.join("baddata/DESCRIPTION"),
        "Package: baddata\nVersion: 1.0\n",
    )?;
    write_disk_text(&ws.join("baddata/data/bad.R"), "stop('bad_data')\n")?;
    let bad_rk = ws.join("bad_magic.rookpkg");
    write_disk_text(&bad_rk, "NOT_A_ROOKPKG_ARCHIVE_HEADER")?;
    let blocker = ws.join("blocker_file");
    write_disk_text(&blocker, "not_a_dir")?;

    for err_cmd in [
        vec!["rook", "pkg", "build", &ws.join("badcol").to_string_lossy()],
        vec![
            "rook",
            "pkg",
            "build",
            &ws.join("baddata").to_string_lossy(),
        ],
        vec![
            "rook",
            "pkg",
            "build",
            &ws.join("missing_pkg").to_string_lossy(),
        ],
        vec![
            "rook",
            "pkg",
            "build",
            &p_bare.to_string_lossy(),
            "-o",
            &ws.join("no_parent/out.rookpkg").to_string_lossy(),
        ],
        vec!["rook", "pkg", "install", &bad_rk.to_string_lossy()],
        vec![
            "rook",
            "pkg",
            "install",
            &ws.join("barepkg_0.1.0.rookpkg").to_string_lossy(),
            "--lib",
            &blocker.to_string_lossy(),
        ],
        vec![
            "rook",
            "pkg",
            "install",
            &ws.join("missing_archive.rookpkg").to_string_lossy(),
        ],
        vec![
            "rook",
            "pkg",
            "lock",
            &ws.join("no_lock_pkg").to_string_lossy(),
        ],
        vec![
            "rook",
            "pkg",
            "lock",
            &p_bare.to_string_lossy(),
            "-o",
            &ws.join("no_parent/rook.lock").to_string_lossy(),
        ],
    ] {
        ensure(exec_cli(&err_cmd).is_err(), "expected pkg I/O error")?;
    }
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}
