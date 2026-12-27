// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed CI workflow provisioning and script-manifest auditor (`rook-quality::ci_audit`).
//!
//! Prevents CI configuration drift in `.github/workflows/ci.yml` by verifying at test,
//! `pre-commit`, and `check-all` time that:
//! 1. Every CI job running `mypy scripts/py` provisions `ruff`, `mypy`, and `pytest` via `pip`
//!    (satisfying `PEP 561` inline `py.typed` stub resolution under `disallow_any_unimported`).
//! 2. Every CI job running `rook-quality -- check-all` provisions `ruff`, `mypy`, `pytest`,
//!    `pytest-cov`, `cargo-llvm-cov`, `cargo-deny`, `shfmt`, and `shellcheck`.
//! 3. Every CI job invoking `./scripts/` checks out the repository via `actions/checkout@`.
//! 4. The `lint` job includes every tracked script in [`crate::REPO_SHELL_TARGETS`] and
//!    [`crate::REPO_SHELL_TESTS`].

use crate::{REPO_SHELL_TARGETS, REPO_SHELL_TESTS};
use rook_error::{RookError, RookResult};
use std::fs;
use std::path::Path;

/// `pip` distributions required in any CI job invoking `mypy scripts/py`.
const MYPY_REQUIRED_PIP_PACKAGES: [&str; 3] = ["ruff", "mypy", "pytest"];

/// `pip` distributions required in any CI job invoking `rook-quality -- check-all`.
const CHECK_ALL_REQUIRED_PIP_PACKAGES: [&str; 4] = ["ruff", "mypy", "pytest", "pytest-cov"];

/// CLI tools required in any CI job invoking `rook-quality -- check-all`.
const CHECK_ALL_REQUIRED_TOOLS: [&str; 4] = ["cargo-llvm-cov", "cargo-deny", "shfmt", "shellcheck"];

/// Parsed top-level CI job definition extracted from `.github/workflows/ci.yml`.
#[derive(Debug, PartialEq, Eq)]
pub struct CiJobBlock {
    /// Job identifier key under `jobs:` (e.g. `"lint"`, `"coverage"`, `"release"`).
    pub id: String,
    /// Normalized newline-joined step and configuration lines inside the job block.
    pub body: String,
}

/// Summary returned after `.github/workflows/ci.yml` passes all provisioning and manifest checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiWorkflowAuditReport {
    /// Number of top-level CI jobs parsed and audited under `jobs:`.
    pub jobs_checked: usize,
    /// Number of tracked repository `.sh` scripts verified in the `lint` job.
    pub shell_scripts_verified: usize,
}

/// Parses top-level 2-space-indented job blocks under `jobs:` from a workflow `YAML` document.
///
/// # Arguments
/// * `yaml_text` - Raw `UTF-8` workflow `YAML` text.
///
/// # Returns
/// Non-empty ordered vector of [`CiJobBlock`] entries.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if no jobs are defined under `jobs:`.
pub fn parse_ci_jobs(yaml_text: &str) -> RookResult<Vec<CiJobBlock>> {
    let mut jobs: Vec<CiJobBlock> = Vec::new();
    let mut current: Option<CiJobBlock> = None;
    let mut in_jobs = false;

    for line in yaml_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line
            .len()
            .saturating_sub(line.trim_start_matches(' ').len());
        if indent == 0 {
            in_jobs = trimmed == "jobs:";
            if !in_jobs && let Some(finished) = current.take() {
                jobs.push(finished);
            }
            continue;
        }
        if !in_jobs {
            continue;
        }
        if indent == 2 {
            if let Some(prev) = current.take() {
                jobs.push(prev);
            }
            current = Some(CiJobBlock {
                id: trimmed.trim_end_matches(':').to_owned(),
                body: String::new(),
            });
        } else if let Some(active) = current.as_mut() {
            active.body.push_str(trimmed);
            active.body.push('\n');
        }
    }
    if let Some(last) = current {
        jobs.push(last);
    }
    if jobs.is_empty() {
        return Err(RookError::ToolQualityGate {
            tool: "ci-workflow-audit",
            message: "no jobs found under `jobs:` in CI workflow".to_owned(),
        });
    }
    Ok(jobs)
}

/// Checks whether `job_body` contains a `pip install` command installing exact package token `pkg`.
///
/// # Arguments
/// * `job_body` - Normalized job block text.
/// * `pkg` - Exact `PyPI` distribution token (e.g. `"pytest"`, `"pytest-cov"`).
///
/// # Returns
/// `true` when at least one `pip install` line lists `pkg` as a whitespace-delimited token.
fn pip_installs_package(job_body: &str, pkg: &str) -> bool {
    for line in job_body.lines() {
        if line.contains("pip install") && line.split_whitespace().any(|tok| tok == pkg) {
            return true;
        }
    }
    false
}

/// Verifies tool provisioning and checkout invariants for a single [`CiJobBlock`].
///
/// # Arguments
/// * `job` - Parsed CI job block to validate.
///
/// # Returns
/// `Ok(())` when `job` satisfies all tool provisioning and checkout invariants.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] if a required `pip` package, quality binary, or
/// `actions/checkout@` step is missing.
fn audit_job_invariants(job: &CiJobBlock) -> RookResult<()> {
    if job.body.contains("mypy scripts/py") {
        for pkg in MYPY_REQUIRED_PIP_PACKAGES {
            if !pip_installs_package(&job.body, pkg) {
                return Err(RookError::ToolQualityGate {
                    tool: "ci-workflow-audit",
                    message: format!(
                        "CI job `{}` runs `mypy scripts/py` without `pip install ... {pkg}` (`PEP 561` requirement)",
                        job.id
                    ),
                });
            }
        }
    }
    if job.body.contains("rook-quality -- check-all") {
        for pkg in CHECK_ALL_REQUIRED_PIP_PACKAGES {
            if !pip_installs_package(&job.body, pkg) {
                return Err(RookError::ToolQualityGate {
                    tool: "ci-workflow-audit",
                    message: format!(
                        "CI job `{}` runs `rook-quality -- check-all` without `pip install ... {pkg}`",
                        job.id
                    ),
                });
            }
        }
        for tool in CHECK_ALL_REQUIRED_TOOLS {
            if !job.body.contains(tool) {
                return Err(RookError::ToolQualityGate {
                    tool: "ci-workflow-audit",
                    message: format!(
                        "CI job `{}` runs `rook-quality -- check-all` without provisioning `{tool}`",
                        job.id
                    ),
                });
            }
        }
    }
    if job.body.contains("./scripts/") && !job.body.contains("actions/checkout@") {
        return Err(RookError::ToolQualityGate {
            tool: "ci-workflow-audit",
            message: format!(
                "CI job `{}` invokes `./scripts/` without `actions/checkout@`",
                job.id
            ),
        });
    }
    Ok(())
}

/// Audits a CI workflow `YAML` string against all job-provisioning and shell-manifest invariants.
///
/// # Arguments
/// * `yaml_text` - Raw `UTF-8` contents of `.github/workflows/ci.yml`.
///
/// # Returns
/// [`CiWorkflowAuditReport`] summarizing audited job and shell-script counts.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on any missing job, missing `pip`/binary dependency,
/// missing `actions/checkout@`, or untracked shell script in `lint`.
pub fn audit_ci_workflow_str(yaml_text: &str) -> RookResult<CiWorkflowAuditReport> {
    let jobs = parse_ci_jobs(yaml_text)?;
    for job in &jobs {
        audit_job_invariants(job)?;
    }
    let Some(lint_job) = jobs.iter().find(|j| j.id == "lint") else {
        return Err(RookError::ToolQualityGate {
            tool: "ci-workflow-audit",
            message: "CI workflow is missing required `lint` job".to_owned(),
        });
    };
    let mut shell_scripts_verified: usize = 0;
    for sh_rel in REPO_SHELL_TARGETS.iter().chain(REPO_SHELL_TESTS.iter()) {
        if !lint_job.body.contains(sh_rel) {
            return Err(RookError::ToolQualityGate {
                tool: "ci-workflow-audit",
                message: format!("CI `lint` job is missing tracked shell script `{sh_rel}`"),
            });
        }
        shell_scripts_verified = shell_scripts_verified.saturating_add(1);
    }
    Ok(CiWorkflowAuditReport {
        jobs_checked: jobs.len(),
        shell_scripts_verified,
    })
}

/// Reads and audits `.github/workflows/ci.yml` at `workflow_path`.
///
/// # Arguments
/// * `workflow_path` - Filesystem path to the CI workflow `YAML` file.
///
/// # Returns
/// [`CiWorkflowAuditReport`] when all CI workflow invariants hold.
///
/// # Errors
/// Returns [`RookError::Io`] if `workflow_path` cannot be read, or
/// [`RookError::ToolQualityGate`] if any CI workflow invariant is violated.
pub fn audit_ci_workflow_file(workflow_path: &Path) -> RookResult<CiWorkflowAuditReport> {
    let yaml_text = fs::read_to_string(workflow_path)
        .map_err(|err| RookError::io_with_path(workflow_path, err))?;
    audit_ci_workflow_str(&yaml_text)
}
