// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Structured R condition handling (`tryCatch`, `withCallingHandlers`, `withRestarts`, signaling).

use super::Vm;
use crate::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_error::RookError;
use std::collections::BTreeMap;

/// Condition handler stack entry (`tryCatch` exiting vs `withCallingHandlers` in-place).
#[derive(Debug, Clone)]
pub enum HandlerEntry {
    /// Exiting `tryCatch` handler frame.
    Exiting {
        /// Unique handler frame id.
        id: u32,
        /// Condition class -> handler function map.
        handlers: BTreeMap<String, RVal>,
    },
    /// In-place `withCallingHandlers` handler frame.
    Calling {
        /// Condition class -> handler function map.
        handlers: BTreeMap<String, RVal>,
        /// Registration environment id.
        env_id: u32,
    },
}

/// Active restart entry established by `withRestarts` (or `warning` / `message` mufflers).
#[derive(Debug, Clone)]
pub struct RestartEntry {
    /// Unique restart target id.
    pub id: u32,
    /// Restart name (e.g. `"muffleWarning"`, `"muffleMessage"`, `"use_fallback"`).
    pub name: String,
    /// Optional restart handler closure (`None` for built-in silent muffle restarts).
    pub handler_fn: Option<RVal>,
}

impl Vm {
    /// Signals a list of static R warning strings in `env_id`.
    ///
    /// # Arguments
    /// * `warns` - Warning messages.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` unless a handler performs a non-local transfer.
    ///
    /// # Errors
    /// Propagates non-local handler jumps (`tryCatch`, `invokeRestart`, `stop`).
    pub fn flush_warnings(&mut self, warns: Vec<&'static str>, env_id: u32) -> FlowResult<()> {
        for msg in warns {
            self.signal_warning(msg, env_id)?;
        }
        Ok(())
    }

    /// Signals an R `warning` condition wrapped in a `"muffleWarning"` restart.
    ///
    /// # Arguments
    /// * `msg` - Warning message.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when muffled or unhandled.
    ///
    /// # Errors
    /// Propagates exiting handler jumps or errors thrown by calling handlers.
    pub fn signal_warning(&mut self, msg: &str, env_id: u32) -> FlowResult<()> {
        let cond = Self::make_condition_obj(
            msg,
            vec![
                "simpleWarning".to_owned(),
                "warning".to_owned(),
                "condition".to_owned(),
            ],
        );
        let rid = self.fresh_id();
        self.restart_stack.push(RestartEntry {
            id: rid,
            name: "muffleWarning".to_owned(),
            handler_fn: None,
        });
        let res = self.signal_condition(cond, false, env_id);
        let _ = self.restart_stack.pop();
        match res {
            Ok(()) => Ok(()),
            Err(EvalFlow::RestartJump { restart_id, .. }) if restart_id == rid => Ok(()),
            Err(other) => Err(other),
        }
    }

    /// Signals an R `message` condition wrapped in a `"muffleMessage"` restart.
    ///
    /// # Arguments
    /// * `msg` - Message text (with trailing `\n` per R `simpleMessage` convention).
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when muffled or printed.
    ///
    /// # Errors
    /// Propagates exiting handler jumps or errors thrown by calling handlers.
    pub fn signal_message(&mut self, msg: &str, env_id: u32) -> FlowResult<()> {
        let with_nl = if msg.ends_with('\n') {
            msg.to_owned()
        } else {
            format!("{msg}\n")
        };
        let cond = Self::make_condition_obj(
            with_nl,
            vec![
                "simpleMessage".to_owned(),
                "message".to_owned(),
                "condition".to_owned(),
            ],
        );
        let rid = self.fresh_id();
        self.restart_stack.push(RestartEntry {
            id: rid,
            name: "muffleMessage".to_owned(),
            handler_fn: None,
        });
        let res = self.signal_condition(cond, false, env_id);
        let _ = self.restart_stack.pop();
        match res {
            Ok(()) => Ok(()),
            Err(EvalFlow::RestartJump { restart_id, .. }) if restart_id == rid => Ok(()),
            Err(other) => Err(other),
        }
    }

    /// Signals a structured condition object across `withCallingHandlers` and `tryCatch` frames.
    ///
    /// # Arguments
    /// * `cond` - Condition `list` object.
    /// * `is_error` - Whether unhandled completion must abort with `EvalFlow::Error`.
    /// * `env_id` - Signal site environment id.
    ///
    /// # Returns
    /// `Ok(())` for unhandled non-error conditions.
    ///
    /// # Errors
    /// Returns [`EvalFlow::ExitingCatch`], [`EvalFlow::RestartJump`], or [`EvalFlow::Error`].
    pub fn signal_condition(&mut self, cond: RVal, is_error: bool, env_id: u32) -> FlowResult<()> {
        let cond_classes = self.class_of(&cond);
        let mut popped = Vec::with_capacity(self.handler_stack.len());
        while let Some(entry) = self.handler_stack.pop() {
            match &entry {
                HandlerEntry::Exiting { id, handlers } => {
                    for cls in &cond_classes {
                        if let Some(hfn) = handlers.get(cls).cloned() {
                            let hid = *id;
                            self.handler_stack.push(entry);
                            self.handler_stack.extend(popped.into_iter().rev());
                            return Err(EvalFlow::ExitingCatch {
                                handler_id: hid,
                                handler_fn: hfn,
                                condition: cond,
                            });
                        }
                    }
                    popped.push(entry);
                }
                HandlerEntry::Calling {
                    handlers,
                    env_id: h_env,
                } => {
                    let h_env_val = *h_env;
                    let matched_fn = cond_classes
                        .iter()
                        .find_map(|cls| handlers.get(cls).cloned());
                    popped.push(entry);
                    if let Some(hfn) = matched_fn {
                        let call_res = self.invoke_evaluated_callable(
                            hfn,
                            vec![(None, cond.clone())],
                            h_env_val,
                        );
                        if let Err(err_flow) = call_res {
                            self.handler_stack.extend(popped.into_iter().rev());
                            return Err(err_flow);
                        }
                    }
                }
            }
        }
        self.handler_stack.extend(popped.into_iter().rev());
        if is_error {
            self.on_unhandled_error(env_id)?;
            let msg = Self::extract_condition_message(&cond);
            return Err(rt_err(if msg.is_empty() {
                "error condition signaled".to_owned()
            } else {
                msg
            })
            .into());
        }
        if cond_classes.iter().any(|c| c == "message") {
            let msg = Self::extract_condition_message(&cond);
            let _ = self.emit_message_str(&msg);
        } else if cond_classes.iter().any(|c| c == "warning") {
            let msg = Self::extract_condition_message(&cond);
            let _ = self.emit_message_str(&format!("Warning message:\n{msg}\n"));
        }
        Ok(())
    }

    /// Evaluates `tryCatch(expr, ..., finally = ...)` running `finally` on normal and non-local exits.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body or handler [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates uncaught non-local transfers after executing `finally`.
    pub(super) fn eval_try_catch_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let mut finally_expr: Option<RVal> = None;
        let mut handlers = BTreeMap::new();
        for (tag, h_expr) in args.iter().skip(1) {
            match tag.as_deref() {
                Some("finally") => finally_expr = Some(h_expr.clone()),
                Some("expr") | None => {}
                Some(cls_name) => {
                    let hfn = self.eval_expr(h_expr, env_id)?.value;
                    handlers.insert(cls_name.to_owned(), hfn);
                }
            }
        }
        let hid = self.fresh_id();
        self.handler_stack.push(HandlerEntry::Exiting {
            id: hid,
            handlers: handlers.clone(),
        });
        let body_res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();

        let caught_res = match body_res {
            Err(EvalFlow::ExitingCatch {
                handler_id,
                handler_fn,
                condition,
            }) if handler_id == hid => {
                self.invoke_evaluated_callable(handler_fn, vec![(None, condition)], env_id)
            }
            Err(EvalFlow::Error(err)) => {
                let matched = ["simpleError", "error", "condition"]
                    .into_iter()
                    .find_map(|cls| handlers.get(cls).cloned());
                if let Some(hfn) = matched {
                    let cond = Self::rook_error_to_condition_obj(&err);
                    self.invoke_evaluated_callable(hfn, vec![(None, cond)], env_id)
                } else {
                    Err(EvalFlow::Error(err))
                }
            }
            other => other,
        };

        if let Some(fin) = finally_expr {
            let _ = self.eval_expr(&fin, env_id)?;
        }
        caught_res
    }

    /// Evaluates `withCallingHandlers(expr, class = fn, ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-local jumps or unhandled errors.
    pub(super) fn eval_with_calling_handlers(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let mut handlers = BTreeMap::new();
        for (tag, h_expr) in args.iter().skip(1) {
            if let Some(cls_name) = tag {
                let hfn = self.eval_expr(h_expr, env_id)?.value;
                handlers.insert(cls_name.clone(), hfn);
            }
        }
        self.handler_stack.push(HandlerEntry::Calling {
            handlers: handlers.clone(),
            env_id,
        });
        let res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();
        if let Err(EvalFlow::Error(ref err)) = res {
            let matched = ["simpleError", "error", "condition"]
                .into_iter()
                .find_map(|cls| handlers.get(cls).cloned());
            if let Some(hfn) = matched {
                let cond = Self::rook_error_to_condition_obj(err);
                let _ = self.invoke_evaluated_callable(hfn, vec![(None, cond)], env_id)?;
            }
        }
        res
    }

    /// Converts a [`RookError`] into an R `simpleError` condition list object.
    ///
    /// # Arguments
    /// * `err` - Originating [`RookError`].
    ///
    /// # Returns
    /// `simpleError` [`RVal`] carrying `message` and `c("simpleError", "error", "condition")` class.
    #[must_use]
    pub fn rook_error_to_condition_obj(err: &RookError) -> RVal {
        let msg = if let RookError::Runtime { message, .. } = err {
            message.clone()
        } else {
            err.to_string()
        };
        Self::make_condition_obj(
            msg,
            vec![
                "simpleError".to_owned(),
                "error".to_owned(),
                "condition".to_owned(),
            ],
        )
    }

    /// Evaluates `withRestarts(expr, name = fn, ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body or invoked restart [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-local jumps not targeting this `withRestarts` frame.
    pub(super) fn eval_with_restarts(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let base_depth = self.restart_stack.len();
        let mut my_restarts = Vec::new();
        for (tag, r_expr) in args.iter().skip(1) {
            if let Some(rname) = tag {
                let rfn = self.eval_expr(r_expr, env_id)?.value;
                let rid = self.fresh_id();
                self.restart_stack.push(RestartEntry {
                    id: rid,
                    name: rname.clone(),
                    handler_fn: Some(rfn.clone()),
                });
                my_restarts.push((rid, rfn));
            }
        }
        let res = self.eval_expr(body_expr, env_id);
        self.restart_stack.truncate(base_depth);
        match res {
            Err(EvalFlow::RestartJump {
                restart_id,
                args: r_args,
            }) => {
                if let Some((_, rfn)) = my_restarts.into_iter().find(|(id, _)| *id == restart_id) {
                    let tagged = r_args.into_iter().map(|v| (None, v)).collect();
                    return self.invoke_evaluated_callable(rfn, tagged, env_id);
                }
                Err(EvalFlow::RestartJump {
                    restart_id,
                    args: r_args,
                })
            }
            other => other,
        }
    }

    /// Evaluates `suppressWarnings(expr)` or `suppressMessages(expr)` via built-in muffle handler.
    ///
    /// # Arguments
    /// * `args` - `[expr]`.
    /// * `is_warning` - `true` for `suppressWarnings`, `false` for `suppressMessages`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates errors.
    pub(super) fn eval_suppress(
        &mut self,
        args: &[(Option<String>, RVal)],
        is_warning: bool,
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let (cls, builtin_muffler) = if is_warning {
            ("warning", ".rook_muffle_warning")
        } else {
            ("message", ".rook_muffle_message")
        };
        let mut handlers = BTreeMap::new();
        handlers.insert(cls.to_owned(), RVal::Builtin(builtin_muffler.to_owned()));
        self.handler_stack
            .push(HandlerEntry::Calling { handlers, env_id });
        let res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();
        res
    }
}
