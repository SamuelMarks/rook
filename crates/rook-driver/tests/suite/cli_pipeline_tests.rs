// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! CLI argument parsing, `rook-fc1` stage emission, `check`/`fmt`/`repl` stream, and 12-domain `rook-lit` tests.

use rook_codegen::{ClangToolDriver, CrtLinkage, OptLevel};
use rook_driver::{
    Fc1Action, FmtMode, InputFormat, PassStage, RookCommand, TargetOverrides, fc1_exit_code,
    parse_fc1_args, parse_rook_args, rook_exit_code, run_fc1_cli, run_repl, run_rook_cli,
};
use rook_error::{RookError, RookResult, ensure};
use rook_lit::{LitConfig, run_lit_suite};
use std::fs;
use std::io::{self, BufRead, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// Converts string slices into owned `Vec<String>` CLI argv vectors.
///
/// # Arguments
/// * `items` - Slice of CLI tokens.
///
/// # Returns
/// Owned `Vec<String>`.
pub(super) fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Mock [`Write`] stream failing once `remaining_ok` operations have been consumed.
pub(super) struct FailingStreamWriter {
    /// Remaining permitted write/flush operations before returning `BrokenPipe`.
    pub(super) remaining_ok: usize,
}

impl Write for FailingStreamWriter {
    /// Writes `buf` or fails once `remaining_ok == 0`.
    ///
    /// # Arguments
    /// * `buf` - Bytes to write.
    ///
    /// # Returns
    /// Written byte count.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::BrokenPipe`] when `remaining_ok == 0`.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.remaining_ok == 0 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "mock write fail"));
        }
        self.remaining_ok = self.remaining_ok.saturating_sub(1);
        Ok(buf.len())
    }

    /// Flushes the stream or fails once `remaining_ok == 0`.
    ///
    /// # Returns
    /// `Ok(())` when `remaining_ok > 0`.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::BrokenPipe`] when `remaining_ok == 0`.
    fn flush(&mut self) -> io::Result<()> {
        if self.remaining_ok == 0 {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "mock flush fail"));
        }
        self.remaining_ok = self.remaining_ok.saturating_sub(1);
        Ok(())
    }
}

/// Mock [`BufRead`] returning an I/O error immediately on `read` or `fill_buf`.
pub(super) struct FailingStreamReader;

impl Read for FailingStreamReader {
    /// Always fails with [`io::ErrorKind::UnexpectedEof`].
    ///
    /// # Arguments
    /// * `_buf` - Unused buffer.
    ///
    /// # Returns
    /// Always `Err`.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::UnexpectedEof`].
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "mock read fail",
        ))
    }
}

impl BufRead for FailingStreamReader {
    /// Always fails with [`io::ErrorKind::UnexpectedEof`].
    ///
    /// # Returns
    /// Always `Err`.
    ///
    /// # Errors
    /// Returns [`io::ErrorKind::UnexpectedEof`].
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "mock fill_buf fail",
        ))
    }

    /// No-op consume implementation.
    ///
    /// # Arguments
    /// * `_amt` - Consumed byte count.
    fn consume(&mut self, _amt: usize) {}
}

/// Recursively collects test files under `dir` whose extension is in `exts`, skipping `negative_syntax`.
///
/// # Arguments
/// * `dir` - Root directory to traverse.
/// * `exts` - Accepted file extensions.
/// * `out` - Output path accumulator.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`RookError::Io`] if directory reading fails.
fn collect_lit_files(dir: &Path, exts: &[&str], out: &mut Vec<PathBuf>) -> RookResult<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|e| RookError::io_with_path(dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            if p.file_name().and_then(|s| s.to_str()) == Some("negative_syntax") {
                continue;
            }
            collect_lit_files(&p, exts, out)?;
        } else if let Some(ext) = p.extension().and_then(|s| s.to_str())
            && exts.contains(&ext)
        {
            out.push(p);
        }
    }
    Ok(())
}

/// Verifies `parse_fc1_args` across all emission actions and optimization levels.
#[test]
fn fc1_cli_parser_covers_all_emit_stages_and_opt_levels() -> RookResult<()> {
    let cases = [
        (
            &["rook-fc1", "--emit-tokens", "-O0", "a.R"][..],
            Fc1Action::EmitTokens,
            OptLevel::O0,
        ),
        (
            &["rook-fc1", "--emit-ast", "-O1", "a.R"][..],
            Fc1Action::EmitAst,
            OptLevel::O1,
        ),
        (
            &["rook-fc1", "--unparse", "-O2", "a.R"][..],
            Fc1Action::Unparse { lossless: false },
            OptLevel::O2,
        ),
        (
            &["rook-fc1", "--unparse", "--lossless", "-O3", "a.R"][..],
            Fc1Action::Unparse { lossless: true },
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-sema", "a.R"][..],
            Fc1Action::EmitSema,
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-hlrir", "a.R"][..],
            Fc1Action::EmitHlrir {
                stage: PassStage::Raw,
            },
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--opt-hlrir", "a.hlrir"][..],
            Fc1Action::EmitHlrir {
                stage: PassStage::Optimized,
            },
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-rir", "a.R"][..],
            Fc1Action::EmitRir {
                stage: PassStage::Raw,
            },
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--opt-rir", "a.rir"][..],
            Fc1Action::EmitRir {
                stage: PassStage::Optimized,
            },
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-mlir", "a.R"][..],
            Fc1Action::EmitMlir,
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-llvm", "a.R"][..],
            Fc1Action::EmitLlvm,
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-asm", "a.R"][..],
            Fc1Action::EmitAsm,
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-wat", "a.R"][..],
            Fc1Action::EmitWat,
            OptLevel::O3,
        ),
        (
            &["rook-fc1", "--emit-wasm", "-o", "out.wasm", "a.R"][..],
            Fc1Action::EmitWasm,
            OptLevel::O3,
        ),
    ];
    for (flags, expected_act, expected_opt) in cases {
        let parsed = parse_fc1_args(&argv(flags))?;
        ensure(
            parsed.action == expected_act && parsed.opt_level == expected_opt,
            "fc1 match",
        )?;
    }
    Ok(())
}

/// Verifies `parse_fc1_args` version flag, `--r-version`, and invalid CLI flag rejection.
#[test]
fn fc1_cli_parser_covers_version_and_error_flags() -> RookResult<()> {
    ensure(
        parse_fc1_args(&argv(&["rook-fc1", "--version"]))?.version_only,
        "fc1 --version",
    )?;
    ensure(
        parse_fc1_args(&argv(&[
            "rook-fc1",
            "--r-version",
            "r4.5",
            "--emit-ast",
            "a.R",
        ]))?
        .target
        .lang_version
            == rook_core::RLanguageVersion::R4_5,
        "fc1 --r-version r4.5",
    )?;
    for bad_fc1 in [
        &["rook-fc1"][..],
        &["rook-fc1", "a.R"],
        &["rook-fc1", "--emit-tokens"],
        &["rook-fc1", "--unknown-flag", "a.R"],
        &["rook-fc1", "--emit-tokens", "--emit-ast", "a.R"],
        &["rook-fc1", "--emit-ast", "a.R", "b.R"],
        &["rook-fc1", "--target"],
        &["rook-fc1", "--emit-wasm", "-o"],
        &["rook-fc1", "--msvc-crt", "invalid", "--emit-llvm", "a.R"],
        &["rook-fc1", "--wasm-opt", "invalid", "--emit-wat", "a.R"],
        &[
            "rook-fc1",
            "--wasm-features",
            "invalid",
            "--emit-wat",
            "a.R",
        ],
        &["rook-fc1", "--wasm-linker", "invalid", "--emit-wat", "a.R"],
        &["rook-fc1", "--std", "r3.6", "--emit-ast", "a.R"],
    ] {
        ensure(
            parse_fc1_args(&argv(bad_fc1)).is_err(),
            "expected fc1 arg error",
        )?;
    }
    Ok(())
}

/// Verifies `parse_rook_args` across `version`, `build`, `run`, and `check` flags.
#[test]
fn rook_cli_parser_covers_build_run_and_check_flags() -> RookResult<()> {
    ensure(
        parse_rook_args(&argv(&["rook", "--version"]))? == RookCommand::Version
            && parse_rook_args(&argv(&["rook", "-V"]))? == RookCommand::Version
            && parse_rook_args(&argv(&["rook", "version"]))? == RookCommand::Version,
        "rook --version aliases",
    )?;
    let b_cmd = parse_rook_args(&argv(&[
        "rook",
        "build",
        "in.R",
        "-o",
        "out.bin",
        "-O3",
        "--target",
        "x86_64-pc-windows-msvc",
        "--target-cpu",
        "x86-64-v3",
        "--msvc-crt",
        "mt",
    ]))?;
    ensure(
        b_cmd
            == RookCommand::Build {
                input: PathBuf::from("in.R"),
                output: PathBuf::from("out.bin"),
                opt_level: OptLevel::O3,
                target: TargetOverrides {
                    triple: Some("x86_64-pc-windows-msvc".to_owned()),
                    cpu: Some("x86-64-v3".to_owned()),
                    crt_linkage: CrtLinkage::StaticMt,
                    ..TargetOverrides::default()
                },
                portable: false,
            },
        "build command with MSVC target overrides",
    )?;
    let p_flag = parse_rook_args(&argv(&[
        "rook",
        "build",
        "--portable",
        "in.R",
        "-o",
        "out.bin",
    ]))?;
    let p_ext = parse_rook_args(&argv(&["rook", "build", "in.R", "-o", "out.rookb"]))?;
    ensure(
        matches!(p_flag, RookCommand::Build { portable: true, .. })
            && matches!(p_ext, RookCommand::Build { portable: true, .. }),
        "build --portable and .rookb auto-detection",
    )?;
    let r_cmd = parse_rook_args(&argv(&[
        "rook",
        "run",
        "-O1",
        "--target-cpu",
        "native",
        "in.R",
        "--",
        "--flag",
        "val",
    ]))?;
    ensure(
        r_cmd
            == RookCommand::Run {
                input: PathBuf::from("in.R"),
                opt_level: OptLevel::O1,
                target: TargetOverrides {
                    triple: None,
                    cpu: Some("native".to_owned()),
                    crt_linkage: CrtLinkage::DynamicMd,
                    ..TargetOverrides::default()
                },
                trailing_args: vec!["--flag".to_owned(), "val".to_owned()],
            },
        "run command",
    )?;
    ensure(
        parse_rook_args(&argv(&["rook", "check", "in.R"]))?
            == RookCommand::Check {
                input: PathBuf::from("in.R"),
                strict_r46: false,
                lang_version: rook_core::RLanguageVersion::R4_6,
            }
            && parse_rook_args(&argv(&[
                "rook",
                "check",
                "--strict-r46",
                "--std",
                "r4.5",
                "in.R",
            ]))? == RookCommand::Check {
                input: PathBuf::from("in.R"),
                strict_r46: true,
                lang_version: rook_core::RLanguageVersion::R4_5,
            },
        "check and check --strict-r46 --std r4.5",
    )
}

/// Verifies `parse_rook_args` across `fmt`, `repl`, `exec-bundle`, malformed flags, and `InputFormat`.
#[test]
fn rook_cli_parser_covers_fmt_repl_exec_bundle_and_error_branches() -> RookResult<()> {
    for (f_args, expected_mode) in [
        (&["rook", "fmt", "in.R"][..], FmtMode::PrintStdout),
        (&["rook", "fmt", "--write", "in.R"], FmtMode::WriteInPlace),
        (&["rook", "fmt", "--check", "in.R"], FmtMode::CheckFormatted),
    ] {
        ensure(
            parse_rook_args(&argv(f_args))?
                == RookCommand::Fmt {
                    input: PathBuf::from("in.R"),
                    mode: expected_mode,
                },
            "fmt mode",
        )?;
    }
    ensure(
        parse_rook_args(&argv(&["rook", "repl", "-O0"]))?
            == RookCommand::Repl {
                opt_level: OptLevel::O0,
                init_opts: rook_driver::ReplInitOptions::default(),
            },
        "repl command",
    )?;
    ensure(
        parse_rook_args(&argv(&["rook", "exec-bundle", "-O3", "--", "argA", "argB"]))?
            == RookCommand::ExecBundle {
                input: None,
                opt_level: OptLevel::O3,
                trailing_args: vec!["argA".to_owned(), "argB".to_owned()],
            }
            && parse_rook_args(&argv(&["rook", "exec-bundle", "prog.rookb", "--", "x"]))?
                == RookCommand::ExecBundle {
                    input: Some(PathBuf::from("prog.rookb")),
                    opt_level: OptLevel::O2,
                    trailing_args: vec!["x".to_owned()],
                },
        "exec-bundle commands",
    )?;
    for bad_rook in [
        &["rook"][..],
        &["rook", "unknown"],
        &["rook", "build"],
        &["rook", "build", "in.R"],
        &["rook", "build", "in.R", "-o"],
        &["rook", "build", "in.R", "--bad", "-o", "out"],
        &["rook", "build", "a.R", "b.R", "-o", "out"],
        &["rook", "build", "in.R", "-o", "out", "--target"],
        &["rook", "build", "in.R", "-o", "out", "--msvc-crt", "bogus"],
        &["rook", "run"],
        &["rook", "run", "--bad", "a.R"],
        &["rook", "run", "a.R", "b.R"],
        &["rook", "run", "in.R", "--target-cpu"],
        &["rook", "check"],
        &["rook", "check", "a.R", "b.R"],
        &["rook", "check", "--bad"],
        &["rook", "check", "--std"],
        &["rook", "check", "--r-version", "bad", "in.R"],
        &["rook", "fmt"],
        &["rook", "fmt", "--bad", "a.R"],
        &["rook", "fmt", "a.R", "b.R"],
        &["rook", "repl", "extra"],
        &["rook", "exec-bundle", "--bad"],
        &["rook", "exec-bundle", "a.rookb", "b.rookb"],
    ] {
        ensure(
            parse_rook_args(&argv(bad_rook)).is_err(),
            "expected rook arg error",
        )?;
    }
    ensure(
        InputFormat::from_path(Path::new("x.hlrir")) == InputFormat::HlrirText
            && InputFormat::from_path(Path::new("x.rir")) == InputFormat::RirText
            && InputFormat::from_path(Path::new("x.R")) == InputFormat::RSource,
        "InputFormat extensions",
    )
}

/// Exercises every `rook-fc1` happy-path inspection stage across `.R`, `.hlrir`, `.rir`, and `.mlir`.
#[test]
fn fc1_pipeline_executes_all_inspection_stages() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_fc1_ok_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_path = tmp.join("sample.R");
    fs::write(
        &r_path,
        "# header\nx <- c(1.0, 2.0, 3.0, 4.0)\nprint(sum(x))\n",
    )?;
    let r_str = r_path.to_string_lossy().into_owned();
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hlrir_str = ws
        .join("tests/lit/hlrir/01_elemental_fusion.hlrir")
        .to_string_lossy()
        .into_owned();
    let rir_str = ws
        .join("tests/lit/rir/01_versioned_fast_slow_elemental.rir")
        .to_string_lossy()
        .into_owned();
    let mlir_str = ws
        .join("tests/lit/mlir/01_linalg_matmul.mlir")
        .to_string_lossy()
        .into_owned();
    let clang = ClangToolDriver::default();

    for fc1_case in [
        vec!["rook-fc1", "--version"],
        vec!["rook-fc1", "--emit-tokens", &r_str],
        vec![
            "rook-fc1",
            "--emit-llvm",
            "--target",
            "x86_64-pc-windows-msvc",
            "--target-cpu",
            "x86-64-v4",
            "--msvc-crt",
            "md",
            &r_str,
        ],
        vec!["rook-fc1", "--emit-ast", &r_str],
        vec!["rook-fc1", "--unparse", &r_str],
        vec!["rook-fc1", "--unparse", "--lossless", &r_str],
        vec!["rook-fc1", "--emit-sema", &r_str],
        vec!["rook-fc1", "--emit-hlrir", &r_str],
        vec!["rook-fc1", "--opt-hlrir", &r_str],
        vec!["rook-fc1", "--opt-hlrir", &hlrir_str],
        vec!["rook-fc1", "--emit-rir", &r_str],
        vec!["rook-fc1", "--opt-rir", &r_str],
        vec!["rook-fc1", "--opt-rir", &rir_str],
        vec!["rook-fc1", "--emit-mlir", &mlir_str],
        vec!["rook-fc1", "--emit-mlir", "-O3", &r_str],
        vec!["rook-fc1", "--emit-llvm", "-O2", &r_str],
        vec!["rook-fc1", "--emit-asm", "-O1", &r_str],
    ] {
        let mut out = Vec::new();
        let code = fc1_exit_code(&argv(&fc1_case), &clang, &mut out, &mut Vec::new());
        ensure(
            code == ExitCode::SUCCESS && !out.is_empty(),
            "fc1 stage succeeded",
        )?;
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Exercises `rook-fc1` format, syntax, target, and output-stream failure branches.
#[test]
fn fc1_pipeline_rejects_invalid_inputs_and_writer_errors() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_fc1_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_path = tmp.join("sample.R");
    let bad_r = tmp.join("bad.R");
    let bad_hl = tmp.join("bad.hlrir");
    let bad_rir = tmp.join("bad.rir");
    let unterm_r = tmp.join("unterm.R");
    fs::write(&r_path, "x <- 1.0\n")?;
    fs::write(&bad_r, "1 +")?;
    fs::write(&bad_hl, "not_valid_hlrir")?;
    fs::write(&bad_rir, "not_valid_rir")?;
    fs::write(&unterm_r, "\"unterminated")?;
    let ws = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let hlrir_str = ws
        .join("tests/lit/hlrir/01_elemental_fusion.hlrir")
        .to_string_lossy()
        .into_owned();
    let rir_str = ws
        .join("tests/lit/rir/01_versioned_fast_slow_elemental.rir")
        .to_string_lossy()
        .into_owned();
    let (r_str, bad_r_s, bad_hl_s, bad_rir_s, unterm_s) = (
        r_path.to_string_lossy().into_owned(),
        bad_r.to_string_lossy().into_owned(),
        bad_hl.to_string_lossy().into_owned(),
        bad_rir.to_string_lossy().into_owned(),
        unterm_r.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    for err_fc1 in [
        vec!["rook-fc1"],
        vec!["rook-fc1", "--emit-tokens", &hlrir_str],
        vec!["rook-fc1", "--emit-ast", &hlrir_str],
        vec!["rook-fc1", "--unparse", &hlrir_str],
        vec!["rook-fc1", "--emit-sema", &hlrir_str],
        vec!["rook-fc1", "--emit-hlrir", &rir_str],
        vec!["rook-fc1", "--emit-tokens", "/nonexistent_rook_fc1_file.R"],
        vec!["rook-fc1", "--emit-tokens", &unterm_s],
        vec!["rook-fc1", "--emit-ast", &bad_r_s],
        vec!["rook-fc1", "--unparse", &bad_r_s],
        vec!["rook-fc1", "--emit-sema", &bad_r_s],
        vec!["rook-fc1", "--emit-hlrir", &bad_r_s],
        vec!["rook-fc1", "--emit-hlrir", &bad_hl_s],
        vec!["rook-fc1", "--emit-rir", &bad_rir_s],
        vec!["rook-fc1", "--emit-mlir", &bad_r_s],
        vec!["rook-fc1", "--emit-mlir", &bad_rir_s],
        vec!["rook-fc1", "--emit-llvm", &bad_r_s],
        vec!["rook-fc1", "--emit-asm", &bad_r_s],
        vec![
            "rook-fc1",
            "--target",
            "invalid-triple",
            "--emit-llvm",
            &r_str,
        ],
    ] {
        let code = fc1_exit_code(&argv(&err_fc1), &clang, &mut Vec::new(), &mut Vec::new());
        ensure(code == ExitCode::FAILURE, "expected fc1 failure")?;
    }
    let wr_err = run_fc1_cli(
        &argv(&["rook-fc1", "--emit-tokens", &r_str]),
        &clang,
        &mut FailingStreamWriter { remaining_ok: 0 },
    )
    .is_err();
    let _ = fs::remove_dir_all(&tmp);
    ensure(wr_err, "fc1 writer error")
}

/// Exercises `rook --version` and `rook check` (`--strict-r46`, syntax errors, missing files, writer errors).
#[test]
fn rook_version_and_check_subcommands_cover_all_branches() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_chk_only_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_ok = tmp.join("ok.R");
    let r_anti = tmp.join("anti.R");
    let r_bad = tmp.join("bad.R");
    fs::write(&r_ok, "x <- c(1.0, 2.0)\n")?;
    fs::write(&r_anti, "x <- T\n")?;
    fs::write(&r_bad, "1 +")?;
    let (ok_s, anti_s, bad_s) = (
        r_ok.to_string_lossy().into_owned(),
        r_anti.to_string_lossy().into_owned(),
        r_bad.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    let mut ver_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "--version"]),
        &clang,
        None,
        &mut empty_in,
        &mut ver_out,
    )?;
    ensure(
        String::from_utf8_lossy(&ver_out).starts_with("rook "),
        "rook --version banner",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "--version"]),
            &clang,
            None,
            &mut empty_in,
            &mut FailingStreamWriter { remaining_ok: 0 },
        )
        .is_err()
            && run_rook_cli(
                &argv(&["rook", "check", &ok_s]),
                &clang,
                None,
                &mut empty_in,
                &mut FailingStreamWriter { remaining_ok: 0 },
            )
            .is_err(),
        "version and check writer errors",
    )?;
    for (chk_args, expected_code) in [
        (&["rook", "check", &ok_s][..], ExitCode::SUCCESS),
        (&["rook", "check", "--strict-r46", &ok_s], ExitCode::SUCCESS),
        (
            &["rook", "check", "--strict-r46", &anti_s],
            ExitCode::FAILURE,
        ),
        (&["rook", "check", &bad_s], ExitCode::FAILURE),
        (&["rook"], ExitCode::FAILURE),
        (
            &["rook", "check", "/nonexistent_check.R"],
            ExitCode::FAILURE,
        ),
    ] {
        let code = rook_exit_code(
            &argv(chk_args),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
            &mut Vec::new(),
        );
        ensure(code == expected_code, "rook check exit code")?;
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Exercises `rook fmt` (`--check`, `--write`, `PrintStdout`, syntax errors, missing file, writer errors).
#[test]
fn rook_fmt_subcommand_covers_all_modes_and_error_branches() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_fmt_only_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_bad = tmp.join("bad.R");
    let r_fmt = tmp.join("messy.R");
    fs::write(&r_bad, "1 +")?;
    fs::write(&r_fmt, "x<-1L+2L\n")?;
    let (bad_s, fmt_s) = (
        r_bad.to_string_lossy().into_owned(),
        r_fmt.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    ensure(
        run_rook_cli(
            &argv(&["rook", "fmt", "--check", &fmt_s]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "messy fmt --check",
    )?;
    let mut printed_fmt = Vec::new();
    run_rook_cli(
        &argv(&["rook", "fmt", &fmt_s]),
        &clang,
        None,
        &mut empty_in,
        &mut printed_fmt,
    )?;
    ensure(!printed_fmt.is_empty(), "fmt stdout output")?;
    let wr_err = run_rook_cli(
        &argv(&["rook", "fmt", &fmt_s]),
        &clang,
        None,
        &mut empty_in,
        &mut FailingStreamWriter { remaining_ok: 0 },
    )
    .is_err();
    let bad_err = run_rook_cli(
        &argv(&["rook", "fmt", &bad_s]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )
    .is_err();
    let miss_err = run_rook_cli(
        &argv(&["rook", "fmt", "/nonexistent_fmt.R"]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )
    .is_err();
    run_rook_cli(
        &argv(&["rook", "fmt", "--write", &fmt_s]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    run_rook_cli(
        &argv(&["rook", "fmt", "--check", &fmt_s]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    let _ = fs::remove_dir_all(&tmp);
    ensure(wr_err && bad_err && miss_err, "fmt error branches")
}

/// Exercises `rook repl` CLI state persistence, diagnostic recovery, EOF, and stream failure branches.
#[test]
fn rook_repl_cli_and_stream_error_branches_succeed() -> RookResult<()> {
    let clang = ClangToolDriver::default();
    let repl_script = b"\nk_pers <- 40L\nk_pers + 2L\n1 +\nstop('repl_err')\n:q\n";
    let mut repl_cursor = Cursor::new(repl_script.as_slice());
    let mut repl_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "repl", "-O2"]),
        &clang,
        None,
        &mut repl_cursor,
        &mut repl_out,
    )?;
    let repl_text = String::from_utf8_lossy(&repl_out);
    ensure(
        repl_text.contains("[1] 42") && repl_text.contains("repl_err"),
        "REPL persistent state + diagnostic recovery",
    )?;

    let mut eof_in = Cursor::new(&b""[..]);
    run_repl(OptLevel::O0, &mut eof_in, &mut Vec::new())?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b""[..]),
            &mut FailingStreamWriter { remaining_ok: 0 },
        )
        .is_err()
            && run_repl(
                OptLevel::O0,
                &mut Cursor::new(&b""[..]),
                &mut FailingStreamWriter { remaining_ok: 1 },
            )
            .is_err()
            && run_repl(OptLevel::O0, &mut FailingStreamReader, &mut Vec::new()).is_err()
            && run_repl(
                OptLevel::O0,
                &mut Cursor::new(&b""[..]),
                &mut FailingStreamWriter { remaining_ok: 2 },
            )
            .is_err()
            && run_repl(
                OptLevel::O0,
                &mut Cursor::new(&b"1L + 1L\n"[..]),
                &mut FailingStreamWriter { remaining_ok: 2 },
            )
            .is_err()
            && run_repl(
                OptLevel::O0,
                &mut Cursor::new(&b"1 +\n"[..]),
                &mut FailingStreamWriter { remaining_ok: 2 },
            )
            .is_err(),
        "REPL stream error branches",
    )
}

/// Runs the parallel `rook-lit` harness across all 12 conformance and IR domains plus all 45 negative syntax files.
#[test]
fn all_twelve_conformance_and_lit_domains_pass_end_to_end() -> RookResult<()> {
    let ws_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut suite_files = Vec::new();
    collect_lit_files(&ws_root.join("tests/conformance"), &["R"], &mut suite_files)?;
    collect_lit_files(
        &ws_root.join("tests/lit"),
        &["hlrir", "rir", "mlir", "ll", "R"],
        &mut suite_files,
    )?;
    ensure(suite_files.len() >= 215, "expected >= 215 lit files")?;

    let sb_root = std::env::temp_dir().join(format!("rook_e2e_lit_sb_{}", std::process::id()));
    let _ = fs::remove_dir_all(&sb_root);
    let cfg = LitConfig::new(
        PathBuf::from(env!("CARGO_BIN_EXE_rook")),
        PathBuf::from(env!("CARGO_BIN_EXE_rook-fc1")),
        sb_root.clone(),
        Duration::from_secs(600),
    );
    let report = run_lit_suite(&suite_files, &cfg)?;
    let _ = fs::remove_dir_all(&sb_root);
    ensure(
        report.passed == suite_files.len() && report.failures.is_empty(),
        "100% pass rate across all 12 conformance domains",
    )?;

    let neg_dir = ws_root.join("tests/conformance/02_parser/negative_syntax");
    let mut neg_files: Vec<PathBuf> = fs::read_dir(&neg_dir)
        .map_err(|e| RookError::io_with_path(&neg_dir, e))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("R"))
        .collect();
    neg_files.sort();
    ensure(neg_files.len() >= 45, "expected 45 negative syntax files")?;
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    for nf in &neg_files {
        let nf_str = nf.to_string_lossy().into_owned();
        ensure(
            run_rook_cli(
                &argv(&["rook", "check", &nf_str]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "negative_syntax file must fail rook check",
        )?;
    }
    Ok(())
}
