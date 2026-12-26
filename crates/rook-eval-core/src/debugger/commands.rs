// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Browser command parser and R 4.6 debugger/tracer/traceback builtins (`rook-eval-core::debugger`).

use super::{ClosureDebugSpec, FunctionTraceSpec, TracebackFrame};
use crate::coerce::{to_chr_vec, to_int_vec};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RVal, rt_err};
use crate::vm::Vm;
use rook_core::RInteger;
use rook_error::{RookError, RookResult};

/// Parsed control action entered at `Browse[depth]> `.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrowserCommand {
    /// `n` / `next`: step to next statement in current or outer frame.
    Next,
    /// `s` / `step`: step into next closure call or next statement.
    StepInto,
    /// `f` / `finish`: finish current loop or current closure.
    Finish,
    /// `c` / `cont`: continue normal execution.
    Continue,
    /// `where`: print active call stack with `srcref` locations and remain at prompt.
    Where,
    /// `Q`: abort cleanly to top-level prompt via [`crate::value::EvalFlow::AbortToTopLevel`].
    QuitToTopLevel,
    /// `:help`: print compact browser command reference and remain at prompt.
    Help,
    /// Arbitrary R source snippet evaluated inside the paused frame environment.
    EvalExpr(
        /// R expression text.
        String,
    ),
}

/// Parses a single `Browse[depth]> ` input line into a [`BrowserCommand`].
///
/// # Arguments
/// * `raw_line` - Raw line read from [`super::DebugInputPort`].
/// * `empty_steps_next` - When `true`, an empty line defaults to `n` (`Next`); otherwise `c` (`Continue`).
///
/// # Returns
/// Parsed [`BrowserCommand`].
///
/// # Errors
/// Returns [`RookError::DebuggerCommandInvalid`] (`E1601`) on unrecognized `:directive` commands.
pub fn parse_browser_command(raw_line: &str, empty_steps_next: bool) -> RookResult<BrowserCommand> {
    let trimmed = raw_line.trim();
    if trimmed.is_empty() {
        return Ok(if empty_steps_next {
            BrowserCommand::Next
        } else {
            BrowserCommand::Continue
        });
    }
    if trimmed.starts_with(':') {
        return if trimmed == ":help" {
            Ok(BrowserCommand::Help)
        } else {
            Err(RookError::DebuggerCommandInvalid {
                command: trimmed.to_owned(),
            })
        };
    }
    Ok(match trimmed {
        "n" | "next" => BrowserCommand::Next,
        "s" | "step" => BrowserCommand::StepInto,
        "f" | "finish" => BrowserCommand::Finish,
        "c" | "cont" => BrowserCommand::Continue,
        "where" => BrowserCommand::Where,
        "Q" => BrowserCommand::QuitToTopLevel,
        other => BrowserCommand::EvalExpr(other.to_owned()),
    })
}

impl Vm {
    /// Evaluates Phase 13.2 debugger builtins (`browser`, `browserText`, `browserCondition`,
    /// `debug`, `debugonce`, `undebug`, `isdebugged`, `trace`, `untrace`, `traceback`, `recover`).
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` argument pairs.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Builtin [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid argument errors or [`crate::value::EvalFlow::AbortToTopLevel`] (`Q`).
    pub fn eval_debugger_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "browser" => self.eval_browser_builtin(args, env_id),
            "browserText" => self.eval_browser_context_query(args, true),
            "browserCondition" => self.eval_browser_context_query(args, false),
            "debug" => self.eval_debug_flag_builtin(args, env_id, false),
            "debugonce" => self.eval_debug_flag_builtin(args, env_id, true),
            "undebug" => self.eval_undebug_builtin(args, env_id),
            "isdebugged" => self.eval_isdebugged_builtin(args, env_id),
            "trace" => self.eval_trace_builtin(args, env_id),
            "untrace" => self.eval_untrace_builtin(args, env_id),
            "traceback" => self.eval_traceback_builtin(args),
            _ => self.eval_recover_builtin(),
        }
    }

    /// Evaluates `browser(text = "", condition = NULL, expr = TRUE, skipCalls = 0L)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active frame environment id.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates invalid `expr`/`skipCalls` coercion errors or [`crate::value::EvalFlow::AbortToTopLevel`].
    fn eval_browser_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let text = Self::arg_by_tag_or_pos(args, "text", 0)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let condition = Self::arg_by_tag_or_pos(args, "condition", 1)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .cloned()
            .unwrap_or(RVal::Null);
        let should_break = match Self::arg_by_tag_or_pos(args, "expr", 2) {
            None | Some(RVal::MissingArg) => true,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        if !should_break {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let mut warns = Vec::new();
        let skip_calls = match Self::arg_by_tag_or_pos(args, "skipCalls", 3) {
            None | Some(RVal::MissingArg) => 0_usize,
            Some(v) => {
                let raw_i = to_int_vec(v, &mut warns)?
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(0)
                    .max(0);
                usize::try_from(raw_i).unwrap_or(0)
            }
        };
        let frame_opt = self
            .call_stack
            .len()
            .checked_sub(skip_calls.saturating_add(1))
            .and_then(|idx| self.call_stack.get(idx))
            .cloned();
        let caller_label = frame_opt.map_or_else(
            || "top level".to_owned(),
            |f| {
                let snap = self.snapshot_call_frame(&f);
                snap.call_lines.first().cloned().unwrap_or_default()
            },
        );
        self.emit_stdout_str(&format!("Called from: {caller_label}\n"));
        if !text.is_empty() {
            self.emit_stdout_str(&format!("Browse text: {text}\n"));
        }
        self.run_browser_loop(env_id, text, condition, false)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `browserText(n = 1L)` (`want_text == true`) or `browserCondition(n = 1L)` (`false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments (`n` >= 1).
    /// * `want_text` - `true` for `browserText`, `false` for `browserCondition`.
    ///
    /// # Returns
    /// Context `character(1)` or `condition` [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `n < 1` or no active browser frame exists at offset `n`.
    fn eval_browser_context_query(
        &self,
        args: &[(Option<String>, RVal)],
        want_text: bool,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let n_i32 = match Self::arg_by_tag_or_pos(args, "n", 0) {
            None | Some(RVal::MissingArg) => 1_i32,
            Some(v) => to_int_vec(v, &mut warns)?
                .first()
                .and_then(|i| i.to_finite_i32())
                .unwrap_or(0),
        };
        if n_i32 < 1 {
            return Err(rt_err("'n' must be >= 1 in browserText/browserCondition").into());
        }
        let n = usize::try_from(n_i32).unwrap_or(1);
        let fallback = if want_text {
            RVal::scalar_str("")
        } else {
            RVal::Null
        };
        let out = self
            .debugger
            .active_browsers
            .len()
            .checked_sub(n)
            .and_then(|idx| self.debugger.active_browsers.get(idx))
            .map_or(fallback, |c| {
                if want_text {
                    RVal::scalar_str(c.text.clone())
                } else {
                    c.condition.clone()
                }
            });
        Ok(EvalOutput::vis(out))
    }

    /// Resolves `fun` in `debug`/`debugonce`/`undebug`/`isdebugged` (accepting either an `RVal::Closure`
    /// or a `character(1)` function name looked up in `env_id`).
    ///
    /// # Arguments
    /// * `arg` - Optional first argument [`RVal`].
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// `ClosureVal::id` of the resolved R closure.
    ///
    /// # Errors
    /// Returns runtime error if `arg` is missing, not a function, or is a primitive `Builtin`.
    fn resolve_debuggable_closure_id(
        &mut self,
        arg: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<u32> {
        let Some(raw) = arg.filter(|v| !matches!(v, RVal::MissingArg)) else {
            return Err(rt_err("argument 'fun' is missing, with no default").into());
        };
        let target = if let RVal::Atomic(vb) = raw
            && let AtomicStorage::Character(chrs) = &vb.storage
            && let [Some(fname)] = chrs.as_slice()
        {
            self.lookup_var(env_id, fname, true)?
        } else {
            raw.clone()
        };
        match target {
            RVal::Closure(cl) => Ok(cl.id),
            RVal::Builtin(b) => {
                Err(rt_err(format!("argument '{b}' must be a closure, not a builtin")).into())
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("argument must be a function").into()),
        }
    }

    /// Evaluates `debug(fun, text = "", condition = NULL)` or `debugonce(...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller lexical environment id.
    /// * `once` - `true` for `debugonce`, `false` for `debug`.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates non-closure `fun` or invalid `text` errors.
    fn eval_debug_flag_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        once: bool,
    ) -> FlowResult {
        let cl_id =
            self.resolve_debuggable_closure_id(Self::arg_by_tag_or_pos(args, "fun", 0), env_id)?;
        let text = Self::arg_by_tag_or_pos(args, "text", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let condition = Self::arg_by_tag_or_pos(args, "condition", 2)
            .filter(|v| !matches!(v, RVal::MissingArg))
            .cloned()
            .unwrap_or(RVal::Null);
        self.debugger.debugged_closures.insert(
            cl_id,
            ClosureDebugSpec {
                once,
                text,
                condition,
            },
        );
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `undebug(fun)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Invisible `NULL` (emitting a warning if `fun` was not currently debugged).
    ///
    /// # Errors
    /// Propagates non-closure `fun` or warning handler jumps.
    fn eval_undebug_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cl_id =
            self.resolve_debuggable_closure_id(Self::arg_by_tag_or_pos(args, "fun", 0), env_id)?;
        if self.debugger.debugged_closures.remove(&cl_id).is_none() {
            self.signal_warning("argument is not being debugged", env_id)?;
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `isdebugged(fun)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Scalar logical `TRUE` or `FALSE`.
    ///
    /// # Errors
    /// Propagates non-closure `fun` errors.
    fn eval_isdebugged_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let cl_id =
            self.resolve_debuggable_closure_id(Self::arg_by_tag_or_pos(args, "fun", 0), env_id)?;
        Ok(EvalOutput::vis(RVal::scalar_bool(
            self.debugger.debugged_closures.contains_key(&cl_id),
        )))
    }

    /// Evaluates `trace(what, tracer, exit, at, print = TRUE)` registering entry, step (`at`), and exit hooks.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Character scalar naming the traced function (`what`).
    ///
    /// # Errors
    /// Propagates missing/invalid `what`, invalid `at` indices, or invalid `print` boolean errors.
    pub fn eval_trace_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some(what_val) =
            Self::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Ok(EvalOutput::vis(RVal::chr_vec(
                self.debugger
                    .traced_names
                    .keys()
                    .cloned()
                    .map(Some)
                    .collect(),
            )));
        };

        let (fn_name, target_val) = if matches!(what_val, RVal::Closure(_) | RVal::Builtin(_)) {
            ("<closure>".to_owned(), what_val.clone())
        } else {
            let fname = to_chr_vec(what_val)?
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("invalid 'what' argument in trace()"))?;
            let resolved = self.lookup_var(env_id, &fname, true)?;
            (fname, resolved)
        };

        let tracer = Self::arg_by_tag_or_pos(args, "tracer", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();
        let exit = Self::arg_by_tag_or_pos(args, "exit", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();
        let at_steps = parse_trace_at_steps(Self::arg_by_tag_or_pos(args, "at", 3))?;
        let print = match Self::arg_by_tag_or_pos(args, "print", 4) {
            None | Some(RVal::MissingArg) => true,
            Some(pv) => self.eval_scalar_cond(pv)?,
        };

        let spec = FunctionTraceSpec {
            name: fn_name.clone(),
            tracer,
            exit,
            at_steps,
            print,
        };
        if let RVal::Closure(ref cl) = target_val {
            self.debugger.traced_closures.insert(cl.id, spec.clone());
        }
        if fn_name != "<closure>" {
            self.debugger.traced_names.insert(fn_name.clone(), spec);
        }
        Ok(EvalOutput::vis(RVal::scalar_str(fn_name)))
    }

    /// Evaluates `untrace(what)` removing registered trace hooks on `what`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// Invisible character scalar naming the untraced function.
    ///
    /// # Errors
    /// Propagates missing or invalid `what` errors.
    pub fn eval_untrace_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some(what_val) =
            Self::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'what' is missing in untrace()").into());
        };
        if let RVal::Closure(cl) = what_val {
            let _ = self.debugger.traced_closures.remove(&cl.id);
            Ok(EvalOutput::invis(RVal::scalar_str("<closure>")))
        } else {
            let fname = to_chr_vec(what_val)?
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("invalid 'what' argument in untrace()"))?;
            let _ = self.debugger.traced_names.remove(&fname);
            if let Ok(RVal::Closure(cl)) = self.lookup_var(env_id, &fname, true) {
                let _ = self.debugger.traced_closures.remove(&cl.id);
            }
            Ok(EvalOutput::invis(RVal::scalar_str(fname)))
        }
    }

    /// Resolves the inner-first [`TracebackFrame`] sequence for `traceback(x = ...)`.
    ///
    /// # Arguments
    /// * `x_arg` - Optional `x` argument passed to `traceback()`.
    ///
    /// # Returns
    /// Ordered [`TracebackFrame`] vector (innermost frame first).
    ///
    /// # Errors
    /// Propagates list/integer coercion errors.
    fn resolve_traceback_frames(&self, x_arg: Option<&RVal>) -> FlowResult<Vec<TracebackFrame>> {
        let mut warns = Vec::new();
        match x_arg.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            None => Ok(self.debugger.last_traceback.iter().rev().cloned().collect()),
            Some(RVal::List(lb)) => {
                let mut custom = Vec::with_capacity(lb.elems.len());
                for el in &lb.elems {
                    let lines: Vec<String> = to_chr_vec(el)?.into_iter().flatten().collect();
                    custom.push(TracebackFrame {
                        call_lines: lines,
                        srcref_loc: None,
                    });
                }
                Ok(custom)
            }
            Some(x_val) if x_val.typeof_str() == "character" => Ok(to_chr_vec(x_val)
                .unwrap_or_default()
                .into_iter()
                .flatten()
                .map(|l| TracebackFrame {
                    call_lines: vec![l],
                    srcref_loc: None,
                })
                .collect()),
            Some(skip_val) => {
                let skip_i = to_int_vec(skip_val, &mut warns)?
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(0)
                    .max(0);
                let skip = usize::try_from(skip_i).unwrap_or(0);
                Ok(self
                    .debugger
                    .last_traceback
                    .iter()
                    .rev()
                    .skip(skip)
                    .cloned()
                    .collect())
            }
        }
    }

    /// Evaluates `traceback(x = NULL, max.lines = getOption("deparse.max.lines"))`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible list of formatted frame character vectors after printing the stack to stdout.
    ///
    /// # Errors
    /// Propagates invalid `x` or `max.lines` coercion errors.
    fn eval_traceback_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut warns = Vec::new();
        let max_lines: Option<usize> = match Self::arg_by_tag_or_pos(args, "max.lines", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned()
            .or_else(|| self.options.get("deparse.max.lines").cloned())
        {
            None | Some(RVal::Null) => None,
            Some(mv) => {
                let k = to_int_vec(&mv, &mut warns)?
                    .first()
                    .and_then(|i| i.to_finite_i32())
                    .unwrap_or(-1);
                if k > 0 { usize::try_from(k).ok() } else { None }
            }
        };

        let frames_inner_first =
            self.resolve_traceback_frames(Self::arg_by_tag_or_pos(args, "x", 0))?;
        if frames_inner_first.is_empty() {
            self.emit_stdout_str("No traceback available\n");
            return Ok(EvalOutput::invis(RVal::list_with_names(Vec::new(), None)));
        }

        let total = frames_inner_first.len();
        let mut out_list = Vec::with_capacity(total);
        for (idx, tf) in frames_inner_first.iter().enumerate() {
            let label_num = total.saturating_sub(idx);
            let limit = max_lines.unwrap_or(tf.call_lines.len());
            let truncated = tf.call_lines.len() > limit;
            let shown = tf
                .call_lines
                .get(..limit.min(tf.call_lines.len()))
                .unwrap_or(&[]);
            for (li, line_txt) in shown.iter().enumerate() {
                let is_last_untruncated = li.saturating_add(1) == shown.len() && !truncated;
                let suffix = if is_last_untruncated {
                    tf.srcref_loc
                        .as_ref()
                        .map_or_else(String::new, |loc| format!(" at {loc}"))
                } else {
                    String::new()
                };
                if li == 0 {
                    self.emit_stdout_str(&format!("{label_num}: {line_txt}{suffix}\n"));
                } else {
                    self.emit_stdout_str(&format!("   {line_txt}{suffix}\n"));
                }
            }
            if truncated {
                self.emit_stdout_str("    ...\n");
            }
            out_list.push(RVal::chr_vec(
                tf.call_lines.iter().cloned().map(Some).collect(),
            ));
        }
        Ok(EvalOutput::invis(RVal::list_with_names(out_list, None)))
    }

    /// Evaluates `utils::recover()` presenting an interactive call-frame menu and entering `Browse[1]> `
    /// inside any selected active [`crate::vm::CallFrame`] environment.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates [`crate::value::EvalFlow::AbortToTopLevel`] if `Q` is entered inside a frame browser.
    fn eval_recover_builtin(&mut self) -> FlowResult {
        if self.call_stack.is_empty() {
            self.emit_stdout_str("No suitable frames for recover()\n");
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let frames = self.call_stack.clone();
        self.emit_stdout_str("\nEnter a frame number, or 0 to exit\n\n");
        for (i, frame) in frames.iter().enumerate() {
            let num = i.saturating_add(1);
            let snap = self.snapshot_call_frame(frame);
            let head = snap.call_lines.first().map_or("", String::as_str);
            self.emit_stdout_str(&format!("{num}: {head}\n"));
        }
        self.emit_stdout_str("\n");

        while let Some(sel_raw) = self.debugger.input_port.read_debug_line("Selection: ") {
            let trimmed = sel_raw.trim();
            if trimmed.is_empty() || trimmed == "0" {
                break;
            }
            let Ok(choice) = trimmed.parse::<usize>() else {
                self.emit_stdout_str("Enter an item from the menu, or 0 to exit\n");
                continue;
            };
            let Some(chosen_frame) = choice.checked_sub(1).and_then(|idx| frames.get(idx)) else {
                self.emit_stdout_str("Enter an item from the menu, or 0 to exit\n");
                continue;
            };
            self.run_browser_loop(
                chosen_frame.env_id,
                format!("recover frame {choice}"),
                RVal::scalar_int(
                    RInteger::from_finite_i32(i32::try_from(choice).unwrap_or(1))
                        .unwrap_or(RInteger::ONE),
                ),
                false,
            )?;
        }
        Ok(EvalOutput::invis(RVal::Null))
    }
}

/// Parses optional positive 1-based `at` step indices in `trace(..., at = ...)`.
///
/// # Arguments
/// * `at_arg` - Optional `at` argument [`RVal`].
///
/// # Returns
/// Validated 1-based statement indices.
///
/// # Errors
/// Returns runtime error on non-positive or `NA` step indices.
fn parse_trace_at_steps(at_arg: Option<&RVal>) -> FlowResult<Vec<usize>> {
    let mut warns = Vec::new();
    match at_arg {
        None | Some(RVal::Null | RVal::MissingArg) => Ok(Vec::new()),
        Some(at_val) => {
            let ints = to_int_vec(at_val, &mut warns)?;
            let mut steps = Vec::with_capacity(ints.len());
            for ri in ints {
                let pos = ri
                    .to_finite_i32()
                    .filter(|&k| k >= 1)
                    .and_then(|k| usize::try_from(k).ok())
                    .ok_or_else(|| rt_err("'at' in trace() must contain positive integers"))?;
                steps.push(pos);
            }
            Ok(steps)
        }
    }
}
