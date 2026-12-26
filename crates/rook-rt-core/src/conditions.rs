// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unwind-safe structured R condition, restart, and `on.exit` stack (`rook-rt::conditions`).
//!
//! Eliminates `C` `setjmp`/`longjmp` undefined behavior across Rust and `LLVM` frames.

use crate::abi::Sexp;
use rook_error::{RookError, RookResult};
use std::collections::VecDeque;

/// Severity / built-in protocol category of an [`RCondition`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RConditionKind {
    /// Error condition (`stop`, `simpleError`), requiring an unwind or restart transfer.
    Error,
    /// Warning condition (`warning`, `simpleWarning`), supporting `muffleWarning` restart.
    Warning,
    /// Diagnostic message condition (`message`, `simpleMessage`), supporting `muffleMessage` restart.
    Message,
}

/// Structured R condition object (`simpleError`, `simpleWarning`, `simpleMessage`, or custom S3 class).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RCondition {
    /// Core protocol kind.
    pub kind: RConditionKind,
    /// S3 class inheritance chain (e.g., `["simpleError", "error", "condition"]`).
    pub classes: Vec<String>,
    /// Human-readable `conditionMessage(c)`.
    pub message: String,
}

impl RCondition {
    /// Constructs a `simpleError` condition (`c("simpleError", "error", "condition")`).
    ///
    /// # Arguments
    /// * `msg` - Error message text.
    ///
    /// # Returns
    /// Constructed [`RCondition`].
    #[must_use]
    pub fn simple_error(msg: &str) -> Self {
        Self {
            kind: RConditionKind::Error,
            classes: vec![
                "simpleError".to_owned(),
                "error".to_owned(),
                "condition".to_owned(),
            ],
            message: msg.to_owned(),
        }
    }

    /// Constructs a `simpleWarning` condition (`c("simpleWarning", "warning", "condition")`).
    ///
    /// # Arguments
    /// * `msg` - Warning message text.
    ///
    /// # Returns
    /// Constructed [`RCondition`].
    #[must_use]
    pub fn simple_warning(msg: &str) -> Self {
        Self {
            kind: RConditionKind::Warning,
            classes: vec![
                "simpleWarning".to_owned(),
                "warning".to_owned(),
                "condition".to_owned(),
            ],
            message: msg.to_owned(),
        }
    }

    /// Constructs a `simpleMessage` condition (`c("simpleMessage", "message", "condition")`).
    ///
    /// # Arguments
    /// * `msg` - Message text.
    ///
    /// # Returns
    /// Constructed [`RCondition`].
    #[must_use]
    pub fn simple_message(msg: &str) -> Self {
        Self {
            kind: RConditionKind::Message,
            classes: vec![
                "simpleMessage".to_owned(),
                "message".to_owned(),
                "condition".to_owned(),
            ],
            message: msg.to_owned(),
        }
    }

    /// Checks whether this condition inherits from S3 class `target` (`inherits(cond, target)`).
    ///
    /// # Arguments
    /// * `target` - Class name (`"error"`, `"warning"`, `"condition"`, etc.).
    ///
    /// # Returns
    /// `true` iff `target` appears in `self.classes`.
    #[must_use]
    pub fn inherits(&self, target: &str) -> bool {
        self.classes.iter().any(|c| c == target)
    }
}

/// Per-frame `on.exit` deferred cleanup queue supporting `add = TRUE/FALSE` and `after = TRUE/FALSE`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OnExitQueue {
    /// Ordered deferred action identifiers (`ExprId::raw()` or callback tags).
    actions: VecDeque<u32>,
}

impl OnExitQueue {
    /// Creates an empty [`OnExitQueue`].
    ///
    /// # Returns
    /// Empty [`OnExitQueue`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces deferred `on.exit` action `action_tag`:
    /// - `action_tag == None` with `add == false` clears all pending actions (`on.exit()`).
    /// - `add == false` replaces any prior actions with `action_tag`.
    /// - `add == true && after == true` appends `action_tag` at the back (`FIFO`).
    /// - `add == true && after == false` prepends `action_tag` at the front (`LIFO`).
    ///
    /// # Arguments
    /// * `action_tag` - Optional deferred action handle (`None` for empty `on.exit()`).
    /// * `add` - Whether to retain existing actions (`TRUE`) or replace (`FALSE`).
    /// * `after` - When `add == true`, whether to run after (`TRUE`, FIFO) or before (`FALSE`, LIFO) existing actions.
    pub fn register(&mut self, action_tag: Option<u32>, add: bool, after: bool) {
        if !add {
            self.actions.clear();
        }
        if let Some(tag) = action_tag {
            if !add || after {
                self.actions.push_back(tag);
            } else {
                self.actions.push_front(tag);
            }
        }
    }

    /// Drains all registered `on.exit` action tags in execution order on frame exit (normal return,
    /// `return()`, `break`/`next`, or condition/restart unwind).
    ///
    /// # Returns
    /// Ordered vector of action tags.
    pub fn drain_for_exit(&mut self) -> Vec<u32> {
        self.actions.drain(..).collect()
    }
}

/// Single handler registration entry (`class_name -> handler_tag`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerSpec {
    /// Matched condition class name (`"error"`, `"warning"`, `"message"`, etc.).
    pub class_name: String,
    /// Closure / handler identifier tag.
    pub handler_tag: u32,
}

/// Entry on [`ConditionStack`] representing `tryCatch`, `withCallingHandlers`, `withRestarts`,
/// `suppressWarnings`, or `suppressMessages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionFrame {
    /// Unwinding handler frame (`tryCatch`), optionally carrying a `finally_tag`.
    TryCatch {
        /// Unique frame depth token.
        frame_token: u32,
        /// Registered unwinding class handlers.
        handlers: Vec<HandlerSpec>,
        /// Optional `finally` expression tag.
        finally_tag: Option<u32>,
    },
    /// In-place signaling handler frame (`withCallingHandlers`).
    CallingHandlers {
        /// Registered in-place class handlers.
        handlers: Vec<HandlerSpec>,
    },
    /// Named restart target frame (`withRestarts`).
    Restarts {
        /// Unique restart frame token.
        frame_token: u32,
        /// Registered `(restart_name, handler_tag)` pairs.
        restarts: Vec<(String, u32)>,
    },
    /// Muffles `warning` conditions (`suppressWarnings`).
    SuppressWarnings,
    /// Muffles `message` conditions (`suppressMessages`).
    SuppressMessages,
}

/// Structured resolution computed by [`ConditionStack::resolve_signal`] without `longjmp`.
#[derive(Debug)]
pub enum SignalResolution {
    /// Condition was muffled in place (`suppressWarnings`, `suppressMessages`, or `muffle*` restart).
    Muffled {
        /// Ordered `CallingHandlers` `handler_tag`s to run in place before muffling, if any.
        calling_handlers: Vec<u32>,
    },
    /// Condition matched an unwinding `tryCatch` handler at `frame_token`.
    UnwindToTryCatch {
        /// In-place `CallingHandlers` `handler_tag`s that execute prior to unwinding.
        calling_handlers: Vec<u32>,
        /// Target `TryCatch` `frame_token`.
        frame_token: u32,
        /// Matched `TryCatch` `handler_tag`.
        handler_tag: u32,
    },
    /// Warning or message had no unwinding handler and was recorded/emitted normally.
    DeliveredNonFatal {
        /// In-place `CallingHandlers` `handler_tag`s to invoke.
        calling_handlers: Vec<u32>,
    },
    /// Error condition was uncaught; converts cleanly into [`RookError::Runtime`].
    UncaughtError {
        /// In-place `CallingHandlers` `handler_tag`s to invoke before top-level abort.
        calling_handlers: Vec<u32>,
        /// Structured [`RookError::Runtime`].
        error: RookError,
    },
}

/// Structured restart jump target returned by [`ConditionStack::resolve_restart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartTarget {
    /// Owning `Restarts` `frame_token` to unwind back to.
    pub frame_token: u32,
    /// Restart handler closure/action tag.
    pub handler_tag: u32,
    /// Value forwarded to the restart handler.
    pub arg: Sexp,
}

/// Unwind-safe stack of active condition handlers, restarts, and warning/message logs.
#[derive(Debug, Clone, Default)]
pub struct ConditionStack {
    /// Active nested [`ConditionFrame`]s (innermost at back).
    pub frames: Vec<ConditionFrame>,
    /// Monotonic token generator for `TryCatch` and `Restarts` frames.
    next_token: u32,
    /// Collected non-muffled warning messages (`warnings()`).
    pub emitted_warnings: Vec<String>,
    /// Collected non-muffled diagnostic messages.
    pub emitted_messages: Vec<String>,
}

impl ConditionStack {
    /// Creates a fresh empty [`ConditionStack`].
    ///
    /// # Returns
    /// Empty [`ConditionStack`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pushes a `tryCatch` frame and returns its unique `frame_token`.
    ///
    /// # Arguments
    /// * `handlers` - Unwinding [`HandlerSpec`]s.
    /// * `finally_tag` - Optional `finally` block tag.
    ///
    /// # Returns
    /// Assigned `frame_token`.
    pub fn push_try_catch(&mut self, handlers: Vec<HandlerSpec>, finally_tag: Option<u32>) -> u32 {
        self.next_token = self.next_token.saturating_add(1);
        let tok = self.next_token;
        self.frames.push(ConditionFrame::TryCatch {
            frame_token: tok,
            handlers,
            finally_tag,
        });
        tok
    }

    /// Pushes an in-place `withCallingHandlers` frame.
    ///
    /// # Arguments
    /// * `handlers` - In-place [`HandlerSpec`]s.
    pub fn push_calling_handlers(&mut self, handlers: Vec<HandlerSpec>) {
        self.frames
            .push(ConditionFrame::CallingHandlers { handlers });
    }

    /// Pushes a `withRestarts` frame and returns its unique `frame_token`.
    ///
    /// # Arguments
    /// * `restarts` - `(restart_name, handler_tag)` pairs.
    ///
    /// # Returns
    /// Assigned `frame_token`.
    pub fn push_restarts(&mut self, restarts: Vec<(String, u32)>) -> u32 {
        self.next_token = self.next_token.saturating_add(1);
        let tok = self.next_token;
        self.frames.push(ConditionFrame::Restarts {
            frame_token: tok,
            restarts,
        });
        tok
    }

    /// Pushes a `suppressWarnings` or `suppressMessages` frame.
    ///
    /// # Arguments
    /// * `frame` - [`ConditionFrame`].
    pub fn push_frame(&mut self, frame: ConditionFrame) {
        self.frames.push(frame);
    }

    /// Pops the innermost [`ConditionFrame`].
    ///
    /// # Returns
    /// Popped [`ConditionFrame`], if any.
    pub fn pop_frame(&mut self) -> Option<ConditionFrame> {
        self.frames.pop()
    }

    /// Unwinds frames inward-to-outward until popping `target_token`, collecting all intermediate
    /// `TryCatch` `finally_tag`s so callers execute every `finally` block deterministically!
    ///
    /// # Arguments
    /// * `target_token` - Destination `TryCatch` or `Restarts` `frame_token`.
    ///
    /// # Returns
    /// Ordered `finally_tag`s encountered during stack unwinding.
    pub fn unwind_to_token(&mut self, target_token: u32) -> Vec<u32> {
        let mut finallies = Vec::new();
        while let Some(top) = self.frames.pop() {
            match top {
                ConditionFrame::TryCatch {
                    frame_token,
                    finally_tag,
                    ..
                } => {
                    if let Some(ft) = finally_tag {
                        finallies.push(ft);
                    }
                    if frame_token == target_token {
                        break;
                    }
                }
                ConditionFrame::Restarts { frame_token, .. } if frame_token == target_token => {
                    break;
                }
                ConditionFrame::Restarts { .. }
                | ConditionFrame::CallingHandlers { .. }
                | ConditionFrame::SuppressWarnings
                | ConditionFrame::SuppressMessages => {}
            }
        }
        finallies
    }

    /// Resolves `invokeRestart(name, arg)` by searching active `Restarts` frames from innermost
    /// to outermost.
    ///
    /// # Arguments
    /// * `name` - Restart identifier (`"muffleWarning"`, `"muffleMessage"`, or user restart).
    /// * `arg` - Forwarded [`Sexp`] argument.
    ///
    /// # Returns
    /// [`RestartTarget`] describing the target frame and handler.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (`"no 'restart' ... found"`) if no matching restart is active.
    pub fn resolve_restart(&self, name: &str, arg: Sexp) -> RookResult<RestartTarget> {
        for frame in self.frames.iter().rev() {
            if let ConditionFrame::Restarts {
                frame_token,
                restarts,
            } = frame
                && let Some((_, htag)) = restarts.iter().find(|(rname, _)| rname == name)
            {
                return Ok(RestartTarget {
                    frame_token: *frame_token,
                    handler_tag: *htag,
                    arg,
                });
            }
        }
        Err(RookError::Runtime {
            message: format!("no 'restart' '{name}' found"),
            span: None,
        })
    }

    /// Computes how `cond` is handled across the active [`ConditionStack`] (in-place calling
    /// handlers first, suppressors, or nearest matching `tryCatch` unwinding handler).
    ///
    /// # Arguments
    /// * `cond` - Signaled [`RCondition`].
    ///
    /// # Returns
    /// [`SignalResolution`] instructing the runtime evaluator/JIT trampoline how to proceed.
    pub fn resolve_signal(&mut self, cond: &RCondition) -> SignalResolution {
        let mut calling_handlers = Vec::new();
        for frame in self.frames.iter().rev() {
            match frame {
                ConditionFrame::CallingHandlers { handlers } => {
                    for h in handlers {
                        if cond.inherits(&h.class_name) {
                            calling_handlers.push(h.handler_tag);
                        }
                    }
                }
                ConditionFrame::SuppressWarnings if cond.kind == RConditionKind::Warning => {
                    return SignalResolution::Muffled { calling_handlers };
                }
                ConditionFrame::SuppressMessages if cond.kind == RConditionKind::Message => {
                    return SignalResolution::Muffled { calling_handlers };
                }
                ConditionFrame::TryCatch {
                    frame_token,
                    handlers,
                    ..
                } => {
                    if let Some(matched) = handlers.iter().find(|h| cond.inherits(&h.class_name)) {
                        return SignalResolution::UnwindToTryCatch {
                            calling_handlers,
                            frame_token: *frame_token,
                            handler_tag: matched.handler_tag,
                        };
                    }
                }
                ConditionFrame::Restarts { .. }
                | ConditionFrame::SuppressWarnings
                | ConditionFrame::SuppressMessages => {}
            }
        }

        match cond.kind {
            RConditionKind::Warning => {
                self.emitted_warnings.push(cond.message.clone());
                SignalResolution::DeliveredNonFatal { calling_handlers }
            }
            RConditionKind::Message => {
                self.emitted_messages.push(cond.message.clone());
                SignalResolution::DeliveredNonFatal { calling_handlers }
            }
            RConditionKind::Error => SignalResolution::UncaughtError {
                calling_handlers,
                error: RookError::Runtime {
                    message: cond.message.clone(),
                    span: None,
                },
            },
        }
    }
}
