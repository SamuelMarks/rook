// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-cov-check`.

use rook_cov_check::{CoverageMetricKind, verify_json_file, verify_json_str};
use rook_error::{RookError, RookResult, ensure};
use std::fs;

/// Verifies passing 100.00% coverage JSON and disk file loading.
#[test]
fn passing_100_percent_json_and_file_verification() -> RookResult<()> {
    let passing_json = r#"{
        "data": [{
            "totals": {
                "functions": {"count": 10, "covered": 10},
                "lines": {"count": 100, "covered": 100},
                "regions": {"count": 120, "covered": 120},
                "branches": {"count": 24, "covered": 24}
            }
        }]
    }"#;

    let summary = verify_json_str(passing_json)?;
    ensure(
        summary.functions.kind == CoverageMetricKind::Functions,
        "fn",
    )?;
    ensure(summary.lines.kind == CoverageMetricKind::Lines, "lines")?;
    ensure(
        summary.regions.kind == CoverageMetricKind::Regions,
        "regions",
    )?;
    ensure(
        summary.branches.kind == CoverageMetricKind::Branches,
        "branches",
    )?;
    ensure(summary.branches.missed() == 0, "0 missed")?;
    ensure(
        CoverageMetricKind::Branches.to_string() == "branches",
        "display",
    )?;

    let tmp = std::env::temp_dir().join("rook_cov_check_sample.json");
    fs::write(&tmp, passing_json)?;
    let from_disk = verify_json_file(&tmp)?;
    let _ = fs::remove_file(&tmp);
    ensure(from_disk == summary, "disk summary matches")?;

    let missing = std::env::temp_dir().join("rook_cov_check_missing_99999.json");
    ensure(
        matches!(verify_json_file(&missing), Err(RookError::Io(_))),
        "missing file Io error",
    )
}

/// Verifies all malformed JSON, missing field, zero-function, and <100% error branches.
#[test]
fn malformed_and_incomplete_coverage_jsons_fail() -> RookResult<()> {
    let cases = [
        "{not valid json",
        "{}",
        r#"{"data": [{"totals": {}}]}"#,
        r#"{"data": [{"totals": {"functions": {}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 5}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 5, "covered": 5}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 5, "covered": 5}, "lines": {"count": 5, "covered": 5}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 5, "covered": 5}, "lines": {"count": 5, "covered": 5}, "regions": {"count": 5, "covered": 5}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 0, "covered": 0}, "lines": {"count": 0, "covered": 0}, "regions": {"count": 0, "covered": 0}, "branches": {"count": 0, "covered": 0}}}]}"#,
        r#"{"data": [{"totals": {"functions": {"count": 10, "covered": 9}, "lines": {"count": 10, "covered": 9}, "regions": {"count": 10, "covered": 9}, "branches": {"count": 10, "covered": 9}}}]}"#,
    ];

    for bad in cases {
        ensure(
            matches!(verify_json_str(bad), Err(RookError::ToolQualityGate { .. })),
            "expected ToolQualityGate error",
        )?;
    }
    Ok(())
}
