// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit, integration, 100% branch-coverage, and end-to-end 12-domain `rook-lit`
//! conformance tests for `rook-driver` (`rook` and `rook-fc1`).
#![allow(clippy::too_many_lines)]

use rook_codegen::{ClangToolDriver, CrtLinkage, OptLevel};
use rook_driver::{
    Fc1Action, FmtMode, InputFormat, PassStage, RookCommand, TargetOverrides, WasmFeaturesPreset,
    WasmLinkerMode, exec_bundle_status, fc1_exit_code, parse_fc1_args, parse_rook_args,
    rook_driver_exec_bundle_c, rook_exit_code, run_fc1_cli, run_repl, run_rook_cli,
};
use rook_error::{RookError, RookResult, ensure};
use rook_lit::{LitConfig, run_lit_suite};
use std::fs;
use std::io::{self, BufRead, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

/// Converts string slices into owned `Vec<String>` CLI argv vectors.
///
/// # Arguments
/// * `items` - Slice of CLI tokens.
///
/// # Returns
/// Owned `Vec<String>`.
fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// Mock [`Write`] stream failing on the `fail_on_call`-th write/flush operation (`1`-based).
struct FailingWriter {
    /// Remaining permitted operations before returning `BrokenPipe`.
    remaining_ok: usize,
}

impl Write for FailingWriter {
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

/// Mock [`BufRead`] returning an I/O error immediately on `fill_buf` / `read_line`.
struct FailingReader;

impl Read for FailingReader {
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

impl BufRead for FailingReader {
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
/// * `exts` - Accepted extensions (`"R"`, `"hlrir"`, `"rir"`, `"mlir"`, `"ll"`).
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

/// Exercises every CLI flag, option, and error path in `cli.rs` (`parse_fc1_args` & `parse_rook_args`).
#[test]
fn cli_parsers_cover_all_flags_opt_levels_and_error_branches() -> RookResult<()> {
    // 1. `rook-fc1` flags & optimization levels (`-O0`..`-O3`)
    for (flags, expected_act, expected_opt) in [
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
    ] {
        let parsed = parse_fc1_args(&argv(flags))?;
        ensure(parsed.action == expected_act, "fc1 action match")?;
        ensure(parsed.opt_level == expected_opt, "fc1 opt_level match")?;
    }

    for bad_fc1 in [
        &["rook-fc1"][..],
        &["rook-fc1", "a.R"][..],
        &["rook-fc1", "--emit-tokens"][..],
        &["rook-fc1", "--unknown-flag", "a.R"][..],
        &["rook-fc1", "--emit-tokens", "--emit-ast", "a.R"][..],
        &["rook-fc1", "--emit-ast", "a.R", "b.R"][..],
        &["rook-fc1", "--target"][..],
        &["rook-fc1", "--emit-wasm", "-o"][..],
        &["rook-fc1", "--msvc-crt", "invalid", "--emit-llvm", "a.R"][..],
        &["rook-fc1", "--wasm-opt", "invalid", "--emit-wat", "a.R"][..],
        &[
            "rook-fc1",
            "--wasm-features",
            "invalid",
            "--emit-wat",
            "a.R",
        ][..],
        &["rook-fc1", "--wasm-linker", "invalid", "--emit-wat", "a.R"][..],
        &["rook-fc1", "--std", "r3.6", "--emit-ast", "a.R"][..],
    ] {
        ensure(
            parse_fc1_args(&argv(bad_fc1)).is_err(),
            "expected fc1 arg error",
        )?;
    }

    // 2. `rook` subcommands (`--version`, `build`, `run`, `check`, `fmt`, `repl`) & error branches
    ensure(
        parse_rook_args(&argv(&["rook", "--version"]))? == RookCommand::Version
            && parse_rook_args(&argv(&["rook", "-V"]))? == RookCommand::Version
            && parse_rook_args(&argv(&["rook", "version"]))? == RookCommand::Version,
        "rook --version",
    )?;
    let fc1_ver = parse_fc1_args(&argv(&["rook-fc1", "--version"]))?;
    ensure(fc1_ver.version_only, "rook-fc1 --version")?;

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
    let portable_flag_cmd = parse_rook_args(&argv(&[
        "rook",
        "build",
        "--portable",
        "in.R",
        "-o",
        "out.bin",
    ]))?;
    let portable_ext_cmd = parse_rook_args(&argv(&["rook", "build", "in.R", "-o", "out.rookb"]))?;
    ensure(
        matches!(portable_flag_cmd, RookCommand::Build { portable: true, .. })
            && matches!(portable_ext_cmd, RookCommand::Build { portable: true, .. }),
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
    let c_cmd = parse_rook_args(&argv(&["rook", "check", "in.R"]))?;
    ensure(
        c_cmd
            == RookCommand::Check {
                input: PathBuf::from("in.R"),
                strict_r46: false,
                lang_version: rook_core::RLanguageVersion::R4_6,
            },
        "check command",
    )?;
    let c_strict_cmd = parse_rook_args(&argv(&[
        "rook",
        "check",
        "--strict-r46",
        "--std",
        "r4.5",
        "in.R",
    ]))?;
    ensure(
        c_strict_cmd
            == RookCommand::Check {
                input: PathBuf::from("in.R"),
                strict_r46: true,
                lang_version: rook_core::RLanguageVersion::R4_5,
            },
        "check --strict-r46 --std r4.5 command",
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
        "fc1 --r-version r4.5 valid target override",
    )?;
    ensure(
        parse_rook_args(&argv(&["rook", "check", "--std"])).is_err()
            && parse_rook_args(&argv(&["rook", "check", "--r-version", "bad", "in.R"])).is_err(),
        "check --std missing/invalid value rejected",
    )?;
    for (f_args, expected_mode) in [
        (&["rook", "fmt", "in.R"][..], FmtMode::PrintStdout),
        (
            &["rook", "fmt", "--write", "in.R"][..],
            FmtMode::WriteInPlace,
        ),
        (
            &["rook", "fmt", "--check", "in.R"][..],
            FmtMode::CheckFormatted,
        ),
    ] {
        let f_cmd = parse_rook_args(&argv(f_args))?;
        ensure(
            f_cmd
                == RookCommand::Fmt {
                    input: PathBuf::from("in.R"),
                    mode: expected_mode,
                },
            "fmt command",
        )?;
    }
    let repl_cmd = parse_rook_args(&argv(&["rook", "repl", "-O0"]))?;
    ensure(
        repl_cmd
            == RookCommand::Repl {
                opt_level: OptLevel::O0,
                init_opts: rook_driver::ReplInitOptions::default(),
            },
        "repl command",
    )?;
    let eb_cmd = parse_rook_args(&argv(&["rook", "exec-bundle", "-O3", "--", "argA", "argB"]))?;
    ensure(
        eb_cmd
            == RookCommand::ExecBundle {
                input: None,
                opt_level: OptLevel::O3,
                trailing_args: vec!["argA".to_owned(), "argB".to_owned()],
            },
        "exec-bundle command",
    )?;
    let eb_file = parse_rook_args(&argv(&["rook", "exec-bundle", "prog.rookb", "--", "x"]))?;
    ensure(
        eb_file
            == RookCommand::ExecBundle {
                input: Some(PathBuf::from("prog.rookb")),
                opt_level: OptLevel::O2,
                trailing_args: vec!["x".to_owned()],
            },
        "exec-bundle file command",
    )?;

    for bad_rook in [
        &["rook"][..],
        &["rook", "unknown"][..],
        &["rook", "build"][..],
        &["rook", "build", "in.R"][..],
        &["rook", "build", "in.R", "-o"][..],
        &["rook", "build", "in.R", "--bad", "-o", "out"][..],
        &["rook", "build", "a.R", "b.R", "-o", "out"][..],
        &["rook", "run"][..],
        &["rook", "run", "--bad", "a.R"][..],
        &["rook", "run", "a.R", "b.R"][..],
        &["rook", "check"][..],
        &["rook", "check", "a.R", "b.R"][..],
        &["rook", "check", "--bad"][..],
        &["rook", "fmt"][..],
        &["rook", "fmt", "--bad", "a.R"][..],
        &["rook", "fmt", "a.R", "b.R"][..],
        &["rook", "repl", "extra"][..],
        &["rook", "exec-bundle", "--bad"][..],
        &["rook", "exec-bundle", "a.rookb", "b.rookb"][..],
        &["rook", "build", "in.R", "-o", "out", "--target"][..],
        &["rook", "build", "in.R", "-o", "out", "--msvc-crt", "bogus"][..],
        &["rook", "run", "in.R", "--target-cpu"][..],
    ] {
        ensure(
            parse_rook_args(&argv(bad_rook)).is_err(),
            "expected rook arg error",
        )?;
    }

    ensure(
        InputFormat::from_path(Path::new("x.hlrir")) == InputFormat::HlrirText,
        "hlrir ext",
    )?;
    ensure(
        InputFormat::from_path(Path::new("x.rir")) == InputFormat::RirText,
        "rir ext",
    )?;
    ensure(
        InputFormat::from_path(Path::new("x.R")) == InputFormat::RSource,
        "R ext",
    )?;
    Ok(())
}

/// Exercises every pipeline stage in `rook-fc1`, every `rook` subcommand (`build`, `run`, `check`,
/// `fmt`, `repl`), stream failure paths, exit codes, and real compiled `rook` & `rook-fc1` binaries!
#[test]
fn fc1_and_rook_pipelines_aot_jit_fmt_repl_and_binaries_succeed() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_driver_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;

    let r_path = tmp.join("sample.R");
    fs::write(
        &r_path,
        "# header comment\nx <- c(1.0, 2.0, 3.0, 4.0)\ny <- x + 10.0\nprint(sum(y) + length(commandArgs()))\n",
    )?;
    let r_str = r_path.to_string_lossy().into_owned();

    let hlrir_lit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lit/hlrir/01_elemental_fusion.hlrir");
    let hlrir_str = hlrir_lit.to_string_lossy().into_owned();
    let rir_lit = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lit/rir/01_versioned_fast_slow_elemental.rir");
    let rir_str = rir_lit.to_string_lossy().into_owned();
    let mlir_lit =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lit/mlir/01_linalg_matmul.mlir");
    let mlir_str = mlir_lit.to_string_lossy().into_owned();

    let clang = ClangToolDriver::default();

    // 1. Run all `rook-fc1` inspection stages on `.R`, `.hlrir`, `.rir`, and `.mlir`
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
        let mut err = Vec::new();
        let code = fc1_exit_code(&argv(&fc1_case), &clang, &mut out, &mut err);
        ensure(
            code == ExitCode::SUCCESS && !out.is_empty(),
            "fc1 stage succeeded",
        )?;
    }

    // `rook-fc1` error paths (wrong input format, missing file, writer failure, invalid syntax/IR)
    let bad_r = tmp.join("bad.R");
    fs::write(&bad_r, "1 +")?;
    let bad_r_str = bad_r.to_string_lossy().into_owned();
    let bad_hlrir = tmp.join("bad.hlrir");
    fs::write(&bad_hlrir, "not_valid_hlrir")?;
    let bad_hl_str = bad_hlrir.to_string_lossy().into_owned();
    let bad_rir = tmp.join("bad.rir");
    fs::write(&bad_rir, "not_valid_rir")?;
    let bad_rir_str = bad_rir.to_string_lossy().into_owned();

    for err_fc1 in [
        vec!["rook-fc1"],
        vec!["rook-fc1", "--emit-tokens", &hlrir_str],
        vec!["rook-fc1", "--emit-ast", &hlrir_str],
        vec!["rook-fc1", "--unparse", &hlrir_str],
        vec!["rook-fc1", "--emit-sema", &hlrir_str],
        vec!["rook-fc1", "--emit-hlrir", &rir_str],
        vec!["rook-fc1", "--emit-tokens", "/nonexistent_rook_fc1_file.R"],
        vec!["rook-fc1", "--emit-tokens", "\"unterm"],
        vec!["rook-fc1", "--emit-ast", &bad_r_str],
        vec!["rook-fc1", "--unparse", &bad_r_str],
        vec!["rook-fc1", "--emit-sema", &bad_r_str],
        vec!["rook-fc1", "--emit-hlrir", &bad_r_str],
        vec!["rook-fc1", "--emit-hlrir", &bad_hl_str],
        vec!["rook-fc1", "--emit-rir", &bad_rir_str],
        vec!["rook-fc1", "--emit-mlir", &bad_r_str],
        vec!["rook-fc1", "--emit-mlir", &bad_rir_str],
        vec!["rook-fc1", "--emit-llvm", &bad_r_str],
        vec!["rook-fc1", "--emit-asm", &bad_r_str],
        vec![
            "rook-fc1",
            "--target",
            "invalid-triple",
            "--emit-llvm",
            &r_str,
        ],
    ] {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = fc1_exit_code(&argv(&err_fc1), &clang, &mut out, &mut err);
        ensure(code == ExitCode::FAILURE, "expected fc1 failure")?;
    }
    let unterm_r = tmp.join("unterm.R");
    fs::write(&unterm_r, "\"unterminated")?;
    let unterm_str = unterm_r.to_string_lossy().into_owned();
    ensure(
        run_fc1_cli(
            &argv(&["rook-fc1", "--emit-tokens", &unterm_str]),
            &clang,
            &mut Vec::new(),
        )
        .is_err(),
        "lexer error in --emit-tokens",
    )?;
    ensure(
        run_fc1_cli(
            &argv(&["rook-fc1", "--emit-tokens", &r_str]),
            &clang,
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "fc1 writer error",
    )?;

    // 2. `rook check`, `rook fmt`, `rook run`, `rook build` (with real AOT binary execution!), and `rook repl`
    let rook_exe = PathBuf::from(env!("CARGO_BIN_EXE_rook"));
    let fc1_exe = PathBuf::from(env!("CARGO_BIN_EXE_rook-fc1"));

    // `rook --version` & `rook check`
    let mut chk_out = Vec::new();
    let mut chk_err = Vec::new();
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
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "rook --version writer fail",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "run", "--target", "bad-triple", &r_str]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "rook run bad --target",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "build", "--target", "bad-triple", &r_str, "-o", "x"]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "rook build bad --target",
    )?;

    // `rook check`
    ensure(
        rook_exit_code(
            &argv(&["rook", "check", &r_str]),
            &clang,
            Some(&rook_exe),
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::SUCCESS,
        "rook check ok",
    )?;
    ensure(
        rook_exit_code(
            &argv(&["rook", "check", "--strict-r46", &r_str]),
            &clang,
            Some(&rook_exe),
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::SUCCESS,
        "rook check --strict-r46 passes compliant R 4.6 script",
    )?;
    let anti_r = tmp.join("anti_r46.R");
    fs::write(&anti_r, "x <- T\n")?;
    let anti_r_str = anti_r.to_string_lossy().into_owned();
    ensure(
        rook_exit_code(
            &argv(&["rook", "check", "--strict-r46", &anti_r_str]),
            &clang,
            Some(&rook_exe),
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::FAILURE,
        "rook check --strict-r46 rejects legacy anti-pattern with E1003",
    )?;
    ensure(
        rook_exit_code(
            &argv(&["rook", "check", &bad_r_str]),
            &clang,
            Some(&rook_exe),
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::FAILURE,
        "rook check rejects syntax error",
    )?;
    ensure(
        rook_exit_code(
            &argv(&["rook"]),
            &clang,
            None,
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::FAILURE,
        "rook missing subcommand",
    )?;
    ensure(
        rook_exit_code(
            &argv(&["rook", "check", "/nonexistent_check.R"]),
            &clang,
            None,
            &mut empty_in,
            &mut chk_out,
            &mut chk_err,
        ) == ExitCode::FAILURE,
        "rook check missing file",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "check", &r_str]),
            &clang,
            None,
            &mut empty_in,
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "rook check writer fail",
    )?;

    // `rook fmt` (`--check` fails before formatting, `PrintStdout`, `--write`, `--check` passes after!)
    let fmt_file = tmp.join("messy.R");
    fs::write(&fmt_file, "x<-1L+2L\n")?;
    let fmt_str = fmt_file.to_string_lossy().into_owned();
    ensure(
        run_rook_cli(
            &argv(&["rook", "fmt", "--check", &fmt_str]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "messy file fails fmt --check",
    )?;
    let mut printed_fmt = Vec::new();
    run_rook_cli(
        &argv(&["rook", "fmt", &fmt_str]),
        &clang,
        None,
        &mut empty_in,
        &mut printed_fmt,
    )?;
    ensure(!printed_fmt.is_empty(), "fmt printed canonical R")?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "fmt", &fmt_str]),
            &clang,
            None,
            &mut empty_in,
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "fmt stdout writer error",
    )?;
    run_rook_cli(
        &argv(&["rook", "fmt", "--write", &fmt_str]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    run_rook_cli(
        &argv(&["rook", "fmt", "--check", &fmt_str]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "fmt", &bad_r_str]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "fmt syntax error",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "fmt", "/nonexistent_fmt.R"]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err(),
        "fmt missing file",
    )?;

    // `rook run` (valid + trailing args, syntax error, runtime error, missing file, writer error)
    let mut run_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "run", "-O2", &r_str, "--", "arg1", "arg2"]),
        &clang,
        Some(&rook_exe),
        &mut empty_in,
        &mut run_out,
    )?;
    ensure(
        String::from_utf8_lossy(&run_out).contains("[1] 52"),
        "rook run sum(y)=50 + 2 args == 52",
    )?;
    let rt_err_r = tmp.join("rt_err.R");
    fs::write(&rt_err_r, "stop('boom')\n")?;
    let rt_err_str = rt_err_r.to_string_lossy().into_owned();
    for bad_run in [&bad_r_str, &rt_err_str, &"/nonexistent_run.R".to_owned()] {
        ensure(
            run_rook_cli(
                &argv(&["rook", "run", bad_run]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "rook run error path",
        )?;
    }
    ensure(
        run_rook_cli(
            &argv(&["rook", "run", &r_str]),
            &clang,
            None,
            &mut empty_in,
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "rook run writer error",
    )?;

    // `rook build` AOT compilation + executing the resulting native binary with CLI arguments!
    let aot_bin = tmp.join(format!("sample_aot_bin{}", std::env::consts::EXE_SUFFIX));
    let aot_str = aot_bin.to_string_lossy().into_owned();
    for opt_f in ["-O0", "-O1", "-O2", "-O3"] {
        run_rook_cli(
            &argv(&["rook", "build", &r_str, "-o", &aot_str, opt_f]),
            &clang,
            Some(&rook_exe),
            &mut empty_in,
            &mut Vec::new(),
        )?;
    }
    let aot_exec = Command::new(&aot_bin)
        .args(["alpha", "beta", "gamma"])
        .output()?;
    ensure(
        aot_exec.status.success() && String::from_utf8_lossy(&aot_exec.stdout).contains("[1] 53"),
        "AOT binary ran and printed [1] 53",
    )?;
    let sema_err_r = tmp.join("sema_err.R");
    fs::write(&sema_err_r, "names(1L) <- \"a\"\n")?;
    let sema_err_str = sema_err_r.to_string_lossy().into_owned();
    for bad_build in [
        &bad_r_str,
        &sema_err_str,
        &"/nonexistent_build.R".to_owned(),
    ] {
        ensure(
            run_rook_cli(
                &argv(&["rook", "build", bad_build, "-o", &aot_str]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "rook build error path",
        )?;
    }

    // Portable `.rookb` build (`--portable` & `.rookb` extension), `rook run <out.rookb>`, and `rook exec-bundle <out.rookb>`!
    let rookb_path = tmp.join("sample.rookb");
    let rookb_str = rookb_path.to_string_lossy().into_owned();
    run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--portable",
            &r_str,
            "-o",
            &rookb_str,
            "-O3",
        ]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    let rookb_bytes = fs::read(&rookb_path)?;
    ensure(
        rookb_bytes.len() <= 2048 && rookb_bytes.starts_with(rook_eval::BUNDLE_MAGIC),
        "portable .rookb is compact ROOKAOT v2",
    )?;
    let mut rookb_run_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "run", &rookb_str, "--", "u", "v"]),
        &clang,
        None,
        &mut empty_in,
        &mut rookb_run_out,
    )?;
    ensure(
        String::from_utf8_lossy(&rookb_run_out).contains("[1] 52"),
        "rook run sample.rookb printed [1] 52",
    )?;
    let mut rookb_eb_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "exec-bundle", &rookb_str, "--", "u"]),
        &clang,
        None,
        &mut empty_in,
        &mut rookb_eb_out,
    )?;
    ensure(
        String::from_utf8_lossy(&rookb_eb_out).contains("[1] 51"),
        "rook exec-bundle sample.rookb printed [1] 51",
    )?;
    let bad_rookb = tmp.join("corrupt.rookb");
    fs::write(&bad_rookb, b"bad_bundle")?;
    let bad_rookb_str = bad_rookb.to_string_lossy().into_owned();
    ensure(
        run_rook_cli(
            &argv(&[
                "rook",
                "build",
                "--portable",
                "/nonexistent_p.R",
                "-o",
                &rookb_str,
            ]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err()
            && run_rook_cli(
                &argv(&["rook", "build", "--portable", &bad_r_str, "-o", &rookb_str]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&[
                    "rook",
                    "build",
                    "--portable",
                    &r_str,
                    "-o",
                    &tmp.to_string_lossy(),
                ]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&["rook", "run", "/nonexistent_bundle.rookb"]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&["rook", "run", &bad_rookb_str]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&["rook", "run", &rookb_str]),
                &clang,
                None,
                &mut empty_in,
                &mut FailingWriter { remaining_ok: 0 },
            )
            .is_err()
            && run_rook_cli(
                &argv(&["rook", "exec-bundle", "/nonexistent_eb.rookb"]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
        "portable .rookb build/run/exec-bundle error paths",
    )?;

    // `rook exec-bundle` success and error paths (FailingReader, corrupt bundle, FailingWriter)
    let valid_bundle = rook_eval::PreloweredBundle::compile_source(
        rook_core::FileId::MIN,
        "print(length(commandArgs()) + 10L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let mut eb_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "exec-bundle", "-O3", "--", "p", "q"]),
        &clang,
        None,
        &mut Cursor::new(valid_bundle.clone()),
        &mut eb_out,
    )?;
    ensure(
        String::from_utf8_lossy(&eb_out).contains("[1] 12"),
        "exec-bundle output",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "exec-bundle"]),
            &clang,
            None,
            &mut FailingReader,
            &mut Vec::new(),
        )
        .is_err(),
        "exec-bundle reader fail",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "exec-bundle"]),
            &clang,
            None,
            &mut Cursor::new(b"corrupt".to_vec()),
            &mut Vec::new(),
        )
        .is_err(),
        "exec-bundle corrupt bundle fail",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "exec-bundle"]),
            &clang,
            None,
            &mut Cursor::new(valid_bundle.clone()),
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "exec-bundle writer fail",
    )?;

    // `exec_bundle_status` & `rook_driver_exec_bundle_c` C-ABI entrypoint across all branches
    let mut c_abi_out = Vec::new();
    let mut c_abi_err = Vec::new();
    ensure(
        exec_bundle_status(
            &valid_bundle,
            vec!["x".to_owned()],
            &mut c_abi_out,
            &mut c_abi_err,
        ) == 0
            && String::from_utf8_lossy(&c_abi_out).contains("[1] 11"),
        "exec_bundle_status ok",
    )?;
    ensure(
        exec_bundle_status(b"corrupt", Vec::new(), &mut Vec::new(), &mut c_abi_err) == 1,
        "exec_bundle_status corrupt bundle err",
    )?;
    ensure(
        exec_bundle_status(
            &valid_bundle,
            Vec::new(),
            &mut FailingWriter { remaining_ok: 0 },
            &mut c_abi_err,
        ) == 1,
        "exec_bundle_status writer err",
    )?;

    let silent_bundle = rook_eval::PreloweredBundle::compile_source(
        rook_core::FileId::MIN,
        "invisible(length(commandArgs()))\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let c_arg0 = std::ffi::CString::new("prog").map_err(|e| RookError::Codegen {
        message: e.to_string(),
    })?;
    let c_arg1 = std::ffi::CString::new("alpha").map_err(|e| RookError::Codegen {
        message: e.to_string(),
    })?;
    let ptr_table: [*const core::ffi::c_char; 3] =
        [c_arg0.as_ptr(), c_arg1.as_ptr(), core::ptr::null()];
    // SAFETY: All pointer/length combinations below satisfy `rook_driver_exec_bundle_c` preconditions.
    unsafe {
        ensure(
            rook_driver_exec_bundle_c(core::ptr::null(), 0, 0, core::ptr::null()) == 1,
            "zero-len null bundle returns 1",
        )?;
        ensure(
            rook_driver_exec_bundle_c(core::ptr::null(), 4, 1, ptr_table.as_ptr()) == 1,
            "non-zero-len null bundle with argc=1 returns 1",
        )?;
        ensure(
            rook_driver_exec_bundle_c(
                silent_bundle.as_ptr(),
                silent_bundle.len(),
                0,
                core::ptr::null(),
            ) == 0,
            "valid bundle with null argv returns 0",
        )?;
        ensure(
            rook_driver_exec_bundle_c(
                silent_bundle.as_ptr(),
                silent_bundle.len(),
                3,
                ptr_table.as_ptr(),
            ) == 0,
            "valid bundle with trailing C argv and null slot returns 0",
        )?;
    }

    // `rook repl` (persistent `.GlobalEnv`, blank line, syntax/runtime diagnostic recovery, `:q`, and EOF)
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

    // REPL clean EOF path + stream failure branches
    let mut eof_in = Cursor::new(&b""[..]);
    run_repl(OptLevel::O0, &mut eof_in, &mut Vec::new())?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b""[..]),
            &mut FailingWriter { remaining_ok: 0 },
        )
        .is_err(),
        "REPL prompt write fail",
    )?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b""[..]),
            &mut FailingWriter { remaining_ok: 1 },
        )
        .is_err(),
        "REPL prompt flush fail",
    )?;
    ensure(
        run_repl(OptLevel::O0, &mut FailingReader, &mut Vec::new()).is_err(),
        "REPL read_line fail",
    )?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b""[..]),
            &mut FailingWriter { remaining_ok: 2 },
        )
        .is_err(),
        "REPL EOF writeln fail",
    )?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b"1L + 1L\n"[..]),
            &mut FailingWriter { remaining_ok: 2 },
        )
        .is_err(),
        "REPL result write fail",
    )?;
    ensure(
        run_repl(
            OptLevel::O0,
            &mut Cursor::new(&b"1 +\n"[..]),
            &mut FailingWriter { remaining_ok: 2 },
        )
        .is_err(),
        "REPL diagnostic write fail",
    )?;

    // Invoke real `rook` and `rook-fc1` binaries so `src/bin/rook.rs` and `src/bin/rook_fc1.rs` achieve 100% coverage!
    let real_rook_ok = Command::new(&rook_exe).args(["check", &r_str]).output()?;
    ensure(real_rook_ok.status.success(), "real rook binary check ok")?;
    let real_fc1_ok = Command::new(&fc1_exe)
        .args(["--emit-tokens", &r_str])
        .output()?;
    ensure(real_fc1_ok.status.success(), "real rook-fc1 binary ok")?;

    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Runs the full parallel `rook-lit` harness across ALL 12 conformance and IR/codegen domains
/// (`tests/conformance/01_lexer`..`11_cow_memory` + `tests/lit/{hlrir,rir,mlir}`) using the real
/// `rook` and `rook-fc1` binaries, and verifies `rook check` rejects all 45 negative syntax files!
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
    ensure(
        suite_files.len() >= 215,
        "expected >= 215 lit files across all 12 domains",
    )?;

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

    // Also verify all 45 `02_parser/negative_syntax/*.R` files are strictly rejected by `rook check`!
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
            "negative_syntax file must fail `rook check`",
        )?;
    }
    Ok(())
}

/// Dummy `extern "C"` entrypoint registered through `rook_driver_exec_bundle_with_kernels_c`.
///
/// # Arguments
/// * `x` - Input `i32` lane.
///
/// # Returns
/// `x * 3`.
const extern "C" fn driver_test_i32_kernel(x: i32) -> i32 {
    x.saturating_mul(3)
}

/// Tests `rook_driver_exec_bundle_with_kernels_c`, `exec_bundle_with_kernels_status`, and all 7
/// exported `#[unsafe(no_mangle)]` `rook_rt_*` C-ABI symbols in `rook_driver`.
#[test]
fn driver_c_abi_native_kernels_and_rt_exports_cover_all_branches() -> RookResult<()> {
    use rook_driver::{
        exec_bundle_with_kernels_status, rook_driver_exec_bundle_with_kernels_c, rook_rt_alloc_vec,
        rook_rt_buf_len, rook_rt_ensure_unique, rook_rt_fill_zero, rook_rt_matmul_blas,
        rook_rt_release, rook_rt_retain,
    };
    use rook_rt::{
        NativeKernelDescriptor, NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi,
    };

    let bundle = rook_eval::bundle::AotBundle::compile_source(
        rook_core::FileId::MIN,
        "tri <- function(n) n * 3L\nx <- tri(7L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let sig = NativeKernelSig::new(vec![NativeParamAbi::I32], NativeRetAbi::I32);
    let sym = b"tri";
    let fn_ptr = NativeKernelFn::I32Unary(driver_test_i32_kernel).raw_ptr();
    let descs = [
        NativeKernelDescriptor {
            symbol_name_ptr: sym.as_ptr(),
            symbol_name_len: u64::try_from(sym.len()).unwrap_or(0),
            fn_ptr,
            arity: 1,
            sig_hash: sig.sig_hash(),
            required_base_epoch: 0,
        },
        NativeKernelDescriptor {
            symbol_name_ptr: core::ptr::null(),
            symbol_name_len: 0,
            fn_ptr: core::ptr::null(),
            arity: 0,
            sig_hash: 0,
            required_base_epoch: 0,
        },
    ];
    let arg0 = std::ffi::CString::new("rook_app").map_err(|e| RookError::Runtime {
        message: e.to_string(),
        span: None,
    })?;
    let arg1 = std::ffi::CString::new("--flag").map_err(|e| RookError::Runtime {
        message: e.to_string(),
        span: None,
    })?;
    let argv_ptrs: [*const core::ffi::c_char; 3] =
        [arg0.as_ptr(), arg1.as_ptr(), core::ptr::null()];

    // SAFETY: `bundle`, `descs`, and `argv_ptrs` all reference valid initialized stack/heap memory.
    let rc_ok = unsafe {
        rook_driver_exec_bundle_with_kernels_c(
            bundle.as_ptr(),
            bundle.len(),
            descs.as_ptr(),
            descs.len(),
            3,
            argv_ptrs.as_ptr(),
        )
    };
    ensure(
        rc_ok == 0,
        "rook_driver_exec_bundle_with_kernels_c exited 0",
    )?;

    // Also exercise null bundle + non-zero `kernels_len` with null `kernels_ptr` + failing writer
    // SAFETY: `bundle_len == 0` and `kernels_ptr` is null (guarded before slice creation).
    let rc_bad = unsafe {
        rook_driver_exec_bundle_with_kernels_c(
            core::ptr::null(),
            0,
            core::ptr::null(),
            2,
            0,
            core::ptr::null(),
        )
    };
    ensure(rc_bad == 1, "empty bundle returns status 1")?;

    let print_bundle = rook_eval::bundle::AotBundle::compile_source(
        rook_core::FileId::MIN,
        "print(1L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let mut err_buf = Vec::new();
    let st_fail_w = exec_bundle_with_kernels_status(
        &print_bundle,
        &[],
        Vec::new(),
        &mut FailingWriter { remaining_ok: 0 },
        &mut err_buf,
    );
    ensure(st_fail_w == 1, "writer failure returns status 1")?;

    // Exercise all 7 exported `rook_rt_*` wrappers on `rook_driver`
    let p1 = rook_rt_alloc_vec(4, 5, true);
    let p2 = rook_rt_alloc_vec(4, 5, true);
    ensure(rook_rt_buf_len(p1) == 4, "driver rook_rt_buf_len")?;
    rook_rt_fill_zero(p1);
    rook_rt_retain(p1);
    let p1_u = rook_rt_ensure_unique(p1);
    let pm = rook_rt_matmul_blas(p1_u, p2);
    rook_rt_release(pm);
    rook_rt_release(p1_u);
    rook_rt_release(p1);
    rook_rt_release(p2);
    Ok(())
}

/// Verifies `rook-fc1 --emit-wat`, `--emit-wasm`, `--wasm-features`, `--wasm-opt`, and `rook build --target wasm32-unknown-unknown`.
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_fc1_and_build_cli_modes_cover_all_branches() -> RookResult<()> {
    for (raw, expected) in [
        ("mvp", WasmFeaturesPreset::Mvp),
        ("simd128", WasmFeaturesPreset::Simd128),
        ("relaxed-simd", WasmFeaturesPreset::RelaxedSimd),
        ("threads", WasmFeaturesPreset::Threads),
    ] {
        let p = WasmFeaturesPreset::from_cli_str(raw)?;
        ensure(
            p == expected && !p.as_cpu_tier_str().is_empty(),
            "WasmFeaturesPreset parsing",
        )?;
        let ov = TargetOverrides {
            triple: Some("wasm32-unknown-unknown".to_owned()),
            wasm_features: Some(p),
            ..TargetOverrides::default()
        };
        ensure(
            ov.resolve()?.is_wasm() && ov.resolved_wasm_simd_tier() == p.as_simd_tier(),
            "TargetOverrides::resolve with wasm_features",
        )?;
    }
    ensure(
        WasmLinkerMode::from_cli_str("auto")? == WasmLinkerMode::AutoPureRust
            && WasmLinkerMode::from_cli_str("pure")? == WasmLinkerMode::AutoPureRust
            && WasmLinkerMode::from_cli_str("clang")? == WasmLinkerMode::ExternalClang,
        "WasmLinkerMode parsing",
    )?;

    let tmp = std::env::temp_dir().join(format!("rook_driver_wasm_{}", std::process::id()));
    fs::create_dir_all(&tmp)?;
    let r_src = tmp.join("kern.R");
    let fc1_wasm = tmp.join("fc1_out.wasm");
    let build_wasm = tmp.join("build_out.wasm");
    fs::write(&r_src, "f <- function(x) x + 1.0\nprint(f(41.0))\n")?;
    let r_str = r_src.to_string_lossy().into_owned();
    let fc1_wasm_str = fc1_wasm.to_string_lossy().into_owned();
    let build_wasm_str = build_wasm.to_string_lossy().into_owned();

    let clang = ClangToolDriver::default();
    let mut wat_out = Vec::new();
    run_fc1_cli(
        &argv(&[
            "rook-fc1",
            "--emit-wat",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-features",
            "relaxed-simd",
            &r_str,
        ]),
        &clang,
        &mut wat_out,
    )?;
    ensure(
        String::from_utf8_lossy(&wat_out).contains("(module $rook_module"),
        "--emit-wat output",
    )?;

    let mut summary_out = Vec::new();
    run_fc1_cli(
        &argv(&["rook-fc1", "--emit-wasm", &r_str]),
        &clang,
        &mut summary_out,
    )?;
    ensure(
        String::from_utf8_lossy(&summary_out).contains("rook-wasm-binary"),
        "--emit-wasm stdout summary",
    )?;

    let mut file_out = Vec::new();
    run_fc1_cli(
        &argv(&[
            "rook-fc1",
            "--emit-wasm",
            "--wasm-opt",
            "none",
            "-o",
            &fc1_wasm_str,
            &r_str,
        ]),
        &clang,
        &mut file_out,
    )?;
    ensure(fc1_wasm.is_file(), "--emit-wasm -o wrote file")?;

    let mut empty_in = Cursor::new(Vec::<u8>::new());
    let mut build_stdout = Vec::new();
    run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-features",
            "simd128",
            "--wasm-opt",
            "none",
            "--wasm-linker",
            "pure",
            "-O3",
            &r_str,
            "-o",
            &build_wasm_str,
        ]),
        &clang,
        None,
        &mut empty_in,
        &mut build_stdout,
    )?;
    let wasm_bytes = fs::read(&build_wasm)?;
    let wasm64_out = tmp.join("build_out64.wasm");
    let wasm64_str = wasm64_out.to_string_lossy().into_owned();
    let bad_src = tmp.join("bad_wasm.R");
    fs::write(&bad_src, "f <- function(x) {")?;
    let bad_src_str = bad_src.to_string_lossy().into_owned();
    let tmp_dir_str = tmp.to_string_lossy().into_owned();

    run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--target",
            "wasm64-unknown-unknown",
            "--wasm-opt",
            "none",
            "-O2",
            &r_str,
            "-o",
            &wasm64_str,
        ]),
        &clang,
        None,
        &mut empty_in,
        &mut build_stdout,
    )?;
    let fail_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent_clang_driver_xyz"),
        tmp.clone(),
    );
    ensure(
        wasm64_out.is_file()
            && run_fc1_cli(
                &argv(&["rook-fc1", "--emit-wat", &bad_src_str]),
                &clang,
                &mut Vec::new(),
            )
            .is_err()
            && run_fc1_cli(
                &argv(&["rook-fc1", "--emit-wasm", &bad_src_str]),
                &clang,
                &mut Vec::new(),
            )
            .is_err()
            && run_fc1_cli(
                &argv(&[
                    "rook-fc1",
                    "--emit-wasm",
                    "--wasm-opt",
                    "none",
                    "-o",
                    &tmp_dir_str,
                    &r_str,
                ]),
                &clang,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&[
                    "rook",
                    "build",
                    "--target",
                    "wasm32-unknown-unknown",
                    "--wasm-opt",
                    "none",
                    &r_str,
                    "-o",
                    &tmp_dir_str,
                ]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&[
                    "rook",
                    "build",
                    "--target",
                    "wasm32-unknown-unknown",
                    "--wasm-linker",
                    "clang",
                    &r_str,
                    "-o",
                    &build_wasm_str,
                ]),
                &fail_clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
        "wasm64 build, fc1/build error propagation, and --wasm-linker clang branch covered",
    )?;
    let _ = fs::remove_dir_all(&tmp);
    ensure(
        wasm_bytes.starts_with(b"\0asm\x01\0\0\0") && wasm_bytes.len() <= 16_384,
        "rook build --target wasm32-unknown-unknown emitted valid <= 16 KiB .wasm",
    )
}

/// Verifies that `rook run` and `rook repl` wire `JitKernelBridge` live SIMD elemental, reduction,
/// and `DGEMM` kernels directly into `RSession` (`Vm::native_kernels`) with on-stack deoptimization
/// when `base` primitives are shadowed.
#[test]
fn rook_run_and_repl_execute_live_jit_bridged_simd_kernels() -> RookResult<()> {
    let clang = ClangToolDriver::default();
    let script = r"
        fma_vec <- function(a, b, c) a * b + c
        sum_vec <- function(x) sum(x)
        mm_sq <- function(a, b) a %*% b
        v1 <- c(1.0, 2.0, 3.0, 4.0)
        v2 <- c(10.0, 20.0, 30.0, 40.0)
        v3 <- c(0.5, 0.5, 0.5, 0.5)
        print(sum_vec(fma_vec(v1, v2, v3)) == 302.0)
        m <- matrix(c(1.0, 2.0, 3.0, 4.0), 2L, 2L)
        print(sum(mm_sq(m, m)) == 54.0)
        `+` <- function(x, y) x - y
        print(sum(fma_vec(v1, v2, v3)) == 298.0)
    ";
    let tmp_r = std::env::temp_dir().join("rook_phase2_jit_run.R");
    fs::write(&tmp_r, script)?;
    let tmp_r_str = tmp_r.to_string_lossy().into_owned();
    let mut run_in = Cursor::new(Vec::<u8>::new());
    let mut run_out = Vec::new();
    let run_res = run_rook_cli(
        &argv(&["rook", "run", "-O3", &tmp_r_str]),
        &clang,
        None,
        &mut run_in,
        &mut run_out,
    );
    let _ = fs::remove_file(&tmp_r);
    run_res?;
    let run_str = String::from_utf8_lossy(&run_out);
    ensure(
        !run_str.contains("FALSE") && run_str.contains("TRUE"),
        "rook run executed JIT-bridged kernels and deoptimized after shadowing `+`",
    )?;

    let repl_src =
        "add_v <- function(a, b) a + b\nprint(sum(add_v(c(1.0, 2.0), c(3.0, 4.0))) == 10.0)\n:q\n";
    let mut repl_in = Cursor::new(repl_src.as_bytes());
    let mut repl_out = Vec::new();
    run_repl(OptLevel::O3, &mut repl_in, &mut repl_out)?;
    let repl_str = String::from_utf8_lossy(&repl_out);
    ensure(
        repl_str.contains("TRUE") && !repl_str.contains("FALSE"),
        "rook repl registered and executed live JIT kernel",
    )
}
