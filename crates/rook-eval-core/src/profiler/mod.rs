// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic & sampling CPU, memory, and Copy-On-Modify (`COW`) profiler (`rook-eval-core`).
//!
//! Implements R 4.6 profiling and allocation-tracing primitives:
//! - `utils::Rprof(filename, append, interval, memory.profiling, gc.profiling, line.profiling)`
//! - `utils::summaryRprof(filename, chunksize, memory, lines)`
//! - `utils::Rprofmem(filename, append, threshold)`
//! - `base::tracemem(x)`, `base::untracemem(x)`, and `base::retracemem(x, previous)`

/// `summaryRprof`, `Rprofmem`, `tracemem`, `untracemem`, and `retracemem` builtin handlers.
///
pub mod summary;

use crate::coerce::{to_chr_vec, to_dbl_vec};
use crate::ports::{EvalPkgPort, default_domain_ports};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, RVal};
use crate::vm::{CallFrame, EnvSlot, VarSlot, Vm};
use core::fmt::Write as _;
use rook_core::RDouble;
use rook_error::RookError;
use std::collections::{BTreeMap, BTreeSet};

/// Optional telemetry modes enabled on an active [`CpuProfileSession`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuProfileFlags {
    /// Include `:small:big:nodes:cow_dups:` prefix on every sample line.
    pub memory_profiling: bool,
    /// Include `"<GC>"` frame token whenever `Vm::gc_collections` advances between samples.
    pub gc_profiling: bool,
    /// Include `#File k: path` directives and `"k#line"` location tokens from `CallFrame::srcref`.
    pub line_profiling: bool,
}

/// Active `Rprof` CPU/line/memory/GC profiling session.
#[derive(Debug, Clone)]
pub struct CpuProfileSession {
    /// Target `VfsPort` output filename (e.g. `"Rprof.out"`).
    pub filename: String,
    /// Whether to append to an existing `filename` on flush.
    pub append: bool,
    /// Sampling interval in seconds (`> 0.0`, default `0.02`).
    pub interval_secs: f64,
    /// Enabled memory, GC, and source-line profiling options.
    pub flags: CpuProfileFlags,
    /// `ClockSnapshot::elapsed_secs` observed at the previous sample (`-1.0` before first sample).
    pub last_sample_elapsed: f64,
    /// `Vm::cow_copies` count at the previous sample.
    pub prev_cow_copies: u64,
    /// `Vm::gc_collections` count at the previous sample.
    pub prev_gc_collections: u64,
    /// Map from `"srcfile"` filename to 1-based `#File k:` index.
    pub file_numbers: BTreeMap<String, usize>,
    /// Accumulated `Rprof.out` header + sample lines.
    pub raw_log: String,
    /// Accumulated flamegraph folded stack counts (`"outer;inner" -> samples`).
    pub folded_counts: BTreeMap<String, u64>,
}

/// Active `Rprofmem` allocation and COW copy logging session.
#[derive(Debug, Clone)]
pub struct MemProfileSession {
    /// Target `VfsPort` output filename (e.g. `"Rprofmem.out"`).
    pub filename: String,
    /// Minimum allocation byte threshold required to emit a record.
    pub threshold_bytes: u64,
    /// Heap addresses already logged during this `Rprofmem` session so repeated borrows do not double-count.
    pub seen_addrs: BTreeSet<usize>,
}

/// Per-VM CPU profiler (`Rprof`), allocation profiler (`Rprofmem`), and `tracemem` registry.
#[derive(Debug, Default)]
pub struct ProfilerState {
    /// Optional active `Rprof` session.
    pub cpu: Option<CpuProfileSession>,
    /// Optional active `Rprofmem` session.
    pub mem: Option<MemProfileSession>,
    /// Set of heap `Rc` pointer addresses currently watched by `tracemem()`.
    pub traced_addrs: BTreeSet<usize>,
}

impl ProfilerState {
    /// Returns `true` when `Rprof` CPU stack sampling is currently running.
    ///
    /// # Returns
    /// `true` iff `self.cpu.is_some()`.
    #[must_use]
    pub const fn is_cpu_active(&self) -> bool {
        self.cpu.is_some()
    }

    /// Returns `true` when `Rprofmem` allocation logging is currently running.
    ///
    /// # Returns
    /// `true` iff `self.mem.is_some()`.
    #[must_use]
    pub const fn is_mem_active(&self) -> bool {
        self.mem.is_some()
    }
}

/// Returns `true` when `name` is handled by [`Vm::eval_profiler_builtin`].
///
/// # Arguments
/// * `name` - Builtin function name.
///
/// # Returns
/// `true` if `name` is `Rprof`, `summaryRprof`, `Rprofmem`, `tracemem`, `untracemem`, or `retracemem`.
#[must_use]
pub fn is_profiler_builtin(name: &str) -> bool {
    matches!(
        name,
        "Rprof" | "summaryRprof" | "Rprofmem" | "tracemem" | "untracemem" | "retracemem"
    )
}

/// Extracts `(filename, start_line)` from an optional `"srcref"` [`RVal`] against `envs`.
///
/// # Arguments
/// * `envs` - VM lexical environment arena slice.
/// * `sr_opt` - Optional `"srcref"` attribute value.
///
/// # Returns
/// `Some((filename, line_no))` when `sr_opt` is a valid `"srcref"` with a non-empty filename.
#[must_use]
pub fn extract_srcref_file_and_line(
    envs: &[EnvSlot],
    sr_opt: Option<&RVal>,
) -> Option<(String, i32)> {
    let Some(RVal::Atomic(vb)) = sr_opt else {
        return None;
    };
    let AtomicStorage::Integer(ref ints) = vb.storage else {
        return None;
    };
    let line_no = ints.first().and_then(|i| i.to_finite_i32())?;
    let Some(RVal::Env(sf_eid)) = vb.attrs.custom.get("srcfile") else {
        return None;
    };
    let slot = usize::try_from(*sf_eid)
        .ok()
        .and_then(|idx| envs.get(idx))?;
    let Some(VarSlot::Eager(RVal::Atomic(fn_vb))) = slot.bindings.get("filename") else {
        return None;
    };
    let AtomicStorage::Character(ref chrs) = fn_vb.storage else {
        return None;
    };
    let fname = chrs.first().cloned().flatten().filter(|s| !s.is_empty())?;
    Some((fname, line_no))
}

/// Extracts a function label from `call_expr` using `pkg.extract_nse_topic_str(...)` for `::` / `:::`.
///
/// # Arguments
/// * `call_expr` - Call expression stored on a [`CallFrame`].
/// * `pkg` - Active [`EvalPkgPort`] adapter.
///
/// # Returns
/// Function identifier suitable for `Rprof.out` and `tracemem` stack output.
#[must_use]
pub(super) fn call_expr_head_label_with_pkg(call_expr: &RVal, pkg: &dyn EvalPkgPort) -> String {
    if let RVal::Call(lc) = call_expr {
        if let RVal::Symbol(ref s) = lc.head {
            return s.clone();
        }
        if let RVal::Call(ref ns_lc) = lc.head
            && matches!(ns_lc.head, RVal::Symbol(ref op) if matches!(op.as_str(), "::" | ":::"))
        {
            let member = ns_lc.args.get(1).map(|(_, v)| v);
            let extracted = pkg.extract_nse_topic_str(member);
            if !extracted.is_empty() {
                return extracted;
            }
        }
    }
    "<Anonymous>".to_owned()
}

/// Extracts a human-readable function label from a call expression [`RVal`].
///
/// # Arguments
/// * `call_expr` - Call expression stored on a [`CallFrame`].
///
/// # Returns
/// Function identifier (`"fn"`, `"member"`, or `"<Anonymous>"`).
#[must_use]
pub fn call_expr_head_label(call_expr: &RVal) -> String {
    call_expr_head_label_with_pkg(call_expr, default_domain_ports().pkg)
}

impl Vm {
    /// Extracts the function label for a [`CallFrame`] via `self.domain_ports.pkg`.
    ///
    /// # Arguments
    /// * `frame` - Active [`CallFrame`].
    ///
    /// # Returns
    /// Clean function identifier suitable for `Rprof.out` and `tracemem` stack lines.
    #[must_use]
    fn frame_function_label(&self, frame: &CallFrame) -> String {
        call_expr_head_label_with_pkg(&frame.call_expr, self.domain_ports.pkg)
    }

    /// Formats a slice of call frames from innermost to outermost as space-separated quoted tokens.
    ///
    /// # Arguments
    /// * `frames` - Active [`CallFrame`] slice.
    ///
    /// # Returns
    /// Quoted stack string (e.g. `"\"inner\" \"outer\" "`).
    #[must_use]
    pub fn format_frames_quoted_inner_first(frames: &[CallFrame]) -> String {
        let mut out = String::new();
        for frame in frames.iter().rev() {
            let label = call_expr_head_label(&frame.call_expr);
            out.push('"');
            out.push_str(&label);
            out.push_str("\" ");
        }
        out
    }

    /// Samples the active call stack into [`ProfilerState::cpu`] when `Rprof` is active.
    pub fn maybe_record_profiler_tick(&mut self) {
        if self.call_stack.is_empty() {
            return;
        }
        let elapsed = self.clock.now().elapsed_secs;
        let pkg = self.domain_ports.pkg;
        let Some(ref mut sess) = self.profiler.cpu else {
            return;
        };
        let should_sample = sess.last_sample_elapsed < 0.0
            || sess.interval_secs <= 0.1
            || (elapsed - sess.last_sample_elapsed) >= sess.interval_secs;
        if !should_sample {
            return;
        }

        let mut extracted: Vec<(String, Option<(String, i32)>)> =
            Vec::with_capacity(self.call_stack.len());
        for frame in &self.call_stack {
            let fn_name = call_expr_head_label_with_pkg(&frame.call_expr, pkg);
            let file_line = if sess.flags.line_profiling {
                extract_srcref_file_and_line(&self.envs, frame.srcref.as_ref())
            } else {
                None
            };
            extracted.push((fn_name, file_line));
        }

        sess.last_sample_elapsed = elapsed;
        let cow_delta = self.cow_copies.saturating_sub(sess.prev_cow_copies);
        sess.prev_cow_copies = self.cow_copies;
        let gc_triggered = self.gc_collections > sess.prev_gc_collections;
        sess.prev_gc_collections = self.gc_collections;

        append_cpu_profile_sample(sess, &extracted, cow_delta, gc_triggered);
    }

    /// Notifies `tracemem` and `Rprofmem` whenever a Copy-On-Modify (`COW`) clone replaces `old_addr`.
    ///
    /// # Arguments
    /// * `old_addr` - Previous heap `Rc` pointer address before COW cloning.
    /// * `new_val` - Newly cloned [`RVal`].
    /// * `span_expr` - Mutating assignment target or call expression (for `srcref` span extraction).
    pub fn on_cow_copy_observed(
        &mut self,
        old_addr: Option<usize>,
        new_val: &RVal,
        span_expr: &RVal,
    ) {
        let new_addr = new_val.tracemem_addr();
        let span_sr = span_expr
            .attrs()
            .and_then(|a| a.custom.get("srcref").cloned())
            .or_else(|| self.call_stack.last().and_then(|f| f.srcref.clone()));
        let span_loc = self.format_srcref_file_line(span_sr.as_ref());

        if old_addr.is_some_and(|old_a| self.profiler.traced_addrs.contains(&old_a)) {
            let old_a = old_addr.unwrap_or(0);
            let new_a = new_addr.unwrap_or(0);
            self.profiler.traced_addrs.insert(new_a);
            let mut stack_names: Vec<String> = self
                .call_stack
                .iter()
                .rev()
                .map(|f| self.frame_function_label(f))
                .collect();
            if let Some(ref loc) = span_loc {
                stack_names.push(format!("at {loc}"));
            }
            let suffix = stack_names.join(" ");
            if suffix.is_empty() {
                self.emit_stdout_str(&format!("tracemem[0x{old_a:x} -> 0x{new_a:x}]: \n"));
            } else {
                self.emit_stdout_str(&format!(
                    "tracemem[0x{old_a:x} -> 0x{new_a:x}]: {suffix} \n"
                ));
            }
        }
        self.record_rprofmem_event(new_val, span_loc.as_deref());
    }

    /// Records a heap allocation into `Rprofmem` if `self.profiler.mem` is active and meets `threshold_bytes`.
    ///
    /// # Arguments
    /// * `val` - Newly returned or cloned [`RVal`].
    /// * `span_loc` - Optional `"file#line"` location string.
    pub fn record_rprofmem_event(&mut self, val: &RVal, span_loc: Option<&str>) {
        let pkg = self.domain_ports.pkg;
        let Some(ref mut mem_sess) = self.profiler.mem else {
            return;
        };
        let Some(addr) = val.tracemem_addr() else {
            return;
        };
        let bytes = val.estimated_alloc_bytes();
        if bytes < mem_sess.threshold_bytes || !mem_sess.seen_addrs.insert(addr) {
            return;
        }
        let fname = mem_sess.filename.clone();
        let mut stack_str = String::new();
        for frame in self.call_stack.iter().rev() {
            let label = call_expr_head_label_with_pkg(&frame.call_expr, pkg);
            stack_str.push('"');
            stack_str.push_str(&label);
            stack_str.push_str("\" ");
        }
        let line = span_loc.map_or_else(
            || format!("{bytes} :{stack_str}\n"),
            |loc| format!("{bytes} :{stack_str}\"{loc}\" \n"),
        );
        let _ = self.io_host.vfs.write_file(&fname, line.as_bytes(), true);
    }

    /// Evaluates Phase 13.3 profiler builtins (`Rprof`, `summaryRprof`, `Rprofmem`, `tracemem`, `untracemem`, `retracemem`).
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Builtin [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`RookError::ProfilerAlreadyActive`] (`E1602`), `VfsPort` I/O, or argument errors.
    pub fn eval_profiler_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        match name {
            "Rprof" => self.eval_rprof_builtin(args),
            "summaryRprof" => self.eval_summary_rprof_builtin(args),
            "Rprofmem" => self.eval_rprofmem_builtin(args),
            "tracemem" => self.eval_tracemem_builtin(args),
            "untracemem" => self.eval_untracemem_builtin(args),
            _ => self.eval_retracemem_builtin(args),
        }
    }

    /// Flushes a finished [`CpuProfileSession`] (`Rprof.out` and `Rprof.out.folded`) to `self.io_host.vfs`.
    ///
    /// # Arguments
    /// * `finished` - Completed [`CpuProfileSession`] taken from `self.profiler.cpu`.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `VfsPort` file-write errors.
    fn flush_finished_cpu_profile(&mut self, finished: &CpuProfileSession) -> FlowResult {
        let resolved = self.io_host.vfs.resolve_path(&finished.filename);
        let mut folded_out = String::new();
        for (stack_key, count) in &finished.folded_counts {
            let _ = writeln!(folded_out, "{stack_key} {count}");
        }
        let folded_path = format!("{resolved}.folded");
        self.io_host
            .vfs
            .write_file(&resolved, finished.raw_log.as_bytes(), finished.append)
            .and_then(|()| {
                self.io_host
                    .vfs
                    .write_file(&folded_path, folded_out.as_bytes(), false)
            })?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `utils::Rprof(filename, append, interval, memory.profiling, gc.profiling, line.profiling)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Raises [`RookError::ProfilerAlreadyActive`] (`E1602`) if starting while active or if `interval <= 0`.
    fn eval_rprof_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let fname_opt: Option<String> = match Self::arg_by_tag_or_pos(args, "filename", 0) {
            None | Some(RVal::MissingArg) => Some("Rprof.out".to_owned()),
            Some(RVal::Null) => None,
            Some(v) => {
                let s = to_chr_vec(v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                if s.is_empty() { None } else { Some(s) }
            }
        };

        let Some(filename) = fname_opt else {
            if let Some(finished) = self.profiler.cpu.take() {
                return self.flush_finished_cpu_profile(&finished);
            }
            return Ok(EvalOutput::invis(RVal::Null));
        };

        if let Some(ref active) = self.profiler.cpu {
            return Err(RookError::ProfilerAlreadyActive {
                detail: format!(
                    "Rprof is already active on '{}'; call Rprof(NULL) before starting '{}'",
                    active.filename, filename
                ),
            }
            .into());
        }

        let append = self.opt_cond_arg(args, "append", 1, false)?;
        let mut warns = Vec::new();
        let interval_secs = match Self::arg_by_tag_or_pos(args, "interval", 2) {
            None | Some(RVal::MissingArg) => 0.02,
            Some(v) => to_dbl_vec(v, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64),
        };
        if !interval_secs.is_finite() || interval_secs <= 0.0 {
            return Err(RookError::ProfilerAlreadyActive {
                detail: format!("'interval' must be a positive finite number, got {interval_secs}"),
            }
            .into());
        }
        let flags = CpuProfileFlags {
            memory_profiling: self.opt_cond_arg(args, "memory.profiling", 3, false)?,
            gc_profiling: self.opt_cond_arg(args, "gc.profiling", 4, false)?,
            line_profiling: self.opt_cond_arg(args, "line.profiling", 5, false)?,
        };
        let header = format_rprof_header(interval_secs, flags);

        self.profiler.cpu = Some(CpuProfileSession {
            filename,
            append,
            interval_secs,
            flags,
            last_sample_elapsed: -1.0,
            prev_cow_copies: self.cow_copies,
            prev_gc_collections: self.gc_collections,
            file_numbers: BTreeMap::new(),
            raw_log: header,
            folded_counts: BTreeMap::new(),
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Reads an optional scalar boolean argument by `(tag, pos)` with `default` fallback.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `tag` - Parameter name.
    /// * `pos` - 0-based positional index.
    /// * `default` - Default boolean when omitted.
    ///
    /// # Returns
    /// Parsed `bool`.
    ///
    /// # Errors
    /// Propagates non-scalar or `NA` condition errors.
    pub(super) fn opt_cond_arg(
        &self,
        args: &[(Option<String>, RVal)],
        tag: &str,
        pos: usize,
        default: bool,
    ) -> FlowResult<bool> {
        match Self::arg_by_tag_or_pos(args, tag, pos) {
            None | Some(RVal::MissingArg) => Ok(default),
            Some(v) => self.eval_scalar_cond(v),
        }
    }
}

/// Formats the initial `Rprof.out` header line from `interval_secs` and `flags`.
///
/// # Arguments
/// * `interval_secs` - Sampling interval in seconds.
/// * `flags` - Active [`CpuProfileFlags`].
///
/// # Returns
/// Formatted header string ending with `\n`.
fn format_rprof_header(interval_secs: f64, flags: CpuProfileFlags) -> String {
    let micros_f = (interval_secs * 1_000_000.0).round().clamp(1.0, 1.0e12);
    let micros_str = format!("{micros_f:.0}");
    let mut header = String::new();
    if flags.memory_profiling {
        header.push_str("memory profiling: ");
    }
    if flags.gc_profiling {
        header.push_str("GC profiling: ");
    }
    if flags.line_profiling {
        header.push_str("line profiling: ");
    }
    let _ = writeln!(header, "sample.interval={micros_str}");
    header
}

/// Appends one sampled stack trace into `sess.raw_log` and increments `sess.folded_counts`.
///
/// # Arguments
/// * `sess` - Active [`CpuProfileSession`].
/// * `extracted` - Outer-to-inner `(fn_name, optional_(file, line))` stack frames.
/// * `cow_delta` - COW copies elapsed since the previous sample.
/// * `gc_triggered` - Whether at least one GC cycle ran since the previous sample.
fn append_cpu_profile_sample(
    sess: &mut CpuProfileSession,
    extracted: &[(String, Option<(String, i32)>)],
    cow_delta: u64,
    gc_triggered: bool,
) {
    for (_, opt_fl) in extracted {
        if let Some((fname, _)) = opt_fl
            && !sess.file_numbers.contains_key(fname)
        {
            let next_num = sess.file_numbers.len().saturating_add(1);
            sess.file_numbers.insert(fname.clone(), next_num);
            let _ = writeln!(sess.raw_log, "#File {next_num}: {fname}");
        }
    }

    if sess.flags.memory_profiling {
        let approx_bytes = cow_delta.saturating_mul(64).saturating_add(64);
        let _ = write!(sess.raw_log, ":{approx_bytes}:0:1:{cow_delta}:");
    }
    if sess.flags.gc_profiling && gc_triggered {
        sess.raw_log.push_str("\"<GC>\" ");
    }
    for (fn_name, opt_fl) in extracted.iter().rev() {
        if let Some((fname, line_no)) = opt_fl {
            let fnum = sess.file_numbers.get(fname).copied().unwrap_or(1);
            let _ = write!(sess.raw_log, "\"{fnum}#{line_no}\" ");
        }
        sess.raw_log.push('"');
        sess.raw_log.push_str(fn_name);
        sess.raw_log.push_str("\" ");
    }
    sess.raw_log.push('\n');

    let folded_key: String = extracted
        .iter()
        .map(|(nm, _)| nm.as_str())
        .collect::<Vec<_>>()
        .join(";");
    let prev = sess.folded_counts.get(&folded_key).copied().unwrap_or(0);
    sess.folded_counts
        .insert(folded_key, prev.saturating_add(1));
}
