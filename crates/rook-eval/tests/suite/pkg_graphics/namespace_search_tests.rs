// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100%-branch-coverage tests for the dual lexical/attached `search()` graph,
//! `.onLoad` sealing (`E1404`), cycle detection (`E1403`), missing export (`E1402`), missing
//! package (`E1401`), `library()`, `require()`, R 4.5+ `use()`, `attach`/`detach`, and `/covlib`.

use super::{assert_r_true, assert_session_errs, write_vfs_bytes, write_vfs_text};
use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::value::{AtomicStorage, RVal};
use rook_eval::{NamespaceSpec, OptLevelTag, PackageManifest, RSession, RookPkgArchive};

/// Virtual package source and data text files installed into `/vlib`.
const VLIB_TEXT_FILES: &[(&str, &str)] = &[
    (
        "/vlib/mathcore/DESCRIPTION",
        "Package: mathcore\nVersion: 1.2.0\nTitle: Math Core\nDescription: Core.\nLicense: MIT\nCollate: 'a_base.R' 'b_s3.R'\nLazyData: true\n",
    ),
    (
        "/vlib/mathcore/NAMESPACE",
        "export(scale_vec, make_box)\nS3method(format, mc_box)\n",
    ),
    (
        "/vlib/mathcore/R/a_base.R",
        r#"
        .boot_count <- 0L
        .internal_secret <- function(x) x * 10L
        scale_vec <- function(x) c(.internal_secret(x), .boot_count)
        make_box <- function(v) structure(list(v = v), class = "mc_box")
        .onLoad <- function(libname, pkgname) { .boot_count <<- .boot_count + 7L }
        "#,
    ),
    (
        "/vlib/mathcore/R/b_s3.R",
        r#"format.mc_box <- function(x, ...) paste0("<box:", x$v, ">")"#,
    ),
    ("/vlib/mathcore/data/tab_csv.csv", "a,b\n1,2\n3,4\n"),
    (
        "/vlib/mathcore/data/tab_r.R",
        "tab_r <- data.frame(k = c(10L, 20L))",
    ),
    ("/vlib/mathcore/data/anon_r.R", "c(42L, 43L)"),
    ("/vlib/mathcore/inst/extdata/readme.txt", "clean-room"),
    (
        "/vlib/analytics/DESCRIPTION",
        "Package: analytics\nVersion: 2.0.0\nTitle: Analytics\nDescription: Downstream.\nLicense: MIT\nDepends: R (>= 4.4.0), mathcore (>= 1.0.0)\nImports: stats\n",
    ),
    (
        "/vlib/analytics/NAMESPACE",
        "import(stats, except = c(\"sd\"))\nimportFrom(mathcore, mc_scale = scale_vec, make_box)\nexportPattern(\"^run_\")\nexport(mutate_sealed_state, conflict_fn)\n",
    ),
    (
        "/vlib/analytics/R/main.R",
        r#"
        pkg_counter <- 1L
        hook_log <- character(0)
        run_pipeline <- function(v) { mc_scale(v) }
        run_box_fmt <- function(v) { format(make_box(v)) }
        mutate_sealed_state <- function() { pkg_counter <<- pkg_counter + 1L }
        conflict_fn <- function() "from_analytics"
        .onAttach <- function(libname, pkgname) { assign("last_attached_pkg", pkgname, envir = .GlobalEnv) }
        .onDetach <- function(libpath) { assign("last_detached_path", libpath, envir = .GlobalEnv) }
        .onUnload <- function(libpath) { assign("last_unloaded_path", libpath, envir = .GlobalEnv) }
        "#,
    ),
    ("/vlib/cyca/DESCRIPTION", "Package: cyca\nVersion: 1.0.0\n"),
    ("/vlib/cyca/NAMESPACE", "import(cycb)\n"),
    ("/vlib/cycb/DESCRIPTION", "Package: cycb\nVersion: 1.0.0\n"),
    ("/vlib/cycb/NAMESPACE", "import(cyca)\n"),
];

/// Populates `/vlib` with `mathcore`, `analytics`, `cyca`/`cycb`, and `fastarchive.rookpkg`.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`] whose VFS will receive `/vlib` fixtures.
///
/// # Returns
/// `Ok(())` when all `/vlib` package fixtures are written.
///
/// # Errors
/// Propagates VFS, RDS, or `.rookpkg` compilation errors.
fn populate_vlib_packages(s: &mut RSession) -> RookResult<()> {
    let _ = s.vm.io_host.vfs.create_dir("/vlib", true, 0o755);
    for &(path, body) in VLIB_TEXT_FILES {
        write_vfs_text(s, path, body)?;
    }
    let rds_raw = s
        .eval_source(FileId::MIN, "serialize(c(99L, 100L), NULL)")?
        .value;
    if let RVal::Atomic(vb) = rds_raw
        && let AtomicStorage::Raw(bytes) = &vb.storage
    {
        write_vfs_bytes(s, "/vlib/mathcore/data/vec_rds.rds", bytes)?;
    }
    let fast_arch = RookPkgArchive::compile_from_sources(
        PackageManifest::parse_description_dcf("Package: fastarchive\nVersion: 3.1.0\n")?,
        NamespaceSpec::parse_namespace_source("export(fast_sq)")?,
        &[("sq.R".to_owned(), "fast_sq <- function(z) z * z".to_owned())],
        OptLevelTag::O3,
        Vec::new(),
        vec![("inst/meta.txt".to_owned(), b"embedded".to_vec())],
    )?;
    write_vfs_bytes(s, "/vlib/fastarchive.rookpkg", &fast_arch.encode())
}

/// Verifies `E1401`–`E1404` namespace error codes and clean dependent unload sequencing on `/vlib`.
///
/// # Arguments
/// * `s` - Active [`RSession`] with `/vlib` loaded and attached.
///
/// # Returns
/// `Ok(())` when all diagnostic codes and unload hooks match expectations.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_vlib_error_codes_and_unload(s: &mut RSession) -> RookResult<()> {
    let e_not_found = s.eval_source(FileId::MIN, "nosuchpkg::fn").err();
    ensure(
        matches!(e_not_found, Some(RookError::PackageNotFound { .. })),
        "E1401 PackageNotFound",
    )?;
    let e_missing_exp = s
        .eval_source(FileId::MIN, "mathcore::.internal_secret")
        .err();
    ensure(
        matches!(
            e_missing_exp,
            Some(RookError::NamespaceExportMissing { .. })
        ),
        "E1402 NamespaceExportMissing on ::",
    )?;
    let e_use_unexp = s
        .eval_source(FileId::MIN, "use(\"mathcore\", \".internal_secret\")")
        .err();
    ensure(
        matches!(e_use_unexp, Some(RookError::NamespaceExportMissing { .. })),
        "E1402 NamespaceExportMissing on use()",
    )?;
    let e_cycle = s.eval_source(FileId::MIN, "loadNamespace(\"cyca\")").err();
    ensure(
        matches!(e_cycle, Some(RookError::NamespaceCycleDetected { .. })),
        "E1403 NamespaceCycleDetected",
    )?;
    for sealed_code in [
        "analytics::mutate_sealed_state()",
        "ns <- asNamespace('analytics'); ns$pkg_counter <- 99L",
        "assign('pkg_counter', 99L, envir = asNamespace('analytics'))",
        "rm('pkg_counter', envir = asNamespace('analytics'))",
        "delayedAssign('p', 1L, assign.env = asNamespace('analytics'))",
        "list2env(list(a = 1L), envir = asNamespace('analytics'))",
        "parent.env(asNamespace('analytics')) <- globalenv()",
    ] {
        let err = s.eval_source(FileId::MIN, sealed_code).err();
        ensure(
            matches!(err, Some(RookError::NamespaceSealedMutation { .. })),
            &format!("expected E1404 NamespaceSealedMutation for: {sealed_code}"),
        )?;
    }
    ensure(
        s.eval_source(FileId::MIN, "unloadNamespace('mathcore')")
            .is_err(),
        "cannot unload imported dependency while dependent is loaded",
    )?;
    assert_r_true(
        s,
        r#"
        detach("package:analytics", unload = TRUE)
        unloadNamespace("mathcore")
        !isNamespaceLoaded("analytics") && !isNamespaceLoaded("mathcore") &&
            grepl("analytics", .GlobalEnv$last_unloaded_path)
        "#,
        "clean detach(unload=TRUE) and unloadNamespace",
    )
}

/// Verifies `/vlib` lexical isolation, lazy datasets, `.rookpkg` loading, R 4.5+ `use()`, and introspection.
///
/// # Arguments
/// * `s` - Active [`RSession`] with `/vlib` populated.
///
/// # Returns
/// `Ok(())` when all isolation, `use()`, and namespace introspection checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_vlib_isolation_use_and_introspection(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        .libPaths("/vlib")
        has_vlib <- "/vlib" %in% .libPaths() && "/rook/library" %in% .libPaths()
        c <- function(...) "HIJACKED_GLOBAL_C"
        res_pipe <- analytics::run_pipeline(5L)
        res_s3 <- analytics::run_box_fmt(99L)
        rm("c")
        sec_internal <- mathcore:::.internal_secret(3L)
        ds_ok <- nrow(mathcore::tab_csv) == 2L && nrow(mathcore::tab_r) == 2L &&
            identical(mathcore::vec_rds, c(99L, 100L)) && identical(mathcore:::anon_r, c(42L, 43L))
        fast_ok <- fastarchive::fast_sq(12L) == 144L &&
            nzchar(system.file("meta.txt", package = "fastarchive", mustWork = TRUE)) &&
            nzchar(system.file("extdata", "readme.txt", package = "mathcore", mustWork = TRUE)) &&
            nzchar(system.file(package = "mathcore")) && system.file("nope.txt", package = "mathcore") == ""
        conflict_fn <- function() "from_global"
        use("analytics", "run_pipeline")
        att_env <- as.environment("package:analytics")
        only_one <- identical(ls("package:analytics"), "run_pipeline") &&
            run_pipeline(4L)[1L] == 40L && .GlobalEnv$last_attached_pkg == "analytics"
        use("analytics", c("run_pipeline", "run_box_fmt"))
        augmented <- length(ls(att_env)) == 2L && run_box_fmt(7L) == "<box:7>"
        use("analytics")
        full_augmented <- "conflict_fn" %in% ls("package:analytics")
        ns_a <- asNamespace("analytics"); ns_b <- asNamespace("base")
        intro_ok <- isNamespace(ns_a) && isNamespace(ns_b) && !isNamespace(.GlobalEnv) &&
            !isNamespace(123L) && isNamespaceLoaded("analytics") &&
            identical(asNamespace(ns_a), ns_a) && identical(getNamespace(ns_b), ns_b) &&
            getNamespaceName(ns_a) == "analytics" && unname(getNamespaceVersion(ns_a)) == "2.0.0" &&
            "run_pipeline" %in% getNamespaceExports(ns_a) && "base" %in% names(getNamespaceImports(ns_a)) &&
            getExportedValue("fastarchive", "fast_sq")(6L) == 36L &&
            getExportedValue("base", "sum")(1:4) == 10L &&
            requireNamespace("fastarchive", quietly = TRUE) &&
            !requireNamespace("missing.pkg", quietly = FALSE) &&
            nzchar(find.package("analytics")) && nzchar(path.package("analytics")) && length(path.package()) >= 2L
        has_vlib && identical(res_pipe, c(50L, 7L)) && res_s3 == "<box:99>" &&
            sec_internal == 30L && ds_ok && fast_ok && only_one && augmented && full_augmented && intro_ok
        "#,
        "dual env isolation, use(), and namespace introspection",
    )
}

/// Verifies `detach`/`library`/`require`, `attach` on lists/envs/`.RData`, and environment helpers on `/vlib`.
///
/// # Arguments
/// * `s` - Active [`RSession`] with `analytics` attached via `use()`.
///
/// # Returns
/// `Ok(())` when all attach/detach and environment helper checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_vlib_attach_detach_and_env_helpers(s: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s,
        r#"
        detach(package:analytics)
        detached_ok <- !("package:analytics" %in% search()) && grepl("analytics", .GlobalEnv$last_detached_path)
        library(analytics)
        reattached_ok <- "package:analytics" %in% search() && "package:mathcore" %in% search() &&
            length(library()) >= 6L && require(analytics, quietly = TRUE) &&
            !suppressWarnings(require(no_such_pkg_xyz, quietly = FALSE))
        e_att <- new.env(parent = emptyenv()); e_att$ev_val <- 777L
        attach(list(lst_val = 555L), name = "my_list_att")
        attach(e_att, name = "my_env_att")
        rdata_tmp <- tempfile(fileext = ".RData"); rd_saved <- 333L
        save(rd_saved, file = rdata_tmp); rm("rd_saved")
        attach(rdata_tmp, name = "my_rdata_att")
        att_vals_ok <- lst_val == 555L && ev_val == 777L && rd_saved == 333L
        detach("my_rdata_att"); detach("my_env_att"); detach(2L)
        e1 <- list2env(list(x = 10L, y = 20L), parent = emptyenv())
        e2 <- new.env(parent = e1); parent.env(e2) <- globalenv()
        assign("z_pos", 88L, pos = 1L); assign("z_inh", 99L, envir = e2, inherits = TRUE)
        env_helpers_ok <- environmentName(globalenv()) == "R_GlobalEnv" &&
            environmentName(ns_a) == "analytics" && environmentName(123L) == "" &&
            identical(parent.env(e2), globalenv()) && length(as.list.environment(e1)) == 2L &&
            z_pos == 88L && z_inh == 99L
        detached_ok && reattached_ok && att_vals_ok && env_helpers_ok
        "#,
        "detach/library/require, attach, and environment helpers",
    )
}

/// Verifies dual environment isolation, `.onLoad` -> sealed namespace (`E1404`), cycle detection (`E1403`),
/// missing export (`E1402`), missing package (`E1401`), `library()`, `require()`, R 4.5+ `use()`, and GC persistence.
///
/// # Returns
/// `Ok(())` when all dual-graph, lifecycle, and diagnostic checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn dual_env_isolation_lifecycle_hooks_sealing_use_and_errors_cover_all_branches() -> RookResult<()>
{
    let mut s = RSession::with_in_memory_io(Vec::new());
    populate_vlib_packages(&mut s)?;
    verify_vlib_isolation_use_and_introspection(&mut s)?;
    verify_vlib_attach_detach_and_env_helpers(&mut s)?;
    s.vm.collect_garbage(&[]);
    assert_r_true(
        &mut s,
        "analytics::run_pipeline(2L)[1L] == 20L",
        "post-GC namespace survival",
    )?;
    verify_vlib_error_codes_and_unload(&mut s)
}

/// Populates `/covlib` valid and archive fixtures (`fppkg`, `mathdep`, `failonload`, `instlay`, `rkonly`, `directrk`).
///
/// # Arguments
/// * `s2` - Virtualized [`RSession`].
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS or archive compilation errors.
fn populate_covlib_valid_packages(s2: &mut RSession) -> RookResult<()> {
    let _ = s2.vm.io_host.vfs.create_dir("/covlib", true, 0o755);
    write_vfs_text(
        s2,
        "/covlib/fppkg/DESCRIPTION",
        "Package: fppkg\nVersion: 1.0.0\nDepends: mathdep\n",
    )?;
    let _ = s2
        .vm
        .io_host
        .vfs
        .create_dir("/covlib/fppkg/R/subdir", true, 0o755);
    write_vfs_text(s2, "/covlib/fppkg/R/notes.txt", "ignore")?;
    write_vfs_text(
        s2,
        "/covlib/fppkg/R/code.R",
        r"
        fp_secret <- 10L
        fp_vec <- c(1L, 2L)
        fp_add <- function(x) x + 5L
        make_nested_setter <- function() { function(v) { fp_secret <<- v } }
        sqrt <- function(x) x
        print.fp_cls <- function(x, ...) x
        ",
    )?;
    let _ = s2
        .vm
        .io_host
        .vfs
        .create_dir("/covlib/fppkg/data/subdir", true, 0o755);
    write_vfs_text(s2, "/covlib/fppkg/data/readme.txt", "ignore")?;
    write_vfs_text(s2, "/covlib/fppkg/data/low_r.r", "low_r <- 77L\n")?;
    write_vfs_text(
        s2,
        "/covlib/mathdep/DESCRIPTION",
        "Package: mathdep\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(s2, "/covlib/mathdep/R/m.R", "mdep_fn <- function() 1L\n")?;
    write_vfs_text(
        s2,
        "/covlib/failonload/DESCRIPTION",
        "Package: failonload\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(
        s2,
        "/covlib/failonload/R/f.R",
        ".onLoad <- function(lib, pkg) stop('onload boom')\n",
    )?;

    let inst_arch = RookPkgArchive::compile_from_sources(
        PackageManifest::parse_description_dcf("Package: instlay\nVersion: 1.0.0\n")?,
        NamespaceSpec::parse_namespace_source("export(il_fn)")?,
        &[("a.R".to_owned(), "il_fn <- function() 88L".to_owned())],
        OptLevelTag::O1,
        Vec::new(),
        vec![("top.txt".to_owned(), b"top".to_vec())],
    )?;
    write_vfs_bytes(s2, "/covlib/instlay/R/instlay.rookpkg", &inst_arch.encode())?;
    write_vfs_text(
        s2,
        "/covlib/instlay/DESCRIPTION",
        "Package: instlay\nVersion: 1.0.0\n",
    )?;
    write_vfs_bytes(s2, "/covlib/rkonly/R/rkonly.rookpkg", &inst_arch.encode())?;
    write_vfs_bytes(s2, "/covlib/directrk.rookpkg", &inst_arch.encode())?;
    write_vfs_bytes(s2, "/covlib/corruptrk.rookpkg", b"BAD_ROOKPKG")
}

/// Broken discovery, dataset, regex, and hook-error fixture files installed into `/covlib`.
const COVLIB_BROKEN_FILES: &[(&str, &str)] = &[
    ("/covlib/baddcfpkg/DESCRIPTION", "NoColonDcf\n"),
    (
        "/covlib/badnspkg/DESCRIPTION",
        "Package: badnspkg\nVersion: 1.0\n",
    ),
    ("/covlib/badnspkg/NAMESPACE", "unknownDir()\n"),
    (
        "/covlib/misscol/DESCRIPTION",
        "Package: misscol\nVersion: 1.0\nCollate: 'nope.R'\n",
    ),
    (
        "/covlib/badrsrc/DESCRIPTION",
        "Package: badrsrc\nVersion: 1.0\n",
    ),
    ("/covlib/badrsrc/R/a.R", "function(\n"),
    (
        "/covlib/topfail/DESCRIPTION",
        "Package: topfail\nVersion: 1.0\n",
    ),
    ("/covlib/topfail/R/a.R", "stop('top_boom')\n"),
    (
        "/covlib/baddsrds/DESCRIPTION",
        "Package: baddsrds\nVersion: 1.0\n",
    ),
    (
        "/covlib/baddssyn/DESCRIPTION",
        "Package: baddssyn\nVersion: 1.0\n",
    ),
    ("/covlib/baddssyn/data/x.R", "function(\n"),
    (
        "/covlib/baddsrt/DESCRIPTION",
        "Package: baddsrt\nVersion: 1.0\n",
    ),
    ("/covlib/baddsrt/data/x.R", "stop('ds_rt_boom')\n"),
    (
        "/covlib/missdep/DESCRIPTION",
        "Package: missdep\nVersion: 1.0\nDepends: no_dep_xyz\n",
    ),
    (
        "/covlib/missimpf/DESCRIPTION",
        "Package: missimpf\nVersion: 1.0\n",
    ),
    ("/covlib/missimpf/NAMESPACE", "importFrom(no_impf_xyz, x)\n"),
    (
        "/covlib/badimpfsym/DESCRIPTION",
        "Package: badimpfsym\nVersion: 1.0\n",
    ),
    (
        "/covlib/badimpfsym/NAMESPACE",
        "importFrom(stats, no_such_stats_sym)\n",
    ),
    (
        "/covlib/boomexp/DESCRIPTION",
        "Package: boomexp\nVersion: 1.0\n",
    ),
    ("/covlib/boomexp/NAMESPACE", "export(boom_val)\n"),
    (
        "/covlib/boomexp/R/a.R",
        "delayedAssign('boom_val', stop('boom_force'))\n",
    ),
    (
        "/covlib/useboom/DESCRIPTION",
        "Package: useboom\nVersion: 1.0\n",
    ),
    ("/covlib/useboom/NAMESPACE", "import(boomexp)\n"),
    (
        "/covlib/badpat/DESCRIPTION",
        "Package: badpat\nVersion: 1.0\n",
    ),
    ("/covlib/badpat/NAMESPACE", "exportPattern('[unclosed')\n"),
    (
        "/covlib/imponly/DESCRIPTION",
        "Package: imponly\nVersion: 1.0\nImports: mathdep\n",
    ),
    ("/covlib/imponly/NAMESPACE", "export(io_fn)\n"),
    (
        "/covlib/imponly/R/a.R",
        "io_fn <- function() 1L\n.onLoad <- 42L\n",
    ),
    (
        "/covlib/hookerr/DESCRIPTION",
        "Package: hookerr\nVersion: 1.0\n",
    ),
    (
        "/covlib/hookerr/R/h.R",
        "hk_fn <- function() 1L\n.onAttach <- function(lib, pkg) { if (isTRUE(.GlobalEnv$fail_att)) stop('att_boom') }\n.onDetach <- function(path) { if (isTRUE(.GlobalEnv$fail_det)) stop('det_boom') }\n.onUnload <- function(path) { if (isTRUE(.GlobalEnv$fail_unl)) stop('unl_boom') }\n",
    ),
    (
        "/covlib/dephookerr/DESCRIPTION",
        "Package: dephookerr\nVersion: 1.0\nDepends: hookerr\n",
    ),
    ("/covlib/dephookerr/R/d.R", "dh_fn <- function() 1L\n"),
];

/// Populates `/covlib` broken discovery, dataset, regex, and hook-error fixture packages.
///
/// # Arguments
/// * `s2` - Virtualized [`RSession`].
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS write errors.
fn populate_covlib_broken_packages(s2: &mut RSession) -> RookResult<()> {
    for &(path, body) in COVLIB_BROKEN_FILES {
        write_vfs_text(s2, path, body)?;
    }
    write_vfs_bytes(s2, "/covlib/baddsrds/data/x.rds", b"NOT_RDS")
}

/// Verifies positive `/covlib` discovery, `numeric_version` ops, `list2env`, `attach`/`detach`, and `assign` edge paths.
///
/// # Arguments
/// * `s2` - Active [`RSession`] with `/covlib` populated.
///
/// # Returns
/// `Ok(())` when all `/covlib` positive edge checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_covlib_positive_suite(s2: &mut RSession) -> RookResult<()> {
    assert_r_true(
        s2,
        r#"
        .libPaths(c("/covlib", "/covlib", "/no_such_dir", "/rook/library"))
        lp_ok <- length(.libPaths()) == 2L
        il_ok <- instlay::il_fn() == 88L &&
            nzchar(system.file("top.txt", package = "instlay", mustWork = TRUE)) &&
            nzchar(system.file("DESCRIPTION", package = "fppkg")) &&
            nzchar(system.file("", "DESCRIPTION", package = "fppkg", lib.loc = "/covlib")) &&
            system.file("x.txt", package = "no_pkg_xyz", mustWork = FALSE) == "" &&
            length(find.package()) >= 5L &&
            length(find.package("stats", lib.loc = "/covlib", quiet = TRUE)) == 0L

        library(mathdep)
        library(fppkg, NULL)
        library(fppkg)
        use("fppkg", c("fp_add", "fp_secret"))
        call_att <- (function() { h <- function(z) fp_secret + z; h(3L) })() == 13L &&
            (function(z) fp_add(z))(3L) == 8L
        detach(paste0("package:", "fppkg"))
        library(fppkg, logical.return = TRUE, quietly = TRUE, warn.conflicts = FALSE, attach.required = FALSE)
        miss_lib_lgl <- !library("no_pkg_xyz", character.only = TRUE, logical.return = TRUE, quietly = TRUE)

        pv <- packageVersion("stats", lib.loc = "/rook/library")
        nv_bad <- numeric_version("bad", strict = FALSE)
        capture.output(print(numeric_version(character(0))))
        capture.output(print.packageDescription(123L))
        capture.output(print.packageDescription(list(123L)))
        capture.output(print.packageDescription(list(a = new.env())))
        pd_two <- packageDescription("stats", fields = c("Package", "Version"), drop = TRUE)
        pd_one_nodrop <- packageDescription("stats", fields = "Version", drop = FALSE)
        nv_na_elem <- structure(list(NA_integer_), class = "numeric_version")
        nv_ops <- ("4.6.0" == pv) && is.na(pv == nv_bad) && is.na(pv == nv_na_elem) &&
            all(numeric_version(c("4.6.0", "4.6.0")) >= pv) && length(character(0) < pv) == 0L &&
            `Ops.numeric_version`(pv, pv) && `as.character.numeric_version`(list("4.6.0")) == "4.6.0" &&
            !(pv < pv) && (pv <= pv) && !(pv > pv) && !(pv != pv) && isNamespaceLoaded("base") &&
            !requireNamespace("missing_quiet_pkg", quietly = TRUE) &&
            nzchar(find.package("rkonly")) && nzchar(find.package("directrk")) &&
            packageVersion("directrk", lib.loc = "/covlib") == "1.0.0" &&
            packageVersion("fppkg", lib.loc = "/covlib") == "1.0.0" &&
            system.file("missing.txt", package = "topfail") == "" &&
            getNamespaceName(baseenv()) == "base" && getNamespaceName(asNamespace("base")) == "base" &&
            unname(getNamespaceVersion(asNamespace("stats"))) == "4.6.0" && length(getNamespaceImports("base")) == 0L

        e_nm <- new.env(parent = emptyenv())
        e_nm$.hid <- 1L
        e_dest <- new.env(parent = emptyenv())
        list2env(list(1L, 2L), envir = e_dest)
        l_na <- list(1L, 2L); names(l_na) <- c(NA_character_, "")
        list2env(l_na, envir = e_dest)
        list2env(list(1L, k = 5L, 2L), envir = e_dest)
        list2env(list(1L, m = 6L), parent = emptyenv())
        env_ok <- environmentName(e_nm) == "" &&
            length(as.list.environment(new.env(parent = emptyenv()), all.names = TRUE)) == 0L &&
            length(as.list.environment(e_nm, all.names = TRUE)) == 1L && e_dest$k == 5L

        attach(list(1L, 2L)); detach()
        attach(l_na); detach()
        attach(list(1L, att_mut = 10L))
        assign("att_mut", 25L, envir = .GlobalEnv, inherits = TRUE)
        att_updated <- get("att_mut", pos = 2L) == 25L
        detach()
        library(paste0("math", "dep"), character.only = TRUE)

        assign("a_def", 1L); assign("a_neg", 2L, pos = -1L); assign("a_chr", 3L, pos = ".GlobalEnv")
        assign("a_b", 4L, envir = baseenv(), inherits = TRUE)
        assign("a_bns", 7L, envir = asNamespace("base"), inherits = TRUE)
        assign("a_e", 5L, envir = emptyenv(), inherits = TRUE)
        assign("a_s", 6L, envir = as.environment("package:stats"), inherits = TRUE)
        ed_ds <- new.env(parent = emptyenv())
        data("low_r", package = "fppkg", envir = ed_ds, verbose = FALSE)
        data("BOD", package = NULL, envir = ed_ds)
        loadNamespace("imponly")
        def_l2e_na_ver_ok <- is.na(pv == NA_character_) && list2env(list(a = 1L))$a == 1L
        stopifnot(TRUE, a_def == 1L, a_neg == 2L, a_chr == 3L, a_b == 4L, a_bns == 7L, a_e == 5L, a_s == 6L, ed_ds$low_r == 77L, length(pd_one_nodrop) == 1L, def_l2e_na_ver_ok, local = TRUE)

        lp_ok && il_ok && call_att && miss_lib_lgl && length(pd_two) == 2L && nv_ops && env_ok && att_updated
        "#,
        "comprehensive namespace.rs, fast_plan.rs, and environment edge cases",
    )
}

/// Error expressions for `/covlib` package discovery failures, hook faults, and missing arguments.
const COVLIB_ERRS_PART1: &[&str] = &[
    "rm('x', envir = TRUE)",
    "eval(quote(x[1] <<- 2L), emptyenv())",
    "loadNamespace('failonload')",
    "!requireNamespace('failonload', quietly = FALSE) && stop('force_err')",
    "as.environment(0L)",
    "`[[.numeric_version`(123L, 1L)",
    "stopifnot(FALSE)",
    "stopifnot(logical(0))",
    "e_a <- new.env(); e_b <- new.env(parent = e_a); parent.env(e_a) <- e_b",
    "detach(pos = 0L)",
    "detach(pos = length(search()))",
    "library('no_such_pkg_err', character.only = TRUE)",
    "unloadNamespace()",
    "asNamespace()",
    "getNamespaceName()",
    "getNamespaceExports()",
    "getNamespaceImports()",
    "getExportedValue()",
    "attachNamespace()",
    "numeric_version()",
    "attach()",
    "assign('x')",
    "loadNamespace('')",
    "loadNamespace(NA_character_)",
    "base::no_such_base_sym_xyz",
    "fppkg:::no_such_internal_xyz",
    "getExportedValue('base', 'no_such_base_sym_xyz')",
    "getExportedValue('fppkg', 'no_such_exp_xyz')",
    "as.environment('no_such_search_item_xyz')",
    "`parent.env<-`(123L, globalenv())",
    "`parent.env<-`(new.env(), 123L)",
    "`parent.env<-`(emptyenv(), globalenv())",
    "`parent.env<-`(baseenv(), globalenv())",
    "unloadNamespace('mathdep')",
    "detach('package:mathdep', unload = TRUE)",
    "loadNamespace('corruptrk')",
    "loadNamespace('baddcfpkg')",
    "loadNamespace('badnspkg')",
    "loadNamespace('misscol')",
    "loadNamespace('badrsrc')",
    "loadNamespace('topfail')",
    "loadNamespace('baddsrds')",
    "loadNamespace('baddssyn')",
    "loadNamespace('baddsrt')",
    "loadNamespace('missdep')",
    "loadNamespace('missimpf')",
    "loadNamespace('badimpfsym')",
    "loadNamespace('useboom')",
    "loadNamespace('badpat')",
    "fail_att <- TRUE; on.exit(fail_att <<- FALSE); library(hookerr)",
    "fail_att <- TRUE; on.exit(fail_att <<- FALSE); library(dephookerr)",
    "fail_att <- FALSE; library(hookerr); fail_det <- TRUE; on.exit(fail_det <<- FALSE); detach('package:hookerr')",
    "fail_det <- TRUE; on.exit(fail_det <<- FALSE); unloadNamespace('hookerr')",
    "fail_det <- FALSE; fail_unl <- TRUE; on.exit(fail_unl <<- FALSE); unloadNamespace('hookerr')",
    "library(stats, character.only = stop('co_boom'))",
    "library(stats, character.only = NA)",
    "detach('':x)",
    "detach(package:'')",
    "library(stop('pos_boom'))",
    "library(stats, pos = stop('arg_boom'))",
    "library(paste0('no_such_', 'pkg'))",
    "e_pr <- new.env(parent = emptyenv()); delayedAssign('p_boom', stop('p_err'), assign.env = e_pr); as.list.environment(e_pr)",
    "attach('')",
    "attach('/no_such_file.RData')",
    "detach(pos = new.env())",
    "data('BOD', envir = asNamespace('stats'))",
    "data('x', package = 'no_such_pkg_xyz')",
    "data('no_such_ds_xyz', package = 'fppkg')",
];

/// Error expressions for `/covlib` invalid-argument `?`-unwinds and condition-handler escalations.
const COVLIB_ERRS_PART2: &[&str] = &[
    "isNamespaceLoaded(new.env())",
    "loadNamespace(new.env())",
    "loadNamespace('stats', lib.loc = new.env())",
    "requireNamespace(new.env())",
    "requireNamespace('stats', quietly = NA)",
    "asNamespace('stats', base.OK = NA)",
    "asNamespace(123L)",
    "asNamespace('')",
    "getNamespaceName(123L)",
    "getNamespaceName('')",
    "getNamespaceName('no_such_pkg_xyz')",
    "getNamespaceExports(123L)",
    "getNamespaceExports('')",
    "getNamespaceExports('no_such_pkg_xyz')",
    "getNamespaceImports(123L)",
    "getNamespaceImports('')",
    "getNamespaceImports('no_such_pkg_xyz')",
    "getExportedValue('stats', new.env())",
    "getExportedValue(123L, 'sd')",
    "getExportedValue('', 'sd')",
    "getExportedValue('no_such_pkg_xyz', 'sd')",
    "attachNamespace(123L)",
    "attachNamespace('')",
    "attachNamespace('stats', pos = 'bad')",
    "attachNamespace('stats', exclude = new.env())",
    "attachNamespace('stats', include.only = new.env())",
    "attachNamespace('no_such_pkg_xyz')",
    "packageVersion(new.env())",
    "packageVersion('stats', lib.loc = new.env())",
    "packageVersion('no_such_pkg_xyz')",
    "numeric_version('1.0', strict = NA)",
    "numeric_version(new.env())",
    "`as.character.numeric_version`(new.env())",
    "`as.character.numeric_version`(structure(list(new.env()), class = 'numeric_version'))",
    "`print.numeric_version`(new.env())",
    "`[[.numeric_version`(packageVersion('stats'), 'bad')",
    "`Ops.numeric_version`(new.env(), '1.0')",
    "`Ops.numeric_version`('1.0', new.env())",
    "packageVersion('stats') == 'bad.ver'",
    "packageDescription(new.env())",
    "packageDescription('stats', lib.loc = new.env())",
    "packageDescription('stats', fields = new.env())",
    "packageDescription('stats', drop = NA)",
    "data(list = new.env())",
    "data(package = new.env())",
    "data('BOD', envir = TRUE)",
    "data(new.env())",
    "assign(new.env(), 1L)",
    "assign('x', 1L, envir = TRUE)",
    "assign('x', 1L, pos = TRUE)",
    "assign('x', 1L, pos = 999L)",
    "assign('x', 1L, pos = 'no_such_search')",
    "assign('x', 1L, inherits = NA)",
    "list2env(list(a = 1L), parent = TRUE)",
    "list2env(list(a = 1L), envir = TRUE)",
    "as.list.environment(globalenv(), all.names = NA)",
    "stopifnot(new.env())",
    ".rook_load_dataset(new.env())",
    ".rook_cmrg_step(1L, NA)",
    ".rook_cmrg_step(new.env(), FALSE)",
    ".rook_cmrg_step(integer(0), FALSE)",
    ".libPaths(new.env())",
    "library(123L, character.only = TRUE)",
    "library('', character.only = TRUE)",
    "library('stats', character.only = TRUE, pos = 'bad')",
    "library('stats', character.only = TRUE, lib.loc = new.env())",
    "library('stats', character.only = TRUE, logical.return = NA)",
    "library('stats', character.only = TRUE, quietly = NA)",
    "library('stats', character.only = TRUE, warn.conflicts = NA)",
    "library('stats', character.only = TRUE, exclude = new.env())",
    "library('stats', character.only = TRUE, include.only = new.env())",
    "library('stats', character.only = TRUE, attach.required = NA)",
    "use(NA_character_)",
    "use('stats', new.env())",
    "attach(list(a = 1L), pos = 'bad')",
    "detach(unload = NA)",
    "detach(1.5, character.only = TRUE)",
    "detach(new.env(), character.only = TRUE)",
    "detach(c('1', 'bad'))",
    "find.package(quiet = NA)",
    "find.package(new.env())",
    "find.package('stats', lib.loc = new.env())",
    "system.file(package = new.env())",
    "system.file(lib.loc = new.env())",
    "system.file(mustWork = NA)",
    "system.file(new.env())",
    "withCallingHandlers(requireNamespace('no_pkg_xyz', quietly = FALSE), message = function(m) stop('m_stop'))",
    "fp_add <- 1L; detach('package:fppkg'); withCallingHandlers(library(fppkg), message = function(m) stop('mask_stop'))",
    "withCallingHandlers(require('no_pkg_xyz', character.only = TRUE), warning = function(w) stop('w_stop'))",
    "withCallingHandlers(packageDescription('no_pkg_xyz'), warning = function(w) stop('w_stop'))",
    "withCallingHandlers(data('no_ds_xyz'), warning = function(w) stop('w_stop'))",
    "withCallingHandlers(.rook_cmrg_step('not_int', FALSE), warning = function(w) stop('w_stop'))",
];

/// Verifies `/covlib` package failure, hook error, and missing-argument error branches (part 1).
///
/// # Arguments
/// * `s2` - Active [`RSession`] with `/covlib` populated.
///
/// # Returns
/// `Ok(())` when every snippet raises an error.
///
/// # Errors
/// Propagates assertion failures.
fn verify_covlib_error_branches_part1(s2: &mut RSession) -> RookResult<()> {
    for sealed_expr in [
        "(fppkg::make_nested_setter())(99L)",
        "eval(quote(fp_secret <- 1L), asNamespace('fppkg'))",
        "eval(quote('fp_secret' <- 1L), asNamespace('fppkg'))",
        "ch <- new.env(parent = asNamespace('fppkg')); eval(quote('fp_secret' <<- 1L), ch)",
        "eval(quote(fp_vec[1] <- 99L), asNamespace('fppkg'))",
    ] {
        let err = s2.eval_source(FileId::MIN, sealed_expr).err();
        ensure(
            matches!(err, Some(RookError::NamespaceSealedMutation { .. })),
            &format!("expected E1404 on: {sealed_expr}"),
        )?;
    }
    assert_session_errs(s2, COVLIB_ERRS_PART1)
}

/// Verifies `/covlib` invalid-argument `?`-unwind and warning/message escalation error branches (part 2).
///
/// # Arguments
/// * `s2` - Active [`RSession`] with `/covlib` populated.
///
/// # Returns
/// `Ok(())` when every snippet raises an error.
///
/// # Errors
/// Propagates assertion failures.
fn verify_covlib_error_branches_part2(s2: &mut RSession) -> RookResult<()> {
    assert_session_errs(s2, COVLIB_ERRS_PART2)
}

/// Exhausts unhydrated std-shell paths, `/covlib` discovery/FastPlan/sealing branches, and all namespace error paths.
///
/// # Returns
/// `Ok(())` when all unhydrated shell, `/covlib`, and error-branch checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn exhaust_namespace_unhydrated_shells_covlib_and_error_branches() -> RookResult<()> {
    let mut s2 = RSession::with_in_memory_io(Vec::new());
    assert_r_true(
        &mut s2,
        r#"
        pre_ln <- "base" %in% loadedNamespaces()
        hyd_ls <- "sessionInfo" %in% ls("package:utils")
        pp_gr <- nzchar(path.package("graphics")) && nzchar(path.package("base"))
        detach("package:graphics")
        s3_base <- eval(quote((structure(1L, class = "k") + 1L) == 2L), asNamespace("base")) &&
            eval(quote((structure(1L, class = "k") + 1L) == 2L), as.environment("package:stats"))
        rds_bns <- identical(unserialize(serialize(asNamespace("base"), NULL)), baseenv())
        post_ln <- "base" %in% loadedNamespaces()
        env_lookups <- identical(as.environment(1L), globalenv()) &&
            identical(as.environment(length(search())), baseenv()) &&
            is.environment(as.environment(2L)) &&
            identical(as.environment(".GlobalEnv"), globalenv()) &&
            identical(as.environment("R_GlobalEnv"), globalenv()) &&
            identical(as.environment("package:base"), baseenv()) &&
            identical(as.environment("base"), baseenv()) &&
            local({ library <- function(v) v + 1L; library(41L) == 42L }) &&
            local({ library <- sum; library(10L, 20L) == 30L })
        pre_ln && hyd_ls && pp_gr && s3_base && rds_bns && post_ln && env_lookups
        "#,
        "unhydrated std shells, RDS BaseNamespaceEnv, S3 search env, and env lookups",
    )?;

    populate_covlib_valid_packages(&mut s2)?;
    populate_covlib_broken_packages(&mut s2)?;
    verify_covlib_positive_suite(&mut s2)?;
    verify_covlib_error_branches_part1(&mut s2)?;
    verify_covlib_error_branches_part2(&mut s2)
}
