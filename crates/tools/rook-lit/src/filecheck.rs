// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core `FileCheck` verification engine evaluating [`CheckDirective`] sequences.
//!
//! Evaluates `CHECK`, `CHECK-LABEL`, `CHECK-NEXT`, `CHECK-SAME`, `CHECK-NOT`, and
//! `CHECK-DAG` assertions with `[[VAR:regex]]` captures and `[[VAR]]` backreferences.

use crate::directives::{CheckDirective, CheckKind};
use crate::pattern::compile_pattern;
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::path::Path;

/// Cursor tracking the line and column byte offset of the latest positive match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct MatchPos {
    /// Zero-based line index into the split input lines.
    line: usize,
    /// Zero-based byte column within `lines[line]`.
    col: usize,
}

/// Verifies all `checks` in order against `input` text.
///
/// # Arguments
/// * `path` - Originating test file path for error reporting.
/// * `checks` - Slice of parsed [`CheckDirective`] entries.
/// * `input` - Combined command output text to verify.
///
/// # Returns
/// `Ok(())` when all positive, positional, DAG, and negative assertions hold.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] with line-annotated context on the first violation.
pub fn verify_filecheck(path: &Path, checks: &[CheckDirective], input: &str) -> RookResult<()> {
    let lines: Vec<&str> = input.lines().collect();
    let mut cursor = MatchPos { line: 0, col: 0 };
    let mut has_prior_match = false;
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut pending_nots: Vec<&CheckDirective> = Vec::new();

    let mut idx: usize = 0;
    while let Some(directive) = checks.get(idx) {
        match directive.kind {
            CheckKind::CheckNot => {
                pending_nots.push(directive);
                idx = idx.saturating_add(1);
            }
            CheckKind::CheckDag => {
                let dag_end_idx = collect_dag_group_end(checks, idx);
                let dag_slice = checks.get(idx..dag_end_idx).unwrap_or(&[]);
                let farthest =
                    verify_dag_group(path, dag_slice, &pending_nots, &lines, cursor, &mut vars)?;
                pending_nots.clear();
                cursor = farthest;
                has_prior_match = true;
                idx = dag_end_idx;
            }
            CheckKind::Check | CheckKind::CheckLabel => {
                let (match_start, match_end) =
                    find_from_cursor(path, directive, &lines, cursor, &mut vars)?;
                verify_pending_nots(path, &pending_nots, &lines, cursor, match_start, &vars)?;
                pending_nots.clear();
                cursor = match_end;
                has_prior_match = true;
                idx = idx.saturating_add(1);
            }
            CheckKind::CheckNext => {
                if !has_prior_match {
                    return Err(RookError::LitCheckFailure {
                        path: path.to_path_buf(),
                        message: format!(
                            "line {}: `CHECK-NEXT` cannot appear before a positive match",
                            directive.line_number
                        ),
                    });
                }
                let target_line = cursor.line.saturating_add(1);
                let (match_start, match_end) =
                    match_on_exact_line(path, directive, &lines, target_line, 0, &mut vars)?;
                verify_pending_nots(path, &pending_nots, &lines, cursor, match_start, &vars)?;
                pending_nots.clear();
                cursor = match_end;
                idx = idx.saturating_add(1);
            }
            CheckKind::CheckSame => {
                if !has_prior_match {
                    return Err(RookError::LitCheckFailure {
                        path: path.to_path_buf(),
                        message: format!(
                            "line {}: `CHECK-SAME` cannot appear before a positive match",
                            directive.line_number
                        ),
                    });
                }
                let (match_start, match_end) = match_on_exact_line(
                    path,
                    directive,
                    &lines,
                    cursor.line,
                    cursor.col,
                    &mut vars,
                )?;
                verify_pending_nots(path, &pending_nots, &lines, cursor, match_start, &vars)?;
                pending_nots.clear();
                cursor = match_end;
                idx = idx.saturating_add(1);
            }
        }
    }

    let eof_pos = MatchPos {
        line: lines.len(),
        col: 0,
    };
    verify_pending_nots(path, &pending_nots, &lines, cursor, eof_pos, &vars)
}

/// Computes the exclusive ending slice index of a contiguous `CHECK-DAG` run starting at `start`.
///
/// # Arguments
/// * `checks` - Complete directive list.
/// * `start` - Index of the first `CHECK-DAG` directive.
///
/// # Returns
/// Exclusive index where the `CHECK-DAG` run ends.
fn collect_dag_group_end(checks: &[CheckDirective], start: usize) -> usize {
    let mut end = start;
    while let Some(d) = checks.get(end) {
        if d.kind != CheckKind::CheckDag {
            break;
        }
        end = end.saturating_add(1);
    }
    end
}

/// Evaluates a contiguous batch of `CHECK-DAG` directives starting from `base_cursor`.
///
/// # Arguments
/// * `path` - Test file path for diagnostics.
/// * `dag_group` - Non-empty slice of `CHECK-DAG` directives.
/// * `pending_nots` - Buffered `CHECK-NOT` directives preceding the `DAG` group.
/// * `lines` - Input lines being checked.
/// * `base_cursor` - Starting cursor position for every member of the `DAG` group.
/// * `vars` - Mutable variable bindings table.
///
/// # Returns
/// Farthest ending [`MatchPos`] across all matched `CHECK-DAG` directives.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if any `CHECK-DAG` fails to match or any
/// preceding `CHECK-NOT` matches before the `DAG` group finishes.
fn verify_dag_group(
    path: &Path,
    dag_group: &[CheckDirective],
    pending_nots: &[&CheckDirective],
    lines: &[&str],
    base_cursor: MatchPos,
    vars: &mut BTreeMap<String, String>,
) -> RookResult<MatchPos> {
    let mut farthest = base_cursor;
    for dag in dag_group {
        let (_start, end) = find_from_cursor(path, dag, lines, base_cursor, vars)?;
        if end > farthest {
            farthest = end;
        }
    }
    verify_pending_nots(path, pending_nots, lines, base_cursor, farthest, vars)?;
    Ok(farthest)
}

/// Searches forward from `cursor` across `lines` for `directive`, returning `(start, end)`.
///
/// # Arguments
/// * `path` - Test file path for diagnostics.
/// * `directive` - Positive `CHECK` / `CHECK-LABEL` / `CHECK-DAG` directive.
/// * `lines` - Split input lines.
/// * `cursor` - Earliest allowed starting position.
/// * `vars` - Mutable variable bindings table.
///
/// # Returns
/// `(match_start, match_end)` positions when found.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if `directive` is not found at or after `cursor`.
fn find_from_cursor(
    path: &Path,
    directive: &CheckDirective,
    lines: &[&str],
    cursor: MatchPos,
    vars: &mut BTreeMap<String, String>,
) -> RookResult<(MatchPos, MatchPos)> {
    let compiled = compile_pattern(path, &directive.pattern, vars)?;
    for (offset, &line_str) in lines.get(cursor.line..).unwrap_or(&[]).iter().enumerate() {
        let line_idx = cursor.line.saturating_add(offset);
        let start_col = if offset == 0 { cursor.col } else { 0 };
        let tail = line_str.get(start_col..).unwrap_or("");
        if let Some((rel_start, rel_end)) = compiled.find_and_bind(tail, vars) {
            return Ok((
                MatchPos {
                    line: line_idx,
                    col: start_col.saturating_add(rel_start),
                },
                MatchPos {
                    line: line_idx,
                    col: start_col.saturating_add(rel_end),
                },
            ));
        }
    }
    Err(RookError::LitCheckFailure {
        path: path.to_path_buf(),
        message: format!(
            "line {}: expected `{}` not found from line {}",
            directive.line_number,
            directive.pattern,
            cursor.line.saturating_add(1)
        ),
    })
}

/// Matches `directive` strictly on `line_idx` starting at or after byte `min_col`.
///
/// # Arguments
/// * `path` - Test file path for diagnostics.
/// * `directive` - `CHECK-NEXT` or `CHECK-SAME` directive.
/// * `lines` - Split input lines.
/// * `line_idx` - Required 0-based line index.
/// * `min_col` - Minimum byte column on `line_idx`.
/// * `vars` - Mutable variable bindings table.
///
/// # Returns
/// `(match_start, match_end)` positions on `line_idx`.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if `line_idx` is out of range or fails to match.
fn match_on_exact_line(
    path: &Path,
    directive: &CheckDirective,
    lines: &[&str],
    line_idx: usize,
    min_col: usize,
    vars: &mut BTreeMap<String, String>,
) -> RookResult<(MatchPos, MatchPos)> {
    let compiled = compile_pattern(path, &directive.pattern, vars)?;
    if let Some(&line_str) = lines.get(line_idx) {
        let tail = line_str.get(min_col..).unwrap_or("");
        if let Some((rel_start, rel_end)) = compiled.find_and_bind(tail, vars) {
            return Ok((
                MatchPos {
                    line: line_idx,
                    col: min_col.saturating_add(rel_start),
                },
                MatchPos {
                    line: line_idx,
                    col: min_col.saturating_add(rel_end),
                },
            ));
        }
    }
    Err(RookError::LitCheckFailure {
        path: path.to_path_buf(),
        message: format!(
            "line {}: `{}` did not match on output line {}",
            directive.line_number,
            directive.pattern,
            line_idx.saturating_add(1)
        ),
    })
}

/// Verifies that no buffered `CHECK-NOT` directive matches inside `[from, until)`.
///
/// # Arguments
/// * `path` - Test file path for diagnostics.
/// * `nots` - Buffered `CHECK-NOT` directives to enforce.
/// * `lines` - Split input lines.
/// * `from` - Inclusive start of the forbidden region.
/// * `until` - Exclusive end of the forbidden region.
/// * `vars` - Variable bindings snapshot used for backreferences inside `CHECK-NOT`.
///
/// # Returns
/// `Ok(())` when none of the `nots` match in `[from, until)`.
///
/// # Errors
/// Returns [`RookError::LitCheckFailure`] if any `CHECK-NOT` pattern matches in `[from, until)`.
fn verify_pending_nots(
    path: &Path,
    nots: &[&CheckDirective],
    lines: &[&str],
    from: MatchPos,
    until: MatchPos,
    vars: &BTreeMap<String, String>,
) -> RookResult<()> {
    for &not_dir in nots {
        let compiled = compile_pattern(path, &not_dir.pattern, vars)?;
        let mut scratch_vars = vars.clone();
        let end_line_inclusive = until.line.min(lines.len().saturating_sub(1));
        if lines.is_empty() {
            continue;
        }
        for line_idx in from.line..=end_line_inclusive {
            let line_str = lines.get(line_idx).copied().unwrap_or("");
            let seg_start = if line_idx == from.line { from.col } else { 0 };
            let seg_end = if line_idx == until.line {
                until.col.min(line_str.len())
            } else {
                line_str.len()
            };
            let segment = line_str.get(seg_start..seg_end).unwrap_or("");
            if compiled.find_and_bind(segment, &mut scratch_vars).is_some() {
                return Err(RookError::LitCheckFailure {
                    path: path.to_path_buf(),
                    message: format!(
                        "line {}: excluded `CHECK-NOT: {}` matched on output line {}",
                        not_dir.line_number,
                        not_dir.pattern,
                        line_idx.saturating_add(1)
                    ),
                });
            }
        }
    }
    Ok(())
}
