// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed JSON showcase compiler, fuel-bounded runner, and checkpointing step debugger (`rook-wasm::showcase`).
//!
//! Powers the `passglass_*` WebAssembly C-ABI exports with multi-stage IR correlation
//! (`MLIR`, `LLVM IR`, `WAT`, `x86_64`, `AArch64`) and non-blocking `RSession` step-through debugging.

/// Strongly-typed `Passglass*` request and response `serde` codecs.
///
mod codecs;
/// Fuel-bounded `RSession` showcase runner and step debugger.
///
mod runner_debugger;

pub use codecs::{
    PassglassBindingView, PassglassBreakpointEntry, PassglassCompileRequest,
    PassglassCompileResponse, PassglassCorrelationView, PassglassDebugDisposeResponse,
    PassglassDebugRequest, PassglassDebugStateResponse, PassglassDebugStepFlags,
    PassglassErrorResponse, PassglassLineRange, PassglassLintView, PassglassOptLevelInput,
    PassglassRunRequest, PassglassRunResponse, PassglassTracebackFrame, format_error_response_json,
    traceback_frame_to_json,
};
pub use runner_debugger::{
    WasmDebugSession, showcase_compile_json, showcase_debug_json, showcase_run_json,
};

use rook_ast::format_ast_sexp;
use rook_codegen::{
    CodegenContext, LineCorrelationMap, OptLevel, OutputLineRange, TargetConfig,
    emit_aarch64_asm_preview, emit_x86_64_asm_preview, lower_mlir_to_wasm,
    lower_rir_to_mlir_with_sources, print_mlir_correlated, run_mlir_passes,
    translate_mlir_to_llvm_ir_correlated,
};
use rook_core::{RLanguageVersion, Resolved, Unresolved};
use rook_error::{RookError, RookResult, SourceProvider};
use rook_hlrir::{lower_sema_module, optimize_hlrir, print_hlrir, scalarize_small_vectors};
use rook_parser::parse_source_for_version;
use rook_rir::{bufferize_hlrir, optimize_rir, print_rir};
use rook_sema::{
    SemaModule, analyze_module_for_version, check_r46_best_practices_for_version,
    enforce_strict_r46_for_version, format_sema_summary,
};
use rook_source::{SourceMap, SymbolInterner};
use rook_unparser::unparse_canonical;
use std::collections::{BTreeMap, BTreeSet};

/// Correlated 1-based output line ranges across all lowered IR and native assembly views for one R source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowcaseLineCorrelation {
    /// One-based R source line number.
    pub source_line: u32,
    /// Correlated 1-based line ranges in textual `MLIR`.
    pub mlir_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in textual `LLVM IR` (`.ll`).
    pub llvm_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in WebAssembly Text (`.wat`).
    pub wat_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in `x86_64` (`SysV` AVX2/FMA) assembly (`.s`).
    pub x86_64_asm_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in `AArch64` (`AAPCS64` NEON) assembly (`.s`).
    pub aarch64_asm_ranges: Vec<OutputLineRange>,
}

/// Static R 4.6 best-practice advisory emitted during showcase compilation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowcaseLintItem {
    /// Canonical rule identifier (e.g. `"seq_one_to_length"`).
    pub rule: String,
    /// One-based source line number.
    pub line: u32,
    /// One-based UTF-8 column number.
    pub col: u32,
    /// Human-readable advisory message.
    pub message: String,
}

/// Full multi-stage compiler showcase output produced by [`compile_showcase_pipeline`].
#[derive(Debug, Clone)]
pub struct ShowcaseCompiledArtifacts {
    /// Selected R 4.x target language standard.
    pub lang_version: RLanguageVersion,
    /// Selected optimization tier (`O0`..`O3`).
    pub opt_level: OptLevel,
    /// Canonically formatted R source (`rook-unparser`).
    pub formatted: String,
    /// S-expression AST dump (`rook-ast`).
    pub ast: String,
    /// Lexical scope, purity, demand, and type-lattice summary (`rook-sema`).
    pub sema: String,
    /// R 4.6 static best-practice advisories (`rook-sema::r46_lints`).
    pub lints: Vec<ShowcaseLintItem>,
    /// Optimized High-Level R Intermediate Representation (`rook-hlrir`).
    pub hlrir: String,
    /// Bufferized Low-Level R Intermediate Representation (`rook-rir`).
    pub rir: String,
    /// Correlated upstream `MLIR` module text.
    pub mlir: String,
    /// Correlated target `LLVM IR` (`.ll`) module text.
    pub llvm_ir: String,
    /// Correlated WebAssembly `SIMD128` `.wat` module text.
    pub wat: String,
    /// Validated `.wasm` binary payload size in bytes.
    pub wasm_size_bytes: usize,
    /// Pure-Rust `x86_64` (`SysV` AVX2/FMA) assembly preview.
    pub x86_64_asm: String,
    /// Pure-Rust `AArch64` (`AAPCS64` NEON) assembly preview.
    pub aarch64_asm: String,
    /// Unified 1-based source-line correlation table across `MLIR`, `LLVM IR`, `WAT`, `x86_64`, and `AArch64`.
    pub line_correlations: BTreeMap<u32, ShowcaseLineCorrelation>,
}

/// Step-debugger action decoded from a `passglass_debug_json` request payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowcaseDebugCommand {
    /// Create a new debug session and pause before the first executable statement.
    Start,
    /// Run until script completion or the next active 1-based line breakpoint.
    Continue,
    /// Advance to the next statement boundary, entering R closures and S3/S4 methods.
    StepInto,
    /// Advance to the next statement at the current or outer call depth.
    StepOver,
    /// Finish the active loop or closure frame.
    StepOut,
    /// Deterministically replay from the nearest periodic VM snapshot to `step_ordinal - 1`.
    StepBack,
    /// Replace the active 1-based breakpoint set without advancing execution.
    SyncBreakpoints,
    /// Dispose and remove the debug session from the generational arena.
    Dispose,
}

impl ShowcaseDebugCommand {
    /// Parses a case-insensitive command token from JSON.
    ///
    /// # Arguments
    /// * `token` - Raw command string (`"Start"`, `"Continue"`, `"StepInto"`, `"StepOver"`, `"StepOut"`, `"StepBack"`, `"SyncBreakpoints"`, `"Dispose"`).
    ///
    /// # Returns
    /// Parsed [`ShowcaseDebugCommand`].
    ///
    /// # Errors
    /// Returns [`RookError::DebuggerCommandInvalid`] (`E1601`) on unknown command names.
    pub fn parse_token(token: &str) -> RookResult<Self> {
        let norm = token.trim().to_ascii_lowercase();
        match norm.as_str() {
            "start" => Ok(Self::Start),
            "continue" | "cont" => Ok(Self::Continue),
            "stepinto" | "step_into" => Ok(Self::StepInto),
            "stepover" | "step_over" => Ok(Self::StepOver),
            "stepout" | "step_out" => Ok(Self::StepOut),
            "stepback" | "step_back" => Ok(Self::StepBack),
            "syncbreakpoints" | "sync_breakpoints" => Ok(Self::SyncBreakpoints),
            "dispose" | "stop" => Ok(Self::Dispose),
            _ => Err(RookError::DebuggerCommandInvalid {
                command: token.to_owned(),
            }),
        }
    }
}

/// Merges five per-backend [`LineCorrelationMap`] tables into a unified `BTreeMap<u32, ShowcaseLineCorrelation>`.
///
/// # Arguments
/// * `mlir_map` - `source_line -> mlir_ranges`.
/// * `llvm_map` - `source_line -> llvm_ranges`.
/// * `wat_map` - `source_line -> wat_ranges`.
/// * `x86_map` - `source_line -> x86_64_asm_ranges`.
/// * `arm_map` - `source_line -> aarch64_asm_ranges`.
///
/// # Returns
/// Unified correlation map keyed by 1-based R source line.
#[must_use]
pub fn merge_line_correlations(
    mlir_map: &LineCorrelationMap,
    llvm_map: &LineCorrelationMap,
    wat_map: &LineCorrelationMap,
    x86_map: &LineCorrelationMap,
    arm_map: &LineCorrelationMap,
) -> BTreeMap<u32, ShowcaseLineCorrelation> {
    let mut all_lines = BTreeSet::new();
    for map in [mlir_map, llvm_map, wat_map, x86_map, arm_map] {
        all_lines.extend(map.keys().copied());
    }
    let mut merged = BTreeMap::new();
    for line in all_lines {
        merged.insert(
            line,
            ShowcaseLineCorrelation {
                source_line: line,
                mlir_ranges: mlir_map.get(&line).cloned().unwrap_or_default(),
                llvm_ranges: llvm_map.get(&line).cloned().unwrap_or_default(),
                wat_ranges: wat_map.get(&line).cloned().unwrap_or_default(),
                x86_64_asm_ranges: x86_map.get(&line).cloned().unwrap_or_default(),
                aarch64_asm_ranges: arm_map.get(&line).cloned().unwrap_or_default(),
            },
        );
    }
    merged
}

/// Intermediate frontend artifacts (`formatted`, `ast`, `sema` summary, `lints`, and verified `SemaModule`).
struct FrontendShowcaseStage {
    /// Resolved semantic module.
    sema_mod: Resolved<SemaModule>,
    /// Canonical formatted R text.
    formatted: String,
    /// S-expression AST dump.
    ast: String,
    /// Semantic scope/lattice summary text.
    sema: String,
    /// R 4.6 best-practice lint items.
    lints: Vec<ShowcaseLintItem>,
}

/// Runs the `rook` frontend (`parse -> unparse -> ast dump -> sema -> R 4.6 lints`) on `source`.
///
/// # Arguments
/// * `filename` - Display filename registered in `smap`.
/// * `source` - UTF-8 R source text.
/// * `lang_version` - Target [`RLanguageVersion`].
/// * `strict_r46` - Whether R 4.6 anti-patterns fail compilation.
/// * `smap` - Mutable [`SourceMap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// [`FrontendShowcaseStage`] bundle.
///
/// # Errors
/// Propagates lexical, syntax, version-gate, strict-lint, or semantic [`RookError`]s.
fn compile_showcase_frontend(
    filename: &str,
    source: &str,
    lang_version: RLanguageVersion,
    strict_r46: bool,
    smap: &mut SourceMap,
    interner: &mut SymbolInterner,
) -> RookResult<FrontendShowcaseStage> {
    smap.add_virtual_file(filename.to_owned(), source.to_owned())
        .and_then(|file_id| {
            let ast_mod = parse_source_for_version(file_id, source, interner, lang_version)?;
            unparse_canonical(&ast_mod, interner).and_then(|formatted| {
                format_ast_sexp(&ast_mod, interner).and_then(|ast| {
                    analyze_module_for_version(Unresolved::new(ast_mod), interner, lang_version)
                        .and_then(|sema_mod| {
                            let raw_lints = check_r46_best_practices_for_version(
                                sema_mod.inner(),
                                interner,
                                lang_version,
                            );
                            let lints = raw_lints
                                .into_iter()
                                .map(|d| {
                                    let (line, col) = smap
                                        .resolve_line(file_id, d.span.start())
                                        .map_or((1, 1), |rl| {
                                            (rl.line_col.line.raw(), rl.line_col.column.raw())
                                        });
                                    ShowcaseLintItem {
                                        rule: d.rule.as_str().to_owned(),
                                        line,
                                        col,
                                        message: d.message,
                                    }
                                })
                                .collect();
                            if strict_r46 {
                                enforce_strict_r46_for_version(
                                    sema_mod.inner(),
                                    interner,
                                    lang_version,
                                )?;
                            }
                            format_sema_summary(sema_mod.inner(), interner).map(|sema| {
                                FrontendShowcaseStage {
                                    sema_mod,
                                    formatted,
                                    ast,
                                    sema,
                                    lints,
                                }
                            })
                        })
                })
            })
        })
}

/// Compiles R `source` through all `rook` frontend, IR, WebAssembly `SIMD128`, and native assembly stages.
///
/// # Arguments
/// * `filename` - Display filename attached to diagnostics and `loc("<file>":<line>:<col>)` metadata.
/// * `source` - UTF-8 R source text.
/// * `lang_version` - Target [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `opt_level` - Optimization tier ([`OptLevel::O0`]..[`OptLevel::O3`]).
/// * `strict_r46` - When `true`, promotes R 4.6 anti-pattern lints (`E1004`) to hard errors under `R4_6`.
/// * `smap` - Mutable [`SourceMap`] registering `(filename, source)`.
///
/// # Returns
/// Populated [`ShowcaseCompiledArtifacts`].
///
/// # Errors
/// Propagates lexical, syntax, standard-version (`E1005`), strict-lint (`E1004`), semantic, or codegen [`RookError`]s.
pub fn compile_showcase_pipeline(
    filename: &str,
    source: &str,
    lang_version: RLanguageVersion,
    opt_level: OptLevel,
    strict_r46: bool,
    smap: &mut SourceMap,
) -> RookResult<ShowcaseCompiledArtifacts> {
    let mut interner = SymbolInterner::new();
    let fe = compile_showcase_frontend(
        filename,
        source,
        lang_version,
        strict_r46,
        smap,
        &mut interner,
    )?;
    let ctx =
        CodegenContext::from_validated_target(TargetConfig::wasm32_unknown_unknown(), opt_level);
    lower_sema_module(&fe.sema_mod, &mut interner)
        .and_then(optimize_hlrir)
        .and_then(|hl_opt| {
            if opt_level >= OptLevel::O2 {
                scalarize_small_vectors(hl_opt)
            } else {
                Ok(hl_opt)
            }
        })
        .and_then(|hl_fin| {
            let hlrir = print_hlrir(hl_fin.inner(), &interner).unwrap_or_default();
            bufferize_hlrir(&hl_fin, &mut interner)
                .and_then(optimize_rir)
                .and_then(|rir_mod| {
                    let rir = print_rir(rir_mod.inner(), &interner).unwrap_or_default();
                    lower_rir_to_mlir_with_sources(&ctx, &rir_mod, &interner, smap)
                        .and_then(|raw_mlir| run_mlir_passes(&ctx, &raw_mlir))
                        .and_then(|mlir_mod| {
                            lower_mlir_to_wasm(&ctx, &mlir_mod).and_then(|wasm_mod| {
                                let (mlir, mlir_corr) = print_mlir_correlated(&mlir_mod);
                                translate_mlir_to_llvm_ir_correlated(&ctx, &mlir_mod).and_then(
                                    |(llvm_ir, llvm_corr)| {
                                        emit_x86_64_asm_preview(&mlir_mod).and_then(
                                            |(x86_64_asm, x86_corr)| {
                                                emit_aarch64_asm_preview(&mlir_mod).map(
                                                    |(aarch64_asm, arm_corr)| {
                                                        let (wat, wat_corr) =
                                                            wasm_mod.print_wat_correlated();
                                                        let wasm_size_bytes =
                                                            wasm_mod.encode_binary().len();
                                                        let line_correlations =
                                                            merge_line_correlations(
                                                                &mlir_corr, &llvm_corr, &wat_corr,
                                                                &x86_corr, &arm_corr,
                                                            );
                                                        ShowcaseCompiledArtifacts {
                                                            lang_version,
                                                            opt_level,
                                                            formatted: fe.formatted,
                                                            ast: fe.ast,
                                                            sema: fe.sema,
                                                            lints: fe.lints,
                                                            hlrir,
                                                            rir,
                                                            mlir,
                                                            llvm_ir,
                                                            wat,
                                                            wasm_size_bytes,
                                                            x86_64_asm,
                                                            aarch64_asm,
                                                            line_correlations,
                                                        }
                                                    },
                                                )
                                            },
                                        )
                                    },
                                )
                            })
                        })
                })
        })
}
