// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic 100% function, line, region, and branch coverage tests for `rook-bench::pgo`
//! (`discover_llvm_profdata`, `collect_conformance_samples`, `run_pgo_training_corpus`,
//! `merge_pgo_profiles`, and `pgo-train` / `pgo-merge` CLI subcommands).

use rook_bench::{
    BenchCommandOutput, BenchCommandSpec, BenchFsPort, BenchProcessPort, BenchSubcommand,
    PgoMergeArgs, PgoTrainArgs, ProcessExitStatus, StdBenchFs, ToolDiscoveryEnv,
    collect_conformance_samples, discover_llvm_profdata, format_profdata_merge_failure,
    merge_pgo_profiles, parse_bench_cli, quote_hyperfine_path, resolve_relative_path,
    run_bench_cli_with_ports, run_pgo_training_corpus,
};
use rook_codegen::{LlvmToolDriver, OptLevel};
use rook_error::{RookError, RookResult, ensure};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Stub [`LlvmToolDriver`] used when exercising `run_bench_cli_with_ports`.
struct StubLlvmDriver;

impl LlvmToolDriver for StubLlvmDriver {
    /// Returns minimal valid assembly text.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    ///
    /// # Returns
    /// Non-empty `.s` string.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let _ = (llvm_ir, opt);
        Ok("\t.text\n\tret\n".to_owned())
    }

    /// No-op object emitter.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `opt` - Unused optimization level.
    /// * `out_obj` - Unused `.o` output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()> {
        let _ = (llvm_ir, opt, out_obj);
        Ok(())
    }

    /// No-op executable linker.
    ///
    /// # Arguments
    /// * `obj_path` - Unused `.o` path.
    /// * `c_stub` - Unused C launcher source.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (obj_path, c_stub, opt, out_bin);
        Ok(())
    }

    /// No-op single-step IR + C stub executable linker.
    ///
    /// # Arguments
    /// * `llvm_ir` - Unused `.ll` input.
    /// * `c_stub` - Unused C launcher source.
    /// * `opt` - Unused optimization level.
    /// * `out_bin` - Unused binary output path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let _ = (llvm_ir, c_stub, opt, out_bin);
        Ok(())
    }
}

/// Fault-injectable in-memory [`BenchFsPort`] for `PGO` workflow tests.
#[derive(Default)]
struct PgoMockFs {
    /// Virtual files indexed by path.
    files: RefCell<BTreeMap<PathBuf, Vec<u8>>>,
    /// Directories where `create_dir_all` fails.
    fail_dirs: BTreeSet<PathBuf>,
    /// Paths where `read_to_string` or `read_bytes` fails.
    fail_reads: BTreeSet<PathBuf>,
    /// Directories where `list_files_with_ext` or `list_subdirs` fails.
    fail_lists: BTreeSet<PathBuf>,
}

impl PgoMockFs {
    /// Registers a UTF-8 virtual file in `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `content` - UTF-8 text payload.
    fn put(&self, path: impl Into<PathBuf>, content: &str) {
        self.files
            .borrow_mut()
            .insert(path.into(), content.as_bytes().to_vec());
    }
}

impl BenchFsPort for PgoMockFs {
    /// Reads UTF-8 text from `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on missing or fault-injected paths.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        let bytes = self.read_bytes(path)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Reads raw bytes from `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Owned byte vector.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on missing or fault-injected paths.
    fn read_bytes(&self, path: &Path) -> RookResult<Vec<u8>> {
        if self.fail_reads.contains(path) {
            return Err(RookError::io_with_path(
                path,
                io::Error::other("simulated read failure"),
            ));
        }
        self.files
            .borrow()
            .get(path)
            .cloned()
            .ok_or_else(|| RookError::io_with_path(path, io::Error::other("missing virtual file")))
    }

    /// Stores `bytes` under `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual destination path.
    /// * `bytes` - Raw bytes.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails in `PgoMockFs`.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> RookResult<()> {
        self.files
            .borrow_mut()
            .insert(path.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    /// Validates `dir` against `self.fail_dirs`.
    ///
    /// # Arguments
    /// * `dir` - Directory path.
    ///
    /// # Returns
    /// `Ok(())` unless fault-injected.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_dirs`.
    fn create_dir_all(&self, dir: &Path) -> RookResult<()> {
        if self.fail_dirs.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated mkdir failure"),
            ));
        }
        Ok(())
    }

    /// Lists virtual files in `dir` matching `ext`.
    ///
    /// # Arguments
    /// * `dir` - Parent directory.
    /// * `ext` - File extension without dot.
    ///
    /// # Returns
    /// Sorted matching virtual paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_lists`.
    fn list_files_with_ext(&self, dir: &Path, ext: &str) -> RookResult<Vec<PathBuf>> {
        if self.fail_lists.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated list_files_with_ext failure"),
            ));
        }
        let mut out: Vec<PathBuf> = self
            .files
            .borrow()
            .keys()
            .filter(|p| {
                p.parent() == Some(dir) && p.extension().and_then(|e| e.to_str()) == Some(ext)
            })
            .cloned()
            .collect();
        out.sort();
        Ok(out)
    }

    /// Lists immediate virtual subdirectories of `dir`.
    ///
    /// # Arguments
    /// * `dir` - Parent directory.
    ///
    /// # Returns
    /// Sorted subdirectory paths.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `dir` is in `self.fail_lists`.
    fn list_subdirs(&self, dir: &Path) -> RookResult<Vec<PathBuf>> {
        if self.fail_lists.contains(dir) {
            return Err(RookError::io_with_path(
                dir,
                io::Error::other("simulated list_subdirs failure"),
            ));
        }
        let mut subdirs = BTreeSet::new();
        for key in self.files.borrow().keys() {
            if let Some(parent) = key.parent()
                && parent.parent() == Some(dir)
            {
                subdirs.insert(parent.to_path_buf());
            }
        }
        Ok(subdirs.into_iter().collect())
    }

    /// Returns `true` when `path` exists in `self.files`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// `true` if `path` is present.
    fn is_file(&self, path: &Path) -> bool {
        self.files.borrow().contains_key(path)
    }
}

/// Scriptable [`BenchProcessPort`] for `PGO` unit and fault-injection tests.
struct PgoMockRunner<'a> {
    /// Reference to [`PgoMockFs`] so simulated training/merge runs can emit `.profraw`/`.profdata`.
    fs: &'a PgoMockFs,
    /// Simulated `rustc --print target-libdir` output (`None` simulates spawn error).
    rustc_stdout: Option<(i32, String)>,
    /// Binary path whose execution returns an `Io` spawn error.
    io_fail_bin: Option<PathBuf>,
    /// Binary path whose execution exits with non-zero status `2`.
    nonzero_bin: Option<PathBuf>,
    /// Whether training runs emit `.profraw` into `LLVM_PROFILE_FILE`'s parent directory.
    emit_profraw: bool,
    /// Bytes written to `-o <merged_out>` when `llvm-profdata merge` runs (`None` skips writing).
    merged_payload: Option<Vec<u8>>,
}

impl<'a> PgoMockRunner<'a> {
    /// Creates a default success [`PgoMockRunner`] backed by `fs`.
    ///
    /// # Arguments
    /// * `fs` - Borrowed [`PgoMockFs`] store.
    ///
    /// # Returns
    /// Configured [`PgoMockRunner`].
    const fn basic(fs: &'a PgoMockFs) -> Self {
        Self {
            fs,
            rustc_stdout: None,
            io_fail_bin: None,
            nonzero_bin: None,
            emit_profraw: true,
            merged_payload: None,
        }
    }
}

impl BenchProcessPort for PgoMockRunner<'_> {
    /// Simulates `rustc`, `rook`, `rook-fc1`, AOT binaries, and `llvm-profdata` invocations.
    ///
    /// # Arguments
    /// * `spec` - Subprocess invocation specification.
    ///
    /// # Returns
    /// Simulated [`BenchCommandOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Io`] when `spec.binary` matches `self.io_fail_bin` or `rustc_stdout` is `None`.
    fn run_command(&self, spec: &BenchCommandSpec) -> RookResult<BenchCommandOutput> {
        if self.io_fail_bin.as_deref() == Some(spec.binary.as_path()) {
            return Err(RookError::io_with_path(
                &spec.binary,
                io::Error::other("simulated spawn error"),
            ));
        }
        if spec.binary.file_stem().and_then(|s| s.to_str()) == Some("rustc") {
            let (code, ref out) = self.rustc_stdout.clone().ok_or_else(|| {
                RookError::io_with_path(&spec.binary, io::Error::other("rustc missing"))
            })?;
            return Ok(BenchCommandOutput {
                status: ProcessExitStatus::from_raw(code),
                stdout: out.clone(),
                stderr: String::new(),
            });
        }
        if self.nonzero_bin.as_deref() == Some(spec.binary.as_path())
            || spec
                .args
                .iter()
                .any(|a| a.to_string_lossy().contains("fail_conf.R"))
        {
            return Ok(BenchCommandOutput {
                status: ProcessExitStatus::from_raw(2),
                stdout: String::new(),
                stderr: "simulated tool failure".to_owned(),
            });
        }
        ensure(
            !(spec.args.first().and_then(|a| a.to_str()) == Some("fmt")
                && spec.args.iter().any(|a| a.to_str() == Some("--check"))),
            "pgo-train must invoke `rook fmt <file>` without `--check`",
        )?;
        if self.emit_profraw
            && let Some(prof_tpl) = spec.env.get("LLVM_PROFILE_FILE")
            && let Some(prof_dir) = Path::new(prof_tpl).parent()
        {
            self.fs.put(prof_dir.join("rook-100-1.profraw"), "PROFRAW");
        }
        if spec.args.first().and_then(|a| a.to_str()) == Some("merge")
            && let Some(out_arg) = spec.args.get(2)
            && let Some(payload) = &self.merged_payload
        {
            self.fs.write_bytes(Path::new(out_arg), payload)?;
        }
        Ok(BenchCommandOutput {
            status: ProcessExitStatus::from_raw(0),
            stdout: "ok\n".to_owned(),
            stderr: String::new(),
        })
    }
}

/// Converts a slice of `&str` tokens into an owned `Vec<String>`.
///
/// # Arguments
/// * `items` - Borrowed CLI string slices.
///
/// # Returns
/// Owned `Vec<String>` ready for [`parse_bench_cli`].
fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Verifies `pgo-train` and `pgo-merge` CLI flag parsing and error branches.
///
/// # Returns
/// `Ok(())` when all CLI parser branches succeed.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn pgo_cli_parsing_covers_all_flags_and_error_branches() -> RookResult<()> {
    ensure(
        quote_hyperfine_path(Path::new(r"C:\Program Files\R\Rscript.exe"))
            == r#""C:\Program Files\R\Rscript.exe""#
            && quote_hyperfine_path(Path::new("/usr/bin/Rscript")) == "/usr/bin/Rscript",
        "quote_hyperfine_path handles spaces and plain paths",
    )?;
    let root = Path::new("/ws");
    let train_cmd = parse_bench_cli(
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
        root,
    )?;
    ensure(
        matches!(train_cmd, BenchSubcommand::PgoTrain(_)),
        "pgo-train",
    )?;

    let train_no_conf = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "pgo-train",
            "--no-conformance",
            "--rook-bin",
            "/bin/rook",
            "--profraw-dir",
            "/ws/pgo",
        ]),
        root,
    )?;
    ensure(
        matches!(
            train_no_conf,
            BenchSubcommand::PgoTrain(PgoTrainArgs {
                conformance_dir: None,
                ..
            })
        ),
        "pgo-train --no-conformance",
    )?;

    for bad in [
        &["rook-bench", "pgo-train", "--bad"][..],
        &["rook-bench", "pgo-train", "--rook-bin"],
        &["rook-bench", "pgo-train", "--profraw-dir", "/ws/pgo"],
        &["rook-bench", "pgo-train", "--rook-bin", "/bin/rook"],
        &["rook-bench", "pgo-merge", "--bad"],
        &["rook-bench", "pgo-merge", "--profraw-dir"],
        &[
            "rook-bench",
            "pgo-merge",
            "--merged-out",
            "/ws/out.profdata",
        ],
        &["rook-bench", "pgo-merge", "--profraw-dir", "/ws/pgo"],
    ] {
        ensure(parse_bench_cli(&argv(bad), root).is_err(), "CLI err case")?;
    }

    let merge_cmd = parse_bench_cli(
        &argv(&[
            "rook-bench",
            "pgo-merge",
            "--profraw-dir",
            "/ws/pgo",
            "--merged-out",
            "/ws/pgo/out.profdata",
            "--llvm-profdata-bin",
            "/bin/llvm-profdata",
        ]),
        root,
    )?;
    ensure(
        matches!(merge_cmd, BenchSubcommand::PgoMerge(_)),
        "pgo-merge",
    )
}

/// Verifies `StdBenchFs` extension/subdir listing and `discover_llvm_profdata` branches.
///
/// # Returns
/// `Ok(())` when all discovery branches pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn profdata_discovery_and_std_fs_helpers_cover_all_branches() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_pgo_fs_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("01_sub")).map_err(|e| RookError::io_with_path(&tmp, e))?;
    fs::write(tmp.join("a.profraw"), b"raw").map_err(|e| RookError::io_with_path(&tmp, e))?;
    fs::write(tmp.join("b.txt"), b"txt").map_err(|e| RookError::io_with_path(&tmp, e))?;
    fs::write(tmp.join("noext"), b"x").map_err(|e| RookError::io_with_path(&tmp, e))?;
    let std_fs = StdBenchFs;
    ensure(
        resolve_relative_path(Path::new("/ws/sub"), Path::new("./a/../b/file.R"))
            == Path::new("/ws/sub").join("b").join("file.R")
            && resolve_relative_path(Path::new("/ws"), Path::new("/abs/file.R"))
                == Path::new("/abs/file.R")
            && resolve_relative_path(Path::new(""), Path::new("rel/file.R"))
                == Path::new("rel/file.R")
            && std_fs.resolve_path(Path::new("./benches")).has_root(),
        "resolve_relative_path and StdBenchFs::resolve_path cover all branches",
    )?;
    ensure(
        std_fs.list_files_with_ext(&tmp, "profraw")?.len() == 1,
        "ext",
    )?;
    ensure(std_fs.list_subdirs(&tmp)?.len() == 1, "subdirs")?;
    let missing_dir = tmp.join("does_not_exist");
    ensure(
        std_fs.list_files_with_ext(&missing_dir, "R").is_err()
            && std_fs.list_subdirs(&missing_dir).is_err(),
        "missing dir errors",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    let mock_fs = PgoMockFs::default();
    mock_fs.put("/explicit/llvm-profdata", "BIN");
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let mut runner = PgoMockRunner {
        fs: &mock_fs,
        rustc_stdout: None,
        io_fail_bin: None,
        nonzero_bin: None,
        emit_profraw: true,
        merged_payload: None,
    };

    ensure(
        discover_llvm_profdata(
            Some(Path::new("/explicit/llvm-profdata")),
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )? == Path::new("/explicit/llvm-profdata"),
        "explicit llvm-profdata",
    )?;
    ensure(
        discover_llvm_profdata(
            Some(Path::new("/explicit/missing")),
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "missing explicit llvm-profdata",
    )?;

    runner.rustc_stdout = Some((1, String::new()));
    ensure(
        discover_llvm_profdata(None, Path::new("rustc"), &empty_env, &mock_fs, &runner).is_err(),
        "rustc non-zero",
    )?;
    runner.rustc_stdout = Some((0, "/\n".to_owned()));
    ensure(
        discover_llvm_profdata(None, Path::new("rustc"), &empty_env, &mock_fs, &runner).is_err(),
        "root target-libdir",
    )?;
    runner.rustc_stdout = Some((
        0,
        "/sysroot/lib/rustlib/x86_64-pc-windows-msvc/lib\n".to_owned(),
    ));
    mock_fs.put(
        "/sysroot/lib/rustlib/x86_64-pc-windows-msvc/bin/llvm-profdata.exe",
        "EXE",
    );
    ensure(
        discover_llvm_profdata(None, Path::new("rustc"), &empty_env, &mock_fs, &runner)?
            .ends_with("llvm-profdata.exe"),
        "sysroot llvm-profdata.exe",
    )?;

    runner.rustc_stdout = None;
    mock_fs.put("/path_bin/llvm-profdata", "BIN");
    let path_env = ToolDiscoveryEnv::new(vec![PathBuf::from("/path_bin")]);
    ensure(
        discover_llvm_profdata(None, Path::new("rustc"), &path_env, &mock_fs, &runner)?
            == Path::new("/path_bin/llvm-profdata"),
        "PATH llvm-profdata",
    )
}

/// Verifies `merge_pgo_profiles` success and fault-injection branches.
///
/// # Returns
/// `Ok(())` when all merge branches pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn merge_pgo_profiles_covers_success_and_all_fault_branches() -> RookResult<()> {
    let mock_fs = PgoMockFs::default();
    mock_fs.put("/explicit/llvm-profdata", "BIN");
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let mut runner = PgoMockRunner {
        fs: &mock_fs,
        rustc_stdout: None,
        io_fail_bin: None,
        nonzero_bin: None,
        emit_profraw: true,
        merged_payload: Some(vec![1, 2, 3, 4]),
    };

    let base_merge = PgoMergeArgs {
        profraw_dir: PathBuf::from("/pgo"),
        merged_out: PathBuf::from("/pgo/merged.profdata"),
        llvm_profdata_bin: Some(PathBuf::from("/explicit/llvm-profdata")),
    };
    ensure(
        merge_pgo_profiles(
            &base_merge,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "0 profraw files",
    )?;
    mock_fs.put("/pgo/a.profraw", "RAW1");
    runner.io_fail_bin = Some(PathBuf::from("/explicit/llvm-profdata"));
    ensure(
        merge_pgo_profiles(
            &base_merge,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "profdata spawn io error",
    )?;
    runner.io_fail_bin = None;
    runner.nonzero_bin = Some(PathBuf::from("/explicit/llvm-profdata"));
    ensure(
        merge_pgo_profiles(
            &base_merge,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "profdata non-zero exit",
    )?;
    let arm64_hint = format_profdata_merge_failure(
        Path::new("llvm-profdata.exe"),
        1,
        "warning: rook.profraw: malformed instrumentation profile data: symbol name is empty",
    );
    let generic_detail = format_profdata_merge_failure(
        Path::new("llvm-profdata"),
        2,
        "error: truncated profile header",
    );
    ensure(
        arm64_hint.contains("-Clinker=rust-lld") && !generic_detail.contains("-Clinker=rust-lld"),
        "format_profdata_merge_failure covers COFF ARM64 hint and generic branches",
    )?;
    runner.nonzero_bin = None;
    runner.merged_payload = Some(Vec::new());
    ensure(
        merge_pgo_profiles(
            &base_merge,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "empty merged profdata",
    )?;
    runner.merged_payload = None;
    let unread_merge = PgoMergeArgs {
        merged_out: PathBuf::from("/pgo/never_written.profdata"),
        ..base_merge
    };
    ensure(
        merge_pgo_profiles(
            &unread_merge,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "unwritten merged profdata read_bytes Io error",
    )
}

/// Verifies `merge_pgo_profiles` directory/discovery errors and CLI `pgo-merge` success.
///
/// # Returns
/// `Ok(())` when remaining merge branches pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn merge_pgo_profiles_fs_discovery_and_cli_success_branches() -> RookResult<()> {
    let mock_fs = PgoMockFs::default();
    mock_fs.put("/explicit/llvm-profdata", "BIN");
    mock_fs.put("/pgo/a.profraw", "RAW1");
    let empty_env = ToolDiscoveryEnv::new(Vec::new());
    let mut runner = PgoMockRunner::basic(&mock_fs);
    let base_merge = PgoMergeArgs {
        profraw_dir: PathBuf::from("/pgo"),
        merged_out: PathBuf::from("/pgo/merged.profdata"),
        llvm_profdata_bin: Some(PathBuf::from("/explicit/llvm-profdata")),
    };

    let mut list_fail_fs = PgoMockFs::default();
    list_fail_fs.put("/explicit/llvm-profdata", "BIN");
    list_fail_fs.fail_lists.insert(PathBuf::from("/pgo"));
    ensure(
        merge_pgo_profiles(
            &base_merge,
            Path::new("rustc"),
            &empty_env,
            &list_fail_fs,
            &runner,
        )
        .is_err(),
        "list_files_with_ext error",
    )?;
    let missing_prof = PgoMergeArgs {
        llvm_profdata_bin: Some(PathBuf::from("/missing/profdata")),
        ..base_merge
    };
    ensure(
        merge_pgo_profiles(
            &missing_prof,
            Path::new("rustc"),
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err(),
        "discover_llvm_profdata error",
    )?;

    runner.merged_payload = Some(vec![10, 20, 30, 40, 50]);
    let cli_line = run_bench_cli_with_ports(
        &argv(&[
            "rook-bench",
            "pgo-merge",
            "--profraw-dir",
            "/pgo",
            "--merged-out",
            "/pgo/merged.profdata",
            "--llvm-profdata-bin",
            "/explicit/llvm-profdata",
        ]),
        Path::new("/"),
        &StubLlvmDriver,
        &empty_env,
        &mock_fs,
        &runner,
    )?;
    ensure(
        run_bench_cli_with_ports(
            &argv(&[
                "rook-bench",
                "pgo-merge",
                "--profraw-dir",
                "/pgo",
                "--merged-out",
                "/pgo/merged.profdata",
                "--llvm-profdata-bin",
                "/missing/profdata",
            ]),
            Path::new("/"),
            &StubLlvmDriver,
            &empty_env,
            &mock_fs,
            &runner,
        )
        .is_err()
            && run_bench_cli_with_ports(
                &argv(&[
                    "rook-bench",
                    "pgo-train",
                    "--rook-bin",
                    "/missing/rook",
                    "--profraw-dir",
                    "/pgo",
                ]),
                Path::new("/"),
                &StubLlvmDriver,
                &empty_env,
                &mock_fs,
                &runner,
            )
            .is_err(),
        "CLI error propagation for pgo-merge and pgo-train",
    )?;
    ensure(cli_line.contains("wrote 5 bytes"), "pgo-merge CLI success")
}

/// Verifies Windows `.exe` + Unix `run_pgo_training_corpus` execution and `collect_conformance_samples`.
///
/// # Returns
/// `Ok(())` when positive training runs succeed.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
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
///
/// # Returns
/// `Ok(())` when every error path returns `Err`.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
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
    let mut runner = PgoMockRunner {
        fs: &mock_fs,
        rustc_stdout: None,
        io_fail_bin: None,
        nonzero_bin: None,
        emit_profraw: true,
        merged_payload: None,
    };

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
///
/// # Returns
/// `Ok(())` when every filesystem and conformance fault branch returns `Err`.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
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
///
/// # Returns
/// `Ok(())` when relative `pgo-train` and `ToolDiscoveryEnv` resolution succeed end-to-end.
///
/// # Errors
/// Returns [`RookError`] on any path resolution or assertion failure.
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
