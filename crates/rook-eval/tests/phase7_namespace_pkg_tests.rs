// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 7 integration and 100%-branch-coverage tests for `NamespaceArena`,
//! `DESCRIPTION` / `NAMESPACE` / `.rookpkg` codecs, dual lexical/attached `search()` graph,
//! bundled R 4.6 standard packages & clean-room `datasets::`, `library()`, and R 4.5+ `use()`.
#![allow(clippy::too_many_lines)]

use rook_core::{ExportTableId, FileId, NamespaceId, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::namespace::NamespaceLifecycle;
use rook_eval::pkg_manifest::os_family_for_target;
use rook_eval::value::RVal;
use rook_eval::{
    DatasetKind, DepVersionOp, NamespaceSpec, OptLevelTag, PackageDepSpec, PackageManifest,
    PackageVersion, RSession, RookPkgArchive, StdPackageKind, is_valid_r_package_name,
    parse_collate_tokens, parse_dcf_key_values,
};

/// Evaluates `code` in a virtualized in-memory [`RSession`] and asserts a scalar `TRUE` result.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `code` - R source snippet expected to evaluate to `TRUE`.
/// * `label` - Diagnostic label on failure.
///
/// # Returns
/// `Ok(())` when `code` evaluates to `TRUE`.
///
/// # Errors
/// Propagates evaluation failure or non-`TRUE` result.
fn assert_r_true(s: &mut RSession, code: &str, label: &str) -> RookResult<()> {
    let out = s.eval_source(FileId::MIN, code)?;
    let lgl = rook_eval::coerce::to_lgl_vec(&out.value)?;
    ensure(
        lgl.as_slice() == [RLogical::True],
        &format!("{label}: expected TRUE, got {:?}", out.value),
    )
}

/// Writes a virtual UTF-8 file into `s.vm.io_host.vfs`, creating parent directories automatically.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`].
/// * `path` - Virtual file path.
/// * `content` - UTF-8 text content.
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS write errors.
fn write_vfs_text(s: &mut RSession, path: &str, content: &str) -> RookResult<()> {
    write_vfs_bytes(s, path, content.as_bytes())
}

/// Writes raw bytes into `s.vm.io_host.vfs`, creating parent directories automatically.
///
/// # Arguments
/// * `s` - Virtualized [`RSession`].
/// * `path` - Virtual file path.
/// * `bytes` - Raw byte slice.
///
/// # Returns
/// `Ok(())` on write success.
///
/// # Errors
/// Propagates VFS write errors.
fn write_vfs_bytes(s: &mut RSession, path: &str, bytes: &[u8]) -> RookResult<()> {
    if let Some((parent, _)) = path.rsplit_once('/')
        && !parent.is_empty()
    {
        let _ = s.vm.io_host.vfs.create_dir(parent, true, 0o755);
    }
    s.vm.io_host.vfs.write_file(path, bytes, false)
}

/// Verifies `DESCRIPTION` DCF, `PackageVersion`, `DepVersionOp`, `NAMESPACE`, and `.rookpkg` codecs.
#[test]
fn pkg_manifest_namespace_and_rookpkg_codecs_cover_all_branches() -> RookResult<()> {
    let v12 = PackageVersion::parse("1.2")?;
    let v120 = PackageVersion::parse("1.2-0")?;
    let v13 = PackageVersion::parse("1.3.1")?;
    ensure(
        v12 == v120 && v12 < v13 && v13 > v120 && v12.to_string() == "1.2",
        "PackageVersion ordering & trailing zero equivalence",
    )?;
    ensure(
        PackageVersion::parse("   ").is_err()
            && PackageVersion::parse("1..2").is_err()
            && PackageVersion::parse("1.a").is_err()
            && PackageVersion::parse("99999999999999999999.1").is_err(),
        "PackageVersion error cases",
    )?;

    for (tok, op, ok_12_vs_13) in [
        ("<", DepVersionOp::Lt, true),
        ("<=", DepVersionOp::Le, true),
        ("==", DepVersionOp::Eq, false),
        (">=", DepVersionOp::Ge, false),
        (">", DepVersionOp::Gt, false),
    ] {
        let parsed = DepVersionOp::parse(tok)?;
        ensure(
            parsed == op && parsed.matches(&v12, &v13) == ok_12_vs_13,
            "DepVersionOp matrix",
        )?;
    }
    ensure(DepVersionOp::parse("~=").is_err(), "bad comparator")?;

    let deps = PackageDepSpec::parse_list(
        "R (>= 4.4.0), , stats, p1 (<= 2.0), p2 (== 1.0), p3 (> 0.1), p4 (< 5.0)",
    )?;
    ensure(deps.len() == 6, "6 parsed deps")?;
    for bad_dep in ["pkg (>= 1.0", "(>= 1.0)", "pkg (1.0)", "pkg (>= bad)"] {
        ensure(
            PackageDepSpec::parse_list(bad_dep).is_err(),
            "malformed dep spec rejected",
        )?;
    }

    ensure(
        !is_valid_r_package_name("a")
            && !is_valid_r_package_name("1pkg")
            && !is_valid_r_package_name("pkg.")
            && !is_valid_r_package_name("pkg_bad")
            && is_valid_r_package_name("pkg.ok2"),
        "is_valid_r_package_name rules",
    )?;
    ensure(
        parse_dcf_key_values("  orphan continuation").is_err()
            && parse_dcf_key_values("NoColonLine").is_err()
            && parse_dcf_key_values(": EmptyKey").is_err(),
        "DCF syntax errors",
    )?;
    let tab_and_empty_dcf =
        parse_dcf_key_values("EmptyFirst:\r\n\tfirst_line\r\n\r\n  second_line\r\n")?;
    ensure(
        tab_and_empty_dcf.get("EmptyFirst").map(String::as_str) == Some("first_line second_line"),
        "DCF empty initial value, CRLF, blank line, and tab continuation",
    )?;
    ensure(
        parse_collate_tokens("\"\" 'a.R' \"b.R\" plain.R foo'c.R'\n  'd.R' 'unclosed.R")
            == vec!["a.R", "b.R", "plain.R", "foo", "c.R", "d.R", "unclosed.R"],
        "parse_collate_tokens",
    )?;

    let dcf = "\
# Leading comment
Package: demo.pkg
Version: 0.4-2
Title: Clean-Room Demo
  Package
Description: First paragraph.
  .
  Second paragraph.
License: Apache-2.0 WITH LLVM-exception
Depends: R (>= 4.0.0), stats
Imports: utils (>= 4.0.0)
Suggests: tools
LinkingTo: methods
Collate: 'first.R' \"second.R\"
Encoding: UTF-8
LazyData: yes
";
    let manifest = PackageManifest::parse_description_dcf(dcf)?;
    ensure(
        manifest.package == "demo.pkg"
            && manifest.lazy_data
            && manifest.title == "Clean-Room Demo Package"
            && manifest
                .description
                .contains("First paragraph.\nSecond paragraph.")
            && manifest.collate == vec!["first.R", "second.R"],
        "PackageManifest full parse",
    )?;
    ensure(
        PackageManifest::parse_description_dcf("NoColonDcf").is_err()
            && PackageManifest::parse_description_dcf("Version: 1.0.0").is_err()
            && PackageManifest::parse_description_dcf("Package: okpkg").is_err()
            && PackageManifest::parse_description_dcf("Package: okpkg\nVersion: bad").is_err()
            && PackageManifest::parse_description_dcf(
                "Package: okpkg\nVersion: 1.0\nDepends: p (bad)",
            )
            .is_err()
            && PackageManifest::parse_description_dcf(
                "Package: okpkg\nVersion: 1.0\nImports: p (bad)",
            )
            .is_err()
            && PackageManifest::parse_description_dcf(
                "Package: okpkg\nVersion: 1.0\nSuggests: p (bad)",
            )
            .is_err()
            && PackageManifest::parse_description_dcf(
                "Package: okpkg\nVersion: 1.0\nLinkingTo: p (bad)",
            )
            .is_err()
            && PackageManifest::parse_description_dcf(
                "Package: okpkg\nVersion: 1.0\nEncoding: EBCDIC",
            )
            .is_err(),
        "PackageManifest missing fields, bad deps, & bad encoding",
    )?;
    let default_enc =
        PackageManifest::parse_description_dcf("Package: okpkg\nVersion: 1.0\nEncoding:   \n")?;
    ensure(!default_enc.lazy_data, "default lazy_data false")?;

    ensure(
        os_family_for_target("windows") == "windows" && os_family_for_target("macos") == "unix",
        "os_family_for_target",
    )?;
    let ns_src = r#"
        {
            export(alpha, c("beta", "gamma", 123L))
            exportPattern("^[a-z]+")
            exportClasses("DemoS4")
            exportMethods("show")
            S3method(print, demo_cls)
            S3method(summary, demo_cls, summary_demo_impl)
            import(stats, except = c("filter"))
            import(stats)
            importFrom(stats, sd)
            importFrom(utils, "head", alias_tail = tail, utils::str, utils:::tail, ... = ..., ..1 = ..1, NULL = x)
            importClassesFrom(methods, "VIRTUAL")
            importClassesFrom(methods, "ANY")
            importMethodsFrom(methods, "show")
            importMethodsFrom(tools, "toTitleCase")
            useDynLib(demo_ext, c_kern, .registration = TRUE, .fixes = "C_")
            useDynLib(demo_ext2, .registration = 1L, .fixes = 123L)
            useDynLib(demo_ext3, .registration = c(TRUE))
        }
        if (TRUE) {
            export(always_on)
        }
        if (1L + 1L) {
            export(non_eq_call_on)
        }
        if (FALSE) {
            export(never_no_else)
        }
        if (FALSE) {
            export(never_on)
        } else {
            export(else_on)
        }
        if (.Platform$OS.type == "unix") {
            export(unix_only)
        } else {
            export(win_only)
        }
        if (.Platform$OS.type == 123L) {
            export(non_str_eq_on)
        }
        if (1L) {
            export(num_cond_on)
        }
        if (NULL) {
            export(null_cond_on)
        }
    "#;
    let spec_unix = NamespaceSpec::parse_namespace_source_for_os(ns_src, "unix")?;
    let spec_win = NamespaceSpec::parse_namespace_source_for_os(ns_src, "windows")?;
    let _ = NamespaceSpec::parse_namespace_source("export(a)")?;
    ensure(
        spec_unix.exports.contains(&"unix_only".to_owned())
            && !spec_unix.exports.contains(&"win_only".to_owned())
            && spec_win.exports.contains(&"win_only".to_owned())
            && spec_unix.exports.contains(&"else_on".to_owned())
            && spec_unix.exports.contains(&"num_cond_on".to_owned())
            && spec_unix.imported_packages() == vec!["stats", "utils", "methods", "tools"]
            && spec_unix.dynlibs.len() == 3,
        "NamespaceSpec conditional & directive lowering",
    )?;

    for bad_ns in [
        "123L",
        "(1 + 1)(a)",
        "{ unknownDirective(x) }",
        "if (TRUE) unknownDirective(x)",
        "if (FALSE) export(a) else unknownDirective(x)",
        "S3method()",
        "S3method(print)",
        "importFrom()",
        "importFrom(123L)",
        "importClassesFrom()",
        "importClassesFrom(123L)",
        "importMethodsFrom()",
        "useDynLib()",
        "useDynLib(123L)",
        "unknownDirective(x)",
        "export(unclosed(",
    ] {
        ensure(
            NamespaceSpec::parse_namespace_source(bad_ns).is_err(),
            &format!("expected NAMESPACE error for {bad_ns}"),
        )?;
    }

    let arch = RookPkgArchive::compile_from_sources(
        manifest,
        NamespaceSpec::parse_namespace_source("export(add_two)")?,
        &[(
            "first.R".to_owned(),
            "add_two <- function(x) x + 2L".to_owned(),
        )],
        OptLevelTag::O2,
        vec![("ds1".to_owned(), vec![1, 2, 3])],
        vec![("inst/extdata/info.txt".to_owned(), b"hello".to_vec())],
    )?;
    let bytes = arch.encode();
    let decoded = RookPkgArchive::decode(&bytes)?;
    ensure(decoded == arch, "RookPkgArchive lossless roundtrip")?;

    ensure(
        RookPkgArchive::decode(b"short").is_err(),
        "truncated header",
    )?;
    let mut bad_magic = bytes.clone();
    if let Some(b0) = bad_magic.first_mut() {
        *b0 = b'X';
    }
    ensure(RookPkgArchive::decode(&bad_magic).is_err(), "bad magic")?;
    let mut bad_csum = bytes.clone();
    if let Some(last) = bad_csum.last_mut() {
        *last ^= 0xFF;
    }
    ensure(RookPkgArchive::decode(&bad_csum).is_err(), "bad checksum")?;

    // Exercise compile_from_sources syntax error and every checksum-valid ROOKPKG truncation/corruption path!
    ensure(
        RookPkgArchive::compile_from_sources(
            default_enc,
            NamespaceSpec::default(),
            &[("bad.R".to_owned(), "function(".to_owned())],
            OptLevelTag::O0,
            Vec::new(),
            Vec::new(),
        )
        .is_err(),
        "compile_from_sources R syntax error",
    )?;
    let wrap_payload = |pl: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(16_usize.saturating_add(pl.len()));
        out.extend_from_slice(rook_eval::ROOKPKG_MAGIC_V1);
        out.extend_from_slice(&rook_eval::bundle::fnv1a64(pl).to_le_bytes());
        out.extend_from_slice(pl);
        out
    };
    let valid_payload = bytes.get(16..).unwrap_or_default();
    for cut in 0..valid_payload.len() {
        let sub = valid_payload.get(..cut).unwrap_or_default();
        ensure(
            RookPkgArchive::decode(&wrap_payload(sub)).is_err(),
            "truncated payload rejected",
        )?;
    }
    let mut trailing = valid_payload.to_vec();
    trailing.push(0);
    ensure(
        RookPkgArchive::decode(&wrap_payload(&trailing)).is_err(),
        "trailing byte rejected",
    )?;
    ensure(
        RookPkgArchive::decode(&wrap_payload(&[2, 0, 0, 0, 0xFF, 0xFE])).is_err(),
        "invalid UTF-8 rejected",
    )?;
    let push_lp = |buf: &mut Vec<u8>, s: &[u8]| {
        buf.extend_from_slice(&u32::try_from(s.len()).unwrap_or(0).to_le_bytes());
        buf.extend_from_slice(s);
    };
    let valid_aot = arch.code_bundle.encode();
    let mut bad_emb_dcf = Vec::new();
    push_lp(&mut bad_emb_dcf, b"NoColon");
    push_lp(&mut bad_emb_dcf, b"");
    push_lp(&mut bad_emb_dcf, &valid_aot);
    ensure(
        RookPkgArchive::decode(&wrap_payload(&bad_emb_dcf)).is_err(),
        "corrupt embedded DESCRIPTION rejected",
    )?;
    let mut bad_emb_ns = Vec::new();
    push_lp(&mut bad_emb_ns, b"Package: okpkg\nVersion: 1.0\n");
    push_lp(&mut bad_emb_ns, b"unknownDir()");
    push_lp(&mut bad_emb_ns, &valid_aot);
    ensure(
        RookPkgArchive::decode(&wrap_payload(&bad_emb_ns)).is_err(),
        "corrupt embedded NAMESPACE rejected",
    )?;
    let mut bad_emb_aot = Vec::new();
    push_lp(&mut bad_emb_aot, b"Package: okpkg\nVersion: 1.0\n");
    push_lp(&mut bad_emb_aot, b"");
    push_lp(&mut bad_emb_aot, b"BADAOT");
    ensure(
        RookPkgArchive::decode(&wrap_payload(&bad_emb_aot)).is_err(),
        "corrupt embedded AOT bundle rejected",
    )?;

    Ok(())
}

/// Verifies all 11 bundled R 4.6 standard packages, all 8 clean-room `datasets::` fixtures,
/// `search()` / `searchpaths()`, `packageVersion` / `numeric_version`, and `packageDescription`.
#[test]
fn std_packages_clean_room_datasets_and_version_metadata_cover_all_branches() -> RookResult<()> {
    for kind in StdPackageKind::ALL {
        ensure(
            StdPackageKind::from_name(kind.as_str()) == Some(kind),
            "StdPackageKind roundtrip",
        )?;
    }
    ensure(StdPackageKind::from_name("nope").is_none(), "unknown std")?;
    ensure(DatasetKind::from_name("nope").is_none(), "unknown dataset")?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    assert_r_true(
        &mut s,
        r##"
        sr <- search()
        sp <- searchpaths()
        ok_search <- sr[1L] == ".GlobalEnv" && sr[length(sr)] == "package:base" &&
            "package:stats" %in% sr && "package:datasets" %in% sr && "Autoloads" %in% sr &&
            length(sr) == length(sp)

        # Lazy datasets on search() and via datasets::
        ok_ds <- nrow(penguins) == 36L && ncol(penguins) == 8L &&
            levels(penguins$species)[1L] == "Adelie" &&
            nrow(iris) == 150L && ncol(iris) == 5L &&
            nrow(mtcars) == 32L && ncol(mtcars) == 11L &&
            identical(dim(volcano), c(87L, 61L)) &&
            nrow(BOD) == 6L && nrow(pressure) == 19L &&
            nrow(trees) == 31L && nrow(faithful) == 40L &&
            nrow(datasets::penguins) == 36L

        # Hydrate all 11 standard namespaces and run their R/intrinsic exports
        ok_tools <- tools::file_ext(c("a.csv", "noext"))[1L] == "csv" &&
            tools::file_path_sans_ext("archive.tar.gz", compression = FALSE) == "archive.tar" &&
            tools::file_path_sans_ext("archive.tar.gz", compression = TRUE) == "archive" &&
            tools::toTitleCase(c("hello rook world", "", NA_character_))[1L] == "Hello Rook World"
        ok_gr <- grDevices::rgb(1, 0, 0.5) == "#FF0080" &&
            grDevices::rgb(255, 0, 0, 128, maxColorValue = 255) == "#FF000080" &&
            grDevices::gray(0) == "#000000" && grDevices::grey(1) == "#FFFFFF"
        ok_grid <- inherits(grid::unit(1:2, "npc"), "unit") &&
            inherits(grid::gpar(col = "red"), "gpar") &&
            is.null(graphics::plot.new())
        ok_comp <- compiler::cmpfun(function(x) x + 1L)(4L) == 5L &&
            identical(compiler::compile(quote(1L + 2L)), quote(1L + 2L)) &&
            compiler::enableJIT(3L) == 3L
        set.seed(42L, kind = "L'Ecuyer-CMRG")
        s1 <- parallel::nextRNGStream(.Random.seed)
        s2 <- parallel::nextRNGSubStream(s1)
        ok_par <- parallel::detectCores() == 1L &&
            length(parallel::splitIndices(10L, 3L)) == 3L &&
            length(parallel::splitIndices(0L, 2L)) == 0L &&
            length(parallel::splitIndices(5L, 1L)) == 1L &&
            length(s2) == length(s1) && !identical(s1, s2)
        ok_utils <- inherits(utils::sessionInfo(), "sessionInfo") &&
            inherits(utils::object.size(1:10), "object_size") &&
            is.function(methods::setClass) && is.function(stats::rnorm) && is.function(base::sum)

        # packageVersion, numeric_version, packageDescription, data()
        pv <- packageVersion("stats")
        nv_na <- numeric_version(c("4.5.0", "bad", NA_character_), strict = FALSE)
        capture.output(print(pv))
        capture.output(print(nv_na))
        ok_ver <- pv == "4.6.0" && pv > "4.5.9" && pv >= "4.6" && pv != "4.5.0" &&
            !(pv < "4.6.0") && pv <= "4.6.0.0" &&
            as.character(pv) == "4.6.0" && is.na(as.character(nv_na)[2L]) &&
            is.na((nv_na == "4.5.0")[2L]) &&
            pv[[1L]] == "4.6.0" && length(pv < character(0)) == 0L

        pd_all <- packageDescription("stats")
        capture.output(print(pd_all))
        pd_one <- packageDescription("stats", fields = "Version")
        pd_nodrop <- packageDescription("stats", fields = c("Package", "MissingField"), drop = FALSE)
        pd_miss <- suppressWarnings(packageDescription("no.such.pkg"))
        rm_ok <- {
            data("BOD", list = "trees")
            exists("BOD", envir = .GlobalEnv, inherits = FALSE) &&
                exists("trees", envir = .GlobalEnv, inherits = FALSE)
        }
        suppressWarnings(data("nonexistent_ds"))

        TRUE
        "##,
        "setup std packages",
    )?;
    for flag in [
        "ok_search",
        "ok_ds",
        "ok_tools",
        "ok_gr",
        "ok_grid",
        "ok_comp",
        "ok_par",
        "ok_utils",
        "ok_ver",
        "pd_one == '4.6.0'",
        "length(pd_nodrop) == 2L",
        "is.na(pd_miss)",
        "rm_ok",
    ] {
        assert_r_true(&mut s, flag, flag)?;
    }
    Ok(())
}

/// Verifies dual environment isolation, `.onLoad` -> sealed namespace (`E1404`), cycle detection (`E1403`),
/// missing export (`E1402`), missing package (`E1401`), `library()`, `require()`, R 4.5+ `use()`, `attach`/`detach`,
/// `system.file`, `.rookpkg` loading, and GC persistence!
#[test]
fn dual_env_isolation_lifecycle_hooks_sealing_use_and_errors_cover_all_branches() -> RookResult<()>
{
    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/vlib", true, 0o755);

    // 1. Upstream package `mathcore` with exported + internal function, S3 method, CSV/R/RDS data, and inst file
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/DESCRIPTION",
        "Package: mathcore\nVersion: 1.2.0\nTitle: Math Core\nDescription: Core.\nLicense: MIT\nCollate: 'a_base.R' 'b_s3.R'\nLazyData: true\n",
    )?;
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/NAMESPACE",
        "export(scale_vec, make_box)\nS3method(format, mc_box)\n",
    )?;
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/R/a_base.R",
        r#"
        .boot_count <- 0L
        .internal_secret <- function(x) x * 10L
        scale_vec <- function(x) c(.internal_secret(x), .boot_count)
        make_box <- function(v) structure(list(v = v), class = "mc_box")
        .onLoad <- function(libname, pkgname) {
            .boot_count <<- .boot_count + 7L
        }
        "#,
    )?;
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/R/b_s3.R",
        r#"
        format.mc_box <- function(x, ...) paste0("<box:", x$v, ">")
        "#,
    )?;
    write_vfs_text(&mut s, "/vlib/mathcore/data/tab_csv.csv", "a,b\n1,2\n3,4\n")?;
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/data/tab_r.R",
        "tab_r <- data.frame(k = c(10L, 20L))",
    )?;
    write_vfs_text(&mut s, "/vlib/mathcore/data/anon_r.R", "c(42L, 43L)")?;
    let rds_raw = s
        .eval_source(FileId::MIN, "serialize(c(99L, 100L), NULL)")?
        .value;
    if let RVal::Atomic(vb) = rds_raw
        && let rook_eval::value::AtomicStorage::Raw(bytes) = &vb.storage
    {
        write_vfs_bytes(&mut s, "/vlib/mathcore/data/vec_rds.rds", bytes)?;
    }
    write_vfs_text(
        &mut s,
        "/vlib/mathcore/inst/extdata/readme.txt",
        "clean-room",
    )?;

    // 2. Downstream package `analytics` importing `mathcore` + testing post-seal `<<-` inside FastPlan closure!
    write_vfs_text(
        &mut s,
        "/vlib/analytics/DESCRIPTION",
        "Package: analytics\nVersion: 2.0.0\nTitle: Analytics\nDescription: Downstream.\nLicense: MIT\nDepends: R (>= 4.4.0), mathcore (>= 1.0.0)\nImports: stats\n",
    )?;
    write_vfs_text(
        &mut s,
        "/vlib/analytics/NAMESPACE",
        "import(stats, except = c(\"sd\"))\nimportFrom(mathcore, mc_scale = scale_vec, make_box)\nexportPattern(\"^run_\")\nexport(mutate_sealed_state, conflict_fn)\n",
    )?;
    write_vfs_text(
        &mut s,
        "/vlib/analytics/R/main.R",
        r#"
        pkg_counter <- 1L
        hook_log <- character(0)
        run_pipeline <- function(v) {
            mc_scale(v)
        }
        run_box_fmt <- function(v) {
            format(make_box(v))
        }
        mutate_sealed_state <- function() {
            pkg_counter <<- pkg_counter + 1L
        }
        conflict_fn <- function() "from_analytics"
        .onAttach <- function(libname, pkgname) {
            assign("last_attached_pkg", pkgname, envir = .GlobalEnv)
        }
        .onDetach <- function(libpath) {
            assign("last_detached_path", libpath, envir = .GlobalEnv)
        }
        .onUnload <- function(libpath) {
            assign("last_unloaded_path", libpath, envir = .GlobalEnv)
        }
        "#,
    )?;

    // 3. Cycle packages `cyca` <-> `cycb`
    write_vfs_text(
        &mut s,
        "/vlib/cyca/DESCRIPTION",
        "Package: cyca\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(&mut s, "/vlib/cyca/NAMESPACE", "import(cycb)\n")?;
    write_vfs_text(
        &mut s,
        "/vlib/cycb/DESCRIPTION",
        "Package: cycb\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(&mut s, "/vlib/cycb/NAMESPACE", "import(cyca)\n")?;

    // 4. Precompiled `.rookpkg` archive installed directly in `/vlib/fastarchive.rookpkg`
    let fast_arch = RookPkgArchive::compile_from_sources(
        PackageManifest::parse_description_dcf("Package: fastarchive\nVersion: 3.1.0\n")?,
        NamespaceSpec::parse_namespace_source("export(fast_sq)")?,
        &[("sq.R".to_owned(), "fast_sq <- function(z) z * z".to_owned())],
        OptLevelTag::O3,
        Vec::new(),
        vec![("inst/meta.txt".to_owned(), b"embedded".to_vec())],
    )?;
    write_vfs_bytes(&mut s, "/vlib/fastarchive.rookpkg", &fast_arch.encode())?;

    assert_r_true(
        &mut s,
        r#"
        .libPaths("/vlib")
        has_vlib <- "/vlib" %in% .libPaths() && "/rook/library" %in% .libPaths()

        # Shadow `c` in .GlobalEnv to prove lexical namespace graph resolves BaseNamespaceEnv `base::c`!
        c <- function(...) "HIJACKED_GLOBAL_C"
        res_pipe <- analytics::run_pipeline(5L)
        res_s3 <- analytics::run_box_fmt(99L)
        rm("c")

        # Verify `::` vs `:::`, LazyData exports, and precompiled `.rookpkg` loading
        sec_internal <- mathcore:::.internal_secret(3L)
        ds_ok <- nrow(mathcore::tab_csv) == 2L && nrow(mathcore::tab_r) == 2L &&
            identical(mathcore::vec_rds, c(99L, 100L)) &&
            identical(mathcore:::anon_r, c(42L, 43L))
        fast_ok <- fastarchive::fast_sq(12L) == 144L &&
            nzchar(system.file("meta.txt", package = "fastarchive", mustWork = TRUE)) &&
            nzchar(system.file("extdata", "readme.txt", package = "mathcore", mustWork = TRUE)) &&
            nzchar(system.file(package = "mathcore")) &&
            system.file("nope.txt", package = "mathcore") == ""

        # Verify R 4.5-4.6 `use()` partial import & augmentation!
        conflict_fn <- function() "from_global"
        use("analytics", "run_pipeline")
        att_env <- as.environment("package:analytics")
        only_one <- identical(ls("package:analytics"), "run_pipeline") &&
            run_pipeline(4L)[1L] == 40L &&
            .GlobalEnv$last_attached_pkg == "analytics"
        use("analytics", c("run_pipeline", "run_box_fmt"))
        augmented <- length(ls(att_env)) == 2L && run_box_fmt(7L) == "<box:7>"
        use("analytics")
        full_augmented <- "conflict_fn" %in% ls("package:analytics")

        # Namespace introspection builtins
        ns_a <- asNamespace("analytics")
        ns_b <- asNamespace("base")
        intro_ok <- isNamespace(ns_a) && isNamespace(ns_b) && !isNamespace(.GlobalEnv) &&
            !isNamespace(123L) && isNamespaceLoaded("analytics") &&
            identical(asNamespace(ns_a), ns_a) && identical(getNamespace(ns_b), ns_b) &&
            getNamespaceName(ns_a) == "analytics" &&
            unname(getNamespaceVersion(ns_a)) == "2.0.0" &&
            "run_pipeline" %in% getNamespaceExports(ns_a) &&
            "base" %in% names(getNamespaceImports(ns_a)) &&
            getExportedValue("fastarchive", "fast_sq")(6L) == 36L &&
            getExportedValue("base", "sum")(1:4) == 10L &&
            requireNamespace("fastarchive", quietly = TRUE) &&
            !requireNamespace("missing.pkg", quietly = FALSE) &&
            nzchar(find.package("analytics")) &&
            nzchar(path.package("analytics")) &&
            length(path.package()) >= 2L

        # Detach & unload lifecycle hooks
        detach(package:analytics)
        detached_ok <- !("package:analytics" %in% search()) &&
            grepl("analytics", .GlobalEnv$last_detached_path)
        library(analytics)
        reattached_ok <- "package:analytics" %in% search() &&
            "package:mathcore" %in% search() &&
            length(library()) >= 6L &&
            require(analytics, quietly = TRUE) &&
            !suppressWarnings(require(no_such_pkg_xyz, quietly = FALSE))

        # attach() / detach() for lists, environments, and .RData + environment helpers
        e_att <- new.env(parent = emptyenv())
        e_att$ev_val <- 777L
        attach(list(lst_val = 555L), name = "my_list_att")
        attach(e_att, name = "my_env_att")
        rdata_tmp <- tempfile(fileext = ".RData")
        rd_saved <- 333L
        save(rd_saved, file = rdata_tmp)
        rm("rd_saved")
        attach(rdata_tmp, name = "my_rdata_att")
        att_vals_ok <- lst_val == 555L && ev_val == 777L && rd_saved == 333L
        detach("my_rdata_att")
        detach("my_env_att")
        detach(2L)

        # assign, environmentName, parent.env, parent.env<-, list2env, as.list.environment
        e1 <- list2env(list(x = 10L, y = 20L), parent = emptyenv())
        e2 <- new.env(parent = e1)
        parent.env(e2) <- globalenv()
        assign("z_pos", 88L, pos = 1L)
        assign("z_inh", 99L, envir = e2, inherits = TRUE)
        env_helpers_ok <- environmentName(globalenv()) == "R_GlobalEnv" &&
            environmentName(ns_a) == "analytics" &&
            environmentName(123L) == "" &&
            identical(parent.env(e2), globalenv()) &&
            length(as.list.environment(e1)) == 2L &&
            z_pos == 88L && z_inh == 99L

        has_vlib && identical(res_pipe, c(50L, 7L)) && res_s3 == "<box:99>" &&
            sec_internal == 30L && ds_ok && fast_ok && only_one && augmented &&
            full_augmented && intro_ok && detached_ok && reattached_ok &&
            att_vals_ok && env_helpers_ok
        "#,
        "dual env graph, lifecycle, use(), attach/detach, and helpers",
    )?;

    // Force mark-sweep GC and verify loaded namespaces & search path survive intact!
    s.vm.collect_garbage(&[]);
    assert_r_true(
        &mut s,
        "analytics::run_pipeline(2L)[1L] == 20L",
        "post-GC namespace survival",
    )?;

    // Verify DiagnosticCode E1401, E1402, E1403, and E1404 error invariants!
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

    // Dependent unload protection, then clean unload order (`analytics` -> `mathcore`)
    ensure(
        s.eval_source(FileId::MIN, "unloadNamespace('mathcore')")
            .is_err(),
        "cannot unload imported dependency while dependent is loaded",
    )?;
    assert_r_true(
        &mut s,
        r#"
        detach("package:analytics", unload = TRUE)
        unloadNamespace("mathcore")
        !isNamespaceLoaded("analytics") && !isNamespaceLoaded("mathcore") &&
            grepl("analytics", .GlobalEnv$last_unloaded_path)
        "#,
        "clean detach(unload=TRUE) and unloadNamespace",
    )?;

    Ok(())
}

/// Exhausts remaining validation, edge, and error branches across `namespace.rs`.
#[test]
fn exhaust_namespace_error_and_lifecycle_branches() -> RookResult<()> {
    let mut lc = NamespaceLifecycle::Loading(rook_core::NamespaceUnit::new_unsealed(
        NamespaceId::MIN,
        rook_core::PackageId::MIN,
        ExportTableId::MIN,
    ));
    ensure(
        !lc.is_sealed()
            && lc.namespace_id() == NamespaceId::MIN
            && lc.package_id() == rook_core::PackageId::MIN
            && lc.exports_id() == ExportTableId::MIN,
        "Loading accessors",
    )?;
    lc.seal_in_place();
    lc.seal_in_place();
    ensure(
        lc.is_sealed()
            && lc.namespace_id() == NamespaceId::MIN
            && lc.package_id() == rook_core::PackageId::MIN
            && lc.exports_id() == ExportTableId::MIN,
        "Sealed accessors",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/badlib", true, 0o755);
    write_vfs_text(
        &mut s,
        "/badlib/mismatch/DESCRIPTION",
        "Package: othername\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(
        &mut s,
        "/badlib/badexp/DESCRIPTION",
        "Package: badexp\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(&mut s, "/badlib/badexp/NAMESPACE", "export(missing_fn)\n")?;
    write_vfs_text(&mut s, "/badlib/badexp/R/a.R", "ok_fn <- function() 1L\n")?;

    write_vfs_text(
        &mut s,
        "/badlib/rfuture/DESCRIPTION",
        "Package: rfuture\nVersion: 1.0.0\nDepends: R (>= 9.9.0)\n",
    )?;
    write_vfs_text(
        &mut s,
        "/badlib/depver/DESCRIPTION",
        "Package: depver\nVersion: 1.0.0\nImports: stats (>= 9.9.0)\n",
    )?;
    write_vfs_text(
        &mut s,
        "/badlib/bads3/DESCRIPTION",
        "Package: bads3\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(&mut s, "/badlib/bads3/NAMESPACE", "S3method(print, foo)\n")?;

    let _ = s.eval_source(FileId::MIN, ".libPaths('/badlib')")?;
    for err_snippet in [
        "loadNamespace('mismatch')",
        "loadNamespace('badexp')",
        "loadNamespace('rfuture')",
        "loadNamespace('depver')",
        "loadNamespace('bads3')",
        "unloadNamespace('base')",
        "unloadNamespace(globalenv())",
        "asNamespace('base', base.OK = FALSE)",
        "asNamespace(baseenv(), base.OK = FALSE)",
        "asNamespace(globalenv())",
        "require()",
        "use()",
        "use(123L)",
        "use(c('a', 'b'))",
        "attach(123L)",
        "detach('.GlobalEnv')",
        "detach('package:base')",
        "detach('no_such_attached')",
        "detach(1L)",
        "detach(999L)",
        "path.package('not_loaded_pkg')",
        "find.package('not_installed_pkg')",
        "system.file('missing.txt', package = 'stats', mustWork = TRUE)",
        "system.file('x.txt', package = 'no_such_pkg', mustWork = TRUE)",
        "numeric_version('bad.ver', strict = TRUE)",
        "numeric_version(NA_character_, strict = TRUE)",
        "packageVersion('stats')[[99L]]",
        "[[.numeric_version(123L, 1L)",
        "packageVersion('stats') + packageVersion('utils')",
        "parent.env(123L)",
        "parent.env(emptyenv())",
        "parent.env(123L) <- globalenv()",
        "parent.env(globalenv()) <- 123L",
        "parent.env(baseenv()) <- globalenv()",
        "e_cyc <- new.env(); parent.env(e_cyc) <- e_cyc",
        "list2env(123L)",
        "as.list.environment(123L)",
        ".rook_load_dataset('no_such_ds')",
        "set.seed(1L); .rook_cmrg_step(.Random.seed, FALSE)",
    ] {
        ensure(
            s.eval_source(FileId::MIN, err_snippet).is_err(),
            &format!("expected error for: {err_snippet}"),
        )?;
    }

    assert_r_true(
        &mut s,
        r#"
        unloadNamespace("not_even_loaded")
        library("base", character.only = TRUE)
        attachNamespace("tools", include.only = "file_ext")
        ok1 <- "package:tools" %in% search() && file_ext("a.R") == "R"
        detach("package:tools")
        attachNamespace("tools", exclude = "toTitleCase")
        ok2 <- !("toTitleCase" %in% ls("package:tools"))
        detach("package:tools")
        ok3 <- length(find.package("no_such_pkg", quiet = TRUE)) == 0L &&
            length(path.package("no_such_pkg", quiet = TRUE)) == 0L &&
            nzchar(system.file("DESCRIPTION", package = "stats", mustWork = TRUE)) &&
            data("penguins", package = "datasets") == "penguins"
        ok1 && ok2 && ok3
        "#,
        "remaining quiet/exclude/attachNamespace branches",
    )?;

    // Additional deep coverage across vm.rs, fast_plan.rs, oop.rs, sys_rds_builtins.rs, std_packages.rs,
    // builtins_ext.rs, and namespace.rs edge cases!
    for kind in StdPackageKind::ALL {
        let _ = kind.intrinsic_exports();
        let _ = kind.bundled_r_source();
        let _ = kind.bundled_extra_exports();
        let _ = kind.manifest();
    }

    let mut s2 = RSession::with_in_memory_io(Vec::new());
    // Unhydrated std package paths (`ls`, `loadedNamespaces`, `path.package`, `detach`, `as.environment`, RDS `BaseNamespaceEnv`, S3 `effective_s3_search_env`)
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

    let _ = s2.vm.io_host.vfs.create_dir("/covlib", true, 0o755);
    // Package `fppkg` without explicit NAMESPACE, with subdirs/non-R files in R/ & data/, nested FastPlan StoreUpvalue, and base/S3 shadowing!
    write_vfs_text(
        &mut s2,
        "/covlib/fppkg/DESCRIPTION",
        "Package: fppkg\nVersion: 1.0.0\nDepends: mathdep\n",
    )?;
    let _ = s2
        .vm
        .io_host
        .vfs
        .create_dir("/covlib/fppkg/R/subdir", true, 0o755);
    write_vfs_text(&mut s2, "/covlib/fppkg/R/notes.txt", "ignore")?;
    write_vfs_text(
        &mut s2,
        "/covlib/fppkg/R/code.R",
        r"
        fp_secret <- 10L
        fp_vec <- c(1L, 2L)
        fp_add <- function(x) x + 5L
        make_nested_setter <- function() {
            function(v) { fp_secret <<- v }
        }
        sqrt <- function(x) x
        print.fp_cls <- function(x, ...) x
        ",
    )?;
    let _ = s2
        .vm
        .io_host
        .vfs
        .create_dir("/covlib/fppkg/data/subdir", true, 0o755);
    write_vfs_text(&mut s2, "/covlib/fppkg/data/readme.txt", "ignore")?;
    write_vfs_text(&mut s2, "/covlib/fppkg/data/low_r.r", "low_r <- 77L\n")?;

    // Dependency `mathdep` + failing `.onLoad` package `failonload` + installed `R/<pkg>.rookpkg` layout `instlay`
    write_vfs_text(
        &mut s2,
        "/covlib/mathdep/DESCRIPTION",
        "Package: mathdep\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/mathdep/R/m.R",
        "mdep_fn <- function() 1L\n",
    )?;

    write_vfs_text(
        &mut s2,
        "/covlib/failonload/DESCRIPTION",
        "Package: failonload\nVersion: 1.0.0\n",
    )?;
    write_vfs_text(
        &mut s2,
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
    write_vfs_bytes(
        &mut s2,
        "/covlib/instlay/R/instlay.rookpkg",
        &inst_arch.encode(),
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/instlay/DESCRIPTION",
        "Package: instlay\nVersion: 1.0.0\n",
    )?;
    // `.rookpkg` without DESCRIPTION (`rkonly/R/rkonly.rookpkg` + `directrk.rookpkg`) and corrupt `.rookpkg`
    write_vfs_bytes(
        &mut s2,
        "/covlib/rkonly/R/rkonly.rookpkg",
        &inst_arch.encode(),
    )?;
    write_vfs_bytes(&mut s2, "/covlib/directrk.rookpkg", &inst_arch.encode())?;
    write_vfs_bytes(&mut s2, "/covlib/corruptrk.rookpkg", b"BAD_ROOKPKG")?;

    // Packages exercising discovery, dependency, dataset, regex, and hook failure paths!
    write_vfs_text(&mut s2, "/covlib/baddcfpkg/DESCRIPTION", "NoColonDcf\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/badnspkg/DESCRIPTION",
        "Package: badnspkg\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/badnspkg/NAMESPACE", "unknownDir()\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/misscol/DESCRIPTION",
        "Package: misscol\nVersion: 1.0\nCollate: 'nope.R'\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/badrsrc/DESCRIPTION",
        "Package: badrsrc\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/badrsrc/R/a.R", "function(\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/topfail/DESCRIPTION",
        "Package: topfail\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/topfail/R/a.R", "stop('top_boom')\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/baddsrds/DESCRIPTION",
        "Package: baddsrds\nVersion: 1.0\n",
    )?;
    write_vfs_bytes(&mut s2, "/covlib/baddsrds/data/x.rds", b"NOT_RDS")?;
    write_vfs_text(
        &mut s2,
        "/covlib/baddssyn/DESCRIPTION",
        "Package: baddssyn\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/baddssyn/data/x.R", "function(\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/baddsrt/DESCRIPTION",
        "Package: baddsrt\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/baddsrt/data/x.R", "stop('ds_rt_boom')\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/missdep/DESCRIPTION",
        "Package: missdep\nVersion: 1.0\nDepends: no_dep_xyz\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/missimpf/DESCRIPTION",
        "Package: missimpf\nVersion: 1.0\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/missimpf/NAMESPACE",
        "importFrom(no_impf_xyz, x)\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/badimpfsym/DESCRIPTION",
        "Package: badimpfsym\nVersion: 1.0\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/badimpfsym/NAMESPACE",
        "importFrom(stats, no_such_stats_sym)\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/boomexp/DESCRIPTION",
        "Package: boomexp\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/boomexp/NAMESPACE", "export(boom_val)\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/boomexp/R/a.R",
        "delayedAssign('boom_val', stop('boom_force'))\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/useboom/DESCRIPTION",
        "Package: useboom\nVersion: 1.0\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/useboom/NAMESPACE", "import(boomexp)\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/badpat/DESCRIPTION",
        "Package: badpat\nVersion: 1.0\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/badpat/NAMESPACE",
        "exportPattern('[unclosed')\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/imponly/DESCRIPTION",
        "Package: imponly\nVersion: 1.0\nImports: mathdep\n",
    )?;
    write_vfs_text(&mut s2, "/covlib/imponly/NAMESPACE", "export(io_fn)\n")?;
    write_vfs_text(
        &mut s2,
        "/covlib/imponly/R/a.R",
        "io_fn <- function() 1L\n.onLoad <- 42L\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/hookerr/DESCRIPTION",
        "Package: hookerr\nVersion: 1.0\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/hookerr/R/h.R",
        r"
        hk_fn <- function() 1L
        .onAttach <- function(lib, pkg) { if (isTRUE(.GlobalEnv$fail_att)) stop('att_boom') }
        .onDetach <- function(path) { if (isTRUE(.GlobalEnv$fail_det)) stop('det_boom') }
        .onUnload <- function(path) { if (isTRUE(.GlobalEnv$fail_unl)) stop('unl_boom') }
        ",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/dephookerr/DESCRIPTION",
        "Package: dephookerr\nVersion: 1.0\nDepends: hookerr\n",
    )?;
    write_vfs_text(
        &mut s2,
        "/covlib/dephookerr/R/d.R",
        "dh_fn <- function() 1L\n",
    )?;

    assert_r_true(
        &mut s2,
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

        # Attach `mathdep` first, then `fppkg` (hitting `already_attached == true`, `bump_base`, `bump_s3`, and `fast_plan` attached upvalue!)
        library(mathdep)
        library(fppkg, NULL)
        library(fppkg)
        use("fppkg", c("fp_add", "fp_secret"))
        call_att <- (function() { h <- function(z) fp_secret + z; h(3L) })() == 13L &&
            (function(z) fp_add(z))(3L) == 8L
        detach(paste0("package:", "fppkg"))
        library(fppkg, logical.return = TRUE, quietly = TRUE, warn.conflicts = FALSE, attach.required = FALSE)
        miss_lib_lgl <- !library("no_pkg_xyz", character.only = TRUE, logical.return = TRUE, quietly = TRUE)

        # numeric_version / packageDescription / environment / data / assign / attach / detach / stopifnot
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
            all(numeric_version(c("4.6.0", "4.6.0")) >= pv) &&
            length(character(0) < pv) == 0L &&
            `Ops.numeric_version`(pv, pv) &&
            `as.character.numeric_version`(list("4.6.0")) == "4.6.0" &&
            !(pv < pv) && (pv <= pv) && !(pv > pv) && !(pv != pv) &&
            isNamespaceLoaded("base") &&
            !requireNamespace("missing_quiet_pkg", quietly = TRUE) &&
            nzchar(find.package("rkonly")) && nzchar(find.package("directrk")) &&
            packageVersion("directrk", lib.loc = "/covlib") == "1.0.0" &&
            packageVersion("fppkg", lib.loc = "/covlib") == "1.0.0" &&
            system.file("missing.txt", package = "topfail") == "" &&
            getNamespaceName(baseenv()) == "base" &&
            getNamespaceName(asNamespace("base")) == "base" &&
            unname(getNamespaceVersion(asNamespace("stats"))) == "4.6.0" &&
            length(getNamespaceImports("base")) == 0L

        e_nm <- new.env(parent = emptyenv())
        e_nm$.hid <- 1L
        e_dest <- new.env(parent = emptyenv())
        list2env(list(1L, 2L), envir = e_dest)
        l_na <- list(1L, 2L)
        names(l_na) <- c(NA_character_, "")
        list2env(l_na, envir = e_dest)
        list2env(list(1L, k = 5L, 2L), envir = e_dest)
        list2env(list(1L, m = 6L), parent = emptyenv())
        env_ok <- environmentName(e_nm) == "" &&
            length(as.list.environment(new.env(parent = emptyenv()), all.names = TRUE)) == 0L &&
            length(as.list.environment(e_nm, all.names = TRUE)) == 1L &&
            e_dest$k == 5L

        attach(list(1L, 2L))
        detach()
        attach(l_na)
        detach()
        attach(list(1L, att_mut = 10L))
        assign("att_mut", 25L, envir = .GlobalEnv, inherits = TRUE)
        att_updated <- get("att_mut", pos = 2L) == 25L
        detach()
        library(paste0("math", "dep"), character.only = TRUE)

        assign("a_def", 1L)
        assign("a_neg", 2L, pos = -1L)
        assign("a_chr", 3L, pos = ".GlobalEnv")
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
    )?;

    // Sealed mutation & error branches across vm.rs, fast_plan.rs, builtins_ext.rs, and namespace.rs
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

    for bad_call in [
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
        // Invalid argument types across all namespace builtins (`?` region coverage!)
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
        // Warning & message escalation paths (`options(warn = 2)` / `withCallingHandlers`)
        "withCallingHandlers(requireNamespace('no_pkg_xyz', quietly = FALSE), message = function(m) stop('m_stop'))",
        "fp_add <- 1L; detach('package:fppkg'); withCallingHandlers(library(fppkg), message = function(m) stop('mask_stop'))",
        "withCallingHandlers(require('no_pkg_xyz', character.only = TRUE), warning = function(w) stop('w_stop'))",
        "withCallingHandlers(packageDescription('no_pkg_xyz'), warning = function(w) stop('w_stop'))",
        "withCallingHandlers(data('no_ds_xyz'), warning = function(w) stop('w_stop'))",
        "withCallingHandlers(.rook_cmrg_step('not_int', FALSE), warning = function(w) stop('w_stop'))",
    ] {
        ensure(
            s2.eval_source(FileId::MIN, bad_call).is_err(),
            &format!("expected error on: {bad_call}"),
        )?;
    }

    Ok(())
}
