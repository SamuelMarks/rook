// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit and repository integration tests for `rook-quality::ci_audit`.

use rook_error::{RookError, RookResult, ensure};
use rook_quality::{
    CiJobBlock, CiWorkflowAuditReport, REPO_SHELL_TARGETS, REPO_SHELL_TESTS,
    audit_ci_workflow_file, audit_ci_workflow_str, parse_ci_jobs,
};
use std::path::{Path, PathBuf};

/// Resolves the canonical repository `.github/workflows/ci.yml` path from `CARGO_MANIFEST_DIR`.
///
/// # Returns
/// Absolute [`PathBuf`] pointing to `.github/workflows/ci.yml`.
pub fn repo_ci_workflow_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../.github/workflows/ci.yml")
}

/// Builds a minimal valid `lint` job block listing all tracked shell scripts.
///
/// # Arguments
/// * `omit_last_shell` - When `true`, omits the final shell test script to trigger a failure.
///
/// # Returns
/// `YAML` job block text for `lint:`.
fn sample_lint_job_yaml(omit_last_shell: bool) -> String {
    let mut out = String::from(
        "  lint:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v7\n      - run: python -m pip install --upgrade pip ruff mypy pytest\n      - run: mypy scripts/py\n      - run: |\n",
    );
    let all_sh: Vec<&str> = REPO_SHELL_TARGETS
        .iter()
        .chain(REPO_SHELL_TESTS.iter())
        .copied()
        .collect();
    let take_n = if omit_last_shell {
        all_sh.len().saturating_sub(1)
    } else {
        all_sh.len()
    };
    for rel in all_sh.iter().take(take_n) {
        out.push_str("          ");
        out.push_str(rel);
        out.push('\n');
    }
    out
}

/// Verifies the live repository `.github/workflows/ci.yml` and derived report/block traits.
#[test]
fn repository_ci_workflow_passes_all_provisioning_and_manifest_invariants() -> RookResult<()> {
    let report = audit_ci_workflow_file(&repo_ci_workflow_path())?;
    let report_copy = report;
    let expected_sh = REPO_SHELL_TARGETS
        .len()
        .saturating_add(REPO_SHELL_TESTS.len());
    ensure(
        report == report_copy
            && report.jobs_checked >= 6
            && report.shell_scripts_verified == expected_sh
            && report
                != CiWorkflowAuditReport {
                    jobs_checked: 0,
                    shell_scripts_verified: report.shell_scripts_verified,
                }
            && report
                != CiWorkflowAuditReport {
                    jobs_checked: report.jobs_checked,
                    shell_scripts_verified: 0,
                }
            && !format!("{report_copy:?}").is_empty(),
        "real ci.yml passes audit and CiWorkflowAuditReport traits hold",
    )?;

    ensure(
        matches!(
            audit_ci_workflow_file(Path::new("/nonexistent_rook_ci_yml_99999.yml")),
            Err(RookError::Io(_))
        ),
        "missing workflow path returns RookError::Io",
    )
}

/// Exercises every parser branch in `parse_ci_jobs` and `CiJobBlock` trait implementations.
#[test]
fn parse_ci_jobs_covers_comments_stray_indents_trailing_keys_and_empty_errors() -> RookResult<()> {
    for empty_yaml in ["", "name: CI\non:\n  push:\njobs:\n# only comment\n"] {
        ensure(
            matches!(
                parse_ci_jobs(empty_yaml),
                Err(RookError::ToolQualityGate { .. })
            ),
            "empty jobs section rejected",
        )?;
    }

    let tricky_yaml = "\
# Leading comment
name: CI

on:
  push:
    branches: [master]

jobs:
    x-stray-before-first-job: ignored
  prep:
    runs-on: ubuntu-latest
  lint:
    runs-on: ubuntu-latest
x-top-level-after-jobs: true
  ignored_outside_jobs:
    runs-on: ubuntu-latest
";
    let jobs = parse_ci_jobs(tricky_yaml)?;
    let first = CiJobBlock {
        id: "prep".to_owned(),
        body: "runs-on: ubuntu-latest\n".to_owned(),
    };
    let diff_id = CiJobBlock {
        id: "other".to_owned(),
        body: first.body.clone(),
    };
    let diff_body = CiJobBlock {
        id: first.id.clone(),
        body: "different\n".to_owned(),
    };
    ensure(
        jobs.len() == 2
            && jobs.first() == Some(&first)
            && first != diff_id
            && first != diff_body
            && !format!("{jobs:?}").is_empty(),
        "parse_ci_jobs flushes on trailing top-level key and ignores stray pre-job indent",
    )
}

/// Exercises every failure invariant in `audit_ci_workflow_str` (`PEP 561` `pytest`, `check-all`, checkout, `SH_FILES`).
#[test]
fn audit_ci_workflow_str_rejects_every_provisioning_and_manifest_regression() -> RookResult<()> {
    let valid_lint = sample_lint_job_yaml(false);

    // 1. Regression from commit 82fb00c: `mypy scripts/py` with `pip install ruff mypy` missing `pytest`.
    let missing_pytest = format!(
        "jobs:\n{valid_lint}  bad_mypy:\n    steps:\n      - run: python -m pip install --upgrade pip ruff mypy\n      - run: mypy scripts/py\n"
    );
    // 2. `mypy scripts/py` with zero `pip install` commands at all.
    let no_pip_at_all =
        format!("jobs:\n{valid_lint}  bare_mypy:\n    steps:\n      - run: mypy scripts/py\n");
    // 3. `rook-quality -- check-all` missing `pytest-cov` in `pip install`.
    let missing_pytest_cov = format!(
        "jobs:\n{valid_lint}  cov_bad_pip:\n    steps:\n      - run: python -m pip install ruff mypy pytest\n      - run: cargo run --locked -p rook-quality -- check-all\n"
    );
    // 4. `rook-quality -- check-all` missing `shellcheck` binary provisioning.
    let missing_shellcheck = format!(
        "jobs:\n{valid_lint}  cov_bad_tool:\n    steps:\n      - run: python -m pip install ruff mypy pytest pytest-cov\n      - with:\n          tool: cargo-llvm-cov,cargo-deny,shfmt\n      - run: cargo run --locked -p rook-quality -- check-all\n"
    );
    // 5. Regression from commit 38d4dd6: `./scripts/sh/...` invoked without `actions/checkout@`.
    let missing_checkout = format!(
        "jobs:\n{valid_lint}  rel_no_checkout:\n    steps:\n      - run: ./scripts/sh/ci_aggregate_release.sh report\n"
    );
    // 6. Workflow missing the `lint` job altogether.
    let missing_lint_job = "jobs:\n  test:\n    runs-on: ubuntu-latest\n".to_owned();
    // 7. `lint` job missing a tracked shell script from `REPO_SHELL_TESTS`.
    let missing_sh_entry = format!("jobs:\n{}", sample_lint_job_yaml(true));
    // 8. Empty workflow (`parse_ci_jobs` error propagation through `audit_ci_workflow_str`).
    let no_jobs = "name: Empty\n".to_owned();

    for (label, broken_yaml) in [
        ("missing pytest for mypy", missing_pytest),
        ("no pip for mypy", no_pip_at_all),
        ("missing pytest-cov for check-all", missing_pytest_cov),
        ("missing shellcheck for check-all", missing_shellcheck),
        ("missing checkout for ./scripts/", missing_checkout),
        ("missing lint job", missing_lint_job),
        ("missing tracked shell script", missing_sh_entry),
        ("no jobs in workflow", no_jobs),
    ] {
        ensure(
            matches!(
                audit_ci_workflow_str(&broken_yaml),
                Err(RookError::ToolQualityGate { .. })
            ),
            label,
        )?;
    }
    Ok(())
}
