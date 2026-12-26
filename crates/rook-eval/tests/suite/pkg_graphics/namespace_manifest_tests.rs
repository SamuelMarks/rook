// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100%-branch-coverage tests for `DESCRIPTION` DCF, `PackageVersion`,
//! `NAMESPACE`, `.rookpkg` archives, bundled R 4.6 standard packages, `datasets::`, and `/badlib` validation.

use super::{assert_r_true, assert_session_errs, write_vfs_text};
use rook_core::{ExportTableId, FileId, NamespaceId, NamespaceUnit, PackageId};
use rook_error::{RookResult, ensure};
use rook_eval::namespace::NamespaceLifecycle;
use rook_eval::pkg_manifest::os_family_for_target;
use rook_eval::{
    DatasetKind, DepVersionOp, NamespaceSpec, OptLevelTag, PackageDepSpec, PackageManifest,
    PackageVersion, ROOKPKG_MAGIC_V1, RSession, RookPkgArchive, StdPackageKind, bundle,
    is_valid_r_package_name, parse_collate_tokens, parse_dcf_key_values,
};

/// Verifies `PackageVersion`, `DepVersionOp`, `PackageDepSpec`, and `is_valid_r_package_name` parsers.
///
/// # Returns
/// `Ok(())` when all version, comparator, dependency-list, and package-name checks pass.
///
/// # Errors
/// Propagates parsing or assertion errors.
fn verify_version_dep_and_pkg_name_parsers() -> RookResult<()> {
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
    )
}

/// Verifies DCF key-value, `Collate` token, and `PackageManifest` `DESCRIPTION` parsers.
///
/// # Returns
/// Parsed `(demo_manifest, default_enc_manifest)` pair for subsequent `.rookpkg` archive tests.
///
/// # Errors
/// Propagates parsing or assertion errors.
fn verify_dcf_collate_and_manifest_parsers() -> RookResult<(PackageManifest, PackageManifest)> {
    ensure(
        parse_dcf_key_values("  orphan continuation").is_err()
            && parse_dcf_key_values("NoColonLine").is_err()
            && parse_dcf_key_values(": EmptyKey").is_err(),
        "DCF syntax errors",
    )?;
    let tab_dcf = parse_dcf_key_values("EmptyFirst:\r\n\tfirst_line\r\n\r\n  second_line\r\n")?;
    ensure(
        tab_dcf.get("EmptyFirst").map(String::as_str) == Some("first_line second_line"),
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
    for bad_dcf in [
        "NoColonDcf",
        "Version: 1.0.0",
        "Package: okpkg",
        "Package: okpkg\nVersion: bad",
        "Package: okpkg\nVersion: 1.0\nDepends: p (bad)",
        "Package: okpkg\nVersion: 1.0\nImports: p (bad)",
        "Package: okpkg\nVersion: 1.0\nSuggests: p (bad)",
        "Package: okpkg\nVersion: 1.0\nLinkingTo: p (bad)",
        "Package: okpkg\nVersion: 1.0\nEncoding: EBCDIC",
    ] {
        ensure(
            PackageManifest::parse_description_dcf(bad_dcf).is_err(),
            "PackageManifest invalid DCF rejected",
        )?;
    }
    let default_enc =
        PackageManifest::parse_description_dcf("Package: okpkg\nVersion: 1.0\nEncoding:   \n")?;
    ensure(!default_enc.lazy_data, "default lazy_data false")?;
    Ok((manifest, default_enc))
}

/// Verifies `NamespaceSpec` conditional directive lowering across OS targets and invalid `NAMESPACE` rejections.
///
/// # Returns
/// `Ok(())` when all `NamespaceSpec` positive and negative checks pass.
///
/// # Errors
/// Propagates parsing or assertion errors.
fn verify_namespace_spec_directives() -> RookResult<()> {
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
        if (TRUE) { export(always_on) }
        if (1L + 1L) { export(non_eq_call_on) }
        if (FALSE) { export(never_no_else) }
        if (FALSE) { export(never_on) } else { export(else_on) }
        if (.Platform$OS.type == "unix") { export(unix_only) } else { export(win_only) }
        if (.Platform$OS.type == 123L) { export(non_str_eq_on) }
        if (1L) { export(num_cond_on) }
        if (NULL) { export(null_cond_on) }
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
    Ok(())
}

/// Verifies `RookPkgArchive` roundtrip encoding, header magic/checksum checks, and syntax errors.
///
/// # Arguments
/// * `manifest` - Full demo [`PackageManifest`].
/// * `default_enc` - Minimal default-encoding [`PackageManifest`].
///
/// # Returns
/// Compiled `(arch, encoded_bytes)` pair for payload-corruption checks.
///
/// # Errors
/// Propagates archive encoding, decoding, or assertion errors.
fn verify_rookpkg_roundtrip_and_header(
    manifest: PackageManifest,
    default_enc: PackageManifest,
) -> RookResult<(RookPkgArchive, Vec<u8>)> {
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
    Ok((arch, bytes))
}

/// Verifies `RookPkgArchive::decode` rejection on truncated payloads, trailing bytes, and corrupt sections.
///
/// # Arguments
/// * `arch` - Valid [`RookPkgArchive`] supplying a reference AOT bundle.
/// * `bytes` - Encoded bytes of `arch`.
///
/// # Returns
/// `Ok(())` when every corrupted payload fails to decode.
///
/// # Errors
/// Propagates assertion errors.
fn verify_rookpkg_payload_corruption(arch: &RookPkgArchive, bytes: &[u8]) -> RookResult<()> {
    let wrap_payload = |pl: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(16_usize.saturating_add(pl.len()));
        out.extend_from_slice(ROOKPKG_MAGIC_V1);
        out.extend_from_slice(&bundle::fnv1a64(pl).to_le_bytes());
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
    )
}

/// Verifies `DESCRIPTION` DCF, `PackageVersion`, `DepVersionOp`, `NAMESPACE`, and `.rookpkg` codecs.
///
/// # Returns
/// `Ok(())` when all manifest, namespace-directive, and archive codec assertions pass.
///
/// # Errors
/// Propagates parsing, codec, or assertion errors.
#[test]
fn pkg_manifest_namespace_and_rookpkg_codecs_cover_all_branches() -> RookResult<()> {
    verify_version_dep_and_pkg_name_parsers()?;
    let (manifest, default_enc) = verify_dcf_collate_and_manifest_parsers()?;
    verify_namespace_spec_directives()?;
    let (arch, bytes) = verify_rookpkg_roundtrip_and_header(manifest, default_enc)?;
    verify_rookpkg_payload_corruption(&arch, &bytes)
}

/// Verifies `StdPackageKind` and `DatasetKind` lookup tables and bundled metadata accessors.
///
/// # Returns
/// `Ok(())` when all standard package and dataset kind roundtrips succeed.
///
/// # Errors
/// Propagates assertion errors.
fn verify_std_package_and_dataset_kinds() -> RookResult<()> {
    for kind in StdPackageKind::ALL {
        ensure(
            StdPackageKind::from_name(kind.as_str()) == Some(kind),
            "StdPackageKind roundtrip",
        )?;
        let _ = kind.intrinsic_exports();
        let _ = kind.bundled_r_source();
        let _ = kind.bundled_extra_exports();
        let _ = kind.manifest();
    }
    ensure(StdPackageKind::from_name("nope").is_none(), "unknown std")?;
    ensure(DatasetKind::from_name("nope").is_none(), "unknown dataset")
}

/// Verifies all 11 bundled R 4.6 standard packages, all 8 clean-room `datasets::` fixtures,
/// `search()` / `searchpaths()`, `packageVersion` / `numeric_version`, and `packageDescription`.
///
/// # Returns
/// `Ok(())` when all standard package, dataset, and version metadata assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn std_packages_clean_room_datasets_and_version_metadata_cover_all_branches() -> RookResult<()> {
    verify_std_package_and_dataset_kinds()?;
    let mut s = RSession::with_in_memory_io(Vec::new());
    assert_r_true(
        &mut s,
        r##"
        sr <- search(); sp <- searchpaths()
        ok_search <- sr[1L] == ".GlobalEnv" && sr[length(sr)] == "package:base" &&
            "package:stats" %in% sr && "package:datasets" %in% sr && "Autoloads" %in% sr && length(sr) == length(sp)
        ok_ds <- nrow(penguins) == 36L && ncol(penguins) == 8L && levels(penguins$species)[1L] == "Adelie" &&
            nrow(iris) == 150L && ncol(iris) == 5L && nrow(mtcars) == 32L && ncol(mtcars) == 11L &&
            identical(dim(volcano), c(87L, 61L)) && nrow(BOD) == 6L && nrow(pressure) == 19L &&
            nrow(trees) == 31L && nrow(faithful) == 40L && nrow(datasets::penguins) == 36L
        ok_tools <- tools::file_ext(c("a.csv", "noext"))[1L] == "csv" &&
            tools::file_path_sans_ext("archive.tar.gz", compression = FALSE) == "archive.tar" &&
            tools::file_path_sans_ext("archive.tar.gz", compression = TRUE) == "archive" &&
            tools::toTitleCase(c("hello rook world", "", NA_character_))[1L] == "Hello Rook World"
        ok_gr <- grDevices::rgb(1, 0, 0.5) == "#FF0080" &&
            grDevices::rgb(255, 0, 0, 128, maxColorValue = 255) == "#FF000080" &&
            grDevices::gray(0) == "#000000" && grDevices::grey(1) == "#FFFFFF"
        ok_grid <- inherits(grid::unit(1:2, "npc"), "unit") &&
            inherits(grid::gpar(col = "red"), "gpar") && is.null(graphics::plot.new())
        ok_comp <- compiler::cmpfun(function(x) x + 1L)(4L) == 5L &&
            identical(compiler::compile(quote(1L + 2L)), quote(1L + 2L)) && compiler::enableJIT(3L) == 3L
        set.seed(42L, kind = "L'Ecuyer-CMRG")
        s1 <- parallel::nextRNGStream(.Random.seed); s2 <- parallel::nextRNGSubStream(s1)
        ok_par <- parallel::detectCores() == 1L && length(parallel::splitIndices(10L, 3L)) == 3L &&
            length(parallel::splitIndices(0L, 2L)) == 0L && length(parallel::splitIndices(5L, 1L)) == 1L &&
            length(s2) == length(s1) && !identical(s1, s2)
        ok_utils <- inherits(utils::sessionInfo(), "sessionInfo") &&
            inherits(utils::object.size(1:10), "object_size") &&
            is.function(methods::setClass) && is.function(stats::rnorm) && is.function(base::sum)
        pv <- packageVersion("stats")
        nv_na <- numeric_version(c("4.5.0", "bad", NA_character_), strict = FALSE)
        capture.output(print(pv)); capture.output(print(nv_na))
        ok_ver <- pv == "4.6.0" && pv > "4.5.9" && pv >= "4.6" && pv != "4.5.0" &&
            !(pv < "4.6.0") && pv <= "4.6.0.0" && as.character(pv) == "4.6.0" &&
            is.na(as.character(nv_na)[2L]) && is.na((nv_na == "4.5.0")[2L]) &&
            pv[[1L]] == "4.6.0" && length(pv < character(0)) == 0L
        pd_all <- packageDescription("stats"); capture.output(print(pd_all))
        pd_one <- packageDescription("stats", fields = "Version")
        pd_nodrop <- packageDescription("stats", fields = c("Package", "MissingField"), drop = FALSE)
        pd_miss <- suppressWarnings(packageDescription("no.such.pkg"))
        rm_ok <- {
            data("BOD", list = "trees")
            exists("BOD", envir = .GlobalEnv, inherits = FALSE) && exists("trees", envir = .GlobalEnv, inherits = FALSE)
        }
        suppressWarnings(data("nonexistent_ds"))
        ok_search && ok_ds && ok_tools && ok_gr && ok_grid && ok_comp && ok_par && ok_utils &&
            ok_ver && pd_one == "4.6.0" && length(pd_nodrop) == 2L && is.na(pd_miss) && rm_ok
        "##,
        "std packages, datasets, and version metadata",
    )
}

/// Validation error snippets exercised against `/badlib` and namespace/environment builtins.
const BADLIB_VALIDATION_ERRS: &[&str] = &[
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
];

/// Verifies `NamespaceLifecycle` unit transitions and `/badlib` manifest/version/export validation errors.
///
/// # Returns
/// `Ok(())` when all lifecycle transitions and `/badlib` error cases behave as expected.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn namespace_lifecycle_and_badlib_manifest_validation_errors_cover_all_branches() -> RookResult<()>
{
    let mut lc = NamespaceLifecycle::Loading(NamespaceUnit::new_unsealed(
        NamespaceId::MIN,
        PackageId::MIN,
        ExportTableId::MIN,
    ));
    ensure(
        !lc.is_sealed()
            && lc.namespace_id() == NamespaceId::MIN
            && lc.package_id() == PackageId::MIN
            && lc.exports_id() == ExportTableId::MIN,
        "Loading accessors",
    )?;
    lc.seal_in_place();
    lc.seal_in_place();
    ensure(
        lc.is_sealed()
            && lc.namespace_id() == NamespaceId::MIN
            && lc.package_id() == PackageId::MIN
            && lc.exports_id() == ExportTableId::MIN,
        "Sealed accessors",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/badlib", true, 0o755);
    for (path, body) in [
        (
            "/badlib/mismatch/DESCRIPTION",
            "Package: othername\nVersion: 1.0.0\n",
        ),
        (
            "/badlib/badexp/DESCRIPTION",
            "Package: badexp\nVersion: 1.0.0\n",
        ),
        ("/badlib/badexp/NAMESPACE", "export(missing_fn)\n"),
        ("/badlib/badexp/R/a.R", "ok_fn <- function() 1L\n"),
        (
            "/badlib/rfuture/DESCRIPTION",
            "Package: rfuture\nVersion: 1.0.0\nDepends: R (>= 9.9.0)\n",
        ),
        (
            "/badlib/depver/DESCRIPTION",
            "Package: depver\nVersion: 1.0.0\nImports: stats (>= 9.9.0)\n",
        ),
        (
            "/badlib/bads3/DESCRIPTION",
            "Package: bads3\nVersion: 1.0.0\n",
        ),
        ("/badlib/bads3/NAMESPACE", "S3method(print, foo)\n"),
    ] {
        write_vfs_text(&mut s, path, body)?;
    }

    let _ = s.eval_source(FileId::MIN, ".libPaths('/badlib')")?;
    assert_session_errs(&mut s, BADLIB_VALIDATION_ERRS)?;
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
    )
}
