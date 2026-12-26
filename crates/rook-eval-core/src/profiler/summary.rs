// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `summaryRprof` log aggregator plus `Rprofmem`, `tracemem`, `untracemem`, and `retracemem` builtins.

use super::MemProfileSession;
use crate::coerce::{to_chr_vec, to_dbl_vec};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use rook_core::{RDouble, RInteger};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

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

impl Vm {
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
    pub(super) fn eval_summary_rprof_builtin(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
        let (interval_secs, total_samples, stats) =
            accumulate_rprof_log_samples(&content, &lines_mode);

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
    pub(super) fn eval_rprofmem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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
        let append = self.opt_cond_arg(args, "append", 1, false)?;
        let mut warns = Vec::new();
        let threshold_f = match Self::arg_by_tag_or_pos(args, "threshold", 2) {
            None | Some(RVal::MissingArg) => 0.0,
            Some(v) => to_dbl_vec(v, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64),
        };
        let threshold_bytes = f64_threshold_to_u64(threshold_f);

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
    pub(super) fn eval_tracemem_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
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

    /// Evaluates `base::untracemem(x)` removing `x`'s heap address from `ProfilerState::traced_addrs`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Returns runtime error if `x` is missing.
    pub(super) fn eval_untracemem_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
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
    pub(super) fn eval_retracemem_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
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

/// Parses `Rprof.out` text into `(interval_secs, total_samples, per_function_stats)`.
///
/// # Arguments
/// * `content` - Full UTF-8 `Rprof.out` contents.
/// * `lines_mode` - `"hide"`, `"show"`, or `"both"`.
///
/// # Returns
/// `(interval_secs, total_samples, stats_map)`.
fn accumulate_rprof_log_samples(
    content: &str,
    lines_mode: &str,
) -> (f64, u64, BTreeMap<String, FnProfileStats>) {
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
        let filtered_tokens =
            filter_rprof_sample_tokens(extract_quoted_tokens(stack_part), &file_map, lines_mode);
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
    (interval_secs, total_samples, stats)
}

/// Filters and expands `"fnum#line"` and `"<GC>"` tokens on a single `Rprof.out` sample line.
///
/// # Arguments
/// * `raw_tokens` - Extracted double-quoted tokens (innermost first).
/// * `file_map` - `#File k: path` lookup table.
/// * `lines_mode` - `"hide"`, `"show"`, or `"both"`.
///
/// # Returns
/// Filtered token sequence.
fn filter_rprof_sample_tokens(
    raw_tokens: Vec<String>,
    file_map: &BTreeMap<usize, String>,
    lines_mode: &str,
) -> Vec<String> {
    let mut filtered = Vec::with_capacity(raw_tokens.len());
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
            filtered.push(format!("{fname}#{lno_s}"));
        } else if lines_mode != "show" {
            filtered.push(tok);
        }
    }
    filtered
}

/// Converts a floating-point byte threshold into a clamped `u64` without `as` casts.
///
/// # Arguments
/// * `threshold_f` - Raw floating-point byte threshold.
///
/// # Returns
/// Clamped `u64` byte threshold.
fn f64_threshold_to_u64(threshold_f: f64) -> u64 {
    if !threshold_f.is_finite() || threshold_f <= 0.0 {
        return 0;
    }
    let clamped = threshold_f.min(4_294_967_295.0).floor();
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
/// * `include_mem` - Whether to append `mem.total` column.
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
