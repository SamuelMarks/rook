// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `run_pgo_training_corpus`, conformance sampling, fault injection, and relative-CWD tests.

use super::fixtures_discovery::{PgoMockFs, PgoMockRunner, StubLlvmDriver, argv};
use rook_bench::{
    BenchCommandOutput, BenchCommandSpec, BenchFsPort, BenchProcessPort, PgoMergeArgs,
    PgoTrainArgs, ProcessExitStatus, StdBenchFs, ToolDiscoveryEnv, collect_conformance_samples,
    merge_pgo_profiles, resolve_relative_path, run_bench_cli_with_ports, run_pgo_training_corpus,
};
use rook_error::{RookError, RookResult, ensure};
use std::fs;
use std::path::{Path, PathBuf};

/// Verifies Windows `.exe` + Unix `run_pgo_training_corpus` execution and `collect_conformance_samples`.
#[test]
fn pgo_training_corpus_runs_windows_and_unix_workloads() -> RookResult<()> {
    let mock_fs = PgoMockFs::default();
    mock_fs.put("/bin/rook.exe", "EXE");
    mock_fs.put("/bin/rook", "ELF");
    mock_fs.put("/bin/rook-fc1.exe", "EXE");
    mock_fs.put("/bin/llvm-profdata.exe", "EXE");
    mock_fs.put("/ws/benches/01_mandelbrot.R", "x <- 1\n");
    mock_fs.put(
        "/ws/tests/conformance/01_lexer/00_neg.R",
        "# RUN: %rook_fc1 --verify %s\n",
    );
    mock_fs.put(
        "/ws/tests/conformance/01_lexer/01_pos.R",
        "# RUN: %rook run %s\nprint(1L)\n",
    );

    let samples = collect_conformance_samples(Path::new("/ws/tests/conformance"), &mock_fs)?;
    ensure(samples.len() == 1, "picks %rook run %s")?;

    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let runner = PgoMockRunner {
        fs: &mock_fs,
        rustc_stdout: None,
        io_fail_bin: None,
        nonzero_bin: None,
        emit_profraw: true,
        merged_payload: Some(vec![9, 9, 9]),
    };

    let summary = run_bench_cli_with_ports(
        &argv(&[
            "rook-bench",
            "pgo-train",
            "--rook-bin",
            "/bin/rook.exe",
            "--rook-fc1-bin",
            "/bin/rook-fc1.exe",
            "--suite-dir",
            "/ws/benches",
            "--conformance-dir",
            "/ws/tests/conformance",
            "--profraw-dir",
            "/ws/pgo",
            "--merged-out",
            "/ws/pgo/merged.profdata",
            "--llvm-profdata-bin",
            "/bin/llvm-profdata.exe",
        ]),
        Path::new("/ws"),
        &StubLlvmDriver,
        &empty_env,
        &mock_fs,
        &runner,
    )?;
    ensure(
        summary.contains("1 bench workloads, 1 conformance samples, 9 commands"),
        "full Windows pgo-train summary",
    )?;

    let unix_args = PgoTrainArgs {
        rook_bin: PathBuf::from("/bin/rook"),
        rook_fc1_bin: None,
        suite_dir: PathBuf::from("/ws/benches"),
        conformance_dir: None,
        profraw_dir: PathBuf::from("/ws/pgo_unix"),
        merged_out: None,
        llvm_profdata_bin: None,
    };
    let unix_rep = run_pgo_training_corpus(
        &unix_args,
        Path::new("rustc"),
        &empty_env,
        &mock_fs,
        &runner,
    )?;
    ensure(unix_rep.commands_executed == 6, "Unix 6-command workload")
}

/// Verifies all fault-injection and I/O error branches of `run_pgo_training_corpus`.
#[test]
fn pgo_training_corpus_fault_injection_covers_all_error_branches() -> RookResult<()> {
    let mock_fs = PgoMockFs::default();
    mock_fs.put("/bin/rook", "ELF");
    mock_fs.put("/ws/benches/01_mandelbrot.R", "x <- 1\n");
    mock_fs.put(
        "/ws/tests/conformance/01_lexer/00_neg.R",
        "# RUN: %rook_fc1 --verify %s\n",
    );
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let base = PgoTrainArgs {
        rook_bin: PathBuf::from("/bin/rook"),
        rook_fc1_bin: None,
        suite_dir: PathBuf::from("/ws/benches"),
        conformance_dir: None,
        profraw_dir: PathBuf::from("/ws/pgo_err"),
        merged_out: None,
        llvm_profdata_bin: None,
    };
    let mut runner = PgoMockRunner::basic(&mock_fs);

    for bad_args in [
        PgoTrainArgs {
            rook_bin: PathBuf::from("/missing/rook"),
            ..base.clone()
        },
        PgoTrainArgs {
            rook_fc1_bin: Some(PathBuf::from("/missing/fc1")),
            ..base.clone()
        },
        PgoTrainArgs {
            suite_dir: PathBuf::from("/ws/empty_benches"),
            ..base.clone()
        },
        PgoTrainArgs {
            merged_out: Some(PathBuf::from("/ws/pgo_err/bad.profdata")),
            llvm_profdata_bin: Some(PathBuf::from("/missing/profdata")),
            ..base.clone()
        },
    ] {
        ensure(
            run_pgo_training_corpus(&bad_args, Path::new("rustc"), &empty_env, &mock_fs, &runner)
                .is_err(),
            "bad PgoTrainArgs rejected",
        )?;
    }

    runner.emit_profraw = false;
    ensure(
        run_pgo_training_corpus(
            &PgoTrainArgs {
                profraw_dir: PathBuf::from("/ws/pgo_zero"),
                ..base.clone()
            },
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "zero .profraw rejected",
    )?;
    runner.emit_profraw = true;
    runner.nonzero_bin = Some(PathBuf::from("/bin/rook"));
    ensure(
        run_pgo_training_corpus(&base, Path::new("rustc"), &empty_env, &mock_fs, &runner).is_err(),
        "non-zero training step",
    )?;
    runner.nonzero_bin = None;
    runner.io_fail_bin = Some(PathBuf::from("/bin/rook"));
    ensure(
        run_pgo_training_corpus(&base, Path::new("rustc"), &empty_env, &mock_fs, &runner).is_err(),
        "spawn io error",
    )
}

/// Verifies filesystem and conformance fault-injection branches of `run_pgo_training_corpus`.
#[test]
fn pgo_training_corpus_fs_and_conformance_fault_branches() -> RookResult<()> {
    let mut mock_fs = PgoMockFs::default();
    mock_fs.put("/bin/rook", "ELF");
    mock_fs.put("/ws/benches/01_mandelbrot.R", "x <- 1\n");
    mock_fs.put(
        "/ws/tests/conformance/01_lexer/00_neg.R",
        "# RUN: %rook_fc1 --verify %s\n",
    );
    mock_fs.put(
        "/ws/tests/conformance/01_lexer/fail_conf.R",
        "# RUN: %rook run %s\n",
    );
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let base = PgoTrainArgs {
        rook_bin: PathBuf::from("/bin/rook"),
        rook_fc1_bin: None,
        suite_dir: PathBuf::from("/ws/benches"),
        conformance_dir: None,
        profraw_dir: PathBuf::from("/ws/pgo_err"),
        merged_out: None,
        llvm_profdata_bin: None,
    };

    mock_fs.fail_dirs.insert(PathBuf::from("/ws/fail_prof"));
    mock_fs
        .fail_dirs
        .insert(PathBuf::from("/ws/fail_aot/aot-scratch"));
    mock_fs.fail_lists.insert(PathBuf::from("/ws/fail_suite"));
    mock_fs
        .fail_lists
        .insert(PathBuf::from("/ws/fail_prof_list"));
    for dir_err_args in [
        PgoTrainArgs {
            profraw_dir: PathBuf::from("/ws/fail_prof"),
            ..base.clone()
        },
        PgoTrainArgs {
            profraw_dir: PathBuf::from("/ws/fail_aot"),
            ..base.clone()
        },
        PgoTrainArgs {
            suite_dir: PathBuf::from("/ws/fail_suite"),
            ..base.clone()
        },
        PgoTrainArgs {
            profraw_dir: PathBuf::from("/ws/fail_prof_list"),
            ..base.clone()
        },
        PgoTrainArgs {
            conformance_dir: Some(PathBuf::from("/ws/tests/conformance")),
            ..base.clone()
        },
    ] {
        let fs_runner = PgoMockRunner::basic(&mock_fs);
        ensure(
            run_pgo_training_corpus(
                &dir_err_args,
                Path::new("rustc"),
                &empty_env,
                &mock_fs,
                &fs_runner,
            )
            .is_err(),
            "fs or conformance step error propagated",
        )?;
    }

    mock_fs
        .fail_reads
        .insert(PathBuf::from("/ws/tests/conformance/01_lexer/00_neg.R"));
    let read_runner = PgoMockRunner::basic(&mock_fs);
    ensure(
        run_pgo_training_corpus(
            &PgoTrainArgs {
                conformance_dir: Some(PathBuf::from("/ws/tests/conformance")),
                ..base
            },
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &read_runner,
        )
        .is_err(),
        "conformance read error propagated",
    )?;
    mock_fs
        .fail_lists
        .insert(PathBuf::from("/ws/tests/conformance/01_lexer"));
    ensure(
        collect_conformance_samples(Path::new("/ws/tests/conformance"), &mock_fs).is_err(),
        "conformance subdir list error",
    )?;
    mock_fs
        .fail_lists
        .insert(PathBuf::from("/ws/tests/conformance"));
    ensure(
        collect_conformance_samples(Path::new("/ws/tests/conformance"), &mock_fs).is_err(),
        "conformance root list error",
    )
}

/// Filesystem adapter anchored at `anchor` emulating relative CWD resolution without mutating global `chdir`.
struct AnchoredFs {
    /// Simulated process working directory root.
    anchor: PathBuf,
}

impl BenchFsPort for AnchoredFs {
    /// Reads UTF-8 text from `path` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `path` - Relative or absolute path.
    ///
    /// # Returns
    /// File contents as `String`.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::read_to_string`] errors.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        StdBenchFs.read_to_string(&self.resolve_path(path))
    }

    /// Reads raw bytes from `path` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `path` - Relative or absolute path.
    ///
    /// # Returns
    /// Owned byte vector.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::read_bytes`] errors.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>> {
        StdBenchFs.read_bytes(&self.resolve_path(path))
    }

    /// Writes `bytes` to `path` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `path` - Destination path.
    /// * `bytes` - Payload slice.
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::write_bytes`] errors.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> RookResult<()> {
        StdBenchFs.write_bytes(&self.resolve_path(path), bytes)
    }

    /// Creates `dir` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `dir` - Directory path.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::create_dir_all`] errors.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()> {
        StdBenchFs.create_dir_all(&self.resolve_path(dir))
    }

    /// Lists files with `ext` inside `dir` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `dir` - Directory path.
    /// * `ext` - Extension without leading dot.
    ///
    /// # Returns
    /// Sorted matching paths.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::list_files_with_ext`] errors.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>> {
        StdBenchFs.list_files_with_ext(&self.resolve_path(dir), ext)
    }

    /// Lists subdirectories inside `dir` resolved against `self.anchor`.
    ///
    /// # Arguments
    /// * `dir` - Parent directory path.
    ///
    /// # Returns
    /// Sorted subdirectory paths.
    ///
    /// # Errors
    /// Propagates [`StdBenchFs::list_subdirs`] errors.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        StdBenchFs.list_subdirs(&self.resolve_path(dir))
    }

    /// Checks file existence after resolving `path` against `self.anchor`.
    ///
    /// # Arguments
    /// * `path` - Candidate file path.
    ///
    /// # Returns
    /// `true` when the resolved file exists.
    fn is_file(&self, path: &Path) -> bool {
        StdBenchFs.is_file(&self.resolve_path(path))
    }

    /// Resolves `path` against `self.anchor` via [`resolve_relative_path`].
    ///
    /// # Arguments
    /// * `path` - Candidate filesystem path.
    ///
    /// # Returns
    /// Anchor-resolved [`PathBuf`].
    fn resolve_path(&self, path: &Path) -> PathBuf {
        resolve_relative_path(&self.anchor, path)
    }
}

/// Process runner asserting that every `.R`, binary, and `-o` path is valid from `spec.working_dir`.
struct CwdCheckingRunner;

impl BenchProcessPort for CwdCheckingRunner {
    /// Verifies child working-directory path invariants and simulates `.profraw` / `.profdata` emission.
    ///
    /// # Arguments
    /// * `spec` - Child command specification.
    ///
    /// # Returns
    /// Successful [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError`] if any path in `spec` would fail resolution from `spec.working_dir`.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput> {
        ensure(
            spec.working_dir.has_root() && spec.working_dir.is_dir(),
            "child working_dir must exist as a rooted directory",
        )?;
        ensure(
            spec.binary.has_root(),
            "child binary path must be rooted across working_dir changes",
        )?;
        for arg in &spec.args {
            let text = arg.to_string_lossy();
            if text.ends_with(".R") {
                let from_child_cwd = resolve_relative_path(&spec.working_dir, Path::new(&*text));
                ensure(
                    from_child_cwd.is_file(),
                    "every .R input must resolve to an existing file from child working_dir",
                )?;
            }
        }
        if spec.args.first().and_then(|a| a.to_str()) == Some("build")
            && let Some(aot_out) = spec.args.get(4)
        {
            let aot_from_cwd = resolve_relative_path(&spec.working_dir, Path::new(aot_out));
            fs::write(&aot_from_cwd, b"AOT")
                .map_err(|e| RookError::io_with_path(&aot_from_cwd, e))?;
        }
        if let Some(prof_tpl) = spec.env.get("LLVM_PROFILE_FILE")
            && let Some(prof_dir) = Path::new(prof_tpl).parent()
        {
            let resolved_prof = resolve_relative_path(&spec.working_dir, prof_dir);
            let shard = resolved_prof.join("rook-1-1.profraw");
            fs::write(&shard, b"RAW").map_err(|e| RookError::io_with_path(&shard, e))?;
        }
        if spec.args.first().and_then(|a| a.to_str()) == Some("merge")
            && let Some(out_arg) = spec.args.get(2)
        {
            let out_from_cwd = resolve_relative_path(&spec.working_dir, Path::new(out_arg));
            fs::write(&out_from_cwd, b"PROFDATA")
                .map_err(|e| RookError::io_with_path(&out_from_cwd, e))?;
        }
        Ok(BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: "ok\n".to_owned(),
            stderr: String::new(),
        })
    }
}

/// Regression test for CI `v0.0.1`: verifies `Path::new(".")` default root and relative CLI paths
/// resolve cleanly when child processes execute inside `aot-scratch` and `profraw_dir`.
#[test]
fn relative_default_root_and_cli_paths_succeed_across_scratch_working_dirs() -> RookResult<()> {
    let ws = std::env::temp_dir().join(format!("rook_pgo_rel_cwd_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(ws.join("benches")).map_err(|e| RookError::io_with_path(&ws, e))?;
    fs::create_dir_all(ws.join("tests").join("conformance").join("01_dom"))
        .map_err(|e| RookError::io_with_path(&ws, e))?;
    fs::create_dir_all(ws.join("bin")).map_err(|e| RookError::io_with_path(&ws, e))?;

    fs::write(
        ws.join("benches").join("01_mandelbrot.R"),
        b"# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception\nprint(1L)\n",
    )
    .map_err(|e| RookError::io_with_path(&ws, e))?;
    fs::write(
        ws.join("tests")
            .join("conformance")
            .join("01_dom")
            .join("01_ok.R"),
        b"# RUN: %rook run %s\nprint(2L)\n",
    )
    .map_err(|e| RookError::io_with_path(&ws, e))?;
    for tool in ["rook", "rook-fc1", "llvm-profdata"] {
        fs::write(ws.join("bin").join(tool), b"BIN")
            .map_err(|e| RookError::io_with_path(&ws, e))?;
    }

    let fs_port = AnchoredFs { anchor: ws.clone() };
    let rel_env = ToolDiscoveryEnv::new(vec![PathBuf::from("./bin")]);
    ensure(
        rel_env.resolve_binary("rook", None, &fs_port)?.has_root()
            && rel_env
                .resolve_binary("rook", Some(Path::new("./bin/rook")), &fs_port)?
                .has_root(),
        "ToolDiscoveryEnv resolves relative search_dirs and explicit paths",
    )?;

    let summary = run_bench_cli_with_ports(
        &argv(&[
            "rook-bench",
            "pgo-train",
            "--rook-bin",
            "./bin/rook",
            "--rook-fc1-bin",
            "./bin/rook-fc1",
            "--profraw-dir",
            "./pgo",
            "--merged-out",
            "./pgo-merged/merged.profdata",
            "--llvm-profdata-bin",
            "./bin/llvm-profdata",
        ]),
        Path::new("."),
        &StubLlvmDriver,
        &rel_env,
        &fs_port,
        &CwdCheckingRunner,
    )?;
    ensure(
        summary.contains("1 bench workloads, 1 conformance samples, 9 commands")
            && ws.join("pgo-merged").join("merged.profdata").is_file(),
        "relative pgo-train completed and wrote merged.profdata",
    )?;

    let _ = fs::remove_dir_all(&ws);

    let mut dir_fail_fs = PgoMockFs::default();
    dir_fail_fs.put("/explicit/llvm-profdata", "BIN");
    dir_fail_fs.put("/pgo/a.profraw", "RAW1");
    dir_fail_fs
        .fail_dirs
        .insert(PathBuf::from("/fail_merged_parent"));
    let fail_runner = PgoMockRunner::basic(&dir_fail_fs);
    ensure(
        merge_pgo_profiles(
            &PgoMergeArgs {
                profraw_dir: PathBuf::from("/pgo"),
                merged_out: PathBuf::from("/fail_merged_parent/merged.profdata"),
                llvm_profdata_bin: Some(PathBuf::from("/explicit/llvm-profdata")),
            },
            Path::new("rustc"),
            &ToolDiscoveryEnv::new(Vec::new()),
            &dir_fail_fs,
            &fail_runner,
        )
        .is_err(),
        "merged_out parent create_dir_all Io error",
    )
}
