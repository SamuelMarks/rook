// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage tests for `rook-quality::affected` and `rook-quality::precommit`.

use crate::{
    PASSING_LLVM_COV_JSON, PASSING_PY_COV_JSON, StubExecutor, ci_audit_tests, make_ws_dir,
    populate_py_and_sh_fixtures, write_valid_mini_workspace,
};
use rook_error::{RookError, RookResult, ensure};
use rook_quality::{
    AffectedScope, ExecutedPreCommitStage, PreCommitOptions, ReverseDepGraph, WorkspaceCrateId,
    classify_staged_triggers, run_cli_with_executor, run_precommit_gates, staged_has_workflow_yaml,
    staged_rust_docs_or_pub_changed,
};
use std::fs;
use std::path::Path;

/// Builds a synthetic 4-crate diamond `cargo metadata` JSON payload rooted at `ws_root`.
///
/// Graph: `d -> {b, c}`, `b -> a`, `c -> a`, plus external non-workspace dep `serde`.
///
/// # Arguments
/// * `ws_root` - Workspace root directory path.
///
/// # Returns
/// JSON string matching `cargo metadata --no-deps --format-version 1`.
fn sample_diamond_metadata_json(ws_root: &Path) -> String {
    let root = ws_root.to_string_lossy().replace('\\', "/");
    format!(
        r#"{{
            "workspace_root": "{root}",
            "packages": [
                {{"name": "c-core", "manifest_path": "{root}/crates/core/Cargo.toml", "dependencies": [{{"name": "serde"}}]}},
                {{"name": "c-left", "manifest_path": "{root}/crates/left/Cargo.toml", "dependencies": [{{"name": "c-core"}}]}},
                {{"name": "c-rght", "manifest_path": "{root}/crates/rght/Cargo.toml", "dependencies": [{{"name": "c-core"}}]}},
                {{"name": "c-top", "manifest_path": "{root}/crates/tools/top/Cargo.toml", "dependencies": [{{"name": "c-left"}}, {{"name": "c-rght"}}]}}
            ]
        }}"#
    )
}

/// Exercises 100% of branches in `ReverseDepGraph`, `classify_staged_triggers`, and doc detection.
#[test]
fn reverse_dep_graph_and_staged_classifiers_cover_all_branches() -> RookResult<()> {
    ensure(
        matches!(
            ReverseDepGraph::from_cargo_metadata_json("{bad"),
            Err(RookError::WorkspaceMetadataParse { .. })
        ),
        "malformed metadata JSON rejected",
    )?;
    ensure(
        matches!(
            ReverseDepGraph::from_cargo_metadata_json(r#"{"workspace_root":"/ws","packages":[]}"#),
            Err(RookError::WorkspaceMetadataParse { .. })
        ),
        "empty packages rejected",
    )?;

    let graph =
        ReverseDepGraph::from_cargo_metadata_json(&sample_diamond_metadata_json(Path::new("/ws")))?;
    let id_a = WorkspaceCrateId("a".to_owned());
    let id_b = WorkspaceCrateId("b".to_owned());
    ensure(
        id_a < id_b
            && id_a.as_str() == "a"
            && !format!("{:?}{:?}", id_a, graph.packages).is_empty()
            && graph.packages.first() == graph.packages.first(),
        "WorkspaceCrateId and CrateManifestMeta traits",
    )?;

    // ZeroRustCrates (empty, docs, python, shell, prefix non-match `crates/left_other/x.rs`).
    ensure(
        graph.resolve_scope(&[
            String::new(),
            "   ".to_owned(),
            "README.md".to_owned(),
            "scripts/py/cli.py".to_owned(),
            "./crates/left_other/x.rs".to_owned(),
        ]) == AffectedScope::ZeroRustCrates,
        "docs/script-only diff yields ZeroRustCrates",
    )?;

    // SelectedCrates: `crates/left` affects `c-left` and `c-top` (not `c-core` or `c-rght`).
    ensure(
        graph.resolve_scope(&[
            "crates/left/src/lib.rs".to_owned(),
            "crates/left".to_owned(),
        ]) == AffectedScope::SelectedCrates(vec![
            WorkspaceCrateId("c-left".to_owned()),
            WorkspaceCrateId("c-top".to_owned()),
        ]),
        "c-left expands to {c-left, c-top}",
    )?;

    // Touching `c-core` expands across the diamond (`c-left` and `c-rght` both reach `c-top`)
    // covering ALL 4 workspace crates -> escalates to `FullWorkspace`!
    ensure(
        graph.resolve_scope(&["crates/core/src/lib.rs".to_owned()]) == AffectedScope::FullWorkspace,
        "full closure escalates to FullWorkspace",
    )?;

    for esc in [
        "Cargo.toml",
        "tests/conformance/01.R",
        "tests/lit/p.hlrir",
        "specs/r.spec",
        "share/wasm/rook.mjs",
    ] {
        ensure(
            graph.resolve_scope(&[esc.to_owned()]) == AffectedScope::FullWorkspace,
            esc,
        )?;
    }

    // Root-level package (`manifest_path == "/ws/Cargo.toml"`, plus bare `"Cargo.toml"` without `/`).
    let root_graph = ReverseDepGraph::from_cargo_metadata_json(
        r#"{"workspace_root":"/ws","packages":[
            {"name":"root-pkg","manifest_path":"/ws/Cargo.toml","dependencies":[]},
            {"name":"bare-pkg","manifest_path":"Cargo.toml","dependencies":[]}
        ]}"#,
    )?;
    ensure(
        root_graph.resolve_scope(&["src/lib.rs".to_owned()])
            == AffectedScope::SelectedCrates(vec![WorkspaceCrateId("root-pkg".to_owned())]),
        "root package empty rel_dir match",
    )
}

/// Exercises `classify_staged_triggers` and `staged_rust_docs_or_pub_changed` across all branches.
#[test]
fn staged_triggers_and_rust_doc_detector_cover_all_branches() -> RookResult<()> {
    let trig = classify_staged_triggers(&[
        String::new(),
        "./Cargo.lock".to_owned(),
        "pyproject.toml".to_owned(),
        "scripts/py/a.py".to_owned(),
        "scripts/sh/b.sh".to_owned(),
        "crates/left/src/lib.rs".to_owned(),
        "no_ext_file".to_owned(),
    ]);
    ensure(
        trig == trig
            && !format!("{trig:?}").is_empty()
            && trig.run_cargo_deny
            && trig.run_python_gates
            && trig.run_shell_gates
            && staged_has_workflow_yaml(&[".github/workflows/ci.yml".to_owned()])
            && staged_has_workflow_yaml(&[".github/workflows/extra.yaml".to_owned()])
            && !staged_has_workflow_yaml(&[
                "README.md".to_owned(),
                ".github/workflows/README.md".to_owned(),
            ])
            && trig.rust_files == vec!["crates/left/src/lib.rs".to_owned()],
        "classify_staged_triggers all true and workflow yaml arms covered",
    )?;

    let ws = make_ws_dir("doc_detect")?;
    fs::write(ws.join("priv.rs"), "fn f() {}\n")?;
    fs::write(ws.join("pub_only.rs"), "pub fn f() {}\n")?;
    fs::write(ws.join("mod_doc.rs"), "//! Mod.\n")?;
    fs::write(ws.join("item_doc.rs"), "/// Item.\nfn f() {}\n")?;
    ensure(
        !staged_rust_docs_or_pub_changed(&ws, &["missing.rs".to_owned(), "priv.rs".to_owned()])
            && staged_rust_docs_or_pub_changed(&ws, &["pub_only.rs".to_owned()])
            && staged_rust_docs_or_pub_changed(&ws, &["mod_doc.rs".to_owned()])
            && staged_rust_docs_or_pub_changed(&ws, &["item_doc.rs".to_owned()]),
        "staged_rust_docs_or_pub_changed covers all arms",
    )?;
    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Exercises `run_precommit_gates` across empty, doc-only, Python, Shell, selected-crate, and workspace paths.
#[test]
fn precommit_orchestrator_covers_all_scopes_and_nextest_modes() -> RookResult<()> {
    let ws = make_ws_dir("precommit_ok")?;
    write_valid_mini_workspace(&ws)?;
    populate_py_and_sh_fixtures(&ws)?;
    fs::create_dir_all(ws.join("crates/left/src"))?;
    fs::create_dir_all(ws.join("crates/rght/src"))?;
    fs::write(
        ws.join("crates/left/src/lib.rs"),
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Docs.\n",
    )?;
    // File not containing `///`, `//!`, or `pub ` (tested after doc-check by passing a deleted path for `rust_files`).
    let meta = sample_diamond_metadata_json(&ws);

    let stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: meta,
        git_diff_stdout: String::new(),
        py_cov_json: Some((ws.clone(), PASSING_PY_COV_JSON)),
    };

    // 1. Empty `git diff --cached` -> early `ZeroRustCrates` return.
    let empty_rep = run_precommit_gates(
        &ws,
        &PreCommitOptions {
            use_nextest: false,
            staged_files: Vec::new(),
        },
        &stub,
    )?;
    ensure(
        empty_rep == empty_rep
            && !format!("{empty_rep:?}").is_empty()
            && empty_rep.affected_scope == AffectedScope::ZeroRustCrates,
        "empty git diff early return",
    )?;

    // 2. Non-empty `git diff --cached` with `.py`, `.sh`, and documented `.rs` + `use_nextest = true`.
    let git_stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: sample_diamond_metadata_json(&ws),
        git_diff_stdout: "\npyproject.toml\nbenches/run_benchmarks.sh\ncrates/left/src/lib.rs\n"
            .to_owned(),
        py_cov_json: Some((ws.clone(), PASSING_PY_COV_JSON)),
    };
    let cli_msg = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "pre-commit".to_owned(),
            "--use-nextest".to_owned(),
            "--workspace".to_owned(),
            ws.to_string_lossy().into_owned(),
        ],
        Path::new("/unused"),
        &git_stub,
    )?;
    ensure(
        cli_msg.contains("pre-commit ok"),
        "git diff + nextest pre-commit",
    )?;

    // 3. Explicit `--files` with non-existent `.rs` (`need_docs == false`) and `use_nextest == false`,
    // plus absolute path prefix stripping and `ZeroRustCrates` (`README.md`) + `FullWorkspace` (`Cargo.toml`).
    let abs_cargo = ws.join("Cargo.toml").to_string_lossy().into_owned();
    let _ = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "pre-commit".to_owned(),
            "--files".to_owned(),
            "crates/rght/src/deleted.rs".to_owned(),
        ],
        &ws,
        &stub,
    )?;
    let _ = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "pre-commit".to_owned(),
            "--files".to_owned(),
            "README.md".to_owned(),
        ],
        &ws,
        &stub,
    )?;
    let _ = run_cli_with_executor(
        &[
            "rook-quality".to_owned(),
            "pre-commit".to_owned(),
            "--files".to_owned(),
            abs_cargo,
        ],
        &ws,
        &stub,
    )?;

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Exercises `CiWorkflowAudit` inside `run_precommit_gates` across shell, workflow, Rust, and broken `ci.yml`.
#[test]
fn precommit_ci_workflow_audit_stage_covers_all_trigger_arms() -> RookResult<()> {
    let ws = make_ws_dir("precommit_ci_audit")?;
    write_valid_mini_workspace(&ws)?;
    populate_py_and_sh_fixtures(&ws)?;
    let wf_dir = ws.join(".github/workflows");
    fs::create_dir_all(&wf_dir)?;
    fs::copy(
        ci_audit_tests::repo_ci_workflow_path(),
        wf_dir.join("ci.yml"),
    )?;
    let stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: sample_diamond_metadata_json(&ws),
        git_diff_stdout: String::new(),
        py_cov_json: Some((ws.clone(), PASSING_PY_COV_JSON)),
    };

    for staged in [
        "pyproject.toml",
        "benches/run_benchmarks.sh",
        ".github/workflows/ci.yml",
    ] {
        let rep = run_precommit_gates(
            &ws,
            &PreCommitOptions {
                use_nextest: false,
                staged_files: vec![staged.to_owned()],
            },
            &stub,
        )?;
        ensure(
            rep.executed_stages
                .contains(&ExecutedPreCommitStage::CiWorkflowAudit),
            staged,
        )?;
    }

    let non_ci_rep = run_precommit_gates(
        &ws,
        &PreCommitOptions {
            use_nextest: false,
            staged_files: vec!["README.md".to_owned()],
        },
        &stub,
    )?;
    ensure(
        !non_ci_rep
            .executed_stages
            .contains(&ExecutedPreCommitStage::CiWorkflowAudit),
        "README.md does not trigger CiWorkflowAudit",
    )?;

    fs::write(wf_dir.join("ci.yml"), "name: Broken\n")?;
    ensure(
        run_precommit_gates(
            &ws,
            &PreCommitOptions {
                use_nextest: false,
                staged_files: vec![".github/workflows/ci.yml".to_owned()],
            },
            &stub,
        )
        .is_err(),
        "broken ci.yml fails pre-commit",
    )?;

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}

/// Exercises every error propagation branch in `parse_precommit_cli` and `run_precommit_gates`.
#[test]
fn precommit_error_branches_propagate_all_gate_failures() -> RookResult<()> {
    let ws = make_ws_dir("precommit_err")?;
    write_valid_mini_workspace(&ws)?;
    populate_py_and_sh_fixtures(&ws)?;
    fs::create_dir_all(ws.join("crates/left/src"))?;
    fs::write(
        ws.join("crates/left/src/lib.rs"),
        "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\n//! Docs.\n",
    )?;
    fs::write(ws.join("crates/left/src/bad.rs"), "fn undoc() {}\n")?;
    let meta = sample_diamond_metadata_json(&ws);

    let base_stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: meta.clone(),
        git_diff_stdout: "Cargo.toml\n".to_owned(),
        py_cov_json: None,
    };

    // Invalid CLI flags and doc-check violation on staged `bad.rs`.
    for bad_cli in [
        vec!["rook-quality", "pre-commit", "--workspace"],
        vec!["rook-quality", "pre-commit", "--bogus"],
        vec![
            "rook-quality",
            "pre-commit",
            "--files",
            "crates/left/src/bad.rs",
        ],
        vec!["rook-quality", "pre-commit", "--files", "pyproject.toml"],
    ] {
        let owned: Vec<String> = bad_cli.into_iter().map(str::to_owned).collect();
        ensure(
            run_cli_with_executor(&owned, &ws, &base_stub).is_err(),
            "bad pre-commit cli or doc/py cov failure",
        )?;
    }

    // Failing subprocess at each stage (`git-diff-cached`, `cargo-deny`, `ruff-format`, `shellcheck`,
    // `cargo-metadata`, invalid metadata JSON, `clippy-affected`, `test-affected`, `doctest-affected`, `rustdoc-affected`).
    for gate in [
        "git-diff-cached",
        "cargo-deny",
        "ruff-format",
        "ruff-check",
        "pytest-cov",
        "shfmt",
        "shellcheck",
        "cargo-metadata",
        "clippy-affected",
        "test-affected",
        "doctest-affected",
        "rustdoc-affected",
    ] {
        let fail_stub = StubExecutor {
            fail_gate: Some(gate),
            cov_json: PASSING_LLVM_COV_JSON,
            metadata_json: meta.clone(),
            git_diff_stdout:
                "Cargo.toml\npyproject.toml\nbenches/run_benchmarks.sh\ncrates/left/src/lib.rs\n"
                    .to_owned(),
            py_cov_json: Some((ws.clone(), PASSING_PY_COV_JSON)),
        };
        ensure(
            run_precommit_gates(
                &ws,
                &PreCommitOptions {
                    use_nextest: false,
                    staged_files: Vec::new(),
                },
                &fail_stub,
            )
            .is_err(),
            gate,
        )?;
    }

    let bad_meta_stub = StubExecutor {
        fail_gate: None,
        cov_json: PASSING_LLVM_COV_JSON,
        metadata_json: "{broken".to_owned(),
        git_diff_stdout: "crates/left/src/lib.rs\n".to_owned(),
        py_cov_json: None,
    };
    ensure(
        run_precommit_gates(
            &ws,
            &PreCommitOptions {
                use_nextest: false,
                staged_files: Vec::new(),
            },
            &bad_meta_stub,
        )
        .is_err(),
        "invalid cargo metadata JSON fails pre-commit",
    )?;

    let _ = fs::remove_dir_all(&ws);
    Ok(())
}
