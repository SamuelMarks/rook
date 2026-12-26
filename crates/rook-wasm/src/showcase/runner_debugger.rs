// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Fuel-bounded `RSession` showcase runner and checkpointing `WasmDebugSession` step debugger (`rook-wasm::showcase::runner_debugger`).

use super::codecs::{
    PassglassBindingView, PassglassCompileRequest, PassglassCompileResponse,
    PassglassCorrelationView, PassglassDebugDisposeResponse, PassglassDebugRequest,
    PassglassDebugStateResponse, PassglassDebugStepFlags, PassglassLintView, PassglassRunRequest,
    PassglassRunResponse, collect_breakpoints, decode_json_object_req, format_error_response_json,
    opt_level_str, request_schema_err, resolve_filename, resolve_fuel, resolve_lang_version,
    resolve_opt_level, traceback_frame_to_json,
};
use super::{ShowcaseDebugCommand, ShowcaseLineCorrelation, compile_showcase_pipeline};
use crate::arena::{GenerationalArena, WasmDebugSessionId};
use crate::ffi::WasmStatusCode;
use rook_codegen::OptLevel;
use rook_core::{FileId, RLanguageVersion};
use rook_error::{RookError, RookResult};
use rook_eval::{
    NonBlockingStepProbe, PausedVmCapture, RSession, StepYieldReason, StepYieldRule,
    VmPeriodicCheckpoint, debugger::TracebackFrame, format::format_rval_for_print,
    hooks_srcref::parse_and_lower_r_with_srcref, value::RVal, vm::Vm,
};
use rook_source::SourceMap;
use std::collections::{BTreeMap, BTreeSet};

/// Bitmask controlling periodic top-level VM checkpoint retention (every 2 top-level statements).
const PERIODIC_SNAPSHOT_MASK: usize = 1;

/// Default statement/loop fuel budget for `passglass_run_json` (`50,000` ticks).
const DEFAULT_RUN_FUEL: u64 = 50_000;

/// Default statement/loop fuel budget per step command in `passglass_debug_json` (`25,000` ticks).
const DEFAULT_DEBUG_STEP_FUEL: u64 = 25_000;

/// Executes the `passglass_compile_json` request/response pipeline.
///
/// # Arguments
/// * `req_json` - UTF-8 JSON request (`{ "source": "...", "std": "r4.6", "optLevel": "O2", "strictR46": false }`).
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
#[must_use]
pub fn showcase_compile_json(req_json: &str) -> (WasmStatusCode, String) {
    let mut smap = SourceMap::new();
    let res = decode_json_object_req::<PassglassCompileRequest>(req_json).and_then(|req| {
        let filename = resolve_filename(req.filename.as_deref(), "<showcase.R>");
        let lang_version = resolve_lang_version(req.std.as_deref(), req.lang_version.as_deref())?;
        let opt_level = resolve_opt_level(req.opt_level.as_ref())?;
        compile_showcase_pipeline(
            &filename,
            &req.source,
            lang_version,
            opt_level,
            req.strict_r46,
            &mut smap,
        )
    });

    match res {
        Ok(art) => {
            let payload = PassglassCompileResponse {
                ok: true,
                status_code: WasmStatusCode::Ok.code(),
                std: art.lang_version.as_token().to_owned(),
                opt_level: opt_level_str(art.opt_level).to_owned(),
                formatted: art.formatted,
                ast: art.ast,
                sema: art.sema,
                lints: art.lints.iter().map(PassglassLintView::from).collect(),
                hlrir: art.hlrir,
                rir: art.rir,
                mlir: art.mlir,
                llvm_ir: art.llvm_ir,
                wat: art.wat,
                wasm_size_bytes: art.wasm_size_bytes,
                x86_64_asm: art.x86_64_asm,
                aarch64_asm: art.aarch64_asm,
                line_correlations: art
                    .line_correlations
                    .values()
                    .map(PassglassCorrelationView::from_correlation)
                    .collect(),
            };
            (
                WasmStatusCode::Ok,
                serde_json::to_string(&payload).unwrap_or_default(),
            )
        }
        Err(err) => format_error_response_json(&err, &smap, "", &[]),
    }
}

/// Builds the JSON response when `showcase_run_json` halts early due to fuel exhaustion.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
/// * `lang_version` - Active [`RLanguageVersion`].
/// * `last_val` - Last completed top-level [`RVal`].
///
/// # Returns
/// `(WasmStatusCode::Ok, json_string)`.
fn build_fuel_exhausted_run_response(
    sess: &mut RSession,
    lang_version: RLanguageVersion,
    last_val: &RVal,
) -> (WasmStatusCode, String) {
    let stdout = sess.take_stdout();
    let cap = sess
        .vm
        .debugger
        .step_probe
        .as_ref()
        .and_then(|p| p.captured.clone());
    let empty_stack: &[TracebackFrame] = &[];
    let call_stack = cap
        .as_ref()
        .map_or(empty_stack, |c| c.call_stack.as_slice())
        .iter()
        .map(traceback_frame_to_json)
        .collect();
    let global_bindings = sess
        .vm
        .summarize_env_bindings(Vm::GLOBAL_ENV)
        .iter()
        .map(PassglassBindingView::from)
        .collect();
    let payload = PassglassRunResponse {
        ok: true,
        status_code: WasmStatusCode::Ok.code(),
        std: lang_version.as_token().to_owned(),
        fuel_exhausted: true,
        source_line: cap.as_ref().and_then(|c| c.source_line),
        stdout,
        value: format_rval_for_print(last_val),
        cow_copies: sess.vm.cow_copies,
        global_bindings,
        call_stack,
    };
    (
        WasmStatusCode::Ok,
        serde_json::to_string(&payload).unwrap_or_default(),
    )
}

/// Executes the fuel-bounded `passglass_run_json` request/response pipeline.
///
/// # Arguments
/// * `req_json` - UTF-8 JSON request (`{ "source": "...", "std": "r4.6", "fuel": 50000 }`).
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
#[must_use]
pub fn showcase_run_json(req_json: &str) -> (WasmStatusCode, String) {
    let mut smap = SourceMap::new();
    let parsed_req = decode_json_object_req::<PassglassRunRequest>(req_json).and_then(|req| {
        let filename = resolve_filename(req.filename.as_deref(), "<showcase.R>");
        let lang_version = resolve_lang_version(req.std.as_deref(), req.lang_version.as_deref())?;
        let fuel = resolve_fuel(req.fuel, DEFAULT_RUN_FUEL);
        smap.add_virtual_file(filename.clone(), req.source.clone())
            .map(|fid| (fid, filename, req.source, lang_version, fuel))
    });
    let (file_id, filename, source, lang_version, fuel) = match parsed_req {
        Ok(tup) => tup,
        Err(err) => return format_error_response_json(&err, &smap, "", &[]),
    };

    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.set_language_version(lang_version);
    let (stmts, srcfile_pin, top_srs) =
        match parse_and_lower_r_with_srcref(&mut sess.vm, file_id, &filename, &source) {
            Ok(res) => res,
            Err(err) => return format_error_response_json(&err, &smap, "", &[]),
        };
    sess.vm.gc_pinned_rvals.push(srcfile_pin);
    sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::Continue,
        u64::MAX,
        0,
        fuel,
    ));

    let mut last_val = RVal::Null;
    for (stmt, sr) in stmts.iter().zip(top_srs.iter()) {
        match sess.eval_single_top_statement(stmt, Some(sr)) {
            Ok(Some(out)) => last_val = out.value,
            Ok(None) => {
                return build_fuel_exhausted_run_response(&mut sess, lang_version, &last_val);
            }
            Err(err) => {
                let stdout = sess.take_stdout();
                let tb = sess.vm.debugger.last_traceback.clone();
                return format_error_response_json(&err, &smap, &stdout, &tb);
            }
        }
    }

    sess.vm.debugger.step_probe = None;
    let _ = sess.vm.drain_pending_finalizers();
    let stdout = sess.take_stdout();
    let global_bindings = sess
        .vm
        .summarize_env_bindings(Vm::GLOBAL_ENV)
        .iter()
        .map(PassglassBindingView::from)
        .collect();
    let payload = PassglassRunResponse {
        ok: true,
        status_code: WasmStatusCode::Ok.code(),
        std: lang_version.as_token().to_owned(),
        fuel_exhausted: false,
        source_line: None,
        stdout,
        value: format_rval_for_print(&last_val),
        cow_copies: sess.vm.cow_copies,
        global_bindings,
        call_stack: Vec::new(),
    };
    (
        WasmStatusCode::Ok,
        serde_json::to_string(&payload).unwrap_or_default(),
    )
}

/// Top-level statement checkpoint pairing statement index, monotonic ordinal, and [`VmPeriodicCheckpoint`].
#[derive(Debug, Clone)]
struct TopLevelCheckpoint {
    /// Zero-based index into `WasmDebugSession::stmts`.
    top_stmt_idx: usize,
    /// Zero-based monotonic statement ordinal at the start of `top_stmt_idx`.
    step_ordinal: u64,
    /// Snapshot of mutable VM state prior to executing `stmts[top_stmt_idx]`.
    vm_snapshot: VmPeriodicCheckpoint,
}

/// Non-blocking, checkpointing `RSession` step-debugger instance stored in [`GenerationalArena`].
pub struct WasmDebugSession {
    /// Virtual script filename (`"script.R"` or `"<debug.R>"`).
    filename: String,
    /// Isolated R 4.x interpreter session.
    session: RSession,
    /// Source map used to render runtime diagnostics with exact line/column excerpts.
    smap: SourceMap,
    /// Pre-lowered top-level statements annotated with `"srcref"` metadata.
    stmts: Vec<RVal>,
    /// Top-level `"srcref"` objects aligned 1:1 with `stmts`.
    top_srcrefs: Vec<RVal>,
    /// Active 1-based source line breakpoints.
    breakpoints: BTreeSet<u32>,
    /// Pre-computed IR and native assembly highlight correlations by 1-based source line.
    line_correlations: BTreeMap<u32, ShowcaseLineCorrelation>,
    /// Periodic top-level VM checkpoints retained every 2 top-level statements for `O(1)` `StepBack` seek.
    periodic_checkpoints: Vec<TopLevelCheckpoint>,
    /// Checkpoint at the start of the currently active top-level statement.
    active_stmt_checkpoint: TopLevelCheckpoint,
    /// Latest captured pause snapshot (`None` once script finishes).
    paused: Option<PausedVmCapture>,
    /// `true` once all top-level statements have finished executing.
    completed: bool,
    /// Total statement ordinals executed up to script completion (used by `StepBack` from `completed`).
    total_executed_ordinals: u64,
    /// Most recent completed top-level statement value.
    last_value: RVal,
    /// Total accumulated `stdout` observed at the previous step response (used for incremental delta streaming).
    prev_total_stdout: String,
}

impl WasmDebugSession {
    /// Creates and initializes a [`WasmDebugSession`], advancing to pause before ordinal `0`.
    ///
    /// # Arguments
    /// * `filename` - Display filename (`"script.R"` or `"<debug.R>"`).
    /// * `source` - UTF-8 R source text.
    /// * `lang_version` - Selected [`RLanguageVersion`].
    /// * `opt_level` - Optimization tier used for IR/assembly line correlations.
    /// * `breakpoints` - Initial 1-based line breakpoints.
    /// * `fuel` - Step fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Initialized [`WasmDebugSession`] and initial incremental `stdout` delta.
    ///
    /// # Errors
    /// Propagates syntax, standard-version (`E1005`), or initialization errors.
    pub fn start_new(
        filename: String,
        source: &str,
        lang_version: RLanguageVersion,
        opt_level: OptLevel,
        breakpoints: BTreeSet<u32>,
        fuel: u64,
    ) -> RookResult<(Self, String)> {
        let mut smap = SourceMap::new();
        compile_showcase_pipeline(&filename, source, lang_version, opt_level, false, &mut smap)
            .and_then(|compiled| {
                let mut session = RSession::with_in_memory_io(Vec::new());
                session.set_language_version(lang_version);
                parse_and_lower_r_with_srcref(&mut session.vm, FileId::MIN, &filename, source).map(
                    |(stmts, srcfile_pin, top_srcrefs)| {
                        session.vm.gc_pinned_rvals.push(srcfile_pin);
                        let initial_cp = TopLevelCheckpoint {
                            top_stmt_idx: 0,
                            step_ordinal: 0,
                            vm_snapshot: session.vm.capture_periodic_checkpoint(),
                        };
                        Self {
                            filename,
                            session,
                            smap,
                            stmts,
                            top_srcrefs,
                            breakpoints,
                            line_correlations: compiled.line_correlations,
                            periodic_checkpoints: vec![initial_cp.clone()],
                            active_stmt_checkpoint: initial_cp,
                            paused: None,
                            completed: false,
                            total_executed_ordinals: 0,
                            last_value: RVal::Null,
                            prev_total_stdout: String::new(),
                        }
                    },
                )
            })
            .and_then(|mut dbg| {
                dbg.advance_from_active_checkpoint(StepYieldRule::StepInto, 0, fuel)
                    .map(|delta| (dbg, delta))
            })
    }

    /// Computes the incremental `stdout` delta since `self.prev_total_stdout` and updates `self.prev_total_stdout`.
    ///
    /// # Returns
    /// UTF-8 `stdout` delta string.
    fn consume_stdout_delta(&mut self) -> String {
        let full_stdout = self.session.take_stdout();
        let delta = full_stdout
            .strip_prefix(&self.prev_total_stdout)
            .unwrap_or("")
            .to_owned();
        self.prev_total_stdout = full_stdout;
        delta
    }

    /// Restores `self.active_stmt_checkpoint` and runs forward until `rule` pauses, fuel expires, or execution completes.
    ///
    /// # Arguments
    /// * `rule` - [`StepYieldRule`] controlling when the probe pauses.
    /// * `min_trigger_ordinal` - Minimum 0-based statement ordinal eligible to pause.
    /// * `fuel` - Statement/loop tick fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Incremental UTF-8 `stdout` delta emitted since the previous step response.
    ///
    /// # Errors
    /// Propagates uncaught runtime [`RookError`]s thrown by the R program.
    fn advance_from_active_checkpoint(
        &mut self,
        rule: StepYieldRule,
        min_trigger_ordinal: u64,
        fuel: u64,
    ) -> RookResult<String> {
        self.session
            .vm
            .restore_periodic_checkpoint(&self.active_stmt_checkpoint.vm_snapshot);
        let start_idx = self.active_stmt_checkpoint.top_stmt_idx;
        let start_ord = self.active_stmt_checkpoint.step_ordinal;
        self.session.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
            self.breakpoints.clone(),
            rule,
            min_trigger_ordinal,
            start_ord,
            fuel,
        ));

        let total_stmts = self.stmts.len();
        for idx in start_idx..total_stmts {
            let stmt = self.stmts.get(idx).cloned().unwrap_or(RVal::Null);
            let top_sr = self.top_srcrefs.get(idx).cloned();
            if let Some(out) = self
                .session
                .eval_single_top_statement(&stmt, top_sr.as_ref())?
            {
                self.last_value = out.value;
                let next_idx = idx.saturating_add(1);
                if next_idx < total_stmts {
                    let next_ord = self
                        .session
                        .vm
                        .debugger
                        .step_probe
                        .as_ref()
                        .map_or(start_ord, |p| p.next_ordinal);
                    let cp = TopLevelCheckpoint {
                        top_stmt_idx: next_idx,
                        step_ordinal: next_ord,
                        vm_snapshot: self.session.vm.capture_periodic_checkpoint(),
                    };
                    if (next_idx & PERIODIC_SNAPSHOT_MASK) == 0
                        && self
                            .periodic_checkpoints
                            .last()
                            .is_none_or(|last| last.top_stmt_idx < next_idx)
                    {
                        self.periodic_checkpoints.push(cp.clone());
                    }
                    self.active_stmt_checkpoint = cp;
                }
            } else {
                self.paused = self
                    .session
                    .vm
                    .debugger
                    .step_probe
                    .as_mut()
                    .and_then(|p| p.captured.take());
                self.completed = false;
                self.session.vm.debugger.step_probe = None;
                return Ok(self.consume_stdout_delta());
            }
        }

        let end_ord = self
            .session
            .vm
            .debugger
            .step_probe
            .as_ref()
            .map_or(start_ord, |p| p.next_ordinal);
        self.session.vm.debugger.step_probe = None;
        let _ = self.session.vm.drain_pending_finalizers();
        self.paused = None;
        self.completed = true;
        self.total_executed_ordinals = end_ord;
        Ok(self.consume_stdout_delta())
    }

    /// Applies a stepping or breakpoint-sync command to this active [`WasmDebugSession`].
    ///
    /// # Arguments
    /// * `cmd` - Decoded [`ShowcaseDebugCommand`] (excluding `Start` and `Dispose`).
    /// * `maybe_breakpoints` - Optional updated 1-based breakpoint set.
    /// * `fuel` - Statement/loop fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Incremental UTF-8 `stdout` delta produced by the step.
    ///
    /// # Errors
    /// Propagates uncaught runtime [`RookError`]s thrown during evaluation.
    pub fn apply_step_command(
        &mut self,
        cmd: ShowcaseDebugCommand,
        maybe_breakpoints: Option<BTreeSet<u32>>,
        fuel: u64,
    ) -> RookResult<String> {
        let _ = maybe_breakpoints.map(|bps| {
            self.breakpoints = bps;
        });
        match cmd {
            ShowcaseDebugCommand::SyncBreakpoints
            | ShowcaseDebugCommand::Start
            | ShowcaseDebugCommand::Dispose => Ok(String::new()),
            ShowcaseDebugCommand::StepBack => {
                let current_ord = self
                    .paused
                    .as_ref()
                    .map_or(self.total_executed_ordinals, |p| p.step_ordinal);
                if current_ord == 0 {
                    return Ok(String::new());
                }
                let target_ordinal = current_ord.saturating_sub(1);
                let _ = self
                    .periodic_checkpoints
                    .iter()
                    .rfind(|cp| cp.step_ordinal <= target_ordinal)
                    .cloned()
                    .map(|chosen| {
                        self.active_stmt_checkpoint = chosen;
                    });
                self.completed = false;
                self.advance_from_active_checkpoint(
                    StepYieldRule::ReplayToOrdinal { target_ordinal },
                    target_ordinal,
                    fuel,
                )
            }
            ShowcaseDebugCommand::Continue
            | ShowcaseDebugCommand::StepInto
            | ShowcaseDebugCommand::StepOver
            | ShowcaseDebugCommand::StepOut => {
                if self.completed {
                    return Ok(String::new());
                }
                let (cur_ord, cur_call_depth, cur_loop_depth) = self
                    .paused
                    .as_ref()
                    .map_or((0, 0, 0), |p| (p.step_ordinal, p.call_depth, p.loop_depth));
                let rule = match cmd {
                    ShowcaseDebugCommand::StepInto => StepYieldRule::StepInto,
                    ShowcaseDebugCommand::StepOver => StepYieldRule::StepOver {
                        max_call_depth: cur_call_depth,
                    },
                    ShowcaseDebugCommand::StepOut => StepYieldRule::StepOut {
                        origin_call_depth: cur_call_depth,
                        target_loop_depth: (cur_loop_depth > 0)
                            .then(|| cur_loop_depth.saturating_sub(1)),
                    },
                    ShowcaseDebugCommand::Continue
                    | ShowcaseDebugCommand::Start
                    | ShowcaseDebugCommand::StepBack
                    | ShowcaseDebugCommand::SyncBreakpoints
                    | ShowcaseDebugCommand::Dispose => StepYieldRule::Continue,
                };
                self.advance_from_active_checkpoint(rule, cur_ord.saturating_add(1), fuel)
            }
        }
    }

    /// Serializes the current debugger session state and `stdout_delta` into a JSON response string.
    ///
    /// # Arguments
    /// * `session_id` - Typed [`WasmDebugSessionId`] handle.
    /// * `stdout_delta` - Incremental `stdout` emitted during this step.
    ///
    /// # Returns
    /// UTF-8 JSON response string.
    #[must_use]
    pub fn format_state_json(&self, session_id: WasmDebugSessionId, stdout_delta: &str) -> String {
        let (
            state_str,
            fuel_exhausted,
            step_ordinal,
            source_line,
            source_file,
            frame_bindings,
            global_bindings,
            call_stack,
        ) = self.paused.as_ref().map_or_else(
            || {
                (
                    "completed",
                    false,
                    self.total_executed_ordinals,
                    None,
                    self.filename.clone(),
                    Vec::new(),
                    self.session
                        .vm
                        .summarize_env_bindings(Vm::GLOBAL_ENV)
                        .iter()
                        .map(PassglassBindingView::from)
                        .collect::<Vec<_>>(),
                    Vec::new(),
                )
            },
            |cap| {
                let is_fuel = cap.reason == StepYieldReason::FuelExhausted;
                let st_label = if is_fuel { "fuel_exhausted" } else { "paused" };
                let f_name = cap
                    .source_file
                    .as_deref()
                    .unwrap_or(&self.filename)
                    .to_owned();
                (
                    st_label,
                    is_fuel,
                    cap.step_ordinal,
                    cap.source_line,
                    f_name,
                    cap.frame_bindings
                        .iter()
                        .map(PassglassBindingView::from)
                        .collect::<Vec<_>>(),
                    cap.global_bindings
                        .iter()
                        .map(PassglassBindingView::from)
                        .collect::<Vec<_>>(),
                    cap.call_stack
                        .iter()
                        .map(traceback_frame_to_json)
                        .collect::<Vec<_>>(),
                )
            },
        );

        let highlight = source_line.map(|ln| {
            let empty = ShowcaseLineCorrelation {
                source_line: ln,
                mlir_ranges: Vec::new(),
                llvm_ranges: Vec::new(),
                wat_ranges: Vec::new(),
                x86_64_asm_ranges: Vec::new(),
                aarch64_asm_ranges: Vec::new(),
            };
            PassglassCorrelationView::from_correlation(
                self.line_correlations.get(&ln).unwrap_or(&empty),
            )
        });

        let payload = PassglassDebugStateResponse {
            ok: true,
            status_code: WasmStatusCode::Ok.code(),
            session_id: session_id.0.get(),
            state: state_str.to_owned(),
            flags: PassglassDebugStepFlags {
                completed: self.completed,
                fuel_exhausted,
                can_step_back: step_ordinal > 0,
            },
            step_ordinal,
            source_file,
            source_line,
            breakpoints: self.breakpoints.iter().copied().collect(),
            frame_bindings,
            global_bindings,
            call_stack,
            stdout_delta: stdout_delta.to_owned(),
            stdout_total: self.prev_total_stdout.clone(),
            last_value: format_rval_for_print(&self.last_value),
            cow_copies: self.session.vm.cow_copies,
            highlight,
        };
        serde_json::to_string(&payload).unwrap_or_default()
    }
}

/// Validates and unwraps a required `session_id` field on non-`Start` debug requests.
///
/// # Arguments
/// * `raw` - Optional `sessionId` integer.
///
/// # Returns
/// Raw `u32` debug session handle.
///
/// # Errors
/// Returns [`RookError::WasmInvalidHandle`] (`E0907`) when `raw` is `None`.
const fn require_session_id(raw: Option<u32>) -> RookResult<u32> {
    match raw {
        Some(id) => Ok(id),
        None => Err(RookError::WasmInvalidHandle {
            kind: "debug_session",
            raw_handle: 0,
            reason: "missing or invalid 'sessionId' integer field",
        }),
    }
}

/// Handles `ShowcaseDebugCommand::Start` inside [`showcase_debug_json`].
///
/// # Arguments
/// * `arena` - Generational debug session arena.
/// * `req` - Decoded [`PassglassDebugRequest`].
///
/// # Returns
/// `(WasmStatusCode, response_json)` pair.
fn handle_debug_start(
    arena: &mut GenerationalArena<WasmDebugSession>,
    req: PassglassDebugRequest,
) -> (WasmStatusCode, String) {
    let mut err_smap = SourceMap::new();
    let start_res = req
        .source
        .ok_or_else(|| request_schema_err("missing required JSON field 'source'".to_owned()))
        .and_then(|source| {
            let filename = resolve_filename(req.filename.as_deref(), "<debug.R>");
            let _ = err_smap.add_virtual_file(filename.clone(), source.clone());
            let lang_version =
                resolve_lang_version(req.std.as_deref(), req.lang_version.as_deref())?;
            let opt_level = resolve_opt_level(req.opt_level.as_ref())?;
            let breakpoints = req
                .breakpoints
                .as_deref()
                .map_or_else(BTreeSet::new, collect_breakpoints);
            let fuel = resolve_fuel(req.fuel, DEFAULT_DEBUG_STEP_FUEL);
            WasmDebugSession::start_new(
                filename,
                &source,
                lang_version,
                opt_level,
                breakpoints,
                fuel,
            )
        })
        .and_then(|(dbg, delta)| arena.insert(dbg).map(|nz| (WasmDebugSessionId(nz), delta)));
    match start_res {
        Ok((sid, delta)) => {
            let json_out = arena
                .get(sid.0.get())
                .map_or_default(|s| s.format_state_json(sid, &delta));
            (WasmStatusCode::Ok, json_out)
        }
        Err(err) => format_error_response_json(&err, &err_smap, "", &[]),
    }
}

/// Executes a `passglass_debug_json` command against the bridge's `debug_sessions` [`GenerationalArena`].
///
/// # Arguments
/// * `arena` - Generational arena storing active [`WasmDebugSession`] instances.
/// * `req_json` - UTF-8 JSON request payload.
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
pub fn showcase_debug_json(
    arena: &mut GenerationalArena<WasmDebugSession>,
    req_json: &str,
) -> (WasmStatusCode, String) {
    let empty_smap = SourceMap::new();
    let req = match decode_json_object_req::<PassglassDebugRequest>(req_json) {
        Ok(r) => r,
        Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
    };
    let cmd = match ShowcaseDebugCommand::parse_token(&req.command) {
        Ok(c) => c,
        Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
    };

    match cmd {
        ShowcaseDebugCommand::Start => handle_debug_start(arena, req),
        ShowcaseDebugCommand::Dispose => {
            let raw_id = match require_session_id(req.session_id) {
                Ok(id) => id,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            match arena.remove(raw_id) {
                Ok(_) => {
                    let resp = PassglassDebugDisposeResponse {
                        ok: true,
                        status_code: WasmStatusCode::Ok.code(),
                        session_id: raw_id,
                        state: "disposed".to_owned(),
                    };
                    (
                        WasmStatusCode::Ok,
                        serde_json::to_string(&resp).unwrap_or_default(),
                    )
                }
                Err(err) => format_error_response_json(&err, &empty_smap, "", &[]),
            }
        }
        ShowcaseDebugCommand::Continue
        | ShowcaseDebugCommand::StepInto
        | ShowcaseDebugCommand::StepOver
        | ShowcaseDebugCommand::StepOut
        | ShowcaseDebugCommand::StepBack
        | ShowcaseDebugCommand::SyncBreakpoints => {
            let raw_id = match require_session_id(req.session_id) {
                Ok(id) => id,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            let dbg_sess = match arena.get_mut(raw_id) {
                Ok(s) => s,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            let maybe_bps = req.breakpoints.as_deref().map(collect_breakpoints);
            let fuel = resolve_fuel(req.fuel, DEFAULT_DEBUG_STEP_FUEL);
            match dbg_sess.apply_step_command(cmd, maybe_bps, fuel) {
                Ok(delta) => {
                    let sid = core::num::NonZeroU32::new(raw_id).map_or(
                        WasmDebugSessionId(core::num::NonZeroU32::MIN),
                        WasmDebugSessionId,
                    );
                    (WasmStatusCode::Ok, dbg_sess.format_state_json(sid, &delta))
                }
                Err(err) => {
                    let stdout = dbg_sess.session.take_stdout();
                    let tb = dbg_sess.session.vm.debugger.last_traceback.clone();
                    format_error_response_json(&err, &dbg_sess.smap, &stdout, &tb)
                }
            }
        }
    }
}
