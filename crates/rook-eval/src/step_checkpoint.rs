// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Non-blocking, fuel-bounded step debugger probe and periodic VM checkpointing (`rook-eval::step_checkpoint`).
//!
//! Enables freestanding WebAssembly (`wasm32-unknown-unknown`) step-through debugging with zero
//! `Asyncify` or blocking stdin by yielding cleanly via [`crate::value::EvalFlow::AbortToTopLevel`]
//! after capturing live frame bindings, `.GlobalEnv` COW summaries, and [`crate::debugger::TracebackFrame`] stacks.

use crate::dataframe::{data_frame_dims, is_data_frame};
use crate::debugger::TracebackFrame;
use crate::fast_plan::BaseGuardEpoch;
use crate::format::{deparse_val, format_rval_for_print};
use crate::oop::{S3DispatchEpoch, S3MethodCache, S4ClassDef, S4DispatchEpoch, S4GenericDef};
use crate::profiler::extract_srcref_file_and_line;
use crate::s4_mop::{RefClassDef, S4CoerceDef};
use crate::value::{EvalFlow, FlowResult, RVal};
use crate::vm::{EnvSlot, PromiseEntry, PromiseStatus, VarSlot, Vm};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Maximum UTF-8 character preview length emitted in [`DebugBindingSummary::preview`].
pub const MAX_BINDING_PREVIEW_CHARS: usize = 96;

/// Summary of a single variable binding inside an active closure frame or `.GlobalEnv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugBindingSummary {
    /// Bound symbol name.
    pub name: String,
    /// R type tag (`"logical"`, `"integer"`, `"double"`, `"character"`, `"data.frame"`, `"closure"`, etc.).
    pub type_tag: String,
    /// Logical element count (`length(x)`).
    pub length: u64,
    /// Optional multi-dimensional extents (`[nrow, ncol]` for matrices, arrays, and `data.frame`s).
    pub dims: Option<Vec<u64>>,
    /// Copy-On-Modify (`COW`) reference-count summary (`"unique (rc=1)"`, `"shared (rc=2)"`, `"compact_seq (O(1))"`).
    pub cow_summary: String,
    /// Compact single-line value preview formatted via [`format_rval_for_print`].
    pub preview: String,
}

/// Stepping rule evaluated at each statement boundary by [`NonBlockingStepProbe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepYieldRule {
    /// Run until completion or until an active 1-based line breakpoint is hit.
    Continue,
    /// Pause at the very next statement boundary, entering R closures and S3/S4 methods.
    StepInto,
    /// Pause at the next statement where `call_depth <= max_call_depth` (or any active breakpoint).
    StepOver {
        /// Maximum call-stack depth eligible for a step-over pause.
        max_call_depth: usize,
    },
    /// Pause upon exiting `origin_call_depth` or `target_loop_depth` (or any active breakpoint).
    StepOut {
        /// Call-stack depth where `StepOut` was initiated.
        origin_call_depth: usize,
        /// Target enclosing loop depth when `StepOut` was initiated inside a loop.
        target_loop_depth: Option<usize>,
    },
    /// Deterministic replay target stopping at `step_ordinal >= target_ordinal`.
    ReplayToOrdinal {
        /// Target 0-based statement ordinal.
        target_ordinal: u64,
    },
}

/// Reason why a [`NonBlockingStepProbe`] yielded control back to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepYieldReason {
    /// Paused cleanly at a matching step boundary or 1-based line breakpoint.
    Paused,
    /// Stopped cleanly because the step fuel budget (`remaining_fuel`) reached `0`.
    FuelExhausted,
}

/// Live VM state snapshot captured at the exact statement boundary where [`NonBlockingStepProbe`] yielded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PausedVmCapture {
    /// Yield reason (`Paused` vs `FuelExhausted`).
    pub reason: StepYieldReason,
    /// Zero-based monotonic statement ordinal of the paused statement.
    pub step_ordinal: u64,
    /// One-based source line extracted from `srcref` (when available).
    pub source_line: Option<u32>,
    /// Source filename extracted from `srcref` (when available).
    pub source_file: Option<String>,
    /// Active closure call-stack depth (`call_stack.len()`).
    pub call_depth: usize,
    /// Active `for`/`while`/`repeat` loop nesting depth.
    pub loop_depth: usize,
    /// Local variable bindings of the innermost active closure/method frame (empty at top-level).
    pub frame_bindings: Vec<DebugBindingSummary>,
    /// User variable bindings in `.GlobalEnv`.
    pub global_bindings: Vec<DebugBindingSummary>,
    /// Active [`TracebackFrame`] call stack (outermost first, innermost last).
    pub call_stack: Vec<TracebackFrame>,
}

/// Non-blocking, fuel-bounded step debugger probe installed on [`crate::debugger::DebuggerState`].
#[derive(Debug, Clone)]
pub struct NonBlockingStepProbe {
    /// Active 1-based source line breakpoints.
    pub breakpoints: BTreeSet<u32>,
    /// Active step rule (`Continue`, `StepInto`, `StepOver`, `StepOut`, or `ReplayToOrdinal`).
    pub rule: StepYieldRule,
    /// Minimum 0-based statement ordinal eligible to trigger a pause (`0` on `Start`, `cur + 1` when advancing).
    pub min_trigger_ordinal: u64,
    /// Monotonic 0-based statement ordinal counter incremented at each statement boundary.
    pub next_ordinal: u64,
    /// Remaining execution fuel ticks before [`StepYieldReason::FuelExhausted`] halts runaway loops.
    pub remaining_fuel: u64,
    /// Captured live state populated immediately prior to unwinding via [`EvalFlow::AbortToTopLevel`].
    pub captured: Option<PausedVmCapture>,
}

impl NonBlockingStepProbe {
    /// Constructs a new [`NonBlockingStepProbe`].
    ///
    /// # Arguments
    /// * `breakpoints` - Active 1-based line breakpoints.
    /// * `rule` - [`StepYieldRule`] predicate.
    /// * `min_trigger_ordinal` - Minimum ordinal eligible to pause.
    /// * `start_ordinal` - Initial `next_ordinal` counter matching the restored checkpoint.
    /// * `fuel` - Maximum statement/loop ticks permitted during this step command (`>= 1`).
    ///
    /// # Returns
    /// Configured [`NonBlockingStepProbe`].
    #[must_use]
    pub const fn new(
        breakpoints: BTreeSet<u32>,
        rule: StepYieldRule,
        min_trigger_ordinal: u64,
        start_ordinal: u64,
        fuel: u64,
    ) -> Self {
        Self {
            breakpoints,
            rule,
            min_trigger_ordinal,
            next_ordinal: start_ordinal,
            remaining_fuel: if fuel == 0 { 1 } else { fuel },
            captured: None,
        }
    }

    /// Evaluates whether statement `ord` at `(line_opt, call_depth, loop_depth)` satisfies `self.rule`.
    ///
    /// # Arguments
    /// * `ord` - Current 0-based statement ordinal.
    /// * `line_opt` - Resolved 1-based source line of the statement.
    /// * `call_depth` - Active `call_stack.len()`.
    /// * `loop_depth` - Active `debugger.loop_depth`.
    ///
    /// # Returns
    /// `true` when execution should pause before running this statement.
    #[must_use]
    pub fn should_pause(
        &self,
        ord: u64,
        line_opt: Option<u32>,
        call_depth: usize,
        loop_depth: usize,
    ) -> bool {
        if ord < self.min_trigger_ordinal {
            return false;
        }
        let bp_hit = line_opt.is_some_and(|ln| self.breakpoints.contains(&ln));
        match self.rule {
            StepYieldRule::ReplayToOrdinal { target_ordinal } => ord >= target_ordinal,
            StepYieldRule::StepInto => true,
            StepYieldRule::Continue => bp_hit,
            StepYieldRule::StepOver { max_call_depth } => call_depth <= max_call_depth || bp_hit,
            StepYieldRule::StepOut {
                origin_call_depth,
                target_loop_depth,
            } => {
                let exited = target_loop_depth.map_or(call_depth < origin_call_depth, |tgt_loop| {
                    call_depth < origin_call_depth
                        || (call_depth == origin_call_depth && loop_depth <= tgt_loop)
                });
                exited || bp_hit
            }
        }
    }
}

/// Compact periodic top-level VM snapshot excluding immutable `emptyenv()` and `baseenv()` frames.
#[derive(Debug, Clone)]
pub struct VmPeriodicCheckpoint {
    /// Cloned environments starting at index `2` (`.GlobalEnv` and allocated child/srcfile frames).
    envs_from_global: Vec<EnvSlot>,
    /// Environment free-list snapshot.
    free_env_ids: Vec<u32>,
    /// Environment liveness bitmap snapshot.
    live_env_bitmap: Vec<bool>,
    /// Environment generation counters snapshot.
    env_generations: Vec<u32>,
    /// Lazy promise arena snapshot.
    promises: Vec<PromiseEntry>,
    /// Promise free-list snapshot.
    free_promise_ids: Vec<u32>,
    /// Promise liveness bitmap snapshot.
    live_promise_bitmap: Vec<bool>,
    /// Promise generation counters snapshot.
    promise_generations: Vec<u32>,
    /// Monotonic closure/handler ID counter.
    next_id: u32,
    /// Dynamic S3 `registerS3method` table.
    s3_registry: BTreeMap<(String, String), RVal>,
    /// Registered S4 classes.
    s4_classes: BTreeMap<String, S4ClassDef>,
    /// Registered S4 generics and method tables.
    s4_generics: BTreeMap<String, S4GenericDef>,
    /// Registered S4 `setAs` coercions.
    s4_coercions: BTreeMap<(String, String), S4CoerceDef>,
    /// Registered `ReferenceClasses`.
    ref_classes: BTreeMap<String, RefClassDef>,
    /// Cumulative Copy-On-Modify clone counter.
    cow_copies: u64,
    /// Guarded base primitive epoch.
    base_guard_epoch: BaseGuardEpoch,
    /// S3 dispatch cache invalidation epoch.
    s3_dispatch_epoch: S3DispatchEpoch,
    /// S4 dispatch cache invalidation epoch.
    s4_dispatch_epoch: S4DispatchEpoch,
    /// Session `options()` table.
    options: BTreeMap<String, RVal>,
    /// Deterministic PRNG state (`SessionRng`).
    rng: rook_rt::SessionRng,
    /// Accumulated UTF-8 `stdout` up to this checkpoint.
    stdout: String,
}

/// Returns `true` when `expr` is a `{ ... }` call containing at least one inner statement.
///
/// # Arguments
/// * `expr` - Lowered homoiconic [`RVal`] expression.
///
/// # Returns
/// `true` iff `expr` is `{ s1; ... }` with `!args.is_empty()`.
#[must_use]
pub fn is_nonempty_brace_block(expr: &RVal) -> bool {
    if let RVal::Call(lc) = expr
        && let RVal::Symbol(head) = &lc.head
    {
        head == "{" && !lc.args.is_empty()
    } else {
        false
    }
}

/// Summarizes the Copy-On-Modify (`COW`) `Rc` reference count of `val`.
///
/// # Arguments
/// * `val` - Evaluated [`RVal`].
///
/// # Returns
/// Human-readable COW ownership and refcount tag.
#[must_use]
pub fn summarize_rval_cow(val: &RVal) -> String {
    let fmt_rc = |n: usize| {
        if n <= 1 {
            "unique (rc=1)".to_owned()
        } else {
            format!("shared (rc={n})")
        }
    };
    match val {
        RVal::Atomic(rc) => fmt_rc(Rc::strong_count(rc)),
        RVal::List(rc) => fmt_rc(Rc::strong_count(rc)),
        RVal::CompactSeq(..) => "compact_seq (O(1))".to_owned(),
        RVal::AltRep(rc) => format!("altrep (rc={})", Rc::strong_count(rc)),
        RVal::Closure(rc) => format!("closure (rc={})", Rc::strong_count(rc)),
        RVal::Call(rc) => format!("call (rc={})", Rc::strong_count(rc)),
        RVal::S4(rc) => format!("s4 (rc={})", Rc::strong_count(rc)),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => "immediate".to_owned(),
    }
}

/// Collapses multi-line `format_rval_for_print` output into a compact single-line preview.
///
/// # Arguments
/// * `raw` - Raw `print()` output from [`format_rval_for_print`].
///
/// # Returns
/// Trimmed preview capped at [`MAX_BINDING_PREVIEW_CHARS`] scalar characters.
#[must_use]
pub fn compact_print_preview(raw: &str) -> String {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(MAX_BINDING_PREVIEW_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

impl Vm {
    /// Captures a lightweight [`VmPeriodicCheckpoint`] at a top-level statement boundary.
    ///
    /// # Returns
    /// Snapshot of mutable session state starting from `.GlobalEnv` (`envs[2..]`).
    #[must_use]
    pub fn capture_periodic_checkpoint(&self) -> VmPeriodicCheckpoint {
        let start_idx = usize::try_from(Self::GLOBAL_ENV).unwrap_or(2);
        let envs_from_global = self.envs.get(start_idx..).unwrap_or(&[]).to_vec();
        VmPeriodicCheckpoint {
            envs_from_global,
            free_env_ids: self.free_env_ids.clone(),
            live_env_bitmap: self.live_env_bitmap.clone(),
            env_generations: self.env_generations.clone(),
            promises: self.promises.clone(),
            free_promise_ids: self.free_promise_ids.clone(),
            live_promise_bitmap: self.live_promise_bitmap.clone(),
            promise_generations: self.promise_generations.clone(),
            next_id: self.next_id,
            s3_registry: self.s3_registry.clone(),
            s4_classes: self.s4_classes.clone(),
            s4_generics: self.s4_generics.clone(),
            s4_coercions: self.s4_coercions.clone(),
            ref_classes: self.ref_classes.clone(),
            cow_copies: self.cow_copies,
            base_guard_epoch: self.base_guard_epoch,
            s3_dispatch_epoch: self.s3_dispatch_epoch,
            s4_dispatch_epoch: self.s4_dispatch_epoch,
            options: self.options.clone(),
            rng: self.rng.clone(),
            stdout: self.stdout.clone(),
        }
    }

    /// Restores mutable VM state from a previously captured [`VmPeriodicCheckpoint`].
    ///
    /// # Arguments
    /// * `cp` - Periodic top-level checkpoint to restore.
    pub fn restore_periodic_checkpoint(&mut self, cp: &VmPeriodicCheckpoint) {
        let start_idx = usize::try_from(Self::GLOBAL_ENV).unwrap_or(2);
        self.envs.truncate(start_idx);
        self.envs.extend_from_slice(&cp.envs_from_global);
        self.free_env_ids.clone_from(&cp.free_env_ids);
        self.live_env_bitmap.clone_from(&cp.live_env_bitmap);
        self.env_generations.clone_from(&cp.env_generations);
        self.promises.clone_from(&cp.promises);
        self.free_promise_ids.clone_from(&cp.free_promise_ids);
        self.live_promise_bitmap.clone_from(&cp.live_promise_bitmap);
        self.promise_generations.clone_from(&cp.promise_generations);
        self.next_id = cp.next_id;
        self.s3_registry.clone_from(&cp.s3_registry);
        self.s4_classes.clone_from(&cp.s4_classes);
        self.s4_generics.clone_from(&cp.s4_generics);
        self.s4_coercions.clone_from(&cp.s4_coercions);
        self.ref_classes.clone_from(&cp.ref_classes);
        self.cow_copies = cp.cow_copies;
        self.base_guard_epoch = cp.base_guard_epoch;
        self.s3_dispatch_epoch = cp.s3_dispatch_epoch;
        self.s4_dispatch_epoch = cp.s4_dispatch_epoch;
        self.options.clone_from(&cp.options);
        self.rng.clone_from(&cp.rng);
        self.stdout.clone_from(&cp.stdout);

        self.call_stack.clear();
        self.handler_stack.clear();
        self.restart_stack.clear();
        self.pending_s4_ctx = None;
        self.builtin_s3_generic_stack.clear();
        self.s3_cache = S3MethodCache::default();
        self.debugger.loop_depth = 0;
        self.debugger.active_browsers.clear();
        self.debugger.suspended_hooks = false;
        self.debugger.error_snapshot_captured = false;
    }

    /// Formats a single evaluated [`RVal`] into a [`DebugBindingSummary`].
    ///
    /// # Arguments
    /// * `name` - Variable name.
    /// * `val` - Evaluated [`RVal`].
    ///
    /// # Returns
    /// Populated [`DebugBindingSummary`].
    #[must_use]
    pub fn summarize_rval_binding(&self, name: String, val: &RVal) -> DebugBindingSummary {
        let type_tag = if is_data_frame(val) {
            "data.frame".to_owned()
        } else if self.class_of(val).iter().any(|c| c == "factor") {
            "factor".to_owned()
        } else if let RVal::S4(sb) = val {
            format!("S4({})", sb.class_name)
        } else {
            val.typeof_str().to_owned()
        };

        let (length, dims) = if let Some((rows, cols)) = data_frame_dims(val) {
            let num_rows = u64::try_from(rows).unwrap_or(0);
            let num_cols = u64::try_from(cols).unwrap_or(0);
            (num_cols, Some(vec![num_rows, num_cols]))
        } else if let Some(d_slice) = val.attrs().and_then(|a| a.dim.as_ref()) {
            let d_u64 = d_slice
                .iter()
                .map(|&d| u64::try_from(d).unwrap_or(0))
                .collect();
            (val.r_len_u64(), Some(d_u64))
        } else {
            (val.r_len_u64(), None)
        };

        let cow_summary = summarize_rval_cow(val);
        let preview = match val {
            RVal::Closure(_) => compact_print_preview(&deparse_val(val)),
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
            | RVal::WeakRef(_) => compact_print_preview(&format_rval_for_print(val)),
        };

        DebugBindingSummary {
            name,
            type_tag,
            length,
            dims,
            cow_summary,
            preview,
        }
    }

    /// Formats all user-visible bindings in `env_id` without forcing unevaluated lazy promises.
    ///
    /// # Arguments
    /// * `env_id` - Target environment index (`Vm::GLOBAL_ENV` or active closure frame).
    ///
    /// # Returns
    /// Deterministically sorted vector of [`DebugBindingSummary`] items.
    #[must_use]
    pub fn summarize_env_bindings(&self, env_id: u32) -> Vec<DebugBindingSummary> {
        let idx = usize::try_from(env_id).unwrap_or(usize::MAX);
        let Some(slot) = self.envs.get(idx) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(slot.bindings.len());
        for (name, vslot) in &slot.bindings {
            if env_id == Self::GLOBAL_ENV
                && matches!(name.as_str(), ".Random.seed" | ".Traceback" | ".Last.value")
            {
                continue;
            }
            let summary = match vslot {
                VarSlot::Eager(val) => self.summarize_rval_binding(name.clone(), val),
                VarSlot::Promise { pid, .. } => {
                    let p_idx = usize::try_from(*pid).unwrap_or(usize::MAX);
                    match self.promises.get(p_idx) {
                        Some(PromiseEntry {
                            state: PromiseStatus::Evaluated(val),
                            ..
                        }) => self.summarize_rval_binding(name.clone(), val),
                        Some(entry) => DebugBindingSummary {
                            name: name.clone(),
                            type_tag: "promise".to_owned(),
                            length: 1,
                            dims: None,
                            cow_summary: "lazy promise".to_owned(),
                            preview: compact_print_preview(&format!(
                                "<promise: {}>",
                                deparse_val(&entry.expr)
                            )),
                        },
                        None => DebugBindingSummary {
                            name: name.clone(),
                            type_tag: "promise".to_owned(),
                            length: 0,
                            dims: None,
                            cow_summary: "invalid promise".to_owned(),
                            preview: "<promise>".to_owned(),
                        },
                    }
                }
                VarSlot::Missing => DebugBindingSummary {
                    name: name.clone(),
                    type_tag: "missing".to_owned(),
                    length: 0,
                    dims: None,
                    cow_summary: "immediate".to_owned(),
                    preview: "<missing>".to_owned(),
                },
                VarSlot::Dots(items) => DebugBindingSummary {
                    name: name.clone(),
                    type_tag: "dots".to_owned(),
                    length: u64::try_from(items.len()).unwrap_or(0),
                    dims: None,
                    cow_summary: "variadic ...".to_owned(),
                    preview: format!("<... ({} args)>", items.len()),
                },
                VarSlot::ActiveBinding { .. } => DebugBindingSummary {
                    name: name.clone(),
                    type_tag: "active_binding".to_owned(),
                    length: 1,
                    dims: None,
                    cow_summary: "active hook".to_owned(),
                    preview: "<active binding>".to_owned(),
                },
            };
            out.push(summary);
        }
        out
    }

    /// Captures a [`PausedVmCapture`] from the current live VM state and `srcref_opt`.
    ///
    /// # Arguments
    /// * `reason` - [`StepYieldReason`] (`Paused` vs `FuelExhausted`).
    /// * `step_ordinal` - Current 0-based statement ordinal.
    /// * `srcref_opt` - Optional `"srcref"` attached to the paused statement.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Populated [`PausedVmCapture`].
    pub fn build_paused_vm_capture(
        &mut self,
        reason: StepYieldReason,
        step_ordinal: u64,
        srcref_opt: Option<&RVal>,
        env_id: u32,
    ) -> PausedVmCapture {
        let resolved_sr = extract_srcref_file_and_line(&self.envs, srcref_opt).or_else(|| {
            let top_sr = self.call_stack.last().and_then(|f| f.srcref.as_ref());
            extract_srcref_file_and_line(&self.envs, top_sr)
        });
        let (source_file, source_line) = match resolved_sr {
            Some((f, ln)) => (Some(f), u32::try_from(ln.max(1)).ok()),
            None => (None, None),
        };

        let frame_bindings = if env_id == Self::GLOBAL_ENV {
            Vec::new()
        } else {
            self.summarize_env_bindings(env_id)
        };
        let global_bindings = self.summarize_env_bindings(Self::GLOBAL_ENV);

        let frames_clone = self.call_stack.clone();
        let mut call_stack = Vec::with_capacity(frames_clone.len());
        for frame in &frames_clone {
            call_stack.push(self.snapshot_call_frame(frame));
        }

        PausedVmCapture {
            reason,
            step_ordinal,
            source_line,
            source_file,
            call_depth: self.call_stack.len(),
            loop_depth: self.debugger.loop_depth,
            frame_bindings,
            global_bindings,
            call_stack,
        }
    }

    /// Evaluates the installed [`NonBlockingStepProbe`] at a statement boundary, capturing live state
    /// and returning `Err(EvalFlow::AbortToTopLevel)` when a pause rule triggers or fuel expires.
    ///
    /// # Arguments
    /// * `srcref_opt` - Optional `"srcref"` of the upcoming statement.
    /// * `env_id` - Active frame environment id.
    ///
    /// # Returns
    /// `Ok(())` when execution should proceed into the statement.
    ///
    /// # Errors
    /// Returns [`EvalFlow::AbortToTopLevel`] when the step probe yields.
    pub fn on_step_probe_boundary(
        &mut self,
        srcref_opt: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<()> {
        if self.debugger.suspended_hooks || self.debugger.step_probe.is_none() {
            return Ok(());
        }
        let line_opt = extract_srcref_file_and_line(&self.envs, srcref_opt)
            .and_then(|(_, ln)| u32::try_from(ln.max(1)).ok());
        let call_depth = self.call_stack.len();
        let loop_depth = self.debugger.loop_depth;

        let decision = self.debugger.step_probe.as_mut().and_then(|probe| {
            let ord = probe.next_ordinal;
            probe.next_ordinal = ord.saturating_add(1);
            if probe.should_pause(ord, line_opt, call_depth, loop_depth) {
                return Some((StepYieldReason::Paused, ord));
            }
            probe.remaining_fuel = probe.remaining_fuel.saturating_sub(1);
            if probe.remaining_fuel == 0 {
                return Some((StepYieldReason::FuelExhausted, ord));
            }
            None
        });

        if let Some((reason, ord)) = decision {
            let cap = self.build_paused_vm_capture(reason, ord, srcref_opt, env_id);
            let _ = self.debugger.step_probe.as_mut().map(|probe| {
                probe.captured = Some(cap);
            });
            return Err(EvalFlow::AbortToTopLevel);
        }
        Ok(())
    }

    /// Evaluates [`NonBlockingStepProbe`] at a `while`, `repeat`, or `for` loop body iteration.
    ///
    /// Braceless single-statement loop bodies trigger a full statement boundary; `{ ... }` loop
    /// bodies delegate statement boundaries to [`Self::on_block_statement_step`] while still
    /// consuming 1 fuel tick so empty `while (TRUE) {}` loops remain strictly fuel-bounded.
    ///
    /// # Arguments
    /// * `body_expr` - Loop body [`RVal`].
    /// * `env_id` - Active loop environment id.
    ///
    /// # Returns
    /// `Ok(())` when the iteration may proceed.
    ///
    /// # Errors
    /// Returns [`EvalFlow::AbortToTopLevel`] when the step probe pauses or exhausts fuel.
    pub fn on_loop_body_step_probe(&mut self, body_expr: &RVal, env_id: u32) -> FlowResult<()> {
        if self.debugger.suspended_hooks || self.debugger.step_probe.is_none() {
            return Ok(());
        }
        let body_sr = body_expr.attrs().and_then(|a| a.custom.get("srcref"));
        if !is_nonempty_brace_block(body_expr) {
            return self.on_step_probe_boundary(body_sr, env_id);
        }
        let exhausted_ord = self.debugger.step_probe.as_mut().and_then(|probe| {
            probe.remaining_fuel = probe.remaining_fuel.saturating_sub(1);
            (probe.remaining_fuel == 0).then_some(probe.next_ordinal)
        });
        if let Some(ord) = exhausted_ord {
            let cap =
                self.build_paused_vm_capture(StepYieldReason::FuelExhausted, ord, body_sr, env_id);
            let _ = self.debugger.step_probe.as_mut().map(|probe| {
                probe.captured = Some(cap);
            });
            return Err(EvalFlow::AbortToTopLevel);
        }
        Ok(())
    }
}
