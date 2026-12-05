// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-cran-harvest`.

use rook_cran_harvest::{
    HarvestKind, PermissiveSpdx, extract_testthat_assertions, extract_tree_sitter_corpus,
    parse_strict_permissive_license, record_notice_attribution, render_lit_test,
    verify_cran_description,
};
use rook_error::{RookError, RookResult, ensure};
use std::fs;

/// Verifies permissive SPDX allowlist, copyleft firewall rejections, and DCF parsing.
#[test]
fn cran_description_and_spdx_firewall_cover_all_branches() -> RookResult<()> {
    let allow_pairs = [
        ("MIT + file LICENSE", PermissiveSpdx::Mit, "MIT"),
        (
            "Apache License (>= 2.0)",
            PermissiveSpdx::Apache2,
            "Apache-2.0",
        ),
        (
            "BSD_2_clause + file LICENSE",
            PermissiveSpdx::Bsd2Clause,
            "BSD-2-Clause",
        ),
        ("BSD-3-Clause", PermissiveSpdx::Bsd3Clause, "BSD-3-Clause"),
        ("CC0", PermissiveSpdx::Cc0, "CC0-1.0"),
    ];
    for (raw, expected_enum, expected_str) in allow_pairs {
        let parsed = parse_strict_permissive_license(raw)?;
        ensure(parsed == expected_enum, "enum match")?;
        ensure(parsed.to_string() == expected_str, "spdx display")?;
    }

    let rejected = [
        "GPL-2",
        "GPL (>= 2)",
        "LGPL-3",
        "AGPL-3",
        "GFDL",
        "MIT | BSD-2-Clause",
        "Proprietary",
    ];
    for bad in rejected {
        ensure(
            matches!(
                parse_strict_permissive_license(bad),
                Err(RookError::ToolQualityGate { .. })
            ),
            "copyleft/unknown license must be rejected",
        )?;
    }

    let lf = char::from(0x0A);
    let tab = char::from(0x09);
    let valid_dcf = [
        "  orphan_indented_line",
        "unstructured line without colon",
        "Package: rlang",
        "Version: 1.1.4",
        "License: MIT + file",
        &format!("{tab}LICENSE"),
        "Author: Posit",
        "  Software PBC",
    ]
    .join(&lf.to_string());
    let meta = verify_cran_description(&valid_dcf)?;
    ensure(meta.package_name == "rlang", "pkg")?;
    ensure(meta.license == PermissiveSpdx::Mit, "mit")?;
    ensure(meta.attribution == "Posit Software PBC", "continuation")?;

    // Fallback attribution when neither Copyright nor Author is present.
    let minimal_dcf = format!("Package: vctrs{lf}Version: 0.6.5{lf}License: MIT{lf}");
    let meta_min = verify_cran_description(&minimal_dcf)?;
    ensure(meta_min.attribution == "vctrs authors", "fallback author")?;

    // Missing required fields.
    ensure(
        verify_cran_description("Version: 1.0").is_err(),
        "no Package",
    )?;
    ensure(verify_cran_description("Package: p").is_err(), "no Version")?;
    ensure(
        verify_cran_description(&format!("Package: p{lf}Version: 1.0")).is_err(),
        "no License",
    )?;
    ensure(
        verify_cran_description(&format!("Package: p{lf}Version: 1.0{lf}License: GPL-3")).is_err(),
        "copyleft DESCRIPTION",
    )
}

/// Verifies `tree-sitter-r` corpus extraction, `testthat` extraction, rendering, and `NOTICE` updates.
#[test]
fn corpus_and_testthat_extractors_render_and_update_notice() -> RookResult<()> {
    let lf = char::from(0x0A);
    let corpus = [
        "==",
        "--",
        "====",
        "Not Closed Header",
        "not_equals",
        "====",
        "Pipe & Lambda!",
        "====",
        "1:4 |> sum()",
        "----",
        "(program)",
        "====",
        "!!!",
        "====",
        "----",
        "====",
        "???",
        "====",
        "x",
        "x <- 1L",
    ]
    .join(&lf.to_string());

    let syntax_cases = extract_tree_sitter_corpus(&corpus);
    ensure(syntax_cases.len() == 2, "2 non-empty corpus cases")?;
    ensure(
        extract_tree_sitter_corpus("====").is_empty(),
        "eof after open fence",
    )?;
    ensure(
        extract_tree_sitter_corpus(&format!("===={lf}Title")).is_empty(),
        "eof after title",
    )?;
    ensure(
        syntax_cases.first().map(|c| c.name.as_str()) == Some("pipe_lambda"),
        "sanitized name",
    )?;
    ensure(
        syntax_cases.get(1).map(|c| c.name.as_str()) == Some("case"),
        "fallback empty sanitized name",
    )?;

    let testthat_src = [
        "expect_identical(c(1L, 2L) + 1L, c(2L, 3L))",
        r#"expect_equal(paste("a,b", "c"), "a,b c")"#,
        "expect_equal(single_arg_ignored)",
        "expect_true(is.na(NA_real_))",
        "expect_false(is.nan(NA_real_))",
        r#"expect_error(stop("boom"), "boom")"#,
        r#"expect_error(1 + "a")"#,
        "expect_equal(.Call(ffi_sym, 1L), 1L)",
        "expect_equal(pkg::fn(1L), 1L)",
        "unrecognized_call(1L)",
        "expect_true_not_paren",
        "expect_true(unclosed",
    ]
    .join(&lf.to_string());

    let assertion_cases = extract_testthat_assertions(&testthat_src);
    ensure(
        assertion_cases.len() == 6,
        "6 pure base-R assertions extracted",
    )?;

    let dcf = format!("Package: air{lf}Version: 0.1.0{lf}License: MIT{lf}Copyright: Posit{lf}");
    let meta = verify_cran_description(&dcf)?;

    for c in syntax_cases.iter().chain(assertion_cases.iter()) {
        let rendered = render_lit_test(c, &meta);
        ensure(rendered.contains("Apache-2.0 WITH LLVM-exception"), "spdx")?;
        match &c.kind {
            HarvestKind::SyntaxRoundTrip => {
                ensure(rendered.contains("--unparse"), "unparse")?;
            }
            HarvestKind::EvalEqual { .. } => {
                ensure(rendered.contains("identical("), "identical")?;
            }
            HarvestKind::EvalError => {
                ensure(rendered.contains("tryCatch("), "tryCatch")?;
            }
        }
    }
    Ok(())
}

/// Read-only [`rook_cran_harvest::NoticeFs`] mock exercising write-failure branches on all OSes.
struct ReadOnlyNoticeFs;

impl rook_cran_harvest::NoticeFs for ReadOnlyNoticeFs {
    /// Returns a canned `# Header` string.
    ///
    /// # Arguments
    /// * `_path` - Ignored notice path.
    ///
    /// # Returns
    /// Canned header string.
    ///
    /// # Errors
    /// Never fails.
    fn read_to_string(&self, _path: &std::path::Path) -> RookResult<String> {
        Ok("# Header".to_owned())
    }

    /// Always fails with a simulated permission-denied `Io` error.
    ///
    /// # Arguments
    /// * `path` - Notice path.
    /// * `_contents` - Ignored text.
    ///
    /// # Returns
    /// Never succeeds.
    ///
    /// # Errors
    /// Always returns [`RookError::Io`].
    fn write_str(&self, path: &std::path::Path, _contents: &str) -> RookResult<()> {
        Err(RookError::io_with_path(
            path,
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "read-only"),
        ))
    }
}

/// Verifies idempotent `third_party/NOTICE` attribution recording and filesystem error handling.
#[test]
fn notice_attribution_updates_and_io_errors() -> RookResult<()> {
    let lf = char::from(0x0A);
    let dcf = format!("Package: air{lf}Version: 0.1.0{lf}License: MIT{lf}Copyright: Posit{lf}");
    let meta = verify_cran_description(&dcf)?;

    let tmp_dir = std::env::temp_dir().join("rook_harvest_notice_test");
    let _ = fs::remove_dir_all(&tmp_dir);
    fs::create_dir_all(&tmp_dir)?;
    let notice = tmp_dir.join("NOTICE");
    fs::write(&notice, "# Header")?;
    ensure(
        matches!(
            rook_cran_harvest::record_notice_attribution_with_fs(&notice, &meta, &ReadOnlyNoticeFs,),
            Err(RookError::Io(_))
        ),
        "read-only notice write error",
    )?;
    ensure(
        rook_cran_harvest::NoticeFs::write_str(
            &rook_cran_harvest::StdNoticeFs,
            &tmp_dir,
            "cannot write to dir",
        )
        .is_err(),
        "StdNoticeFs write error on directory",
    )?;
    ensure(record_notice_attribution(&notice, &meta)?, "first insert")?;
    ensure(!record_notice_attribution(&notice, &meta)?, "idempotent")?;

    // Unwritable path (`tmp_dir` directory passed where file expected) & missing file errors.
    let missing_notice = tmp_dir.join("missing_NOTICE");
    ensure(
        matches!(
            record_notice_attribution(&missing_notice, &meta),
            Err(RookError::Io(_))
        ),
        "missing notice read error",
    )?;
    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(())
}
