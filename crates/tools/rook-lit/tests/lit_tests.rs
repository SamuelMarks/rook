// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-lit`.

use rook_error::{RookError, RookResult, ensure};
use rook_lit::{
    CheckDirective, CheckKind, ExecutionParallelism, LitConfig, LitOutcome, LitRunnerMode,
    compile_pattern, expand_substitutions, normalize_lit_output, parse_lit_directives,
    run_internal_tokens, run_lit_file, run_lit_suite, split_and_chained_commands,
    tokenize_lit_argv, verify_filecheck,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Verifies `#` and `//` directive parsing across all `RUN`, `XFAIL`, and `CHECK*` forms.
#[test]
fn directive_parser_handles_all_tags_and_errors() -> RookResult<()> {
    let lf = char::from(0x0A);
    let src = [
        "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception",
        "# RUN: %rook %s",
        "// RUN: %rook_fc1 --emit-hlrir %s",
        "# XFAIL: pending-feature",
        "# regular comment ignored",
        "x <- 1 + 2",
        "# CHECK-LABEL: fn @main",
        "# CHECK: %[[V0:[0-9]+]] = const 1",
        "// CHECK-NEXT: %[[V1:[0-9]+]] = add %[[V0]]",
        "# CHECK-SAME: , i32",
        "# CHECK-NOT: unreachable_op",
        "# CHECK-DAG: meta_b",
        "# CHECK-DAG: meta_a",
    ]
    .join(&lf.to_string());

    let p = Path::new("sample.R");
    let spec = parse_lit_directives(p, &src)?;
    ensure(spec.xfail, "xfail parsed")?;
    ensure(spec.run_commands.len() == 2, "two RUN commands")?;
    ensure(spec.checks.len() == 7, "seven CHECK directives")?;
    ensure(
        spec.checks.first().map(|d| d.kind) == Some(CheckKind::CheckLabel),
        "label",
    )?;

    let bad_inputs = [
        "x <- 1",
        "# RUN:   ",
        "# RUN: echo hi
# XFAIL:   ",
        "# RUN: echo hi
# CHECK:   ",
    ];
    for bad in bad_inputs {
        ensure(
            matches!(
                parse_lit_directives(p, bad),
                Err(RookError::LitDirective { .. })
            ),
            "expected LitDirective error",
        )?;
    }
    Ok(())
}

/// Verifies `[[VAR:regex]]` captures, `[[VAR]]` backreferences, and invalid pattern errors.
#[test]
fn pattern_compiler_captures_backrefs_and_rejects_malformed() -> RookResult<()> {
    let p = Path::new("pat.R");
    let mut vars = BTreeMap::new();

    let pat1 = compile_pattern(p, "val %[[REG_1:[0-9]+]] = [[_TMP:[a-z]+]]", &vars)?;
    ensure(pat1.find_and_bind("nope", &mut vars).is_none(), "no match")?;
    let m1 = pat1.find_and_bind("  val %42 = add_i32", &mut vars);
    ensure(m1.is_some(), "matched capture")?;
    ensure(vars.get("REG_1").map(String::as_str) == Some("42"), "REG_1")?;
    ensure(vars.get("_TMP").map(String::as_str) == Some("add"), "_TMP")?;

    let pat2 = compile_pattern(p, "use %[[REG_1]]", &vars)?;
    ensure(
        pat2.find_and_bind("use %42", &mut vars).is_some(),
        "backref",
    )?;

    let bad_patterns = [
        "unclosed [[VAR:.*",
        "empty name [[:abc]]",
        "bad start [[1VAR:abc]]",
        "bad char [[V-1:abc]]",
        "empty regex [[VAR:]]",
        "undefined [[NO_SUCH_VAR]]",
        "bad regex [[VAR:(unclosed]]",
    ];
    for bad in bad_patterns {
        ensure(
            matches!(
                compile_pattern(p, bad, &vars),
                Err(RookError::LitCheckFailure { .. })
            ),
            "expected invalid pattern error",
        )?;
    }
    Ok(())
}

/// Verifies `verify_filecheck` positive, positional, DAG, and `CHECK-NOT` semantics.
#[test]
fn filecheck_engine_verifies_all_directive_flavors_and_failures() -> RookResult<()> {
    let p = Path::new("fc.hlrir");
    let lf = char::from(0x0A);
    let output = [
        "fn @compute() {",
        "  %0 = const 10 : i32",
        "  %1 = add %0, %0 : i32",
        "  attr_y = true",
        "  attr_x = false",
        "  return %1",
        "}",
    ]
    .join(&lf.to_string());

    let checks = vec![
        CheckDirective {
            kind: CheckKind::CheckLabel,
            pattern: "fn @compute".to_owned(),
            line_number: 1,
        },
        CheckDirective {
            kind: CheckKind::Check,
            pattern: "%[[C:[0-9]+]] = const 10".to_owned(),
            line_number: 2,
        },
        CheckDirective {
            kind: CheckKind::CheckSame,
            pattern: ": i32".to_owned(),
            line_number: 3,
        },
        CheckDirective {
            kind: CheckKind::CheckNext,
            pattern: "%[[SUM:[0-9]+]] = add %[[C]], %[[C]]".to_owned(),
            line_number: 4,
        },
        CheckDirective {
            kind: CheckKind::CheckNot,
            pattern: "forbidden_mid".to_owned(),
            line_number: 5,
        },
        CheckDirective {
            kind: CheckKind::CheckDag,
            pattern: "attr_x = false".to_owned(),
            line_number: 6,
        },
        CheckDirective {
            kind: CheckKind::CheckDag,
            pattern: "attr_y = true".to_owned(),
            line_number: 7,
        },
        CheckDirective {
            kind: CheckKind::Check,
            pattern: "return %[[SUM]]".to_owned(),
            line_number: 8,
        },
        CheckDirective {
            kind: CheckKind::CheckNot,
            pattern: "forbidden_tail".to_owned(),
            line_number: 9,
        },
    ];
    verify_filecheck(p, &checks, &output)?;

    // `CHECK-NOT` on completely empty output succeeds cleanly.
    verify_filecheck(
        p,
        &[CheckDirective {
            kind: CheckKind::CheckNot,
            pattern: "anything".to_owned(),
            line_number: 1,
        }],
        "",
    )
}

/// Builds a [`CheckDirective`] at line 1 for concise table-driven tests.
///
/// # Arguments
/// * `kind` - Assertion flavor.
/// * `pattern` - Pattern text.
///
/// # Returns
/// Constructed [`CheckDirective`].
fn make_check(kind: CheckKind, pattern: &str) -> CheckDirective {
    CheckDirective {
        kind,
        pattern: pattern.to_owned(),
        line_number: 1,
    }
}

/// Verifies all negative/error paths of `verify_filecheck`.
#[test]
fn filecheck_engine_rejects_mismatched_and_misordered_directives() -> RookResult<()> {
    let p = Path::new("fc_err.hlrir");
    let lf = char::from(0x0A);
    let output = [
        "fn @compute() {",
        "  %0 = const 10 : i32",
        "  return %0",
        "}",
    ]
    .join(&lf.to_string());

    let failure_suites: Vec<Vec<CheckDirective>> = vec![
        vec![make_check(CheckKind::CheckNext, "fn")],
        vec![make_check(CheckKind::CheckSame, "fn")],
        vec![make_check(CheckKind::Check, "nonexistent_symbol")],
        vec![
            make_check(CheckKind::Check, "fn @compute"),
            make_check(CheckKind::CheckNext, "return"),
        ],
        vec![
            make_check(CheckKind::Check, "}"),
            make_check(CheckKind::CheckNext, "after_eof"),
        ],
        vec![
            make_check(CheckKind::Check, "fn @compute"),
            make_check(CheckKind::CheckNot, "const 10"),
            make_check(CheckKind::Check, "return"),
        ],
        vec![make_check(CheckKind::CheckDag, "missing_dag")],
        vec![
            make_check(CheckKind::CheckNot, "const 10"),
            make_check(CheckKind::CheckDag, "return"),
        ],
        vec![
            make_check(CheckKind::Check, "fn @compute"),
            make_check(CheckKind::CheckSame, "nonexistent_same"),
        ],
    ];

    for bad_checks in &failure_suites {
        ensure(
            matches!(
                verify_filecheck(p, bad_checks, &output),
                Err(RookError::LitCheckFailure { .. })
            ),
            "expected FileCheck failure",
        )?;
    }
    Ok(())
}

/// Verifies `CHECK-NOT` before `CHECK-NEXT`/`CHECK-SAME` and invalid `[[` error propagation.
#[test]
fn filecheck_engine_rejects_not_violations_and_bad_patterns() -> RookResult<()> {
    let p = Path::new("fc_err2.hlrir");
    let lf = char::from(0x0A);
    let output = [
        "fn @compute() {",
        "  %0 = const 10 : i32",
        "  return %0",
        "}",
    ]
    .join(&lf.to_string());

    let failure_suites: Vec<Vec<CheckDirective>> = vec![
        // CHECK-NOT failing before CHECK-NEXT.
        vec![
            CheckDirective {
                kind: CheckKind::Check,
                pattern: "fn @compute".to_owned(),
                line_number: 1,
            },
            CheckDirective {
                kind: CheckKind::CheckNot,
                pattern: "()".to_owned(),
                line_number: 2,
            },
            CheckDirective {
                kind: CheckKind::CheckNext,
                pattern: "%0 = const".to_owned(),
                line_number: 3,
            },
        ],
        // CHECK-NOT failing before CHECK-SAME.
        vec![
            CheckDirective {
                kind: CheckKind::Check,
                pattern: "%0 =".to_owned(),
                line_number: 1,
            },
            CheckDirective {
                kind: CheckKind::CheckNot,
                pattern: "const".to_owned(),
                line_number: 2,
            },
            CheckDirective {
                kind: CheckKind::CheckSame,
                pattern: ": i32".to_owned(),
                line_number: 3,
            },
        ],
        // Malformed `[[` pattern in find_from_cursor, match_on_exact_line, and verify_pending_nots.
        vec![CheckDirective {
            kind: CheckKind::Check,
            pattern: "[[UNCLOSED".to_owned(),
            line_number: 1,
        }],
        vec![
            CheckDirective {
                kind: CheckKind::Check,
                pattern: "fn @compute".to_owned(),
                line_number: 1,
            },
            CheckDirective {
                kind: CheckKind::CheckNext,
                pattern: "[[UNCLOSED".to_owned(),
                line_number: 2,
            },
        ],
        vec![CheckDirective {
            kind: CheckKind::CheckNot,
            pattern: "[[UNCLOSED".to_owned(),
            line_number: 1,
        }],
    ];

    for bad_checks in &failure_suites {
        ensure(
            matches!(
                verify_filecheck(p, bad_checks, &output),
                Err(RookError::LitCheckFailure { .. })
            ),
            "expected FileCheck failure",
        )?;
    }
    Ok(())
}

/// Verifies cross-platform `&&` splitting, quote/backslash tokenization, CRLF normalization, and built-ins.
#[test]
fn internal_shell_tokenizer_chaining_and_builtins_cover_all_branches() -> RookResult<()> {
    ensure(
        normalize_lit_output("a\r\nb\r\n") == "a\nb\n",
        "CRLF normalized to LF",
    )?;
    let chained = split_and_chained_commands(
        r#" && echo 'a && b' && echo "C:\Temp\x \" && d" && echo a & b && %rook run %s | FileCheck %s &&   "#,
    );
    ensure(
        chained.len() == 4,
        "&& split outside quotes + single & + leading/trailing &&",
    )?;

    let p = Path::new("tok.R");
    ensure(
        run_internal_tokens(p, "", &[], Path::new("."), Duration::from_secs(1))?.is_empty(),
        "empty tokens return empty output",
    )?;
    let toks = tokenize_lit_argv(
        p,
        r#"  %rook "C:\Program Files\Rook\a \"b\".R" 'single arg' C:\Temp\plain  "#,
    )?;
    ensure(
        toks.len() == 4
            && toks.get(1).map(String::as_str) == Some(r#"C:\Program Files\Rook\a "b".R"#)
            && toks.get(2).map(String::as_str) == Some("single arg")
            && toks.get(3).map(String::as_str) == Some(r"C:\Temp\plain"),
        "Windows paths, escaped double quotes, and single quotes preserved",
    )?;
    ensure(tokenize_lit_argv(p, "   ")?.is_empty(), "whitespace-only")?;
    ensure(
        tokenize_lit_argv(p, "'unterminated").is_err()
            && tokenize_lit_argv(p, "\"unterminated").is_err(),
        "unterminated quotes rejected",
    )
}

/// Verifies built-ins, `rustc` child outcomes, OS timeout killing, and `ExternalShell` execution.
#[test]
fn internal_builtins_process_timeouts_and_external_shell_pass() -> RookResult<()> {
    let base = std::env::temp_dir().join("rook_lit_builtins_dir");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base)?;
    let cfg = LitConfig::new(
        PathBuf::from("rustc"),
        PathBuf::from("rustc"),
        base.join("sb"),
        Duration::from_secs(60),
    );
    let lf = char::from(0x0A);

    let t_builtins = base.join("builtins.R");
    fs::write(
        &t_builtins,
        format!("# RUN: true && sleep 0 && exit 0 && %rook --version{lf}# CHECK: rustc{lf}"),
    )?;
    ensure(
        run_lit_file(&t_builtins, &base.join("sb_ok"), &cfg)? == LitOutcome::Passed,
        "built-ins + real rustc child pass",
    )?;

    let t_false = base.join("false_cmd.R");
    fs::write(&t_false, format!("# RUN: false{lf}"))?;
    ensure(
        matches!(
            run_lit_file(&t_false, &base.join("sb_false"), &cfg)?,
            LitOutcome::Failed(_)
        ),
        "built-in false fails",
    )?;

    let t_bad_quote = base.join("bad_quote.R");
    fs::write(&t_bad_quote, format!("# RUN: echo 'unclosed{lf}"))?;
    ensure(
        matches!(
            run_lit_file(&t_bad_quote, &base.join("sb_bq"), &cfg)?,
            LitOutcome::Failed(_)
        ),
        "unclosed quote in RUN fails",
    )?;

    let t_rustc_fail = base.join("rustc_fail.R");
    fs::write(
        &t_rustc_fail,
        format!("# RUN: %rook --invalid-flag-xyz-999{lf}"),
    )?;
    ensure(
        matches!(
            run_lit_file(&t_rustc_fail, &base.join("sb_rf"), &cfg)?,
            LitOutcome::Failed(_)
        ),
        "non-zero external binary fails",
    )?;

    // Exercise real OS child timeout (`Duration::ZERO` on `rustc --version`) and ExternalShell success!
    let mut zero_to_cfg = cfg.clone();
    zero_to_cfg.timeout = Duration::ZERO;
    let t_proc_slow = base.join("proc_slow.R");
    fs::write(&t_proc_slow, format!("# RUN: %rook --version{lf}"))?;
    ensure(
        matches!(
            run_lit_file(&t_proc_slow, &base.join("sb_pto"), &zero_to_cfg)?,
            LitOutcome::Failed(msg) if msg.contains("timed out")
        ),
        "OS child timeout",
    )?;

    let mut ext_ok_cfg = cfg;
    ext_ok_cfg.runner_mode = LitRunnerMode::ExternalShell {
        program: "rustc".to_owned(),
        flag: "--print".to_owned(),
    };
    let t_ext = base.join("ext_ok.R");
    fs::write(&t_ext, format!("# RUN: cfg{lf}# CHECK: target_arch{lf}"))?;
    ensure(
        run_lit_file(&t_ext, &base.join("sb_ext"), &ext_ok_cfg)? == LitOutcome::Passed,
        "ExternalShell mode passes",
    )?;

    let _ = fs::remove_dir_all(&base);
    Ok(())
}

/// Verifies `ExecutionParallelism::SequentialInProcess` and `for_env_arch` for WASM hosts.
#[test]
fn execution_parallelism_sequential_and_arch_selection() -> RookResult<()> {
    ensure(
        ExecutionParallelism::default() == ExecutionParallelism::RayonThreadPool
            && ExecutionParallelism::for_env_arch("wasm32")
                == ExecutionParallelism::SequentialInProcess
            && ExecutionParallelism::for_env_arch("wasm64")
                == ExecutionParallelism::SequentialInProcess
            && ExecutionParallelism::for_env_arch("x86_64")
                == ExecutionParallelism::RayonThreadPool,
        "ExecutionParallelism::for_env_arch",
    )?;
    let base = std::env::temp_dir().join(format!("rook_lit_seq_{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base)?;
    let t_pass = base.join("01_seq.R");
    fs::write(&t_pass, "# RUN: echo seq_ok\n# CHECK: seq_ok\n")?;
    let cfg = LitConfig::new(
        PathBuf::from("rook"),
        PathBuf::from("rook-fc1"),
        base.join("sb"),
        Duration::from_secs(5),
    )
    .with_parallelism(ExecutionParallelism::SequentialInProcess);
    let rep = run_lit_suite(&[t_pass], &cfg)?;
    let _ = fs::remove_dir_all(&base);
    ensure(
        rep.passed == 1 && rep.xfailed == 0,
        "sequential suite passed",
    )
}

/// Verifies substitutions, single-file outcomes, timeouts, spawn errors, and parallel suite runs.
#[test]
#[allow(clippy::too_many_lines)]
fn lit_runner_substitutions_timeouts_and_parallel_suite() -> RookResult<()> {
    let base = std::env::temp_dir().join("rook_lit_runner_test_dir");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base)?;

    let cfg = LitConfig::new(
        PathBuf::from("/bin/echo_rook"),
        PathBuf::from("/bin/echo_fc1"),
        base.join("sandboxes"),
        Duration::from_secs(5),
    );

    let expanded = expand_substitutions(
        "%rook_fc1 %s -o %t && %rook %t",
        &cfg,
        Path::new("a.R"),
        Path::new("/tmp/stem"),
    );
    ensure(
        expanded == "/bin/echo_fc1 a.R -o /tmp/stem && /bin/echo_rook /tmp/stem",
        "substitution order",
    )?;

    let lf = char::from(0x0A);
    let t_pass = base.join("01_pass.R");
    fs::write(
        &t_pass,
        format!("# RUN: echo 'hello 123'{lf}# CHECK: hello [[N:[0-9]+]]{lf}"),
    )?;

    let t_no_checks = base.join("02_nochecks.R");
    fs::write(&t_no_checks, format!("# RUN: true{lf}"))?;

    let t_xfail = base.join("03_xfail.R");
    fs::write(&t_xfail, format!("# RUN: exit 1{lf}# XFAIL: known-bug{lf}"))?;

    let report = run_lit_suite(&[t_pass.clone(), t_no_checks, t_xfail], &cfg)?;
    ensure(report.passed == 2 && report.xfailed == 1, "suite counts")?;

    // XPASS (`XFAIL` that succeeds) and unexpected `Failed` must fail `run_lit_suite`.
    let unexpected_pass_file = base.join("04_xpass.R");
    fs::write(
        &unexpected_pass_file,
        format!("# RUN: true{lf}# XFAIL: fixed{lf}"),
    )?;
    let mismatch_file = base.join("05_fail.R");
    fs::write(
        &mismatch_file,
        format!("# RUN: echo 'wrong'{lf}# CHECK: expected_str{lf}"),
    )?;
    ensure(
        matches!(
            run_lit_suite(&[unexpected_pass_file, mismatch_file], &cfg),
            Err(RookError::LitCheckFailure { .. })
        ),
        "xpass and fail trigger suite error",
    )?;

    // Timeout enforcement.
    let mut short_cfg = cfg.clone();
    short_cfg.timeout = Duration::from_millis(15);
    let t_slow = base.join("06_slow.R");
    fs::write(&t_slow, format!("# RUN: sleep 2{lf}"))?;
    let slow_outcome = run_lit_file(&t_slow, &base.join("sb_slow"), &short_cfg)?;
    ensure(
        matches!(slow_outcome, LitOutcome::Failed(msg) if msg.contains("timed out")),
        "timeout outcome",
    )?;

    // Invalid shell binary triggers Io spawn error inside `execute_spec`, reported as `Failed`.
    let bad_shell_cfg = cfg
        .clone()
        .with_external_shell("/nonexistent_rook_shell_99999");
    let bad_shell_outcome = run_lit_file(&t_pass, &base.join("sb_shell"), &bad_shell_cfg)?;
    ensure(
        matches!(bad_shell_outcome, LitOutcome::Failed(_)),
        "bad shell spawn failure",
    )?;

    // Missing test file propagates `RookError::Io` from `run_lit_suite` under both parallelism modes.
    let missing_file = base.join("nonexistent_test.R");
    let seq_cfg = cfg
        .clone()
        .with_parallelism(ExecutionParallelism::SequentialInProcess);
    ensure(
        matches!(
            run_lit_suite(core::slice::from_ref(&missing_file), &cfg),
            Err(RookError::Io(_))
        ) && matches!(
            run_lit_suite(&[missing_file], &seq_cfg),
            Err(RookError::Io(_))
        ),
        "missing test file Io error across RayonThreadPool and SequentialInProcess",
    )?;

    // Malformed directives in `run_lit_file` propagate `RookError::LitDirective`.
    let bad_dir_file = base.join("07_no_run.R");
    fs::write(&bad_dir_file, "x <- 1")?;
    ensure(
        matches!(
            run_lit_file(&bad_dir_file, &base.join("sb_bad"), &cfg),
            Err(RookError::LitDirective { .. })
        ),
        "no RUN directive error",
    )?;

    // Passing an existing regular file as `sandbox_dir` triggers `create_dir_all` Io error.
    ensure(
        matches!(run_lit_file(&t_pass, &t_pass, &cfg), Err(RookError::Io(_))),
        "blocked sandbox_dir Io error",
    )?;

    // Built-in `not` negation command: succeeds on non-zero child exit, fails on zero exit or missing subcommand.
    ensure(
        run_internal_tokens(
            &t_pass,
            "not",
            &["not".to_owned()],
            &base,
            Duration::from_secs(5),
        )
        .is_err(),
        "empty 'not' command fails",
    )?;
    let not_fail_ok = run_internal_tokens(
        &t_pass,
        "not sh -c 'echo boom; exit 1'",
        &[
            "not".to_owned(),
            "sh".to_owned(),
            "-c".to_owned(),
            "echo boom; exit 1".to_owned(),
        ],
        &base,
        Duration::from_secs(5),
    )?;
    ensure(
        not_fail_ok.contains("boom"),
        "'not' captures non-zero output",
    )?;
    ensure(
        run_internal_tokens(
            &t_pass,
            "not sh -c 'exit 0'",
            &[
                "not".to_owned(),
                "sh".to_owned(),
                "-c".to_owned(),
                "exit 0".to_owned(),
            ],
            &base,
            Duration::from_secs(5),
        )
        .is_err(),
        "'not' fails when child exits 0",
    )?;

    let _ = fs::remove_dir_all(&base);
    Ok(())
}
