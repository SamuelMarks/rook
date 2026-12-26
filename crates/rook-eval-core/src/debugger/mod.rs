// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Interactive R 4.6 step debugger, call-stack `traceback`, `recover`, and function `trace` hooks.
//!
//! Provides hexagonal [`DebugInputPort`] adapters, unhandled-error [`TracebackFrame`] snapshots,
//! statement/closure step hooks, and interactive `Browse[depth]> ` read-eval-step sessions.

/// Browser command parser and `browser`/`debug`/`trace`/`traceback`/`recover` builtin handlers.
///
pub mod commands;

pub use commands::{BrowserCommand, parse_browser_command};

use crate::format::deparse_val;
use crate::lower_ast::parse_and_lower_r;
use crate::profiler::extract_srcref_file_and_line;
use crate::step_checkpoint::{NonBlockingStepProbe, is_nonempty_brace_block};
use crate::value::{EvalFlow, EvalOutput, FlowResult, RVal};
use crate::vm::{CallFrame, HandlerEntry, Vm};
use rook_core::FileId;
use std::collections::{BTreeMap, VecDeque};

/// Hexagonal input port supplying interactive commands to `Browse[depth]> ` and `recover()`'s `Selection: `.
pub trait DebugInputPort {
    /// Reads the next command string for `prompt`, or `None` on input `EOF` (which resumes execution).
    ///
    /// # Arguments
    /// * `prompt` - Active prompt label (`"Browse[1]> "` or `"Selection: "`).
    ///
    /// # Returns
    /// `Some(command_line)` or `None` on stream exhaustion.
    fn read_debug_line(&mut self, prompt: &str) -> Option<String>;
}

/// Default non-interactive [`DebugInputPort`] returning `None` (`EOF` / auto-continue) so batch scripts never block.
#[derive(Debug, Default, Clone, Copy)]
pub struct AutoContinueDebugPort;

impl DebugInputPort for AutoContinueDebugPort {
    /// Returns `None` immediately so `browser()` and `recover()` resume cleanly in non-interactive runs.
    ///
    /// # Arguments
    /// * `_prompt` - Ignored prompt string.
    ///
    /// # Returns
    /// Always `None`.
    fn read_debug_line(&mut self, _prompt: &str) -> Option<String> {
        None
    }
}

/// Deterministic queue-backed [`DebugInputPort`] driving scripted `Browse[depth]> ` and `recover()` sessions.
#[derive(Debug, Default, Clone)]
pub struct ScriptedDebugPort {
    /// FIFO queue of commands returned on successive prompts.
    commands: VecDeque<String>,
}

impl ScriptedDebugPort {
    /// Constructs a [`ScriptedDebugPort`] from an ordered command list.
    ///
    /// # Arguments
    /// * `commands` - Ordered browser/recover command lines.
    ///
    /// # Returns
    /// Initialized [`ScriptedDebugPort`].
    #[must_use]
    pub fn new(commands: Vec<String>) -> Self {
        Self {
            commands: VecDeque::from(commands),
        }
    }
}

impl DebugInputPort for ScriptedDebugPort {
    /// Pops and returns the next scripted command line, or `None` once exhausted.
    ///
    /// # Arguments
    /// * `_prompt` - Prompt string requested by the debugger.
    ///
    /// # Returns
    /// Next queued command string or `None`.
    fn read_debug_line(&mut self, _prompt: &str) -> Option<String> {
        self.commands.pop_front()
    }
}

/// Snapshot of a single active [`CallFrame`] captured when an unhandled error occurs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracebackFrame {
    /// Deparsed lines of the active call expression.
    pub call_lines: Vec<String>,
    /// Optional `"filename#line"` source location extracted from `srcref`.
    pub srcref_loc: Option<String>,
}

/// Per-closure breakpoint metadata registered via `debug()` or `debugonce()`.
#[derive(Debug, Clone)]
pub struct ClosureDebugSpec {
    /// When `true` (`debugonce`), this registration is automatically cleared upon first entry.
    pub once: bool,
    /// User text tag retrievable via `browserText()`.
    pub text: String,
    /// User condition payload retrievable via `browserCondition()`.
    pub condition: RVal,
}

/// Function entry/exit/step tracing specification registered via `trace()`.
#[derive(Debug, Clone)]
pub struct FunctionTraceSpec {
    /// Display name of the traced function.
    pub name: String,
    /// Optional R expression or callable evaluated on entry (or before each 1-based step in `at`).
    pub tracer: Option<RVal>,
    /// Optional R expression or callable evaluated on closure/builtin exit.
    pub exit: Option<RVal>,
    /// Optional 1-based statement indices inside `{ ... }` closure bodies where `tracer` fires.
    pub at_steps: Vec<usize>,
    /// Whether to emit `"Tracing <call> on entry"` / `"step k"` / `"on exit"` lines to stdout.
    pub print: bool,
}

/// Active statement/call stepping policy controlled by `n`, `s`, `f`, and `c` inside `Browse[depth]> `.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StepMode {
    /// Normal execution without single-statement pauses.
    #[default]
    Run,
    /// `n`: Pause before the next statement when `call_stack.len() <= max_call_depth`.
    Next {
        /// Maximum call-stack depth at which statement pauses trigger (stepping over deeper calls).
        max_call_depth: usize,
    },
    /// `s`: Pause upon entering the next closure or before the next statement at any depth.
    StepInto,
    /// `f`: Finish the active loop or enclosing closure frame.
    Finish {
        /// Call-stack depth of the frame where `f` was issued.
        origin_call_depth: usize,
        /// Target outer loop depth if `f` was issued inside a `for`/`while`/`repeat` loop.
        target_loop_depth: Option<usize>,
    },
}

/// Active `Browse[depth]> ` context frame pushed onto [`DebuggerState::active_browsers`].
#[derive(Debug, Clone)]
pub struct ActiveBrowserContext {
    /// Text string passed to `browser(text = ...)` or `debug(fun, text = ...)`.
    pub text: String,
    /// Condition value passed to `browser(condition = ...)` or `debug(fun, condition = ...)`.
    pub condition: RVal,
}

/// Per-VM interactive debugging, tracing, and traceback state.
pub struct DebuggerState {
    /// Hexagonal command input port for `Browse[depth]> ` and `recover()`.
    pub input_port: Box<dyn DebugInputPort>,
    /// Closures flagged by `debug()` / `debugonce()`, keyed by `ClosureVal::id`.
    pub debugged_closures: BTreeMap<u32, ClosureDebugSpec>,
    /// Closures instrumented by `trace()`, keyed by `ClosureVal::id`.
    pub traced_closures: BTreeMap<u32, FunctionTraceSpec>,
    /// Named functions (including `Builtin`s) instrumented by `trace()`, keyed by symbol name.
    pub traced_names: BTreeMap<String, FunctionTraceSpec>,
    /// Current statement/closure stepping mode.
    pub step_mode: StepMode,
    /// Current dynamic nesting depth of `for`/`while`/`repeat` loops.
    pub loop_depth: usize,
    /// Stack of active nested `Browse[depth]> ` sessions (`depth == active_browsers.len()`).
    pub active_browsers: Vec<ActiveBrowserContext>,
    /// Re-entrancy guard preventing `trace()` callbacks or browser snippets from triggering recursive hooks.
    pub suspended_hooks: bool,
    /// Whether the current in-flight unhandled error has already captured `last_traceback`.
    pub error_snapshot_captured: bool,
    /// Most recent unhandled error call-stack snapshot (outermost first, innermost last).
    pub last_traceback: Vec<TracebackFrame>,
    /// Optional non-blocking step-debugger probe installed by WebAssembly showcase debug sessions.
    pub step_probe: Option<NonBlockingStepProbe>,
}

impl Default for DebuggerState {
    /// Constructs an idle [`DebuggerState`] backed by [`AutoContinueDebugPort`].
    ///
    /// # Returns
    /// Default [`DebuggerState`].
    fn default() -> Self {
        Self {
            input_port: Box::new(AutoContinueDebugPort),
            debugged_closures: BTreeMap::new(),
            traced_closures: BTreeMap::new(),
            traced_names: BTreeMap::new(),
            step_mode: StepMode::Run,
            loop_depth: 0,
            active_browsers: Vec::new(),
            suspended_hooks: false,
            error_snapshot_captured: false,
            last_traceback: Vec::new(),
            step_probe: None,
        }
    }
}

impl DebuggerState {
    /// Returns `true` when an installed [`NonBlockingStepProbe`] has captured a pause snapshot.
    ///
    /// # Returns
    /// `true` iff `self.step_probe` has `captured.is_some()`.
    #[must_use]
    pub fn step_probe_yielded(&self) -> bool {
        self.step_probe
            .as_ref()
            .is_some_and(|p| p.captured.is_some())
    }

    /// Returns `true` when closure invocations must use full [`CallFrame`] execution rather than `FastPlan`.
    ///
    /// # Returns
    /// `true` when any closure debug/trace hook, single-step mode, or non-blocking step probe is active.
    #[must_use]
    pub fn requires_frame_hooks(&self) -> bool {
        !self.suspended_hooks
            && (!self.debugged_closures.is_empty()
                || !self.traced_closures.is_empty()
                || !self.traced_names.is_empty()
                || self.step_mode != StepMode::Run
                || self.step_probe.is_some())
    }
}

/// Returns `true` when `name` is handled by [`Vm::eval_debugger_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` if `name` belongs to the Phase 13.2 debugger/traceback/trace family.
#[must_use]
pub fn is_debugger_builtin(name: &str) -> bool {
    matches!(
        name,
        "browser"
            | "browserText"
            | "browserCondition"
            | "debug"
            | "debugonce"
            | "undebug"
            | "isdebugged"
            | "trace"
            | "untrace"
            | "traceback"
            | "recover"
    )
}

impl Vm {
    /// Replaces the hexagonal [`DebugInputPort`] used by `browser()` and `recover()`.
    ///
    /// # Arguments
    /// * `port` - Boxed [`DebugInputPort`] implementation.
    pub fn set_debug_port(&mut self, port: Box<dyn DebugInputPort>) {
        self.debugger.input_port = port;
    }

    /// Formats an optional `"srcref"` [`RVal`] into `"filename#line"` (e.g. `"script.R#12"`).
    ///
    /// # Arguments
    /// * `srcref_opt` - Optional `"srcref"` attribute value.
    ///
    /// # Returns
    /// `Some("file#line")` when `srcref` has a finite start line and `"srcfile"` filename, else `None`.
    #[must_use]
    pub fn format_srcref_file_line(&self, srcref_opt: Option<&RVal>) -> Option<String> {
        let (fname, line_no) = extract_srcref_file_and_line(&self.envs, srcref_opt)?;
        Some(format!("{fname}#{line_no}"))
    }

    /// Formats a [`CallFrame`] into deparsed call lines and optional `"file#line"` location.
    ///
    /// # Arguments
    /// * `frame` - Active [`CallFrame`] to snapshot.
    ///
    /// # Returns
    /// Structured [`TracebackFrame`].
    pub fn snapshot_call_frame(&mut self, frame: &CallFrame) -> TracebackFrame {
        let deparsed = deparse_val(&frame.call_expr);
        let call_lines: Vec<String> = deparsed.lines().map(str::to_owned).collect();
        let srcref_loc = self.format_srcref_file_line(frame.srcref.as_ref());
        TracebackFrame {
            call_lines,
            srcref_loc,
        }
    }

    /// Returns `true` when `self.handler_stack` contains an exiting `tryCatch` handler matching error conditions.
    ///
    /// # Returns
    /// `true` iff an active `tryCatch` handler catches `"simpleError"`, `"error"`, or `"condition"`.
    #[must_use]
    pub fn has_active_exiting_error_handler(&self) -> bool {
        self.handler_stack.iter().any(|h| match h {
            HandlerEntry::Exiting { handlers, .. } => {
                handlers.contains_key("simpleError")
                    || handlers.contains_key("error")
                    || handlers.contains_key("condition")
            }
            HandlerEntry::Calling { .. } => false,
        })
    }

    /// Captures [`DebuggerState::last_traceback`] (and `.GlobalEnv$.Traceback`) from `self.call_stack`
    /// and invokes `getOption("error")` when an unhandled error occurs outside `tryCatch`.
    ///
    /// # Arguments
    /// * `env_id` - Active signal or frame environment id.
    ///
    /// # Returns
    /// `Ok(())` normally, or `Err(EvalFlow::AbortToTopLevel)` if `options(error = recover)` issued `Q`.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] if the error handler aborts to top-level.
    pub fn on_unhandled_error(&mut self, env_id: u32) -> FlowResult<()> {
        if self.debugger.error_snapshot_captured || self.has_active_exiting_error_handler() {
            return Ok(());
        }
        self.debugger.error_snapshot_captured = true;
        let frames_clone = self.call_stack.clone();
        let mut snaps = Vec::with_capacity(frames_clone.len());
        for frame in &frames_clone {
            snaps.push(self.snapshot_call_frame(frame));
        }
        let tb_rvals: Vec<RVal> = snaps
            .iter()
            .rev()
            .map(|tf| RVal::chr_vec(tf.call_lines.iter().cloned().map(Some).collect()))
            .collect();
        self.set_var(
            Self::GLOBAL_ENV,
            ".Traceback".to_owned(),
            RVal::list_with_names(tb_rvals, None),
        );
        self.debugger.last_traceback = snaps;

        if let Some(err_opt) = self.options.get("error").cloned() {
            let handler_res = if matches!(err_opt, RVal::Closure(_) | RVal::Builtin(_)) {
                self.invoke_evaluated_callable(err_opt, Vec::new(), env_id)
            } else if let RVal::List(ref lb) = err_opt
                && lb.is_expr_vec
            {
                let mut last = Ok(EvalOutput::invis(RVal::Null));
                for el in &lb.elems {
                    last = self.eval_expr(el, env_id);
                    if last.is_err() {
                        break;
                    }
                }
                last
            } else {
                self.eval_expr(&err_opt, env_id)
            };
            if matches!(handler_res, Err(EvalFlow::AbortToTopLevel)) {
                return Err(EvalFlow::AbortToTopLevel);
            }
        }
        Ok(())
    }

    /// Evaluates a `trace()` hook (`tracer` or `exit`) while suspending recursive debugger hooks.
    ///
    /// # Arguments
    /// * `hook` - Trace expression or zero-argument callable [`RVal`].
    /// * `env_id` - Frame environment id in which `hook` executes.
    ///
    /// # Returns
    /// `Ok(())` on completion.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] or uncaught errors thrown by `hook`.
    pub fn exec_trace_hook_expr(&mut self, hook: &RVal, env_id: u32) -> FlowResult<()> {
        let prev_susp = self.debugger.suspended_hooks;
        self.debugger.suspended_hooks = true;
        let res = if matches!(hook, RVal::Closure(_) | RVal::Builtin(_)) {
            self.invoke_evaluated_callable(hook.clone(), Vec::new(), env_id)
        } else {
            self.eval_expr(hook, env_id)
        };
        self.debugger.suspended_hooks = prev_susp;
        res.map(|_| ())
    }

    /// Checks whether statement `stmt_idx_1based` inside `{ ... }` should trigger a `trace(..., at = ...)`
    /// hook or an interactive `Browse[depth]> ` pause before executing `stmt`.
    ///
    /// # Arguments
    /// * `stmt_idx_1based` - 1-based statement index within the `{` block.
    /// * `stmt` - Statement expression about to execute.
    /// * `stmt_srcref` - Optional `"srcref"` attached to `stmt`.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// `Ok(())` to continue executing `stmt`.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] (`Q`) or trace hook errors.
    pub fn on_block_statement_step(
        &mut self,
        stmt_idx_1based: usize,
        stmt: &RVal,
        stmt_srcref: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<()> {
        if let Some(sr) = stmt_srcref
            && let Some(top_frame) = self.call_stack.last_mut()
            && top_frame.env_id == env_id
        {
            top_frame.srcref = Some(sr.clone());
        }
        self.maybe_record_profiler_tick();

        if self.debugger.suspended_hooks {
            return Ok(());
        }

        self.on_step_probe_boundary(stmt_srcref, env_id)?;

        let at_trace = self
            .call_stack
            .last()
            .filter(|frame| frame.env_id == env_id)
            .and_then(|frame| Self::closure_id_of_rval(&frame.func))
            .and_then(|cid| self.debugger.traced_closures.get(&cid).cloned());
        if let Some(spec) = at_trace
            && spec.at_steps.contains(&stmt_idx_1based)
        {
            if spec.print {
                self.emit_stdout_str(&format!("Tracing {} step {stmt_idx_1based}\n", spec.name));
            }
            if let Some(ref hook) = spec.tracer {
                self.exec_trace_hook_expr(hook, env_id)?;
            }
        }

        let cur_depth = self.call_stack.len();
        let should_pause = match self.debugger.step_mode {
            StepMode::Run => false,
            StepMode::StepInto => true,
            StepMode::Next { max_call_depth } => cur_depth <= max_call_depth,
            StepMode::Finish {
                origin_call_depth,
                target_loop_depth,
            } => target_loop_depth.map_or(cur_depth < origin_call_depth, |tgt_loop| {
                cur_depth < origin_call_depth
                    || (cur_depth == origin_call_depth && self.debugger.loop_depth <= tgt_loop)
            }),
        };
        if should_pause {
            let loc_prefix = self
                .format_srcref_file_line(stmt_srcref)
                .map_or_else(|| "debug: ".to_owned(), |loc| format!("debug at {loc}: "));
            let stmt_txt = deparse_val(stmt);
            let first_line = stmt_txt.lines().next().unwrap_or("");
            self.emit_stdout_str(&format!("{loc_prefix}{first_line}\n"));
            self.run_browser_loop(env_id, String::new(), RVal::Null, true)?;
        }
        Ok(())
    }

    /// Extracts `ClosureVal::id` when `val` is an [`RVal::Closure`].
    ///
    /// # Arguments
    /// * `val` - Candidate [`RVal`].
    ///
    /// # Returns
    /// `Some(id)` for closures, `None` otherwise.
    #[must_use]
    pub fn closure_id_of_rval(val: &RVal) -> Option<u32> {
        match val {
            RVal::Closure(cl) => Some(cl.id),
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => None,
        }
    }

    /// Runs closure-entry `trace()` and `debug()` / `debugonce()` / `StepInto` hooks upon entering `cl`.
    ///
    /// # Arguments
    /// * `cl_id` - `ClosureVal::id` of the entered closure.
    /// * `cl_body` - Lowered closure body expression.
    /// * `full_call` - Originating call expression.
    /// * `frame_env` - Newly bound closure frame environment id.
    ///
    /// # Returns
    /// Optional [`FunctionTraceSpec`] if an `on.exit` trace hook needs to run when the frame unwinds.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] or trace hook errors.
    pub fn on_closure_entry_debug_and_trace(
        &mut self,
        cl_id: u32,
        cl_body: &RVal,
        full_call: &RVal,
        frame_env: u32,
    ) -> FlowResult<Option<FunctionTraceSpec>> {
        self.maybe_record_profiler_tick();
        if self.debugger.suspended_hooks {
            return Ok(None);
        }

        if !is_nonempty_brace_block(cl_body) {
            let probe_sr = cl_body
                .attrs()
                .and_then(|a| a.custom.get("srcref").cloned())
                .or_else(|| self.call_stack.last().and_then(|f| f.srcref.clone()));
            self.on_step_probe_boundary(probe_sr.as_ref(), frame_env)?;
        }

        let call_head_name = if let RVal::Call(lc) = full_call
            && let RVal::Symbol(s) = &lc.head
        {
            Some(s.clone())
        } else {
            None
        };
        let trace_spec = self
            .debugger
            .traced_closures
            .get(&cl_id)
            .cloned()
            .or_else(|| {
                call_head_name
                    .as_deref()
                    .and_then(|nm| self.debugger.traced_names.get(nm).cloned())
            });

        if let Some(ref spec) = trace_spec
            && spec.at_steps.is_empty()
        {
            if spec.print {
                let dep = deparse_val(full_call);
                let first_line = dep.lines().next().unwrap_or(&spec.name);
                self.emit_stdout_str(&format!("Tracing {first_line} on entry\n"));
            }
            if let Some(ref hook) = spec.tracer {
                self.exec_trace_hook_expr(hook, frame_env)?;
            }
        }

        let dbg_spec = if let Some(existing) = self.debugger.debugged_closures.get(&cl_id).cloned()
        {
            if existing.once {
                let _ = self.debugger.debugged_closures.remove(&cl_id);
            }
            Some(existing)
        } else if self.debugger.step_mode == StepMode::StepInto {
            Some(ClosureDebugSpec {
                once: true,
                text: String::new(),
                condition: RVal::Null,
            })
        } else {
            None
        };

        if let Some(dspec) = dbg_spec {
            let dep = deparse_val(full_call);
            let first_line = dep.lines().next().unwrap_or("<closure>");
            self.emit_stdout_str(&format!("debugging in: {first_line}\n"));
            let body_sr = self.call_stack.last().and_then(|f| f.srcref.clone());
            let loc_prefix = self
                .format_srcref_file_line(body_sr.as_ref())
                .map_or_else(|| "debug: ".to_owned(), |loc| format!("debug at {loc}: "));
            let body_txt = deparse_val(cl_body);
            let body_head = body_txt.lines().next().unwrap_or("{");
            self.emit_stdout_str(&format!("{loc_prefix}{body_head}\n"));
            self.run_browser_loop(frame_env, dspec.text, dspec.condition, true)?;
        }

        Ok(trace_spec)
    }

    /// Runs closure-exit `trace(..., exit = ...)` hooks when `trace_spec` was active on frame entry.
    ///
    /// # Arguments
    /// * `spec` - Active [`FunctionTraceSpec`] returned by [`Self::on_closure_entry_debug_and_trace`].
    /// * `full_call` - Originating call expression.
    /// * `frame_env` - Closure frame environment id.
    ///
    /// # Returns
    /// `Ok(())` on completion.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] or exit hook errors.
    pub fn on_closure_exit_trace(
        &mut self,
        spec: &FunctionTraceSpec,
        full_call: &RVal,
        frame_env: u32,
    ) -> FlowResult<()> {
        if let Some(ref exit_hook) = spec.exit {
            if spec.print {
                let dep = deparse_val(full_call);
                let first_line = dep.lines().next().unwrap_or(&spec.name);
                self.emit_stdout_str(&format!("Tracing {first_line} on exit\n"));
            }
            self.exec_trace_hook_expr(exit_hook, frame_env)?;
        }
        Ok(())
    }

    /// Runs an interactive `Browse[depth]> ` read-eval-step loop inside `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Paused lexical frame environment id.
    /// * `text` - Context string returned by `browserText()`.
    /// * `condition` - Context payload returned by `browserCondition()`.
    /// * `empty_steps_next` - Whether an empty input line defaults to `n` (`true`) or `c` (`false`).
    ///
    /// # Returns
    /// `Ok(())` once the user issues a resume/step command (`n`, `s`, `f`, `c`) or `EOF`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::AbortToTopLevel`] on `Q`, or [`rook_error::RookError::DebuggerCommandInvalid`]
    /// (`E1601`) when `options(rook.browser.strict = TRUE)` and an invalid `:directive` is entered.
    pub fn run_browser_loop(
        &mut self,
        env_id: u32,
        text: String,
        condition: RVal,
        empty_steps_next: bool,
    ) -> FlowResult<()> {
        self.debugger
            .active_browsers
            .push(ActiveBrowserContext { text, condition });
        let depth = self.debugger.active_browsers.len();
        let prompt = format!("Browse[{depth}]> ");
        let res = self.browser_loop_inner(&prompt, env_id, empty_steps_next);
        let _ = self.debugger.active_browsers.pop();
        res
    }

    /// Inner loop implementation for [`Self::run_browser_loop`] ensuring `active_browsers` is always popped.
    ///
    /// # Arguments
    /// * `prompt` - Formatted `"Browse[depth]> "` string.
    /// * `env_id` - Active frame environment id.
    /// * `empty_steps_next` - Empty-line default behavior.
    ///
    /// # Returns
    /// `Ok(())` on step/continue.
    ///
    /// # Errors
    /// Propagates `Q` ([`EvalFlow::AbortToTopLevel`]) or strict `E1601` errors.
    fn browser_loop_inner(
        &mut self,
        prompt: &str,
        env_id: u32,
        empty_steps_next: bool,
    ) -> FlowResult<()> {
        loop {
            let Some(raw_line) = self.debugger.input_port.read_debug_line(prompt) else {
                self.debugger.step_mode = StepMode::Run;
                return Ok(());
            };
            let parsed = match parse_browser_command(&raw_line, empty_steps_next) {
                Ok(cmd) => cmd,
                Err(err) => {
                    let strict = self
                        .options
                        .get("rook.browser.strict")
                        .is_some_and(|v| self.eval_scalar_cond(v).unwrap_or(false));
                    if strict {
                        self.debugger.step_mode = StepMode::Run;
                        return Err(EvalFlow::Error(err));
                    }
                    self.emit_stdout_str(&format!("Error [{}]: {err}\n", err.code()));
                    continue;
                }
            };

            match parsed {
                BrowserCommand::Next => {
                    self.debugger.step_mode = StepMode::Next {
                        max_call_depth: self.call_stack.len(),
                    };
                    return Ok(());
                }
                BrowserCommand::StepInto => {
                    self.debugger.step_mode = StepMode::StepInto;
                    return Ok(());
                }
                BrowserCommand::Finish => {
                    let target_loop = if self.debugger.loop_depth > 0 {
                        Some(self.debugger.loop_depth.saturating_sub(1))
                    } else {
                        None
                    };
                    self.debugger.step_mode = StepMode::Finish {
                        origin_call_depth: self.call_stack.len(),
                        target_loop_depth: target_loop,
                    };
                    return Ok(());
                }
                BrowserCommand::Continue => {
                    self.debugger.step_mode = StepMode::Run;
                    return Ok(());
                }
                BrowserCommand::QuitToTopLevel => {
                    self.debugger.step_mode = StepMode::Run;
                    return Err(EvalFlow::AbortToTopLevel);
                }
                BrowserCommand::Help => {
                    self.emit_stdout_str(
                        "n          next statement (step over)\ns          step into call\nf          finish current loop or function\nc / cont   continue execution\nwhere      print call stack\nQ          quit to top-level prompt\n<expr>     evaluate R expression in current frame\n",
                    );
                }
                BrowserCommand::Where => {
                    self.emit_where_stack();
                }
                BrowserCommand::EvalExpr(src) => {
                    self.eval_browser_snippet(&src, env_id)?;
                }
            }
        }
    }

    /// Prints the active call stack for `where` inside `Browse[depth]> `, innermost frame first.
    fn emit_where_stack(&mut self) {
        let frames = self.call_stack.clone();
        if frames.is_empty() {
            self.emit_stdout_str("where 1: <top-level>\n");
            return;
        }
        for (idx, frame) in frames.iter().rev().enumerate() {
            let num = idx.saturating_add(1);
            let snap = self.snapshot_call_frame(frame);
            let head = snap.call_lines.first().map_or("", String::as_str);
            if let Some(loc) = snap.srcref_loc {
                self.emit_stdout_str(&format!("where {num} at {loc}: {head}\n"));
            } else {
                self.emit_stdout_str(&format!("where {num}: {head}\n"));
            }
        }
    }

    /// Evaluates an interactive R snippet typed at `Browse[depth]> ` inside `env_id`.
    ///
    /// # Arguments
    /// * `src` - R expression text.
    /// * `env_id` - Paused frame environment id.
    ///
    /// # Returns
    /// `Ok(())` once evaluated and printed.
    ///
    /// # Errors
    /// Propagates [`EvalFlow::AbortToTopLevel`] if a nested browser issued `Q`.
    fn eval_browser_snippet(&mut self, src: &str, env_id: u32) -> FlowResult<()> {
        let stmts = match parse_and_lower_r(FileId::MIN, src) {
            Ok(s) => s,
            Err(parse_err) => {
                self.emit_stdout_str(&format!("Error: {parse_err}\n"));
                return Ok(());
            }
        };
        let prev_mode = self.debugger.step_mode;
        let prev_susp = self.debugger.suspended_hooks;
        self.debugger.step_mode = StepMode::Run;
        self.debugger.suspended_hooks = true;

        let mut abort_flow: Option<EvalFlow> = None;
        for stmt in &stmts {
            let step_res = self.eval_expr(stmt, env_id).and_then(|out| {
                if out.visible {
                    self.eval_print(out.value, env_id)
                } else {
                    Ok(out)
                }
            });
            match step_res {
                Ok(_) => {}
                Err(EvalFlow::AbortToTopLevel) => {
                    abort_flow = Some(EvalFlow::AbortToTopLevel);
                    break;
                }
                Err(EvalFlow::Error(err)) => {
                    self.emit_stdout_str(&format!("Error: {err}\n"));
                    break;
                }
                Err(
                    EvalFlow::Return(_)
                    | EvalFlow::TailCall(_)
                    | EvalFlow::Break
                    | EvalFlow::Next
                    | EvalFlow::ExitingCatch { .. }
                    | EvalFlow::RestartJump { .. },
                ) => {
                    self.emit_stdout_str("Error: non-local jump not permitted at browser prompt\n");
                    break;
                }
            }
        }

        self.debugger.step_mode = prev_mode;
        self.debugger.suspended_hooks = prev_susp;
        if let Some(flow) = abort_flow {
            return Err(flow);
        }
        Ok(())
    }
}
