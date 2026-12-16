// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic & sampling CPU, memory, and Copy-On-Modify (`COW`) profiler (`rook-eval::profiler`).
//!
//! Implements R 4.6 profiling and allocation-tracing primitives:
//! - `utils::Rprof(filename, append, interval, memory.profiling, gc.profiling, line.profiling)`:
//!   samples active [`crate::vm::CallFrame`] stacks via [`crate::temporal::ClockPort`] and deterministic
//!   statement/call ticks, writing GNU R-compatible `Rprof.out` logs (with `#File k: path` `srcref`
//!   headers, `:mem:` COW byte/duplication deltas, and `"<GC>"` markers) plus flamegraph-ready
//!   `<filename>.folded` output (`outer;middle;leaf <count>`). Raises [`rook_error::RookError::ProfilerAlreadyActive`]
//!   (`E1602`) on invalid lifecycle state transitions.
//! - `utils::summaryRprof(filename, chunksize, memory, lines)`: aggregates `Rprof.out` logs into
//!   `list(by.self, by.total, sample.interval, sampling.time)` `data.frame`s.
//! - `utils::Rprofmem(filename, append, threshold)` and `base::tracemem(x)` / `base::untracemem(x)` /
//!   `base::retracemem(x, previous)`: records exact vector allocations and `rook` COW clone events
//!   (`tracemem[0xOLD -> 0xNEW]: <stack>`) with `srcref` source spans!

use crate::coerce::{to_chr_vec, to_dbl_vec};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use core::fmt::Write as _;
use rook_core::{RDouble, RInteger};
use rook_error::RookError;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Active `Rprof` CPU/line/memory/GC profiling session.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
pub struct CpuProfileSession {
    /// Target `VfsPort` output filename (e.g. `"Rprof.out"`).
    pub filename: String,
    /// Whether to append to an existing `filename` on flush.
    pub append: bool,
    /// Sampling interval in seconds (`> 0.0`, default `0.02`).
    pub interval_secs: f64,
    /// Include `:small:big:nodes:cow_dups:` prefix on every sample line.
    pub memory_profiling: bool,
    /// Include `"<GC>"` frame token whenever `Vm::gc_collections` advances between samples.
    pub gc_profiling: bool,
    /// Include `#File k: path` directives and `"k#line"` location tokens from `CallFrame::srcref`.
    pub line_profiling: bool,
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
/// `true` if `name` is one of `Rprof`, `summaryRprof`, `Rprofmem`, `tracemem`, `untracemem`, or `retracemem`.
#[must_use]
pub fn is_profiler_builtin(name: &str) -> bool {
    matches!(
        name,
        "Rprof" | "summaryRprof" | "Rprofmem" | "tracemem" | "untracemem" | "retracemem"
    )
}

/// Accumulated self, total, and memory metrics for a single profiled function in `summaryRprof`.
#[derive(Debug, Default, Clone, Copy)]
struct FnProfileStats {
    /// Number of samples where this function was at the leaf of the stack.
    self_samples: u64,
    /// Number of samples where this function appeared anywhere on the stack.
    total_samples: u64,
    /// Sum of memory byte deltas across samples containing this function.
    mem_bytes: u64,
}

/// Extracts `(filename, start_line)` from an optional `"srcref"` [`RVal`] against `envs`.
///
/// # Arguments
/// * `envs` - VM lexical environment arena slice.
/// * `sr_opt` - Optional `"srcref"` attribute value.
///
/// # Returns
/// `Some((filename, line_no))` when `sr_opt` is a valid `"srcref"` with a non-empty `"srcfile"` filename.
#[must_use]
pub fn extract_srcref_file_and_line(
    envs: &[crate::vm::EnvSlot],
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
    let Some(crate::vm::VarSlot::Eager(RVal::Atomic(fn_vb))) = slot.bindings.get("filename") else {
        return None;
    };
    let AtomicStorage::Character(ref chrs) = fn_vb.storage else {
        return None;
    };
    let fname = chrs.first().cloned().flatten().filter(|s| !s.is_empty())?;
    Some((fname, line_no))
}

/// Extracts a human-readable function label from a call expression [`RVal`] (`"fn"`, `"member"`, or `"<Anonymous>"`).
///
/// # Arguments
/// * `call_expr` - Call expression stored on a [`crate::vm::CallFrame`].
///
/// # Returns
/// Function identifier suitable for `Rprof.out` and `tracemem` stack output.
#[must_use]
pub fn call_expr_head_label(call_expr: &RVal) -> String {
    if let RVal::Call(lc) = call_expr {
        if let RVal::Symbol(ref s) = lc.head {
            return s.clone();
        }
        if let RVal::Call(ref ns_lc) = lc.head
            && matches!(ns_lc.head, RVal::Symbol(ref op) if matches!(op.as_str(), "::" | ":::"))
        {
            return Vm::extract_nse_topic_str(ns_lc.args.get(1).map(|(_, v)| v));
        }
    }
    "<Anonymous>".to_owned()
}

impl Vm {
    /// Extracts the function label for a [`crate::vm::CallFrame`] (`"fn_name"` or `"<Anonymous>"`).
    ///
    /// # Arguments
    /// * `frame` - Active [`crate::vm::CallFrame`].
    ///
    /// # Returns
    /// Clean function identifier suitable for `Rprof.out` and `tracemem` stack lines.
    #[must_use]
    fn frame_function_label(frame: &crate::vm::CallFrame) -> String {
        call_expr_head_label(&frame.call_expr)
    }

    /// Formats a slice of call frames from innermost to outermost as space-separated quoted tokens.
    ///
    /// # Arguments
    /// * `frames` - Active [`crate::vm::CallFrame`] slice.
    ///
    /// # Returns
    /// Quoted stack string (e.g. `"\"inner\" \"outer\" "`).
    #[must_use]
    pub fn format_frames_quoted_inner_first(frames: &[crate::vm::CallFrame]) -> String {
        let mut out = String::new();
        for frame in frames.iter().rev() {
            let label = Self::frame_function_label(frame);
            out.push('"');
            out.push_str(&label);
            out.push_str("\" ");
        }
        out
    }

    /// Samples the active call stack into [`ProfilerState::cpu`] when `Rprof` is active and either
    /// the elapsed clock interval has advanced or deterministic statement/call stepping fires.
    pub fn maybe_record_profiler_tick(&mut self) {
        if self.call_stack.is_empty() {
            return;
        }
        let elapsed = self.clock.now().elapsed_secs;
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
            let fn_name = Self::frame_function_label(frame);
            let file_line = if sess.line_profiling {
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

        // Register any newly discovered `#File k: filename` headers first
        for (_, opt_fl) in &extracted {
            if let Some((fname, _)) = opt_fl
                && !sess.file_numbers.contains_key(fname)
            {
                let next_num = sess.file_numbers.len().saturating_add(1);
                sess.file_numbers.insert(fname.clone(), next_num);
                let _ = writeln!(sess.raw_log, "#File {next_num}: {fname}");
            }
        }

        if sess.memory_profiling {
            let approx_bytes = cow_delta.saturating_mul(64).saturating_add(64);
            let _ = write!(sess.raw_log, ":{approx_bytes}:0:1:{cow_delta}:");
        }
        if sess.gc_profiling && gc_triggered {
            sess.raw_log.push_str("\"<GC>\" ");
        }
        // Innermost leaf first in `Rprof.out`!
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

        // Outer-to-inner semicolon-delimited flamegraph stack (`outer;middle;leaf`)
        let folded_key: String = extracted
            .iter()
            .map(|(nm, _)| nm.as_str())
            .collect::<Vec<_>>()
            .join(";");
        let prev = sess.folded_counts.get(&folded_key).copied().unwrap_or(0);
        sess.folded_counts
            .insert(folded_key, prev.saturating_add(1));
    }

    /// Notifies `tracemem` and `Rprofmem` whenever a Copy-On-Modify (`COW`) clone replaces `old_addr`
    /// with `new_val` at expression `span_expr`.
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
                .map(Self::frame_function_label)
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

    /// Records a heap vector/list/S4 allocation into `Rprofmem` if `self.profiler.mem` is active
    /// and `val`'s estimated byte size meets `threshold_bytes`.
    ///
    /// # Arguments
    /// * `val` - Newly returned or cloned [`RVal`].
    /// * `span_loc` - Optional `"file#line"` location string.
    pub fn record_rprofmem_event(&mut self, val: &RVal, span_loc: Option<&str>) {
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
        let stack_str = Self::format_frames_quoted_inner_first(&self.call_stack);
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
    /// Propagates [`RookError::ProfilerAlreadyActive`] (`E1602`), `VfsPort` I/O errors, or argument validation errors.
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

    /// Evaluates `utils::Rprof(filename = "Rprof.out", append = FALSE, interval = 0.02, memory.profiling = FALSE, gc.profiling = FALSE, line.profiling = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Raises [`RookError::ProfilerAlreadyActive`] (`E1602`) if starting while already active or if `interval <= 0`.
    #[allow(clippy::too_many_lines)]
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

        // `Rprof(NULL)` or `Rprof("")` stops and flushes active CPU profiling
        let Some(filename) = fname_opt else {
            if let Some(finished) = self.profiler.cpu.take() {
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

        let append = match Self::arg_by_tag_or_pos(args, "append", 1) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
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
        let memory_profiling = match Self::arg_by_tag_or_pos(args, "memory.profiling", 3) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let gc_profiling = match Self::arg_by_tag_or_pos(args, "gc.profiling", 4) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let line_profiling = match Self::arg_by_tag_or_pos(args, "line.profiling", 5) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };

        let micros_f = (interval_secs * 1_000_000.0).round().clamp(1.0, 1.0e12);
        let micros_str = format!("{micros_f:.0}");
        let mut header = String::new();
        if memory_profiling {
            header.push_str("memory profiling: ");
        }
        if gc_profiling {
            header.push_str("GC profiling: ");
        }
        if line_profiling {
            header.push_str("line profiling: ");
        }
        let _ = writeln!(header, "sample.interval={micros_str}");

        self.profiler.cpu = Some(CpuProfileSession {
            filename,
            append,
            interval_secs,
            memory_profiling,
            gc_profiling,
            line_profiling,
            last_sample_elapsed: -1.0,
            prev_cow_copies: self.cow_copies,
            prev_gc_collections: self.gc_collections,
            file_numbers: BTreeMap::new(),
            raw_log: header,
            folded_counts: BTreeMap::new(),
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `utils::summaryRprof(filename = "Rprof.out", chunksize = 5000L, memory = "none", lines = "hide")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Named `list(by.self, by.total, sample.interval, sampling.time)`.
    ///
    /// # Errors
    /// Propagates missing file, invalid `memory`/`lines` mode, or malformed profile errors.
    #[allow(clippy::too_many_lines)]
    fn eval_summary_rprof_builtin(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let filename = match Self::arg_by_tag_or_pos(args, "filename", 0) {
            None | Some(RVal::MissingArg) => "Rprof.out".to_owned(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("invalid 'filename' in summaryRprof()"))?,
        };
        let memory_mode = match Self::arg_by_tag_or_pos(args, "memory", 2) {
            None | Some(RVal::MissingArg) => "none".to_owned(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
        };
        if !matches!(memory_mode.as_str(), "none" | "both" | "tseries" | "stats") {
            return Err(rt_err(format!(
                "invalid 'memory' argument '{memory_mode}' in summaryRprof()"
            ))
            .into());
        }
        let lines_mode = match Self::arg_by_tag_or_pos(args, "lines", 3) {
            None | Some(RVal::MissingArg) => "hide".to_owned(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
        };
        if !matches!(lines_mode.as_str(), "hide" | "show" | "both") {
            return Err(rt_err(format!(
                "invalid 'lines' argument '{lines_mode}' in summaryRprof()"
            ))
            .into());
        }

        let resolved = self.io_host.vfs.resolve_path(&filename);
        let raw_bytes = self.io_host.vfs.read_file(&resolved)?;
        let content = String::from_utf8_lossy(&raw_bytes);

        let mut interval_secs = 0.02_f64;
        let mut file_map: BTreeMap<usize, String> = BTreeMap::new();
        let mut total_samples: u64 = 0;
        let mut stats: BTreeMap<String, FnProfileStats> = BTreeMap::new();

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some(pos) = line.find("sample.interval=") {
                let tail = line.get(pos.saturating_add(16)..).unwrap_or("");
                if let Ok(micros) = tail.trim().parse::<f64>()
                    && micros > 0.0
                {
                    interval_secs = micros / 1_000_000.0;
                }
                continue;
            }
            if let Some(rest) = line.strip_prefix("#File ") {
                if let Some((num_part, path_part)) = rest.split_once(':')
                    && let Ok(fnum) = num_part.trim().parse::<usize>()
                {
                    file_map.insert(fnum, path_part.trim().to_owned());
                }
                continue;
            }

            let (mem_delta, stack_part) = parse_rprof_sample_prefix(line);
            let raw_tokens = extract_quoted_tokens(stack_part);
            let mut filtered_tokens: Vec<String> = Vec::with_capacity(raw_tokens.len());
            for tok in raw_tokens {
                if tok == "<GC>" {
                    continue;
                }
                if let Some((fnum_s, lno_s)) = tok.split_once('#')
                    && let Ok(fnum) = fnum_s.parse::<usize>()
                {
                    if lines_mode == "hide" {
                        continue;
                    }
                    let fallback_file = format!("File{fnum}");
                    let fname = file_map.get(&fnum).cloned().unwrap_or(fallback_file);
                    filtered_tokens.push(format!("{fname}#{lno_s}"));
                } else if lines_mode != "show" {
                    filtered_tokens.push(tok);
                }
            }
            let Some(leaf) = filtered_tokens.first().cloned() else {
                continue;
            };
            total_samples = total_samples.saturating_add(1);
            let leaf_entry = stats.entry(leaf).or_default();
            leaf_entry.self_samples = leaf_entry.self_samples.saturating_add(1);
            let mut unique_in_sample = BTreeSet::new();
            for tok in filtered_tokens {
                if unique_in_sample.insert(tok.clone()) {
                    let entry = stats.entry(tok).or_default();
                    entry.total_samples = entry.total_samples.saturating_add(1);
                    entry.mem_bytes = entry.mem_bytes.saturating_add(mem_delta);
                }
            }
        }

        let total_f = u32::try_from(total_samples).map_or(1.0, f64::from);
        let sampling_time = if total_samples == 0 {
            0.0
        } else {
            total_f * interval_secs
        };
        let include_mem = memory_mode == "both";

        let mut self_rows: Vec<(String, FnProfileStats)> = stats
            .iter()
            .filter(|(_, st)| st.self_samples > 0)
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        self_rows.sort_by(|a, b| {
            b.1.self_samples
                .cmp(&a.1.self_samples)
                .then_with(|| a.0.cmp(&b.0))
        });

        let mut total_rows: Vec<(String, FnProfileStats)> = stats.into_iter().collect();
        total_rows.sort_by(|a, b| {
            b.1.total_samples
                .cmp(&a.1.total_samples)
                .then_with(|| a.0.cmp(&b.0))
        });

        let by_self_df =
            build_summary_rprof_df(&self_rows, interval_secs, total_samples, true, include_mem);
        let by_total_df = build_summary_rprof_df(
            &total_rows,
            interval_secs,
            total_samples,
            false,
            include_mem,
        );

        Ok(EvalOutput::vis(RVal::list_with_names(
            vec![
                by_self_df,
                by_total_df,
                RVal::scalar_dbl(RDouble::from_f64(interval_secs)),
                RVal::scalar_dbl(RDouble::from_f64(sampling_time)),
            ],
            Some(vec![
                Some("by.self".to_owned()),
                Some("by.total".to_owned()),
                Some("sample.interval".to_owned()),
                Some("sampling.time".to_owned()),
            ]),
        )))
    }

    /// Evaluates `utils::Rprofmem(filename = "Rprofmem.out", append = FALSE, threshold = 0)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Propagates argument coercion or `VfsPort` write errors.
    fn eval_rprofmem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let fname_opt: Option<String> = match Self::arg_by_tag_or_pos(args, "filename", 0) {
            None | Some(RVal::MissingArg) => Some("Rprofmem.out".to_owned()),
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
            self.profiler.mem = None;
            return Ok(EvalOutput::invis(RVal::Null));
        };
        let append = match Self::arg_by_tag_or_pos(args, "append", 1) {
            None | Some(RVal::MissingArg) => false,
            Some(v) => self.eval_scalar_cond(v)?,
        };
        let mut warns = Vec::new();
        let threshold_f = match Self::arg_by_tag_or_pos(args, "threshold", 2) {
            None | Some(RVal::MissingArg) => 0.0,
            Some(v) => to_dbl_vec(v, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64),
        };
        let threshold_bytes = if !threshold_f.is_finite() || threshold_f <= 0.0 {
            0_u64
        } else {
            let clamped = threshold_f.min(4_294_967_295.0).floor();
            // Safe bounded f64 -> u64 conversion via binary search on `0..=u32::MAX` without `as` casts
            let mut lo: u32 = 0;
            let mut hi: u32 = u32::MAX;
            while lo < hi {
                let mid = lo
                    .saturating_add(hi.saturating_sub(lo) / 2)
                    .saturating_add(1);
                if f64::from(mid) <= clamped {
                    lo = mid;
                } else {
                    hi = mid.saturating_sub(1);
                }
            }
            u64::from(lo)
        };

        let resolved = self.io_host.vfs.resolve_path(&filename);
        if !append {
            self.io_host.vfs.write_file(&resolved, b"", false)?;
        }
        self.profiler.mem = Some(MemProfileSession {
            filename: resolved,
            threshold_bytes,
            seen_addrs: BTreeSet::new(),
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `base::tracemem(x)` registering `x`'s heap address for COW copy reporting.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Formatted pointer tag `character(1)` (`"<0x...>"`).
    ///
    /// # Errors
    /// Returns runtime error if `x` is missing, `NULL`, or non-traceable (`environment`, `symbol`, `builtin`).
    fn eval_tracemem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(x) =
            Self::arg_by_tag_or_pos(args, "x", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'x' is missing in tracemem()").into());
        };
        let Some(addr) = x.tracemem_addr() else {
            return Err(rt_err(format!(
                "cannot trace objects of type '{}' in tracemem()",
                x.typeof_str()
            ))
            .into());
        };
        self.profiler.traced_addrs.insert(addr);
        Ok(EvalOutput::vis(RVal::scalar_str(format!("<0x{addr:x}>"))))
    }

    /// Evaluates `base::untracemem(x)` removing `x`'s heap address from [`ProfilerState::traced_addrs`].
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Returns runtime error if `x` is missing.
    fn eval_untracemem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(x) =
            Self::arg_by_tag_or_pos(args, "x", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'x' is missing in untracemem()").into());
        };
        if let Some(addr) = x.tracemem_addr() {
            let _ = self.profiler.traced_addrs.remove(&addr);
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `base::retracemem(x, previous = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible pointer tag `character(1)` (or `NULL` when untraceable).
    ///
    /// # Errors
    /// Propagates invalid `previous` character coercion errors.
    fn eval_retracemem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(x) =
            Self::arg_by_tag_or_pos(args, "x", 0).filter(|v| !matches!(v, RVal::MissingArg))
        else {
            return Err(rt_err("argument 'x' is missing in retracemem()").into());
        };
        let prev_tag = match Self::arg_by_tag_or_pos(args, "previous", 1) {
            None | Some(RVal::Null | RVal::MissingArg) => None,
            Some(pv) => to_chr_vec(pv)?.first().cloned().flatten(),
        };
        let Some(addr) = x.tracemem_addr() else {
            return Ok(EvalOutput::invis(RVal::Null));
        };
        self.profiler.traced_addrs.insert(addr);
        let new_tag = format!("<0x{addr:x}>");
        if let Some(prev) = prev_tag
            && prev != new_tag
        {
            self.emit_stdout_str(&format!("tracemem[{prev} -> {new_tag}]: \n"));
        }
        Ok(EvalOutput::invis(RVal::scalar_str(new_tag)))
    }
}

/// Parses an optional `:mem_a:mem_b:nodes:dups:` prefix from an `Rprof.out` sample line.
///
/// # Arguments
/// * `line` - Trimmed `Rprof.out` sample line.
///
/// # Returns
/// `(mem_bytes_delta, remaining_quoted_stack_slice)`.
fn parse_rprof_sample_prefix(line: &str) -> (u64, &str) {
    let Some(after_first) = line.strip_prefix(':') else {
        return (0, line);
    };
    let mut parts = after_first.splitn(5, ':');
    let a = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let b = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let _nodes = parts.next();
    let _dups = parts.next();
    let rest = parts.next().unwrap_or("");
    (a.saturating_add(b), rest)
}

/// Extracts all double-quoted `"token"` strings in order from `stack_part`.
///
/// # Arguments
/// * `stack_part` - Quoted stack portion of an `Rprof.out` line.
///
/// # Returns
/// Ordered token strings.
fn extract_quoted_tokens(stack_part: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut in_quote = false;
    let mut cur = String::new();
    for ch in stack_part.chars() {
        if ch == '"' {
            if in_quote {
                tokens.push(core::mem::take(&mut cur));
                in_quote = false;
            } else {
                in_quote = true;
            }
        } else if in_quote {
            cur.push(ch);
        }
    }
    tokens
}

/// Builds a classed `"data.frame"` [`RVal`] for `summaryRprof()$by.self` or `summaryRprof()$by.total`.
///
/// # Arguments
/// * `rows` - Ordered `(fn_name, FnProfileStats)` rows.
/// * `interval_secs` - Sample interval in seconds.
/// * `total_samples` - Total non-empty sample count.
/// * `self_first` - `true` for `by.self` column order, `false` for `by.total` column order.
/// * `include_mem` - Whether to append `mem.total` (in MB / bytes) column.
///
/// # Returns
/// Classed `"data.frame"` [`RVal`].
fn build_summary_rprof_df(
    rows: &[(String, FnProfileStats)],
    interval_secs: f64,
    total_samples: u64,
    self_first: bool,
    include_mem: bool,
) -> RVal {
    let n = rows.len();
    let mut self_time = Vec::with_capacity(n);
    let mut self_pct = Vec::with_capacity(n);
    let mut total_time = Vec::with_capacity(n);
    let mut total_pct = Vec::with_capacity(n);
    let mut mem_col = Vec::with_capacity(n);
    let mut row_names = Vec::with_capacity(n);

    let denom = u32::try_from(total_samples.max(1)).map_or(1.0, f64::from);
    for (fname, st) in rows {
        let sf = u32::try_from(st.self_samples).map_or(0.0, f64::from);
        let tf = u32::try_from(st.total_samples).map_or(0.0, f64::from);
        let mf = u32::try_from(st.mem_bytes).map_or(0.0, f64::from);
        self_time.push(RDouble::from_f64(
            (sf * interval_secs * 100.0).round() / 100.0,
        ));
        self_pct.push(RDouble::from_f64((sf / denom * 10_000.0).round() / 100.0));
        total_time.push(RDouble::from_f64(
            (tf * interval_secs * 100.0).round() / 100.0,
        ));
        total_pct.push(RDouble::from_f64((tf / denom * 10_000.0).round() / 100.0));
        mem_col.push(RDouble::from_f64(mf));
        row_names.push(Some(format!("\"{fname}\"")));
    }

    let (mut cols, mut col_names) = if self_first {
        (
            vec![
                RVal::dbl_vec(self_time),
                RVal::dbl_vec(self_pct),
                RVal::dbl_vec(total_time),
                RVal::dbl_vec(total_pct),
            ],
            vec![
                Some("self.time".to_owned()),
                Some("self.pct".to_owned()),
                Some("total.time".to_owned()),
                Some("total.pct".to_owned()),
            ],
        )
    } else {
        (
            vec![
                RVal::dbl_vec(total_time),
                RVal::dbl_vec(total_pct),
                RVal::dbl_vec(self_time),
                RVal::dbl_vec(self_pct),
            ],
            vec![
                Some("total.time".to_owned()),
                Some("total.pct".to_owned()),
                Some("self.time".to_owned()),
                Some("self.pct".to_owned()),
            ],
        )
    };
    if include_mem {
        cols.push(RVal::dbl_vec(mem_col));
        col_names.push(Some("mem.total".to_owned()));
    }

    let mut attrs = RAttrs {
        names: Some(col_names),
        class: Some(vec!["data.frame".to_owned()]),
        ..RAttrs::default()
    };
    let rn_val = if row_names.is_empty() {
        RVal::int_vec(Vec::new())
    } else {
        RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(row_names),
            RAttrs::default(),
        )))
    };
    let _ = RInteger::ZERO;
    attrs.custom.insert("row.names".to_owned(), rn_val);
    RVal::List(Rc::new(ListBox {
        elems: cols,
        is_pairlist: false,
        is_expr_vec: false,
        attrs,
    }))
}
