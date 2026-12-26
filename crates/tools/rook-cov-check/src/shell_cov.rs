// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cross-platform `*.sh` 100.00% function, line, and branch coverage verifier (`rook-cov-check::shell_cov`).
//!
//! Provides both a strongly-typed JSON report schema ([`ShellCoverageReport`]) and a pure-Rust
//! POSIX/Bash AST probe instrumenter ([`trace_and_verify_shell_suite`]) enforcing exact 100.00%
//! function, statement-line, and true/false decision-branch coverage without `ptrace` or `kcov`.

use crate::{CoverageMetricKind, CoverageSummary, MetricCounts};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic nonce preventing temporary staging directory collisions across parallel tests.
static STAGE_NONCE: AtomicU64 = AtomicU64::new(1);

/// Strongly-typed JSON coverage report for a suite of `*.sh` scripts.
#[derive(Deserialize)]
pub struct ShellCoverageReport {
    /// Per-script function, line, and branch coverage records.
    pub files: Vec<ShellFileCoverage>,
}

impl ShellCoverageReport {
    /// Formats this [`ShellCoverageReport`] into deterministic JSON without fallible `Result` branches.
    ///
    /// # Returns
    /// UTF-8 JSON representation parseable by [`verify_shell_coverage_json`].
    #[must_use]
    pub fn to_json_string(&self) -> String {
        let mut buf = String::from("{\"files\":[");
        for (idx, file) in self.files.iter().enumerate() {
            if idx > 0 {
                buf.push(',');
            }
            buf.push_str("{\"path\":\"");
            push_json_escaped(&mut buf, &file.path);
            buf.push_str("\",\"functions_total\":");
            buf.push_str(&file.functions_total.to_string());
            buf.push_str(",\"functions_covered\":");
            buf.push_str(&file.functions_covered.to_string());
            buf.push_str(",\"lines_total\":");
            buf.push_str(&file.lines_total.to_string());
            buf.push_str(",\"lines_covered\":");
            buf.push_str(&file.lines_covered.to_string());
            buf.push_str(",\"branches_total\":");
            buf.push_str(&file.branches_total.to_string());
            buf.push_str(",\"branches_covered\":");
            buf.push_str(&file.branches_covered.to_string());
            buf.push_str(",\"missed\":[");
            for (m_idx, item) in file.missed.iter().enumerate() {
                if m_idx > 0 {
                    buf.push(',');
                }
                buf.push('"');
                push_json_escaped(&mut buf, item);
                buf.push('"');
            }
            buf.push_str("]}");
        }
        buf.push_str("]}\n");
        buf
    }
}

/// Appends JSON-escaped characters of `raw` (`\` and `"`) into `buf`.
///
/// # Arguments
/// * `buf` - Destination JSON string buffer.
/// * `raw` - Raw string slice to escape.
fn push_json_escaped(buf: &mut String, raw: &str) {
    for ch in raw.chars() {
        if ch == '\\' || ch == '"' {
            buf.push('\\');
        }
        buf.push(ch);
    }
}

/// Coverage record for a single `*.sh` script inside [`ShellCoverageReport`].
#[derive(Clone, Deserialize)]
pub struct ShellFileCoverage {
    /// Relative or logical path of the measured `*.sh` script.
    pub path: String,
    /// Total defined shell functions.
    pub functions_total: u64,
    /// Executed shell functions.
    pub functions_covered: u64,
    /// Total executable statement lines inside functions.
    pub lines_total: u64,
    /// Executed statement lines.
    pub lines_covered: u64,
    /// Total true/false `if`/`elif`/`case` decision branches.
    pub branches_total: u64,
    /// Executed decision branches.
    pub branches_covered: u64,
    /// Human-readable descriptions of any uncovered functions, lines, or branches.
    #[serde(default)]
    pub missed: Vec<String>,
}

impl ShellFileCoverage {
    /// Checks whether all functions, lines, and branches in this script achieved 100.00% coverage.
    ///
    /// # Returns
    /// `true` when every count matches its total and `missed` is empty.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        let fn_ok = self.functions_covered == self.functions_total;
        let ln_ok = self.lines_covered == self.lines_total;
        let br_ok = self.branches_covered == self.branches_total;
        fn_ok && ln_ok && br_ok && self.missed.is_empty()
    }
}

/// Reads a [`ShellCoverageReport`] JSON file from `json_path` and enforces 100.00% coverage.
///
/// # Arguments
/// * `json_path` - Path to the exported shell coverage JSON file.
///
/// # Returns
/// Verified [`CoverageSummary`] when every function, line, and branch across all files is covered.
///
/// # Errors
/// Returns [`RookError::Io`] on read failure or [`RookError::ShellQualityGate`] on violation.
pub fn verify_shell_coverage_file(json_path: &Path) -> RookResult<CoverageSummary> {
    let raw = fs::read_to_string(json_path).map_err(|e| RookError::io_with_path(json_path, e))?;
    verify_shell_coverage_json(&raw)
}

/// Parses a [`ShellCoverageReport`] JSON string and enforces 100.00% function, line, and branch coverage.
///
/// # Arguments
/// * `json_text` - Raw UTF-8 JSON serialized from [`ShellCoverageReport`].
///
/// # Returns
/// Verified [`CoverageSummary`] when zero functions, lines, or branches are missed.
///
/// # Errors
/// Returns [`RookError::ShellQualityGate`] if JSON is invalid, `files` is empty, `functions_total == 0`,
/// or any script has `covered < total` or non-empty `missed`.
pub fn verify_shell_coverage_json(json_text: &str) -> RookResult<CoverageSummary> {
    let report: ShellCoverageReport =
        serde_json::from_str(json_text).map_err(|err| RookError::ShellQualityGate {
            stage: "coverage",
            detail: format!("invalid shell coverage JSON: {err}"),
        })?;

    if report.files.is_empty() {
        return Err(RookError::ShellQualityGate {
            stage: "coverage",
            detail: "shell coverage report contains 0 target scripts".to_owned(),
        });
    }

    let mut fn_tot: u64 = 0;
    let mut fn_cov: u64 = 0;
    let mut ln_tot: u64 = 0;
    let mut ln_cov: u64 = 0;
    let mut br_tot: u64 = 0;
    let mut br_cov: u64 = 0;
    let mut failures = Vec::new();

    for f in &report.files {
        fn_tot = fn_tot.saturating_add(f.functions_total);
        fn_cov = fn_cov.saturating_add(f.functions_covered);
        ln_tot = ln_tot.saturating_add(f.lines_total);
        ln_cov = ln_cov.saturating_add(f.lines_covered);
        br_tot = br_tot.saturating_add(f.branches_total);
        br_cov = br_cov.saturating_add(f.branches_covered);

        if !f.is_complete() {
            failures.push(format!(
                "{} (fn {}/{}, lines {}/{}, branches {}/{}: [{}])",
                f.path,
                f.functions_covered,
                f.functions_total,
                f.lines_covered,
                f.lines_total,
                f.branches_covered,
                f.branches_total,
                f.missed.join(", ")
            ));
        }
    }

    if fn_tot == 0 {
        return Err(RookError::ShellQualityGate {
            stage: "coverage",
            detail: "shell coverage report measured 0 functions".to_owned(),
        });
    }
    if ln_tot == 0 {
        return Err(RookError::ShellQualityGate {
            stage: "coverage",
            detail: "shell coverage report measured 0 lines".to_owned(),
        });
    }

    if !failures.is_empty() {
        return Err(RookError::ShellQualityGate {
            stage: "coverage",
            detail: format!("shell coverage below 100%: {}", failures.join("; ")),
        });
    }

    Ok(CoverageSummary {
        functions: MetricCounts {
            kind: CoverageMetricKind::Functions,
            count: fn_tot,
            covered: fn_cov,
        },
        lines: MetricCounts {
            kind: CoverageMetricKind::Lines,
            count: ln_tot,
            covered: ln_cov,
        },
        regions: MetricCounts {
            kind: CoverageMetricKind::Regions,
            count: ln_tot,
            covered: ln_cov,
        },
        branches: MetricCounts {
            kind: CoverageMetricKind::Branches,
            count: br_tot,
            covered: br_cov,
        },
    })
}

/// Registered probe metadata for one instrumented `*.sh` target file.
pub struct InstrumentedScriptMeta {
    /// Relative path from workspace root (e.g. `"benches/run_benchmarks.sh"`).
    pub rel_path: String,
    /// `(probe_id, fn_name, line_1based)` for every shell function.
    pub functions: Vec<(String, String, usize)>,
    /// `(probe_id, line_1based)` for every executable statement line.
    pub lines: Vec<(String, usize)>,
    /// `(probe_id, label)` for every `if`/`elif` true/false arm and `case` pattern arm.
    pub branches: Vec<(String, String)>,
}

/// Active `if` / `elif` chain frame inside a shell function body.
struct IfChainState {
    /// Ordered `BR:<file>:<line>` base IDs for the opening `if` and any subsequent `elif` arms.
    chain_ids: Vec<String>,
    /// Whether an explicit `else` clause was encountered before `fi`.
    saw_else: bool,
}

/// Mutable block nesting state tracked while instrumenting a shell function body.
#[derive(Default)]
struct FnBlockState {
    /// Nested `if` / `elif` / `else` / `fi` stack.
    if_stack: Vec<IfChainState>,
    /// Nesting depth of `case ... in` / `esac` blocks (`> 0` when inside `case`).
    case_depth: usize,
    /// Total compound-block depth (`if` + `case` + `while`/`for`) preventing inner `}` misdetection.
    compound_depth: usize,
}

/// Writes `contents` to `root.join(rel_path)`, creating intermediate subdirectories if present.
///
/// # Arguments
/// * `root` - Base directory that already exists.
/// * `rel_path` - Relative file path beneath `root`.
/// * `contents` - UTF-8 file payload to write.
///
/// # Returns
/// Full written destination path on success.
///
/// # Errors
/// Returns [`RookError::Io`] if creating subdirectories or writing the file fails.
fn write_staged_file(
    root: &Path,
    rel_path: &str,
    contents: &str,
) -> RookResult<std::path::PathBuf> {
    let parent = rel_path
        .rsplit_once('/')
        .map_or_else(|| root.to_path_buf(), |(dir_part, _)| root.join(dir_part));
    fs::create_dir_all(parent)?;
    let dst = root.join(rel_path);
    fs::write(&dst, contents)?;
    Ok(dst)
}

/// Instruments `target_rel_paths` under `workspace_root` using an automatic unique temp staging dir.
///
/// # Arguments
/// * `workspace_root` - Workspace directory containing the target and test `.sh` scripts.
/// * `target_rel_paths` - Relative paths of production `.sh` scripts to instrument.
/// * `test_rel_paths` - Relative paths of `.sh` test scripts to execute against the staged mirror.
/// * `shell_program` - POSIX/Bash interpreter (`"bash"` or `"sh"`).
/// * `json_out` - Optional destination path to persist the resulting [`ShellCoverageReport`] JSON.
///
/// # Returns
/// Verified [`CoverageSummary`] when all tests exit `0` and 100.00% of functions, lines, and branches hit.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem errors or [`RookError::ShellQualityGate`] if any test fails
/// or any function, line, or branch is uncovered.
pub fn trace_and_verify_shell_suite(
    workspace_root: &Path,
    target_rel_paths: &[&str],
    test_rel_paths: &[&str],
    shell_program: &str,
    json_out: Option<&Path>,
) -> RookResult<CoverageSummary> {
    let nonce = STAGE_NONCE.fetch_add(1, Ordering::Relaxed);
    let stage_dir =
        std::env::temp_dir().join(format!("rook_sh_cov_{}_{nonce}", std::process::id()));
    let _ = fs::remove_dir_all(&stage_dir);
    let res = trace_and_verify_shell_suite_in_dir(
        &stage_dir,
        workspace_root,
        target_rel_paths,
        test_rel_paths,
        shell_program,
        json_out,
    );
    let _ = fs::remove_dir_all(&stage_dir);
    res
}

/// Instruments `target_rel_paths` into `stage_dir`, runs `test_rel_paths`, and verifies 100.00% coverage.
///
/// # Arguments
/// * `stage_dir` - Explicit staging directory path for instrumented scripts and `trace.log`.
/// * `workspace_root` - Workspace directory containing the target and test `.sh` scripts.
/// * `target_rel_paths` - Relative paths of production `.sh` scripts to instrument.
/// * `test_rel_paths` - Relative paths of `.sh` test scripts to execute.
/// * `shell_program` - POSIX/Bash interpreter (`"bash"` or `"sh"`).
/// * `json_out` - Optional destination path to persist the resulting [`ShellCoverageReport`] JSON.
///
/// # Returns
/// Verified [`CoverageSummary`] when all tests exit `0` and 100.00% of functions, lines, and branches hit.
///
/// # Errors
/// Returns [`RookError::Io`] on filesystem errors or [`RookError::ShellQualityGate`] on test/coverage failure.
pub fn trace_and_verify_shell_suite_in_dir(
    stage_dir: &Path,
    workspace_root: &Path,
    target_rel_paths: &[&str],
    test_rel_paths: &[&str],
    shell_program: &str,
    json_out: Option<&Path>,
) -> RookResult<CoverageSummary> {
    let trace_file = write_staged_file(stage_dir, "trace.log", "")?;

    let mut metas = Vec::with_capacity(target_rel_paths.len());
    for (file_idx, &rel) in target_rel_paths.iter().enumerate() {
        let src_path = workspace_root.join(rel);
        let raw = fs::read_to_string(&src_path)?;
        let (instrumented_src, meta) = instrument_shell_source(file_idx, rel, &raw);
        let _ = write_staged_file(stage_dir, rel, &instrumented_src)?;
        metas.push(meta);
    }

    for &test_rel in test_rel_paths {
        let src_test = workspace_root.join(test_rel);
        let raw_test = fs::read_to_string(&src_test)?;
        let dst_test = write_staged_file(stage_dir, test_rel, &raw_test)?;

        let output = Command::new(shell_program)
            .arg(&dst_test)
            .current_dir(stage_dir)
            .env("ROOK_SH_TRACE_FILE", &trace_file)
            .env("ROOK_SH_WORKSPACE_ROOT", workspace_root)
            .output()?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
            return Err(RookError::ShellQualityGate {
                stage: "test",
                detail: format!("shell test `{test_rel}` failed: {stderr}"),
            });
        }
    }

    let trace_raw = fs::read_to_string(&trace_file)?;

    let hits: BTreeSet<&str> = trace_raw.lines().map(str::trim).collect();
    let report = build_shell_report(&metas, &hits);
    let serialized = report.to_json_string();
    if let Some(out_path) = json_out {
        fs::write(out_path, &serialized)?;
    }
    verify_shell_coverage_json(&serialized)
}

/// Aggregates recorded trace IDs against `metas` into a [`ShellCoverageReport`].
///
/// # Arguments
/// * `metas` - Probe metadata per instrumented target script.
/// * `hits` - Set of executed probe tokens read from `ROOK_SH_TRACE_FILE`.
///
/// # Returns
/// Populated [`ShellCoverageReport`].
fn build_shell_report(
    metas: &[InstrumentedScriptMeta],
    hits: &BTreeSet<&str>,
) -> ShellCoverageReport {
    let mut files = Vec::with_capacity(metas.len());
    for meta in metas {
        let mut missed = Vec::new();
        let mut fn_cov: u64 = 0;
        for (id, fname, line_no) in &meta.functions {
            if hits.contains(id.as_str()) {
                fn_cov = fn_cov.saturating_add(1);
            } else {
                missed.push(format!("fn {fname}@{line_no}"));
            }
        }
        let mut ln_cov: u64 = 0;
        for (id, line_no) in &meta.lines {
            if hits.contains(id.as_str()) {
                ln_cov = ln_cov.saturating_add(1);
            } else {
                missed.push(format!("line {line_no}"));
            }
        }
        let mut br_cov: u64 = 0;
        for (id, label) in &meta.branches {
            if hits.contains(id.as_str()) {
                br_cov = br_cov.saturating_add(1);
            } else {
                missed.push(format!("branch {label}"));
            }
        }
        files.push(ShellFileCoverage {
            path: meta.rel_path.clone(),
            functions_total: u64::try_from(meta.functions.len()).unwrap_or(0),
            functions_covered: fn_cov,
            lines_total: u64::try_from(meta.lines.len()).unwrap_or(0),
            lines_covered: ln_cov,
            branches_total: u64::try_from(meta.branches.len()).unwrap_or(0),
            branches_covered: br_cov,
            missed,
        });
    }
    ShellCoverageReport { files }
}

/// Injects `FN`, `LN`, and `BR` trace probes into a single POSIX/Bash script buffer.
///
/// # Arguments
/// * `file_idx` - Unique numeric index of the target file in the suite.
/// * `rel_path` - Relative path label stored in metadata.
/// * `source` - Original UTF-8 shell script source.
///
/// # Returns
/// `(instrumented_source_string, InstrumentedScriptMeta)`.
#[must_use]
pub fn instrument_shell_source(
    file_idx: usize,
    rel_path: &str,
    source: &str,
) -> (String, InstrumentedScriptMeta) {
    let mut out = String::with_capacity(source.len().saturating_mul(2));
    let mut meta = InstrumentedScriptMeta {
        rel_path: rel_path.to_owned(),
        functions: Vec::new(),
        lines: Vec::new(),
        branches: Vec::new(),
    };
    let mut in_fn = false;
    let mut state = FnBlockState::default();
    let mut continuation = false;

    for (zero_idx, raw_line) in source.lines().enumerate() {
        let line_no = zero_idx.saturating_add(1);
        let t = raw_line.trim();

        if continuation {
            out.push_str(raw_line);
            out.push('\n');
            continuation = t.ends_with('\\');
            continue;
        }

        if let Some(fn_name) = parse_sh_fn_header(t) {
            in_fn = true;
            state = FnBlockState::default();
            let fn_id = format!("FN:{file_idx}:{line_no}");
            meta.functions.push((fn_id.clone(), fn_name, line_no));
            out.push_str(raw_line);
            out.push('\n');
            push_probe(&mut out, &fn_id);
            continue;
        }

        if in_fn && t == "}" && state.compound_depth == 0 {
            in_fn = false;
            out.push_str(raw_line);
            out.push('\n');
            continue;
        }

        if !in_fn || t.is_empty() || t.starts_with('#') {
            out.push_str(raw_line);
            out.push('\n');
            continuation = !t.starts_with('#') && t.ends_with('\\');
            continue;
        }

        process_fn_body_line(
            (file_idx, line_no),
            (raw_line, t),
            &mut state,
            &mut meta,
            &mut out,
        );
        continuation = t.ends_with('\\');
    }

    (out, meta)
}

/// Emits probes for `if` / `elif` / `else` / `fi` lines when `t` matches an `if`-chain keyword.
///
/// # Arguments
/// * `loc` - `(file_idx, line_no)` file index and 1-based line number.
/// * `line_pair` - `(raw_line, t)` untrimmed and trimmed source lines.
/// * `state` - Mutable [`FnBlockState`].
/// * `meta` - Mutable probe metadata accumulator.
/// * `out` - Mutable instrumented script buffer.
///
/// # Returns
/// `true` if `t` was handled as an `if` / `elif` / `else` / `fi` line, otherwise `false`.
fn try_process_if_chain_line(
    loc: (usize, usize),
    line_pair: (&str, &str),
    state: &mut FnBlockState,
    meta: &mut InstrumentedScriptMeta,
    out: &mut String,
) -> bool {
    let (file_idx, line_no) = loc;
    let (raw_line, t) = line_pair;
    if t.starts_with("if ") && t.ends_with("; then") {
        let ln_id = register_line(file_idx, line_no, meta);
        push_probe(out, &ln_id);
        let br_base = register_if_branches(file_idx, line_no, meta);
        out.push_str(raw_line);
        out.push('\n');
        push_probe(out, &format!("{br_base}:T"));
        state.if_stack.push(IfChainState {
            chain_ids: vec![br_base],
            saw_else: false,
        });
        state.compound_depth = state.compound_depth.saturating_add(1);
        return true;
    }
    if t.starts_with("elif ") && t.ends_with("; then") {
        let next_base = register_if_branches(file_idx, line_no, meta);
        out.push_str(raw_line);
        out.push('\n');
        let ln_id = register_line(file_idx, line_no, meta);
        push_probe(out, &ln_id);
        if let Some(top) = state.if_stack.last_mut() {
            for prev in &top.chain_ids {
                push_probe(out, &format!("{prev}:F"));
            }
            top.chain_ids.push(next_base.clone());
        }
        push_probe(out, &format!("{next_base}:T"));
        return true;
    }
    if t == "else" {
        out.push_str(raw_line);
        out.push('\n');
        if let Some(top) = state.if_stack.last_mut() {
            top.saw_else = true;
            for prev in &top.chain_ids {
                push_probe(out, &format!("{prev}:F"));
            }
        }
        return true;
    }
    if t == "fi" {
        if let Some(popped) = state.if_stack.pop() {
            state.compound_depth = state.compound_depth.saturating_sub(1);
            if !popped.saw_else {
                out.push_str("else\n");
                for prev in &popped.chain_ids {
                    push_probe(out, &format!("{prev}:F"));
                }
            }
        }
        out.push_str(raw_line);
        out.push('\n');
        return true;
    }
    false
}

/// Processes and instruments a single non-blank, non-comment line inside a shell function body.
///
/// # Arguments
/// * `loc` - `(file_idx, line_no)` file index and 1-based line number.
/// * `line_pair` - `(raw_line, t)` untrimmed and trimmed source lines.
/// * `state` - Mutable [`FnBlockState`] inside the current function.
/// * `meta` - Mutable probe metadata accumulator.
/// * `out` - Mutable instrumented script buffer.
fn process_fn_body_line(
    loc: (usize, usize),
    line_pair: (&str, &str),
    state: &mut FnBlockState,
    meta: &mut InstrumentedScriptMeta,
    out: &mut String,
) {
    let (file_idx, line_no) = loc;
    let (raw_line, t) = line_pair;
    if try_process_if_chain_line(loc, line_pair, state, meta, out) {
        return;
    }
    if t.starts_with("case ") && t.ends_with(" in") {
        let ln_id = register_line(file_idx, line_no, meta);
        push_probe(out, &ln_id);
        state.case_depth = state.case_depth.saturating_add(1);
        state.compound_depth = state.compound_depth.saturating_add(1);
        out.push_str(raw_line);
        out.push('\n');
        return;
    }
    if t == "esac" {
        state.case_depth = state.case_depth.saturating_sub(1);
        state.compound_depth = state.compound_depth.saturating_sub(1);
        out.push_str(raw_line);
        out.push('\n');
        return;
    }
    if (t.starts_with("while ") || t.starts_with("for ")) && t.ends_with("; do") {
        let ln_id = register_line(file_idx, line_no, meta);
        push_probe(out, &ln_id);
        state.compound_depth = state.compound_depth.saturating_add(1);
        out.push_str(raw_line);
        out.push('\n');
        return;
    }
    if t == "done" || t == ";;" {
        if t == "done" {
            state.compound_depth = state.compound_depth.saturating_sub(1);
        }
        out.push_str(raw_line);
        out.push('\n');
        return;
    }
    if state.case_depth > 0 && is_case_pattern_header(t) {
        let arm_id = format!("BR:{file_idx}:{line_no}:CASE");
        meta.branches
            .push((arm_id.clone(), format!("case@{line_no}")));
        out.push_str(raw_line);
        out.push('\n');
        push_probe(out, &arm_id);
        return;
    }

    let ln_id = register_line(file_idx, line_no, meta);
    push_probe(out, &ln_id);
    out.push_str(raw_line);
    out.push('\n');
}

/// Appends a POSIX shell trace probe line writing `token` to `ROOK_SH_TRACE_FILE`.
///
/// # Arguments
/// * `out` - Mutable instrumented script buffer.
/// * `token` - Probe identifier string (`FN:...`, `LN:...`, or `BR:...`).
fn push_probe(out: &mut String, token: &str) {
    out.push_str("printf '%s\\n' '");
    out.push_str(token);
    out.push_str("' >> \"${ROOK_SH_TRACE_FILE}\"\n");
}

/// Registers an executable line probe in `meta` and returns its `LN:...` token.
///
/// # Arguments
/// * `file_idx` - File index.
/// * `line_no` - One-based line number.
/// * `meta` - Mutable metadata accumulator.
///
/// # Returns
/// Registered `LN:<file>:<line>` string.
fn register_line(file_idx: usize, line_no: usize, meta: &mut InstrumentedScriptMeta) -> String {
    let id = format!("LN:{file_idx}:{line_no}");
    meta.lines.push((id.clone(), line_no));
    id
}

/// Registers true (`:T`) and false (`:F`) decision branches for an `if` at `line_no`.
///
/// # Arguments
/// * `file_idx` - File index.
/// * `line_no` - One-based line number.
/// * `meta` - Mutable metadata accumulator.
///
/// # Returns
/// Base branch identifier `BR:<file>:<line>`.
fn register_if_branches(
    file_idx: usize,
    line_no: usize,
    meta: &mut InstrumentedScriptMeta,
) -> String {
    let base = format!("BR:{file_idx}:{line_no}");
    meta.branches
        .push((format!("{base}:T"), format!("{line_no}:true")));
    meta.branches
        .push((format!("{base}:F"), format!("{line_no}:false")));
    base
}

/// Parses `<fn_name>() {` POSIX/Bash function headers.
///
/// # Arguments
/// * `trimmed` - Trimmed source line.
///
/// # Returns
/// `Some(function_name)` when `trimmed` opens a named shell function, otherwise `None`.
fn parse_sh_fn_header(trimmed: &str) -> Option<String> {
    let ident = trimmed.strip_suffix("() {")?.trim();
    let valid_start = ident
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_');
    let valid_all = valid_start
        && ident
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
    valid_all.then(|| ident.to_owned())
}

/// Recognizes standalone `case` arm headers such as `wasip1)` or `--warmup)` (excluding `$(...)` and `=`).
///
/// # Arguments
/// * `trimmed` - Trimmed line inside a `case ... in` block.
///
/// # Returns
/// `true` when `trimmed` is a pattern arm header ending in `)`.
fn is_case_pattern_header(trimmed: &str) -> bool {
    trimmed.ends_with(')') && !trimmed.contains("$(") && !trimmed.contains('=')
}
