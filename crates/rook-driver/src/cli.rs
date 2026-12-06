// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed CLI flag and subcommand parsers for `rook` and `rook-fc1` (`rook-driver::cli`).
//!
//! Mirrors LLVM Flang's `flang` user driver vs `flang -fc1` developer frontend split, parsing raw
//! `argv` slices into validated [`RookCommand`] and [`Fc1Options`] values without panics.

use rook_codegen::{CrtLinkage, OptLevel, TargetConfig};
use rook_error::{RookError, RookResult};
use std::path::PathBuf;

/// Optional CLI target triple, microarchitecture CPU, and MSVC CRT linkage overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetOverrides {
    /// Optional `--target <triple>` override (`None` selects [`TargetConfig::host`]).
    pub triple: Option<String>,
    /// Optional `--target-cpu <cpu>` override (`"native"`, `"x86-64-v2"`, `"x86-64-v3"`, `"x86-64-v4"`, `"oryon-1"`, etc.).
    pub cpu: Option<String>,
    /// Windows `MSVC` CRT linkage mode (`--msvc-crt <md|mt>`, defaults to [`CrtLinkage::DynamicMd`]).
    pub crt_linkage: CrtLinkage,
}

impl TargetOverrides {
    /// Resolves these CLI overrides into a validated [`TargetConfig`].
    ///
    /// # Returns
    /// Resolved [`TargetConfig`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) if `self.triple` or `self.cpu` is unrecognized.
    pub fn resolve(&self) -> RookResult<TargetConfig> {
        TargetConfig::from_cli_overrides(
            self.triple.as_deref(),
            self.cpu.as_deref(),
            self.crt_linkage,
        )
    }
}

/// Optimization stage selector for `rook-fc1` IR emission (`--emit-hlrir` vs `--opt-hlrir`,
/// `--emit-rir` vs `--opt-rir`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassStage {
    /// Emit verified IR prior to pass optimization (`--emit-hlrir` / `--emit-rir`).
    Raw,
    /// Emit verified IR after running optimization passes (`--opt-hlrir` / `--opt-rir`).
    Optimized,
}

/// Pipeline inspection stage requested from `rook-fc1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fc1Action {
    /// `--emit-tokens`: Lossless token and trivia dump.
    EmitTokens,
    /// `--emit-ast`: Canonical S-expression AST dump.
    EmitAst,
    /// `--unparse`: Canonical minimal-parenthesis (or `--lossless` trivia-preserving) R source.
    Unparse {
        /// When `true` (`--lossless`), emits trivia-preserving lossless source text.
        lossless: bool,
    },
    /// `--emit-sema`: Scope graph, purity, primitive guards, strictness, and lattice summary.
    EmitSema,
    /// `--emit-hlrir` / `--opt-hlrir`: Textual `.hlrir` SSA assembly before/after optimization.
    EmitHlrir {
        /// Raw vs pass-optimized `HLRIR` stage.
        stage: PassStage,
    },
    /// `--emit-rir` / `--opt-rir`: Bufferized & loop-versioned `.rir` assembly before/after COW opt.
    EmitRir {
        /// Raw vs pass-optimized `RIR` stage.
        stage: PassStage,
    },
    /// `--emit-mlir`: Lowered and optimized upstream MLIR dialects.
    EmitMlir,
    /// `--emit-llvm`: Target-configured opaque-pointer LLVM IR (`.ll`).
    EmitLlvm,
    /// `--emit-asm`: Native target assembly (`.s` / `.asm`).
    EmitAsm,
}

/// Validated `rook-fc1` developer frontend invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fc1Options {
    /// When `true` (`--version` / `-V`), prints compiler version & target metadata and exits.
    pub version_only: bool,
    /// Pipeline inspection action to perform.
    pub action: Fc1Action,
    /// Input `.R`, `.hlrir`, or `.rir` file path (empty when `version_only` is `true`).
    pub input: PathBuf,
    /// Optimization tier (`-O0`..`-O3`, defaults to `OptLevel::O3`).
    pub opt_level: OptLevel,
    /// Optional `--target`, `--target-cpu`, and `--msvc-crt` overrides.
    pub target: TargetOverrides,
}

/// Output mode for `rook fmt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtMode {
    /// Print canonically formatted R source to standard output.
    PrintStdout,
    /// Overwrite the input `.R` file in place (`-w` / `--write`).
    WriteInPlace,
    /// Verify the input `.R` file is already canonically formatted (`--check`).
    CheckFormatted,
}

/// Validated user-facing `rook` CLI subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RookCommand {
    /// `rook --version` / `rook -V`: Print version, host triple, and default SIMD microarchitecture.
    Version,
    /// `rook build [--portable] <file.R> -o <bin|out.rookb>`: Ahead-of-Time native binary or portable `.rookb` compilation.
    Build {
        /// Input `.R` script path.
        input: PathBuf,
        /// Destination executable or `.rookb` bundle path (`-o <path>`).
        output: PathBuf,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Target triple, CPU, and MSVC CRT overrides.
        target: TargetOverrides,
        /// Emit a standalone OS/CPU-independent `.rookb` (`ROOKAOT\x02`) bytecode bundle.
        portable: bool,
    },
    /// `rook run <file.R> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [-- args...]`: ORC JIT compile and execute in-process.
    Run {
        /// Input `.R` script path.
        input: PathBuf,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Target triple and CPU overrides for JIT preparation.
        target: TargetOverrides,
        /// Trailing script arguments following `--` (`commandArgs()`).
        trailing_args: Vec<String>,
    },
    /// `rook check <file.R>`: Fast static syntax, lexical scope, purity, and lattice verification.
    Check {
        /// Input `.R` script path.
        input: PathBuf,
    },
    /// `rook fmt [-w|--write|--check] <file.R>`: Canonical R source formatting via `rook-unparser`.
    Fmt {
        /// Input `.R` script path.
        input: PathBuf,
        /// Formatting output/verification mode.
        mode: FmtMode,
    },
    /// `rook repl [-O0|-O1|-O2|-O3]`: Interactive JIT REPL maintaining persistent `.GlobalEnv`.
    Repl {
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
    },
    /// `rook exec-bundle [<bundle.rookb>] [-O0|-O1|-O2|-O3] [-- args...]`: Execute a pre-lowered `ROOKAOT` bundle from disk or `stdin`.
    ExecBundle {
        /// Optional path to a `.rookb` bundle file (`None` reads from `stdin`).
        input: Option<PathBuf>,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Trailing script arguments following `--` (`commandArgs()`).
        trailing_args: Vec<String>,
    },
}

/// Constructs a structured driver CLI diagnostic error.
///
/// # Arguments
/// * `tool` - CLI driver name (`"rook"` or `"rook-fc1"`).
/// * `message` - Human-readable error explanation.
///
/// # Returns
/// [`RookError::ToolQualityGate`] carrying `tool` and `message`.
#[must_use]
pub fn driver_err(tool: &'static str, message: impl Into<String>) -> RookError {
    RookError::ToolQualityGate {
        tool,
        message: message.into(),
    }
}

/// Matches `-O0`..`-O3` optimization flags without fallible branches.
///
/// # Arguments
/// * `tok` - Candidate CLI token.
///
/// # Returns
/// `Some(OptLevel)` for `-O0`..`-O3`, otherwise `None`.
#[must_use]
fn match_opt_flag(tok: &str) -> Option<OptLevel> {
    match tok {
        "-O0" => Some(OptLevel::O0),
        "-O1" => Some(OptLevel::O1),
        "-O2" => Some(OptLevel::O2),
        "-O3" => Some(OptLevel::O3),
        _ => None,
    }
}

/// Consumes a `--target`, `--target-cpu`, or `--msvc-crt` two-token flag pair from `tokens` at `idx`.
///
/// # Arguments
/// * `tool` - CLI driver name (`"rook"` or `"rook-fc1"`).
/// * `tok` - Current flag token (`tokens[idx]`).
/// * `tokens` - Full slice of CLI tokens.
/// * `idx` - Current token index.
/// * `overrides` - Mutable [`TargetOverrides`] accumulator.
///
/// # Returns
/// `Ok(Some(next_idx))` when `tok` was a target flag, `Ok(None)` when unrelated.
///
/// # Errors
/// Returns [`RookError`] on missing flag argument or invalid `--msvc-crt` value.
fn try_parse_target_flag(
    tool: &'static str,
    tok: &str,
    tokens: &[String],
    idx: usize,
    overrides: &mut TargetOverrides,
) -> RookResult<Option<usize>> {
    let flag_kind = match tok {
        "--target" => 1_u8,
        "--target-cpu" => 2_u8,
        "--msvc-crt" => 3_u8,
        _ => return Ok(None),
    };
    let val_idx = idx.saturating_add(1);
    let Some(val) = tokens.get(val_idx) else {
        return Err(driver_err(tool, format!("flag '{tok}' requires a value")));
    };
    match flag_kind {
        1 => overrides.triple = Some(val.clone()),
        2 => overrides.cpu = Some(val.clone()),
        _ => overrides.crt_linkage = CrtLinkage::from_cli_str(val)?,
    }
    Ok(Some(idx.saturating_add(2)))
}

/// Parses `rook-fc1` arguments (including `argv[0]`) into a strongly-typed [`Fc1Options`].
///
/// # Arguments
/// * `args` - Full command-line argument slice starting with `argv[0]`.
///
/// # Returns
/// Validated [`Fc1Options`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] or [`RookError::UnsupportedTargetSpec`] on unknown, conflicting, or missing flags/inputs.
pub fn parse_fc1_args(args: &[String]) -> RookResult<Fc1Options> {
    let rest = args.get(1..).unwrap_or_default();
    let mut action: Option<Fc1Action> = None;
    let mut lossless = false;
    let mut opt_level = OptLevel::O3;
    let mut target = TargetOverrides::default();
    let mut input: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(arg) = rest.get(idx) {
        if matches!(arg.as_str(), "--version" | "-V") {
            return Ok(Fc1Options {
                version_only: true,
                action: Fc1Action::EmitTokens,
                input: PathBuf::new(),
                opt_level,
                target,
            });
        }
        if let Some(next_idx) = try_parse_target_flag("rook-fc1", arg, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(arg) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        let parsed_act = match arg.as_str() {
            "--emit-tokens" => Some(Fc1Action::EmitTokens),
            "--emit-ast" => Some(Fc1Action::EmitAst),
            "--unparse" => Some(Fc1Action::Unparse { lossless: false }),
            "--emit-sema" => Some(Fc1Action::EmitSema),
            "--emit-hlrir" => Some(Fc1Action::EmitHlrir {
                stage: PassStage::Raw,
            }),
            "--opt-hlrir" => Some(Fc1Action::EmitHlrir {
                stage: PassStage::Optimized,
            }),
            "--emit-rir" => Some(Fc1Action::EmitRir {
                stage: PassStage::Raw,
            }),
            "--opt-rir" => Some(Fc1Action::EmitRir {
                stage: PassStage::Optimized,
            }),
            "--emit-mlir" => Some(Fc1Action::EmitMlir),
            "--emit-llvm" => Some(Fc1Action::EmitLlvm),
            "--emit-asm" => Some(Fc1Action::EmitAsm),
            _ => None,
        };
        if let Some(next_act) = parsed_act {
            if action.is_some() {
                return Err(driver_err("rook-fc1", "multiple emit actions supplied"));
            }
            action = Some(next_act);
            idx = idx.saturating_add(1);
            continue;
        }
        match arg.as_str() {
            "--lossless" => lossless = true,
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook-fc1",
                    format!("unknown rook-fc1 flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook-fc1",
                        "multiple input files supplied to rook-fc1",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
        idx = idx.saturating_add(1);
    }

    let Some(mut resolved_action) = action else {
        return Err(driver_err(
            "rook-fc1",
            "rook-fc1 requires an emit action (--emit-tokens, --emit-ast, --unparse, --emit-sema, --emit-hlrir, --opt-hlrir, --emit-rir, --opt-rir, --emit-mlir, --emit-llvm, --emit-asm)",
        ));
    };
    let Some(input_path) = input else {
        return Err(driver_err(
            "rook-fc1",
            "rook-fc1 requires an input source file",
        ));
    };
    if let Fc1Action::Unparse { lossless: l_slot } = &mut resolved_action {
        *l_slot = lossless;
    }

    Ok(Fc1Options {
        version_only: false,
        action: resolved_action,
        input: input_path,
        opt_level,
        target,
    })
}

/// Parses user-facing `rook` CLI arguments (including `argv[0]`) into a [`RookCommand`].
///
/// # Arguments
/// * `args` - Full command-line argument slice starting with `argv[0]`.
///
/// # Returns
/// Validated [`RookCommand`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] or [`RookError::UnsupportedTargetSpec`] on missing subcommands, invalid flags, or missing paths.
pub fn parse_rook_args(args: &[String]) -> RookResult<RookCommand> {
    let Some(sub) = args.get(1).map(String::as_str) else {
        return Err(driver_err(
            "rook",
            "usage: rook <build|run|check|fmt|repl|--version> [options] [file.R]",
        ));
    };
    let rest = args.get(2..).unwrap_or_default();
    match sub {
        "--version" | "-V" | "version" => Ok(RookCommand::Version),
        "build" => parse_build_subcommand(rest),
        "run" => parse_run_subcommand(rest),
        "check" => parse_check_subcommand(rest),
        "fmt" => parse_fmt_subcommand(rest),
        "repl" => parse_repl_subcommand(rest),
        "exec-bundle" => parse_exec_bundle_subcommand(rest),
        other => Err(driver_err(
            "rook",
            format!(
                "unknown rook subcommand '{other}' (expected build, run, check, fmt, repl, or --version)"
            ),
        )),
    }
}

/// Parses `rook build <file.R> -o <bin> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [--msvc-crt <md|mt>]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook build`.
///
/// # Returns
/// [`RookCommand::Build`].
///
/// # Errors
/// Returns [`RookError`] on missing `<file.R>`, missing `-o <bin>`, or unknown flags.
fn parse_build_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut target = TargetOverrides::default();
    let mut portable = false;
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if let Some(next_idx) = try_parse_target_flag("rook", tok, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        match tok.as_str() {
            "--portable" => {
                portable = true;
            }
            "-o" => {
                let next_idx = idx.saturating_add(1);
                let Some(out_str) = rest.get(next_idx) else {
                    return Err(driver_err(
                        "rook",
                        "flag '-o' requires an output executable path",
                    ));
                };
                output = Some(PathBuf::from(out_str));
                idx = idx.saturating_add(2);
                continue;
            }
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook",
                    format!("unknown 'rook build' flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook",
                        "multiple input files supplied to 'rook build'",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
        idx = idx.saturating_add(1);
    }

    let Some(in_path) = input else {
        return Err(driver_err(
            "rook",
            "'rook build' requires an input <file.R>",
        ));
    };
    let Some(out_path) = output else {
        return Err(driver_err("rook", "'rook build' requires '-o <bin>'"));
    };
    let is_rookb_ext = out_path.extension().and_then(|e| e.to_str()) == Some("rookb");
    Ok(RookCommand::Build {
        input: in_path,
        output: out_path,
        opt_level,
        target,
        portable: portable || is_rookb_ext,
    })
}

/// Parses `rook run <file.R> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [-- args...]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook run`.
///
/// # Returns
/// [`RookCommand::Run`].
///
/// # Errors
/// Returns [`RookError`] on missing `<file.R>` or unknown flags before `--`.
fn parse_run_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut target = TargetOverrides::default();
    let mut trailing_args = Vec::new();
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if tok == "--" {
            let tail_start = idx.saturating_add(1);
            trailing_args.extend(rest.get(tail_start..).unwrap_or_default().iter().cloned());
            break;
        }
        if let Some(next_idx) = try_parse_target_flag("rook", tok, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook run' flag '{tok}'"),
            ));
        }
        if input.is_some() {
            return Err(driver_err(
                "rook",
                "unexpected positional argument in 'rook run' (pass '--' before script args)",
            ));
        }
        input = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }

    let Some(in_path) = input else {
        return Err(driver_err("rook", "'rook run' requires an input <file.R>"));
    };
    Ok(RookCommand::Run {
        input: in_path,
        opt_level,
        target,
        trailing_args,
    })
}

/// Parses `rook check <file.R>`.
///
/// # Arguments
/// * `rest` - Arguments following `rook check`.
///
/// # Returns
/// [`RookCommand::Check`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] unless exactly one `<file.R>` path is provided.
fn parse_check_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let [only] = rest else {
        return Err(driver_err("rook", "usage: rook check <file.R>"));
    };
    if only.starts_with('-') {
        return Err(driver_err(
            "rook",
            format!("unknown 'rook check' flag '{only}'"),
        ));
    }
    Ok(RookCommand::Check {
        input: PathBuf::from(only),
    })
}

/// Parses `rook fmt [-w|--write|--check] <file.R>`.
///
/// # Arguments
/// * `rest` - Arguments following `rook fmt`.
///
/// # Returns
/// [`RookCommand::Fmt`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on missing `<file.R>` or unknown flags.
fn parse_fmt_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut mode = FmtMode::PrintStdout;
    let mut input: Option<PathBuf> = None;

    for tok in rest {
        match tok.as_str() {
            "-w" | "--write" => mode = FmtMode::WriteInPlace,
            "--check" => mode = FmtMode::CheckFormatted,
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook",
                    format!("unknown 'rook fmt' flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook",
                        "multiple input files supplied to 'rook fmt'",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
    }

    let Some(in_path) = input else {
        return Err(driver_err(
            "rook",
            "usage: rook fmt [-w|--write|--check] <file.R>",
        ));
    };
    Ok(RookCommand::Fmt {
        input: in_path,
        mode,
    })
}

/// Parses `rook repl [-O0|-O1|-O2|-O3]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook repl`.
///
/// # Returns
/// [`RookCommand::Repl`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on unknown flags or unexpected positional arguments.
fn parse_repl_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut opt_level = OptLevel::O2;
    for tok in rest {
        let Some(ol) = match_opt_flag(tok) else {
            return Err(driver_err(
                "rook",
                format!("unexpected 'rook repl' argument '{tok}'"),
            ));
        };
        opt_level = ol;
    }
    Ok(RookCommand::Repl { opt_level })
}

/// Parses `rook exec-bundle [<bundle.rookb>] [-O0|-O1|-O2|-O3] [-- args...]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook exec-bundle`.
///
/// # Returns
/// [`RookCommand::ExecBundle`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on unknown flags or multiple bundle file paths before `--`.
fn parse_exec_bundle_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut trailing_args = Vec::new();
    for (idx, tok) in rest.iter().enumerate() {
        if tok == "--" {
            let tail_start = idx.saturating_add(1);
            trailing_args.extend(rest.get(tail_start..).unwrap_or_default().iter().cloned());
            break;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook exec-bundle' flag '{tok}'"),
            ));
        }
        if input.is_some() {
            return Err(driver_err(
                "rook",
                "multiple bundle files supplied to 'rook exec-bundle'",
            ));
        }
        input = Some(PathBuf::from(tok));
    }
    Ok(RookCommand::ExecBundle {
        input,
        opt_level,
        trailing_args,
    })
}
