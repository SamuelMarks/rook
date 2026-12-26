// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 03–11 conformance verification tests for `rook-eval`.

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_lit::{parse_lit_directives, verify_filecheck};
use std::fs;
use std::path::{Path, PathBuf};

/// Recursively collects `.R` files under `dir` in deterministic sorted order.
///
/// # Arguments
/// * `dir` - Directory to scan.
/// * `out` - Output list of `.R` file paths.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError::Io`] if directory traversal fails.
fn collect_r_files(dir: &Path, out: &mut Vec<PathBuf>) -> RookResult<()> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| RookError::io_with_path(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_r_files(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("R") {
            out.push(path);
        }
    }
    Ok(())
}

/// Executes all 99 `.R` conformance files across Domains 03 through 11 against [`RSession`]
/// and verifies every `FileCheck` assertion.
///
/// # Returns
/// `Ok(())` when every Domain 03–11 conformance script passes `FileCheck`.
///
/// # Errors
/// Returns [`RookError`] if file discovery fails or any conformance check fails.
#[test]
fn domains_03_to_11_conformance_suites_pass_100_percent() -> RookResult<()> {
    let conf_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance");
    let domains = [
        "03_scalars",
        "04_vectors",
        "05_subsetting",
        "06_arrays",
        "07_closures_promises",
        "08_nse",
        "09_control_conditions",
        "10_oop",
        "11_cow_memory",
    ];

    let mut files = Vec::new();
    for dom in domains {
        collect_r_files(&conf_root.join(dom), &mut files)?;
    }
    ensure(
        files.len() >= 99,
        "expected all 99 Domain 03-11 .R conformance files",
    )?;

    let mut failures = Vec::new();
    for path in &files {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let spec = parse_lit_directives(path, &src)?;
        let mut session = RSession::default();
        match session.eval_source(FileId::MIN, &src) {
            Ok(_) => {
                let stdout = session.take_stdout();
                if let Err(err) = verify_filecheck(path, &spec.checks, &stdout) {
                    failures.push(format!("{}: {err}", path.display()));
                }
            }
            Err(err) => {
                failures.push(format!("{}: eval error: {err}", path.display()));
            }
        }
    }

    ensure(
        failures.is_empty(),
        &format!(
            "{} conformance failure(s): {}",
            failures.len(),
            failures.join(" | ")
        ),
    )
}
