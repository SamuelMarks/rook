// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100% branch-coverage tests for `rook-cov-check` (`llvm-cov`, `V8`, `Python`, `Shell`).

use rook_cov_check::{
    CoverageMetricKind, ShellCoverageReport, ShellFileCoverage, instrument_shell_source,
    trace_and_verify_shell_suite, trace_and_verify_shell_suite_in_dir, verify_json_file,
    verify_json_str, verify_python_coverage_file, verify_python_coverage_json,
    verify_shell_coverage_file, verify_shell_coverage_json, verify_v8_coverage_dir,
    verify_v8_coverage_json_strs,
};
use rook_error::{RookError, RookResult, ensure};
use std::fs;
use std::path::Path;

/// Verifies passing 100.00% `llvm-cov` coverage JSON and disk file loading.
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
        summary.functions.kind == CoverageMetricKind::Functions
            && summary.lines.kind == CoverageMetricKind::Lines
            && summary.regions.kind == CoverageMetricKind::Regions
            && summary.branches.kind == CoverageMetricKind::Branches
            && summary.branches.missed() == 0
            && CoverageMetricKind::Functions.to_string() == "functions"
            && CoverageMetricKind::Lines.to_string() == "lines"
            && CoverageMetricKind::Regions.to_string() == "regions"
            && CoverageMetricKind::Branches.to_string() == "branches",
        "metric kinds and Display strings match",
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

/// Verifies all malformed JSON, empty dataset, zero-function, and `< 100%` error branches.
#[test]
fn malformed_and_incomplete_coverage_jsons_fail() -> RookResult<()> {
    let cases = [
        "{not valid json",
        "{}",
        r#"{"data": []}"#,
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

/// Verifies 100.00% `NODE_V8_COVERAGE` multi-process aggregation and directory loading.
#[test]
fn v8_coverage_verifier_passes_multiprocess_and_dir_exports() -> RookResult<()> {
    let proc1 = r#"{
        "result": [
            {"url": "node:internal/bootstrap", "functions": []},
            {
                "url": "file:///ws/share/wasm/rook.mjs",
                "functions": [{
                    "functionName": "a",
                    "isBlockCoverage": true,
                    "ranges": [
                        {"startOffset": 0, "endOffset": 40, "count": 1},
                        {"startOffset": 10, "endOffset": 20, "count": 0}
                    ]
                }]
            }
        ]
    }"#;
    let proc2 = r#"{
        "result": [
            {
                "url": "file:///ws/share/wasm/rook.mjs",
                "functions": [{
                    "functionName": "a",
                    "isBlockCoverage": true,
                    "ranges": [
                        {"startOffset": 0, "endOffset": 40, "count": 1},
                        {"startOffset": 10, "endOffset": 20, "count": 2}
                    ]
                }]
            },
            {
                "url": "file:///ws/share/wasm/rook_worker.mjs",
                "functions": [{"ranges": [{"startOffset": 0, "endOffset": 30, "count": 1}]}]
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
    )
}

/// Verifies all error branches of `verify_v8_coverage_dir` and `verify_v8_coverage_json_strs`.
#[test]
fn v8_coverage_verifier_rejects_invalid_and_uncovered_inputs() -> RookResult<()> {
    let partial = r#"{"result":[{"url":"file:///ws/share/wasm/rook.mjs","functions":[{"functionName":"a","isBlockCoverage":true,"ranges":[{"startOffset":0,"endOffset":40,"count":1},{"startOffset":10,"endOffset":20,"count":0}]}]}]}"#;
    let targets = ["share/wasm/rook.mjs", "share/wasm/rook_worker.mjs"];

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
        verify_v8_coverage_json_strs(&[partial.to_owned()], &targets).is_err(),
        "missing second script rejected",
    )?;
    ensure(
        verify_v8_coverage_json_strs(&[partial.to_owned()], &["share/wasm/rook.mjs"]).is_err(),
        "uncovered branch range rejected",
    )?;

    for bad_v8 in [
        "{bad",
        "{}",
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs"}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"isBlockCoverage": false, "ranges": [{"startOffset":0,"endOffset":1,"count":1}]}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": []}]}]}"#,
        r#"{"result": [{"url": "file:///share/wasm/rook.mjs", "functions": [{"ranges": [{}]}]}]}"#,
    ] {
        ensure(
            verify_v8_coverage_json_strs(&[bad_v8.to_owned()], &["share/wasm/rook.mjs"]).is_err(),
            "malformed V8 JSON rejected",
        )?;
    }
    Ok(())
}

/// Verifies `verify_python_coverage_json` and `verify_python_coverage_file` across 100% and failing branches.
#[test]
fn python_coverage_verifier_covers_all_success_and_error_branches() -> RookResult<()> {
    let ok_py = r#"{
        "files": {
            "scripts/py/rook_scripts/cli.py": {
                "summary": {"num_statements": 12, "covered_lines": 12, "missing_lines": 0, "excluded_lines": 0, "num_branches": 4, "missing_branches": 0},
                "missing_lines": [],
                "excluded_lines": [],
                "functions": {
                    "": {"summary": {"num_statements": 2, "covered_lines": 2}},
                    "empty_fn": {"summary": {"num_statements": 0, "covered_lines": 0}},
                    "run_cli": {"summary": {"num_statements": 10, "covered_lines": 10}}
                }
            }
        },
        "totals": {"num_statements": 12, "covered_lines": 12, "missing_lines": 0, "excluded_lines": 0, "num_branches": 4, "missing_branches": 0}
    }"#;
    let sum = verify_python_coverage_json(ok_py)?;
    ensure(
        sum.files_checked == 1
            && sum.functions.count == 1
            && sum.functions.covered == 1
            && sum.lines.covered == 12
            && sum.branches.covered == 4,
        "100% Python coverage with functions map passes",
    )?;

    let ok_no_fn_map = r#"{"files":{"a.py":{"summary":{"num_statements":3,"covered_lines":3,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}},"totals":{"num_statements":3,"covered_lines":3,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}"#;
    ensure(
        verify_python_coverage_json(ok_no_fn_map)?.functions.covered == 1,
        "fallback function count",
    )?;

    let tmp = std::env::temp_dir().join(format!("rook_py_cov_{}.json", std::process::id()));
    fs::write(&tmp, ok_py)?;
    let disk_sum = verify_python_coverage_file(&tmp)?;
    let _ = fs::remove_file(&tmp);
    ensure(disk_sum == sum, "python file verification matches")?;
    ensure(
        matches!(
            verify_python_coverage_file(Path::new("/nonexistent_py_cov_999.json")),
            Err(RookError::Io(_))
        ),
        "missing python cov file returns Io",
    )?;

    for bad_py in [
        "{bad",
        r#"{"files":{},"totals":{"num_statements":0,"covered_lines":0,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":0,"covered_lines":0,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}},"totals":{"num_statements":0,"covered_lines":0,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":1,"covered_lines":1,"missing_lines":0,"excluded_lines":0}}},"totals":{"num_statements":1,"covered_lines":1,"missing_lines":0,"excluded_lines":0}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":1,"covered_lines":1,"missing_lines":0,"excluded_lines":0,"num_branches":2}}},"totals":{"num_statements":1,"covered_lines":1,"missing_lines":0,"excluded_lines":0,"num_branches":2}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":1,"num_branches":0,"missing_branches":0},"excluded_lines":[5]}},"totals":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":1,"num_branches":0,"missing_branches":0}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0},"excluded_lines":[5]}},"totals":{"num_statements":2,"covered_lines":2,"missing_lines":0,"excluded_lines":0,"num_branches":0,"missing_branches":0}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":4,"covered_lines":3,"missing_lines":1,"excluded_lines":0,"num_branches":2,"missing_branches":1},"missing_lines":[8],"functions":{"f":{"summary":{"num_statements":4,"covered_lines":3}}}}},"totals":{"num_statements":4,"covered_lines":3,"missing_lines":1,"excluded_lines":0,"num_branches":2,"missing_branches":1}}"#,
        r#"{"files":{"a.py":{"summary":{"num_statements":4,"covered_lines":3,"missing_lines":1,"excluded_lines":0,"num_branches":0,"missing_branches":0}}},"totals":{"num_statements":4,"covered_lines":3,"missing_lines":1,"excluded_lines":0,"num_branches":0,"missing_branches":0}}"#,
    ] {
        ensure(
            matches!(
                verify_python_coverage_json(bad_py),
                Err(RookError::PythonQualityGate { .. })
            ),
            "invalid or <100% Python coverage rejected",
        )?;
    }
    Ok(())
}

/// Builds the synthetic multi-construct POSIX shell target script used in coverage tests.
///
/// # Returns
/// UTF-8 shell script exercising `if`/`elif`/`else`, single-arm `if`, `case`, `while`, `for`, and continuations.
fn sample_shell_target_script() -> String {
    [
        "#!/bin/sh",
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "set -eu",
        "TOP_CONT=\"1\" \\",
        "",
        "# () {",
        ": \"() {\"",
        "true \"() {\"",
        "classify_mode() {",
        "    mode=\"$1\"",
        "",
        "    # comment inside function",
        "    printf '%s' \\",
        "        \"\" >/dev/null",
        "    if [ \"${mode}\" = \"fast\" ]; then",
        "        {",
        "            :",
        "        }",
        "    else",
        "        :",
        "    fi",
        "    if [ \"${mode}\" = \"fast\" ]; then",
        "        out=\"F\"",
        "    elif [ \"${mode}\" = \"mid\" ]; then",
        "        out=\"M\"",
        "    else",
        "        out=\"S\"",
        "    fi",
        "    if [ \"${mode}\" = \"fast\" ]; then",
        "        out=\"${out}1\"",
        "    fi",
        "    case \"${mode}\" in",
        "        fast)",
        "            sub=$(printf '%s' ok)",
        "            (pair=1)",
        "            tag=\"${sub}:a=1\"",
        "            ;;",
        "        *)",
        "            tag=\"other\"",
        "            ;;",
        "    esac",
        "    n=0",
        "    while [ \"${n}\" -lt 1 ]; do",
        "        n=1",
        "    done",
        "    for item in a b; do",
        "        last=\"${item}\"",
        "    done",
        "    printf '%s:%s:%s\\n' \"${out}\" \"${tag}\" \"${last}\"",
        "}",
        "unused_helper() {",
        "    printf '%s\\n' \"hi\"",
        "}",
        "# () { and bad-fn() { non-headers",
        "if [ \"${ROOK_SH_SOURCE_ONLY:-0}\" != \"1\" ]; then",
        "    {",
        "        classify_mode \"$@\"",
        "    }",
        "fi",
        "",
    ]
    .join("\n")
}

/// Verifies `trace_and_verify_shell_suite` passing 100% coverage and rejecting partial branch runs.
#[test]
fn shell_coverage_instrumenter_verifies_complete_and_partial_suites() -> RookResult<()> {
    let ws = std::env::temp_dir().join(format!("rook_sh_suite_{}", std::process::id()));
    ensure(
        matches!(
            trace_and_verify_shell_suite(
                &ws,
                &["scripts/demo.sh"],
                &["tests/full_test.sh"],
                "sh",
                Some(Path::new("/nonexistent_out_dir_999/cov.json"))
            ),
            Err(RookError::Io(_))
        ),
        "unwritable json_out Io",
    )?;
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(ws.join("scripts"))?;
    fs::create_dir_all(ws.join("tests"))?;
    fs::write(ws.join("scripts/demo.sh"), sample_shell_target_script())?;
    fs::write(
        ws.join("root_helper.sh"),
        "#!/bin/sh\nroot_ping() {\n  printf '%s\\n' pong\n}\n",
    )?;

    let full_test_sh = [
        "#!/bin/sh",
        "set -eu",
        "ROOK_SH_SOURCE_ONLY=1",
        "export ROOK_SH_SOURCE_ONLY",
        ". ./scripts/demo.sh",
        ". ./root_helper.sh",
        "r1=\"$(classify_mode fast)\"",
        "r_mid=\"$(classify_mode mid)\"",
        "r2=\"$(classify_mode slow)\"",
        "uh=\"$(unused_helper)\"",
        "rp=\"$(root_ping)\"",
        "[ \"${r1}\" = \"F1:ok:a=1:b\" ]",
        "[ \"${r_mid}\" = \"M:other:b\" ]",
        "[ \"${r2}\" = \"S:other:b\" ]",
        "[ \"${uh}\" = \"hi\" ]",
        "[ \"${rp}\" = \"pong\" ]",
        "",
    ]
    .join("\n");
    fs::write(ws.join("full_test.sh"), &full_test_sh)?;

    let json_path = ws.join("sh_cov.json");
    let summary = trace_and_verify_shell_suite(
        &ws,
        &["scripts/demo.sh", "root_helper.sh"],
        &["full_test.sh"],
        "sh",
        Some(&json_path),
    )?;
    ensure(
        summary.functions.covered == 3
            && summary.branches.covered == 10
            && verify_shell_coverage_file(&json_path)? == summary,
        "100% shell function, line, and true/false/elif/case branch coverage verified",
    )?;

    let partial_test_sh = "#!/bin/sh\nset -eu\nROOK_SH_SOURCE_ONLY=1\nexport ROOK_SH_SOURCE_ONLY\n. ./scripts/demo.sh\nclassify_mode fast >/dev/null\n";
    fs::write(ws.join("tests/partial_test.sh"), partial_test_sh)?;
    ensure(
        matches!(
            trace_and_verify_shell_suite(
                &ws,
                &["scripts/demo.sh"],
                &["tests/partial_test.sh"],
                "sh",
                None
            ),
            Err(RookError::ShellQualityGate { .. })
        ),
        "partial shell branch coverage rejected",
    )?;
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Verifies shell coverage I/O errors and failing test scripts.
#[test]
fn shell_coverage_verifier_rejects_io_and_test_errors() -> RookResult<()> {
    let ws = std::env::temp_dir().join(format!("rook_sh_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(ws.join("scripts"))?;
    fs::create_dir_all(ws.join("tests"))?;
    fs::write(ws.join("scripts/demo.sh"), "#!/bin/sh\nf() {\n  x=1\n}\n")?;
    fs::write(ws.join("tests/full_test.sh"), "#!/bin/sh\nexit 0\n")?;
    fs::write(ws.join("tests/fail_test.sh"), "#!/bin/sh\nexit 2\n")?;
    fs::write(
        ws.join("tests/unlink_trace.sh"),
        "#!/bin/sh\nrm -f \"${ROOK_SH_TRACE_FILE}\"\nexit 0\n",
    )?;

    ensure(
        matches!(
            trace_and_verify_shell_suite(
                &ws,
                &["scripts/demo.sh"],
                &["tests/fail_test.sh"],
                "sh",
                None
            ),
            Err(RookError::ShellQualityGate { .. })
        ),
        "failing shell test rejected",
    )?;
    ensure(
        trace_and_verify_shell_suite(&ws, &["scripts/missing.sh"], &[], "sh", None).is_err(),
        "missing target script Io",
    )?;
    ensure(
        trace_and_verify_shell_suite(&ws, &["scripts/demo.sh"], &["tests/missing.sh"], "sh", None)
            .is_err(),
        "missing test script Io",
    )?;
    ensure(
        trace_and_verify_shell_suite(
            &ws,
            &["scripts/demo.sh"],
            &["tests/full_test.sh"],
            "/nonexistent_shell_bin_999",
            None,
        )
        .is_err(),
        "missing shell binary Io",
    )?;
    ensure(
        trace_and_verify_shell_suite(
            &ws,
            &["scripts/demo.sh"],
            &["tests/full_test.sh"],
            "sh",
            Some(Path::new("/nonexistent_out_dir_999/cov.json")),
        )
        .is_err(),
        "unwritable json_out Io",
    )?;
    ensure(
        trace_and_verify_shell_suite(
            &ws,
            &["scripts/demo.sh"],
            &["tests/unlink_trace.sh"],
            "sh",
            None,
        )
        .is_err(),
        "missing trace.log after test returns Io",
    )?;
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Verifies `trace_and_verify_shell_suite_in_dir` staging directory creation and collision errors.
#[test]
fn shell_coverage_stage_dir_collisions_return_io_errors() -> RookResult<()> {
    let ws = std::env::temp_dir().join(format!("rook_sh_col_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(ws.join("scripts"))?;
    fs::create_dir_all(ws.join("tests"))?;
    fs::write(ws.join("scripts/demo.sh"), "#!/bin/sh\nf() {\n  x=1\n}\n")?;
    fs::write(ws.join("tests/full_test.sh"), "#!/bin/sh\nexit 0\n")?;
    let blocker_file = ws.join("not_a_dir");
    fs::write(&blocker_file, "x")?;
    ensure(
        matches!(
            trace_and_verify_shell_suite_in_dir(
                &blocker_file.join("blocked"),
                &ws,
                &["scripts/demo.sh"],
                &["tests/full_test.sh"],
                "sh",
                None,
            ),
            Err(RookError::Io(_))
        ),
        "uncreatable stage_dir returns Io",
    )?;
    let stage_collide = ws.join("collide");
    fs::create_dir_all(stage_collide.join("scripts/demo.sh"))?;
    fs::create_dir_all(stage_collide.join("tests/full_test.sh"))?;
    ensure(
        trace_and_verify_shell_suite_in_dir(
            &stage_collide,
            &ws,
            &["scripts/demo.sh"],
            &["tests/full_test.sh"],
            "sh",
            None,
        )
        .is_err(),
        "target path blocked by existing directory returns Io",
    )?;
    let _ = fs::remove_dir_all(stage_collide.join("scripts/demo.sh"));
    ensure(
        trace_and_verify_shell_suite_in_dir(
            &stage_collide,
            &ws,
            &["scripts/demo.sh"],
            &["tests/full_test.sh"],
            "sh",
            None,
        )
        .is_err(),
        "test path blocked by existing directory returns Io",
    )?;
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Verifies `verify_shell_coverage_json`, `verify_shell_coverage_file`, and JSON escaping.
#[test]
fn shell_coverage_json_verifier_and_serializer_cover_all_branches() -> RookResult<()> {
    ensure(
        matches!(
            verify_shell_coverage_file(Path::new("/nonexistent_sh_cov_999.json")),
            Err(RookError::Io(_))
        ),
        "missing shell cov file Io",
    )?;
    for bad_sh_json in [
        "{bad",
        r#"{"files":[]}"#,
        r#"{"files":[{"path":"empty.sh","functions_total":0,"functions_covered":0,"lines_total":1,"lines_covered":1,"branches_total":0,"branches_covered":0}]}"#,
        r#"{"files":[{"path":"nolines.sh","functions_total":1,"functions_covered":1,"lines_total":0,"lines_covered":0,"branches_total":0,"branches_covered":0}]}"#,
        r#"{"files":[{"path":"fn_miss.sh","functions_total":2,"functions_covered":1,"lines_total":4,"lines_covered":4,"branches_total":2,"branches_covered":2,"missed":["fn \"q\"\\1"]}]}"#,
        r#"{"files":[{"path":"ln_miss.sh","functions_total":2,"functions_covered":2,"lines_total":4,"lines_covered":3,"branches_total":2,"branches_covered":2,"missed":["line 4"]}]}"#,
        r#"{"files":[{"path":"br_miss.sh","functions_total":2,"functions_covered":2,"lines_total":4,"lines_covered":4,"branches_total":2,"branches_covered":1,"missed":["branch 2:false"]}]}"#,
        r#"{"files":[{"path":"missed_tag.sh","functions_total":1,"functions_covered":1,"lines_total":1,"lines_covered":1,"branches_total":0,"branches_covered":0,"missed":["extra"]}]}"#,
    ] {
        ensure(
            matches!(
                verify_shell_coverage_json(bad_sh_json),
                Err(RookError::ShellQualityGate { .. })
            ),
            "malformed or <100% shell coverage JSON rejected",
        )?;
    }

    let f_ok = ShellFileCoverage {
        path: "dir/\"quoted\"\\s.sh".to_owned(),
        functions_total: 1,
        functions_covered: 1,
        lines_total: 1,
        lines_covered: 1,
        branches_total: 0,
        branches_covered: 0,
        missed: vec![],
    };
    let f_bad = ShellFileCoverage {
        path: "b.sh".to_owned(),
        functions_total: 1,
        functions_covered: 0,
        lines_total: 1,
        lines_covered: 1,
        branches_total: 0,
        branches_covered: 0,
        missed: vec!["fn \"x\"".to_owned(), "line 2".to_owned()],
    };
    let rep_ok = ShellCoverageReport {
        files: vec![f_ok.clone()],
    };
    let rep_two = ShellCoverageReport {
        files: vec![f_ok, f_bad],
    };
    ensure(
        verify_shell_coverage_json(&rep_ok.to_json_string()).is_ok()
            && verify_shell_coverage_json(&rep_two.to_json_string()).is_err(),
        "ShellCoverageReport::to_json_string handles escaping and multi-file arrays",
    )?;

    // Directly exercise unbalanced / single-line fallback branches in `instrument_shell_source`.
    let synthetic = [
        "f() {",
        "  if true; then :; fi",
        "  elif false; then :; fi",
        "  elif true; then",
        "  else",
        "  fi",
        "  case x in_other",
        "  while false; do :; done",
        "  for x in a; do :; done",
        "}",
    ]
    .join("\n");
    let (inst_src, meta) = instrument_shell_source(0, "edge.sh", &synthetic);
    ensure(
        inst_src.contains("FN:0:1") && meta.functions.len() == 1,
        "instrument_shell_source handles degenerate lines without panicking",
    )
}

/// Verifies exact 100.00% function, line, and branch coverage across all 10 repository `*.sh` scripts!
#[test]
fn entire_rook_shell_suite_passes_100_percent_branch_coverage() -> RookResult<()> {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "test",
            message: "failed to locate workspace root".to_owned(),
        })?;
    let targets = [
        "benches/run_benchmarks.sh",
        "scripts/sh/lib/rook_error.sh",
        "scripts/sh/lib/rook_types.sh",
        "scripts/sh/run_cached_quality_tool.sh",
        "scripts/sh/ci_wasm_build.sh",
        "scripts/sh/ci_wasm_conformance.sh",
        "scripts/sh/ci_wasm_v8_coverage.sh",
        "scripts/sh/ci_package_unix_release.sh",
        "scripts/sh/ci_package_wasm_release.sh",
        "scripts/sh/ci_smoke_wasm_release.sh",
        "scripts/sh/ci_aggregate_release.sh",
    ];
    let tests = [
        "scripts/sh/tests/test_rook_error_and_types.sh",
        "scripts/sh/tests/test_run_benchmarks.sh",
        "scripts/sh/tests/test_ci_wasm_scripts.sh",
        "scripts/sh/tests/test_ci_release_scripts.sh",
    ];
    let summary = trace_and_verify_shell_suite(workspace_root, &targets, &tests, "sh", None)?;
    ensure(
        summary.functions.count >= 25
            && summary.functions.missed() == 0
            && summary.lines.missed() == 0
            && summary.branches.missed() == 0,
        "all 10 repository shell scripts achieved 100.00% function, line, and branch coverage",
    )
}
