// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-cov-check`.

use rook_cov_check::{
    CoverageMetricKind, verify_json_file, verify_json_str, verify_v8_coverage_dir,
    verify_v8_coverage_json_strs,
};
use rook_error::{RookError, RookResult, ensure};
use std::fs;
use std::path::Path;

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

/// Verifies 100.00% `NODE_V8_COVERAGE` multi-process aggregation and all error branches.
#[test]
#[allow(clippy::too_many_lines)]
fn v8_coverage_verifier_covers_passing_aggregation_and_all_error_branches() -> RookResult<()> {
    let proc1 = r#"{
        "result": [
            {"url": "node:internal/bootstrap", "functions": []},
            {
                "url": "file:///ws/share/wasm/rook.mjs",
                "functions": [
                    {
                        "functionName": "a",
                        "isBlockCoverage": true,
                        "ranges": [
                            {"startOffset": 0, "endOffset": 40, "count": 1},
                            {"startOffset": 10, "endOffset": 20, "count": 0}
                        ]
                    }
                ]
            }
        ]
    }"#;
    let proc2 = r#"{
        "result": [
            {
                "url": "file:///ws/share/wasm/rook.mjs",
                "functions": [
                    {
                        "functionName": "a",
                        "isBlockCoverage": true,
                        "ranges": [
                            {"startOffset": 0, "endOffset": 40, "count": 1},
                            {"startOffset": 10, "endOffset": 20, "count": 2}
                        ]
                    }
                ]
            },
            {
                "url": "file:///ws/share/wasm/rook_worker.mjs",
                "functions": [
                    {
                        "ranges": [
                            {"startOffset": 0, "endOffset": 30, "count": 1}
                        ]
                    }
                ]
            }
        ]
    }"#;

    let targets = ["share/wasm/rook.mjs", "share/wasm/rook_worker.mjs"];
    let sum = verify_v8_coverage_json_strs(&[proc1.to_owned(), proc2.to_owned()], &targets)?;
    ensure(
        sum.scripts_checked == 2
            && sum.functions.count == 2
            && sum.functions.covered == 2
            && sum.ranges.count == 3
            && sum.ranges.covered == 3,
        "multi-process V8 block coverage aggregated to 100%",
    )?;

    let dir = std::env::temp_dir().join(format!("rook_v8_cov_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("coverage-1.json"), proc1)?;
    fs::write(dir.join("coverage-2.json"), proc2)?;
    fs::write(dir.join("ignore.txt"), "skip")?;
    let dir_sum = verify_v8_coverage_dir(&dir, &targets)?;
    fs::write(dir.join("coverage-bad-utf8.json"), [0xFF_u8, 0xFE_u8])?;
    let utf8_err = verify_v8_coverage_dir(&dir, &targets);
    let _ = fs::remove_dir_all(&dir);
    ensure(
        dir_sum == sum && matches!(utf8_err, Err(RookError::Io(_))),
        "verify_v8_coverage_dir matches and rejects non-UTF-8 json",
    )?;

    ensure(
        matches!(
            verify_v8_coverage_dir(Path::new("/nonexistent_v8_cov_dir_999"), &targets),
            Err(RookError::Io(_))
        ),
        "missing V8 dir Io error",
    )?;
    ensure(
        verify_v8_coverage_json_strs(&[], &[]).is_err(),
        "empty required_suffixes rejected",
    )?;
    ensure(
        verify_v8_coverage_json_strs(&[proc1.to_owned()], &targets).is_err(),
        "missing second script rejected",
    )?;
    ensure(
        verify_v8_coverage_json_strs(&[proc1.to_owned()], &["share/wasm/rook.mjs"]).is_err(),
        "uncovered branch range rejected",
    )?;

    for bad_v8 in [
        "{bad",
        "{}",
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs"}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"isBlockCoverage": false, "ranges": [{"startOffset":0,"endOffset":1,"count":1}]}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": []}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": [{}]}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": [{"startOffset": 0}]}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": [{"startOffset": 0, "endOffset": 1}]}]}]}"#,
        r#"{"result": [{}]}"#,
    ] {
        ensure(
            verify_v8_coverage_json_strs(&[bad_v8.to_owned()], &["share/wasm/rook.mjs"]).is_err(),
            "malformed V8 JSON rejected",
        )?;
    }
    Ok(())
}
