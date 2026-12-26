// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `RDS`-isolated thread worker pool and `mclapply`/`mcmapply`/`par*apply` execution builtins.

pub use super::cluster_arena::{eval_cluster_apply, eval_cluster_call};
pub use super::eval_split_indices;

use super::cluster_arena::{ClusterBatchReq, resolve_live_cluster_id, run_cluster_element_batches};
use super::{
    WorkerJobResult, WorkerJobSpec, WorkerTaskPayload, build_mc_worker_seeds,
    collect_extra_arg_docs, compute_split_ranges, export_doc, finalize_matrix_apply_results,
    opt_tagged_bool, parse_mc_cores_arg, simplify_parallel_list, slice_matrix_along_margin,
    snapshot_global_env_rds, worker_flow_to_fault,
};
use crate::sys_rds_builtins::import_rds_doc_to_rval;
use rook_core::RInteger;
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_list_elems};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::RdsDocument;
use rook_rt_stats::SessionRng;
use std::collections::BTreeMap;

#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

/// Executes a single [`WorkerJobSpec`] inside an isolated [`Vm`] inheriting `job.parent_ports`.
///
/// # Arguments
/// * `job` - Thread-safe worker job specification.
///
/// # Returns
/// Completed [`WorkerJobResult`].
///
/// # Errors
/// Returns [`rook_error::RookError::ParallelWorkerFault`] (`E1504`) if worker evaluation fails.
fn run_isolated_worker_job(job: WorkerJobSpec) -> RookResult<WorkerJobResult> {
    let mut vm = Vm::with_in_memory_io_and_ports(Vec::new(), job.parent_ports);
    for (name, doc) in &job.init_globals {
        let hydrated = import_rds_doc_to_rval(&mut vm, doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
        vm.set_var(Vm::GLOBAL_ENV, name.clone(), hydrated);
    }
    if let Some(ref seed_ints) = job.rng_seed {
        vm.rng = SessionRng::from_random_seed_ints(seed_ints).unwrap_or_default();
        vm.publish_rng_to_global_seed();
    }

    let outputs = exec_worker_payload(&mut vm, job.worker_id, job.payload)?;
    let (updated_globals, updated_seed) = if job.capture_state {
        let _ = vm.sync_rng_from_global_seed();
        (
            snapshot_global_env_rds(&mut vm),
            Some(vm.rng.to_random_seed_ints()),
        )
    } else {
        (BTreeMap::new(), None)
    };

    Ok(WorkerJobResult {
        worker_slot: job.worker_id.saturating_sub(1),
        outputs,
        updated_globals,
        updated_seed,
    })
}

/// Evaluates `payload` inside an initialized worker `vm`.
///
/// # Arguments
/// * `vm` - Isolated worker [`Vm`].
/// * `worker_id` - 1-based worker rank for `E1504` fault attribution.
/// * `payload` - [`WorkerTaskPayload`] batch or expression.
///
/// # Returns
/// Ordered `(output_slot, RdsDocument)` results produced by this worker.
///
/// # Errors
/// Returns [`rook_error::RookError::ParallelWorkerFault`] on unhandled R error or control flow.
fn exec_worker_payload(
    vm: &mut Vm,
    worker_id: usize,
    payload: WorkerTaskPayload,
) -> RookResult<Vec<(usize, RdsDocument)>> {
    let mut outputs = Vec::new();
    match payload {
        WorkerTaskPayload::ApplyBatch {
            fun_doc,
            extra_args,
            items,
        } => {
            let fun_val =
                import_rds_doc_to_rval(vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let hydrated_extras = hydrate_tagged_docs(vm, &extra_args);
            for (out_idx, item_doc) in items {
                let elem =
                    import_rds_doc_to_rval(vm, &item_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                let mut call_args = Vec::with_capacity(hydrated_extras.len().saturating_add(1));
                call_args.push((None, elem));
                call_args.extend(hydrated_extras.clone());
                let res_val = vm
                    .invoke_evaluated_callable(fun_val.clone(), call_args, Vm::GLOBAL_ENV)
                    .map_err(|f| worker_flow_to_fault(worker_id, f))?
                    .value;
                outputs.push((out_idx, export_doc(vm, &res_val, Vm::GLOBAL_ENV)));
            }
        }
        WorkerTaskPayload::MapplyBatch {
            fun_doc,
            more_args,
            tuples,
        } => {
            let fun_val =
                import_rds_doc_to_rval(vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let hydrated_more = hydrate_tagged_docs(vm, &more_args);
            for (out_idx, tup_docs) in tuples {
                let mut call_args =
                    Vec::with_capacity(tup_docs.len().saturating_add(hydrated_more.len()));
                for tdoc in &tup_docs {
                    let tv = import_rds_doc_to_rval(vm, tdoc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                    call_args.push((None, tv));
                }
                call_args.extend(hydrated_more.clone());
                let res_val = vm
                    .invoke_evaluated_callable(fun_val.clone(), call_args, Vm::GLOBAL_ENV)
                    .map_err(|f| worker_flow_to_fault(worker_id, f))?
                    .value;
                outputs.push((out_idx, export_doc(vm, &res_val, Vm::GLOBAL_ENV)));
            }
        }
        WorkerTaskPayload::EvalQuoted { expr_doc } => {
            let expr_val =
                import_rds_doc_to_rval(vm, &expr_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let res_val = vm
                .eval_expr(&expr_val, Vm::GLOBAL_ENV)
                .map_err(|f| worker_flow_to_fault(worker_id, f))?
                .value;
            outputs.push((
                worker_id.saturating_sub(1),
                export_doc(vm, &res_val, Vm::GLOBAL_ENV),
            ));
        }
        WorkerTaskPayload::CallOnce { fun_doc, call_args } => {
            let fun_val =
                import_rds_doc_to_rval(vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let hydrated_args = hydrate_tagged_docs(vm, &call_args);
            let res_val = vm
                .invoke_evaluated_callable(fun_val, hydrated_args, Vm::GLOBAL_ENV)
                .map_err(|f| worker_flow_to_fault(worker_id, f))?
                .value;
            outputs.push((
                worker_id.saturating_sub(1),
                export_doc(vm, &res_val, Vm::GLOBAL_ENV),
            ));
        }
    }
    Ok(outputs)
}

/// Hydrates serialized `(optional_tag, RdsDocument)` pairs inside a worker `vm`.
///
/// # Arguments
/// * `vm` - Worker [`Vm`].
/// * `docs` - Serialized tagged arguments.
///
/// # Returns
/// Hydrated `(Option<String>, RVal)` vector.
fn hydrate_tagged_docs(
    vm: &mut Vm,
    docs: &[(Option<String>, RdsDocument)],
) -> Vec<(Option<String>, RVal)> {
    docs.iter()
        .map(|(tag, doc)| {
            (
                tag.clone(),
                import_rds_doc_to_rval(vm, doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null),
            )
        })
        .collect()
}

/// Executes `jobs` across `rayon` worker threads when `parallel_threads && jobs.len() > 1`.
///
/// # Arguments
/// * `jobs` - Prepared worker job specifications.
/// * `parallel_threads` - Whether multi-threaded `rayon` execution is enabled.
///
/// # Returns
/// Completed [`WorkerJobResult`] vector in job order.
///
/// # Errors
/// Propagates the first [`rook_error::RookError::ParallelWorkerFault`] encountered.
pub(super) fn execute_worker_jobs(
    jobs: Vec<WorkerJobSpec>,
    parallel_threads: bool,
) -> RookResult<Vec<WorkerJobResult>> {
    #[cfg(not(target_arch = "wasm32"))]
    let raw_results: Vec<RookResult<WorkerJobResult>> = if parallel_threads && jobs.len() > 1 {
        jobs.into_par_iter().map(run_isolated_worker_job).collect()
    } else {
        jobs.into_iter().map(run_isolated_worker_job).collect()
    };

    #[cfg(target_arch = "wasm32")]
    let raw_results: Vec<RookResult<WorkerJobResult>> = {
        let _ = parallel_threads;
        jobs.into_iter().map(run_isolated_worker_job).collect()
    };

    raw_results.into_iter().collect()
}

/// Hydrates indexed worker [`RdsDocument`] outputs into an ordered `Vec<RVal>`.
///
/// # Arguments
/// * `vm` - Target [`Vm`] session.
/// * `len` - Output vector length.
/// * `completed` - Completed worker results.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Ordered `Vec<RVal>`.
fn hydrate_indexed_worker_outputs(
    vm: &mut Vm,
    len: usize,
    completed: Vec<WorkerJobResult>,
    env_id: u32,
) -> Vec<RVal> {
    let mut ordered = vec![RVal::Null; len];
    for job_out in completed {
        for (slot_idx, doc) in job_out.outputs {
            let val = import_rds_doc_to_rval(vm, &doc, env_id).unwrap_or(RVal::Null);
            for dst in ordered.iter_mut().skip(slot_idx).take(1) {
                dst.clone_from(&val);
            }
        }
    }
    ordered
}

/// Evaluates `mclapply(X, FUN, ..., mc.preschedule = TRUE, mc.set.seed = TRUE, mc.cores = ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Result `list` [`FlowResult`] preserving `names(X)`.
///
/// # Errors
/// Propagates argument or `E1504` `ParallelWorkerFault` errors.
pub fn eval_mclapply_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    const MC_RESERVED: &[&str] = &[
        "X",
        "FUN",
        "mc.preschedule",
        "mc.set.seed",
        "mc.silent",
        "mc.cores",
        "mc.cleanup",
        "mc.allow.recursive",
        "affinity.list",
    ];
    let x_val = Vm::arg_by_tag_or_pos(args, "X", 0)
        .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
    let fun_raw = Vm::arg_by_tag_or_pos(args, "FUN", 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;

    let preschedule = opt_tagged_bool(args, "mc.preschedule", true)?;
    let set_seed = opt_tagged_bool(args, "mc.set.seed", true)?;
    let default_cores = vm
        .options
        .get("mc.cores")
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1)
        .unwrap_or(1);
    let mc_cores = parse_mc_cores_arg(
        args.iter()
            .find(|(t, _)| t.as_deref() == Some("mc.cores"))
            .map(|(_, v)| v),
        default_cores,
        warns,
    )?;

    let extra_docs = collect_extra_arg_docs(vm, args, MC_RESERVED, &["X", "FUN"], env_id);
    let elems = to_list_elems(x_val)?;
    let out_names = x_val.attrs().and_then(|a| a.names.clone());
    if elems.is_empty() {
        return Ok(EvalOutput::vis(RVal::list_with_names(
            Vec::new(),
            out_names,
        )));
    }

    let fun_doc = export_doc(vm, &fun_val, env_id);
    let elem_docs: Vec<RdsDocument> = elems.iter().map(|el| export_doc(vm, el, env_id)).collect();
    let globals_snap = snapshot_global_env_rds(vm);
    let chunks: Vec<Vec<(usize, RdsDocument)>> = if preschedule {
        compute_split_ranges(elem_docs.len(), mc_cores)
            .into_iter()
            .map(|(st, en)| {
                (st..en)
                    .filter_map(|idx| elem_docs.get(idx).cloned().map(|d| (idx, d)))
                    .collect()
            })
            .collect()
    } else {
        elem_docs
            .into_iter()
            .enumerate()
            .map(|(idx, doc)| vec![(idx, doc)])
            .collect()
    };

    let seeds = build_mc_worker_seeds(vm, chunks.len(), set_seed)?;
    let parent_ports = vm.domain_ports;
    let jobs: Vec<WorkerJobSpec> = chunks
        .into_iter()
        .enumerate()
        .map(|(j_idx, items)| WorkerJobSpec {
            worker_id: j_idx.saturating_add(1),
            parent_ports,
            init_globals: globals_snap.clone(),
            rng_seed: seeds.get(j_idx).cloned().flatten(),
            payload: WorkerTaskPayload::ApplyBatch {
                fun_doc: fun_doc.clone(),
                extra_args: extra_docs.clone(),
                items,
            },
            capture_state: false,
        })
        .collect();

    let completed = execute_worker_jobs(jobs, mc_cores > 1)?;
    let ordered = hydrate_indexed_worker_outputs(vm, elems.len(), completed, env_id);
    Ok(EvalOutput::vis(RVal::list_with_names(ordered, out_names)))
}

/// Evaluates `mcmapply(FUN, ..., MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.preschedule = TRUE, mc.set.seed = TRUE, mc.cores = ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Simplified vector/matrix or `list` [`FlowResult`].
///
/// # Errors
/// Propagates recycling or `E1504` `ParallelWorkerFault` errors.
pub fn eval_mcmapply_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let fun_raw = Vm::arg_by_tag_or_pos(args, "FUN", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;

    let simplify = opt_tagged_bool(args, "SIMPLIFY", true)?;
    let use_names = opt_tagged_bool(args, "USE.NAMES", true)?;
    let preschedule = opt_tagged_bool(args, "mc.preschedule", true)?;
    let set_seed = opt_tagged_bool(args, "mc.set.seed", true)?;
    let mc_cores = parse_mc_cores_arg(
        args.iter()
            .find(|(t, _)| t.as_deref() == Some("mc.cores"))
            .map(|(_, v)| v),
        1,
        warns,
    )?;

    let more_args_docs = extract_more_args_docs(vm, args, env_id)?;
    let Some((all_tuples, out_names)) = prepare_mcmapply_tuples(vm, args, use_names, env_id)?
    else {
        return Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)));
    };
    let max_len = all_tuples.len();
    let fun_doc = export_doc(vm, &fun_val, env_id);
    let globals_snap = snapshot_global_env_rds(vm);
    let batches: Vec<Vec<(usize, Vec<RdsDocument>)>> = if preschedule {
        compute_split_ranges(max_len, mc_cores)
            .into_iter()
            .map(|(st, en)| {
                (st..en)
                    .filter_map(|idx| all_tuples.get(idx).cloned())
                    .collect()
            })
            .collect()
    } else {
        all_tuples.into_iter().map(|t| vec![t]).collect()
    };

    let seeds = build_mc_worker_seeds(vm, batches.len(), set_seed)?;
    let parent_ports = vm.domain_ports;
    let jobs: Vec<WorkerJobSpec> = batches
        .into_iter()
        .enumerate()
        .map(|(j_idx, tuples)| WorkerJobSpec {
            worker_id: j_idx.saturating_add(1),
            parent_ports,
            init_globals: globals_snap.clone(),
            rng_seed: seeds.get(j_idx).cloned().flatten(),
            payload: WorkerTaskPayload::MapplyBatch {
                fun_doc: fun_doc.clone(),
                more_args: more_args_docs.clone(),
                tuples,
            },
            capture_state: false,
        })
        .collect();

    let completed = execute_worker_jobs(jobs, mc_cores > 1)?;
    let ordered = hydrate_indexed_worker_outputs(vm, max_len, completed, env_id);
    let final_val = if simplify {
        simplify_parallel_list(ordered, out_names, warns)
    } else {
        RVal::list_with_names(ordered, out_names)
    };
    Ok(EvalOutput::vis(final_val))
}

/// Extracts and serializes `MoreArgs = list(...)` for `mcmapply`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `mcmapply` arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Serialized `(Option<String>, RdsDocument)` pairs.
///
/// # Errors
/// Returns runtime error if `MoreArgs` is neither `NULL` nor a `list`.
fn extract_more_args_docs(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<Vec<(Option<String>, RdsDocument)>> {
    let mut more_args_docs = Vec::new();
    if let Some(ma_val) = args
        .iter()
        .find(|(t, _)| t.as_deref() == Some("MoreArgs"))
        .map(|(_, v)| v)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let RVal::List(lb) = ma_val else {
            return Err(rt_err("'MoreArgs' must be a list or NULL").into());
        };
        for (idx, el) in lb.elems.iter().enumerate() {
            let tag = lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(idx))
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty());
            more_args_docs.push((tag, export_doc(vm, el, env_id)));
        }
    }
    Ok(more_args_docs)
}

/// Type alias for recycled `mcmapply` input tuples paired with optional output names.
type McmapplyTuplesAndNames = (Vec<(usize, Vec<RdsDocument>)>, Option<Vec<Option<String>>>);

/// Recycles `...` inputs of `mcmapply` into serialized per-index tuples and output names.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `mcmapply` arguments.
/// * `use_names` - `USE.NAMES` flag.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `Ok(None)` when `...` is empty or has a zero-length input, else `Ok(Some((tuples, names)))`.
///
/// # Errors
/// Propagates list coercion errors.
fn prepare_mcmapply_tuples(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    use_names: bool,
    env_id: u32,
) -> FlowResult<Option<McmapplyTuplesAndNames>> {
    const MCM_RESERVED: &[&str] = &[
        "FUN",
        "MoreArgs",
        "SIMPLIFY",
        "USE.NAMES",
        "mc.preschedule",
        "mc.set.seed",
        "mc.silent",
        "mc.cores",
        "mc.cleanup",
    ];
    let mut unnamed_seen = 0_usize;
    let mut dot_inputs: Vec<&RVal> = Vec::new();
    for (tag, val) in args {
        if let Some(t) = tag.as_deref().filter(|s| !s.is_empty()) {
            if !MCM_RESERVED.contains(&t) {
                dot_inputs.push(val);
            }
        } else {
            unnamed_seen = unnamed_seen.saturating_add(1);
            if unnamed_seen > 1 {
                dot_inputs.push(val);
            }
        }
    }
    if dot_inputs.is_empty() || dot_inputs.iter().any(|v| v.r_len_u64() == 0) {
        return Ok(None);
    }

    let mut input_lists = Vec::with_capacity(dot_inputs.len());
    let mut max_len = 0_usize;
    for inp in &dot_inputs {
        let el = to_list_elems(inp)?;
        max_len = max_len.max(el.len());
        input_lists.push(el);
    }

    let first_in = dot_inputs.first().copied().unwrap_or(&RVal::Null);
    let out_names = if use_names {
        let base_nms = first_in.attrs().and_then(|a| a.names.clone()).or_else(|| {
            (first_in.typeof_str() == "character").then(|| to_chr_vec(first_in).unwrap_or_default())
        });
        base_nms.map(|nms| {
            (0..max_len)
                .map(|i| {
                    nms.get(i.checked_rem(nms.len()).unwrap_or(0))
                        .cloned()
                        .flatten()
                })
                .collect()
        })
    } else {
        None
    };

    let mut all_tuples = Vec::with_capacity(max_len);
    for k in 0..max_len {
        let tup = input_lists
            .iter()
            .map(|lst| {
                let el = lst
                    .get(k.checked_rem(lst.len()).unwrap_or(0))
                    .unwrap_or(&RVal::Null);
                export_doc(vm, el, env_id)
            })
            .collect();
        all_tuples.push((k, tup));
    }
    Ok(Some((all_tuples, out_names)))
}

/// Evaluates `parLapply(cl = NULL, X, fun, ...)` and `parSapply(cl = NULL, X, FUN, ..., simplify = TRUE, USE.NAMES = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `is_sapply` - `true` for `parSapply`, `false` for `parLapply`.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `list` (for `parLapply`) or simplified vector/matrix/`list` (for `parSapply`) [`FlowResult`].
///
/// # Errors
/// Propagates cluster, callable, or `E1504` `ParallelWorkerFault` errors.
pub fn eval_par_lapply_sapply(
    vm: &mut Vm,
    is_sapply: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    const PAR_L_RESERVED: &[&str] = &[
        "cl",
        "X",
        "fun",
        "FUN",
        "simplify",
        "USE.NAMES",
        "chunk.size",
    ];
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let x_val = Vm::arg_by_tag_or_pos(args, "X", 1)
        .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
    let fun_tag = if is_sapply { "FUN" } else { "fun" };
    let fun_raw = Vm::arg_by_tag_or_pos(args, fun_tag, 2)
        .or_else(|| Vm::arg_by_tag_or_pos(args, "FUN", 2))
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;

    let simplify = is_sapply && opt_tagged_bool(args, "simplify", true)?;
    let use_names = if is_sapply {
        opt_tagged_bool(args, "USE.NAMES", true)?
    } else {
        true
    };
    let prim_formals: &[&str] = if is_sapply {
        &["cl", "X", "FUN"]
    } else {
        &["cl", "X", "fun"]
    };
    let extra_docs = collect_extra_arg_docs(vm, args, PAR_L_RESERVED, prim_formals, env_id);
    let elems = to_list_elems(x_val)?;
    let out_names = if !use_names {
        None
    } else if let Some(nms) = x_val.attrs().and_then(|a| a.names.clone()) {
        Some(nms)
    } else if is_sapply && x_val.typeof_str() == "character" {
        Some(to_chr_vec(x_val).unwrap_or_default())
    } else {
        None
    };

    let results = run_cluster_element_batches(
        vm,
        ClusterBatchReq {
            cid,
            elems: &elems,
            fun_val: &fun_val,
            extra_docs: &extra_docs,
            contiguous_splits: true,
            env_id,
        },
    )?;
    let final_val = if simplify {
        simplify_parallel_list(results, out_names, warns)
    } else {
        RVal::list_with_names(results, out_names)
    };
    Ok(EvalOutput::vis(final_val))
}

/// Evaluates `parApply(cl = NULL, X, MARGIN, FUN, ..., simplify = TRUE)`, `parRapply`, and `parCapply`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - `"parApply"`, `"parRapply"`, or `"parCapply"`.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Simplified vector/matrix or `list` [`FlowResult`].
///
/// # Errors
/// Propagates non-matrix `X`, invalid `MARGIN`, or `E1504` `ParallelWorkerFault` errors.
pub fn eval_par_matrix_apply(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    const PAR_M_RESERVED: &[&str] = &["cl", "X", "x", "MARGIN", "FUN", "simplify", "chunk.size"];
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let is_par_apply = name == "parApply";
    let x_val = Vm::arg_by_tag_or_pos(args, if is_par_apply { "X" } else { "x" }, 1)
        .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;

    let (margin, fun_pos, prim_formals): (usize, usize, &[&str]) = if is_par_apply {
        let mv = Vm::arg_by_tag_or_pos(args, "MARGIN", 2)
            .ok_or_else(|| rt_err("argument \"MARGIN\" is missing, with no default"))?;
        let m_i = to_int_vec(mv, warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .unwrap_or(0);
        if m_i != 1 && m_i != 2 {
            return Err(rt_err("'MARGIN' must be 1 or 2 in 'parApply'").into());
        }
        (
            usize::try_from(m_i).unwrap_or(1),
            3,
            &["cl", "X", "MARGIN", "FUN"],
        )
    } else if name == "parRapply" {
        (1, 2, &["cl", "x", "FUN"])
    } else {
        (2, 2, &["cl", "x", "FUN"])
    };

    let fun_raw = Vm::arg_by_tag_or_pos(args, "FUN", fun_pos)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;
    let simplify = opt_tagged_bool(args, "simplify", true)?;
    let (slices, axis_names) = slice_matrix_along_margin(x_val, margin, warns)?;
    let extra_docs = collect_extra_arg_docs(vm, args, PAR_M_RESERVED, prim_formals, env_id);

    let results = run_cluster_element_batches(
        vm,
        ClusterBatchReq {
            cid,
            elems: &slices,
            fun_val: &fun_val,
            extra_docs: &extra_docs,
            contiguous_splits: true,
            env_id,
        },
    )?;
    Ok(EvalOutput::vis(finalize_matrix_apply_results(
        results,
        axis_names,
        simplify,
        is_par_apply,
        warns,
    )?))
}
