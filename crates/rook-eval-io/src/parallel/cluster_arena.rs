// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Persistent `PSOCK` / `FORK` cluster lifecycle, state export, `clusterEvalQ`, and `clusterCall`/`Apply`.

use super::exec_workers::execute_worker_jobs;
use super::{
    ClusterWorkerNode, WorkerJobResult, WorkerJobSpec, WorkerTaskPayload, collect_extra_arg_docs,
    compute_split_ranges, export_doc, snapshot_global_env_rds, step_cmrg_seed_ints,
};
use crate::sys_rds_builtins::import_rds_doc_to_rval;
use rook_core::RInteger;
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_list_elems};
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::RdsDocument;
use rook_rt_stats::{RngAlgorithm, SessionRng};
use std::collections::BTreeMap;

/// Extracts the internal cluster identifier attribute from a `"cluster"` [`RVal`].
///
/// # Arguments
/// * `val` - Candidate `"cluster"` [`RVal`].
///
/// # Returns
/// Optional reference to the integer cluster-id attribute [`RVal`].
fn extract_cluster_id_attr(val: &RVal) -> Option<&RVal> {
    val.attrs().and_then(|a| {
        a.custom
            .get(".rook_cluster_id")
            .or_else(|| a.custom.get("cluster_id"))
    })
}

/// Resolves a cluster argument (`cl` or `getDefaultCluster()` when `cl` is `NULL`) into its live `cluster_id`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `cl_opt` - Optional cluster argument [`RVal`].
///
/// # Returns
/// Validated `cluster_id` in `vm.parallel_clusters.clusters`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if no valid live cluster is supplied or registered.
pub fn resolve_live_cluster_id(vm: &Vm, cl_opt: Option<&RVal>) -> RookResult<u32> {
    let candidate = match cl_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        Some(v) => v,
        None => vm
            .parallel_clusters
            .default_cluster
            .as_ref()
            .ok_or_else(|| rt_err("no cluster 'cl' supplied and none is registered"))?,
    };
    let is_cluster = candidate
        .attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|cl| cl.iter().any(|c| c == "cluster"));
    if !is_cluster {
        return Err(rt_err("not a valid cluster"));
    }
    let mut warns = Vec::new();
    let cid_val =
        extract_cluster_id_attr(candidate).ok_or_else(|| rt_err("corrupt cluster handle"))?;
    let cid_i32 = to_int_vec(cid_val, &mut warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .ok_or_else(|| rt_err("corrupt cluster handle"))?;
    let cid = u32::try_from(cid_i32).unwrap_or(0);
    if !vm.parallel_clusters.clusters.contains_key(&cid) {
        return Err(rt_err("cluster has already been stopped"));
    }
    Ok(cid)
}

/// Evaluates `makeCluster`, `makePSOCKcluster`, and `makeForkCluster`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Cluster constructor name.
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// S3 `c("SOCKcluster", "cluster")` handle [`FlowResult`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on invalid `spec`/`names`/`nnodes` or unknown cluster `type`.
pub fn eval_make_cluster_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let (spec_opt, is_fork) = match name {
        "makeForkCluster" => (Vm::arg_by_tag_or_pos(args, "nnodes", 0), true),
        "makePSOCKcluster" => (Vm::arg_by_tag_or_pos(args, "names", 0), false),
        _ => {
            let sp = Vm::arg_by_tag_or_pos(args, "spec", 0);
            let ty = Vm::arg_by_tag_or_pos(args, "type", 1)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                .map_or_else(
                    || "PSOCK".to_owned(),
                    |v| {
                        to_chr_vec(v)
                            .ok()
                            .and_then(|c| c.first().cloned().flatten())
                            .unwrap_or_default()
                    },
                );
            let fork_flag = match ty.as_str() {
                "PSOCK" | "SOCK" => false,
                "FORK" => true,
                other => return Err(rt_err(format!("unknown cluster type '{other}'")).into()),
            };
            (sp, fork_flag)
        }
    };

    let hosts = resolve_cluster_hosts(vm, spec_opt, warns)?;
    let init_globals = if is_fork {
        snapshot_global_env_rds(vm)
    } else {
        BTreeMap::new()
    };
    let workers: Vec<ClusterWorkerNode> = hosts
        .into_iter()
        .enumerate()
        .map(|(idx, host)| ClusterWorkerNode {
            rank: idx.saturating_add(1),
            host,
            globals: init_globals.clone(),
            rng_seed: None,
        })
        .collect();
    Ok(EvalOutput::vis(
        vm.parallel_clusters.register_cluster(workers),
    ))
}

/// Resolves the worker host list from `spec`/`names`/`nnodes` in `makeCluster`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `spec_opt` - Optional cluster specification [`RVal`].
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Non-empty hostname vector (`"localhost"` repeated for integer counts).
///
/// # Errors
/// Propagates empty or `< 1` node-count errors.
fn resolve_cluster_hosts(
    vm: &Vm,
    spec_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> FlowResult<Vec<String>> {
    match spec_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        None => {
            let detected = vm
                .parallel_host
                .detect_cores(false, true)
                .unwrap_or(1)
                .max(1);
            Ok(vec!["localhost".to_owned(); detected])
        }
        Some(sv) if sv.typeof_str() == "character" => {
            let chrs = to_chr_vec(sv).unwrap_or_default();
            if chrs.is_empty() {
                return Err(rt_err("numeric 'names' must be >= 1 or non-empty character").into());
            }
            Ok(chrs
                .into_iter()
                .map(|c| c.unwrap_or_else(|| "localhost".to_owned()))
                .collect())
        }
        Some(sv) => {
            let n_i = to_int_vec(sv, warns)?
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .filter(|&n| n >= 1)
                .ok_or_else(|| rt_err("numeric 'names' must be >= 1"))?;
            Ok(vec![
                "localhost".to_owned();
                usize::try_from(n_i).unwrap_or(1)
            ])
        }
    }
}

/// Evaluates `stopCluster(cl = NULL)` retiring `cl` and clearing `default_cluster` if matched.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates invalid or already-stopped cluster errors.
pub fn eval_stop_cluster(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    vm.parallel_clusters.clusters.remove(&cid);
    let clear_default = vm
        .parallel_clusters
        .default_cluster
        .as_ref()
        .and_then(extract_cluster_id_attr)
        .and_then(|v| to_int_vec(v, warns).ok())
        .and_then(|v| v.first().copied())
        .and_then(RInteger::to_finite_i32)
        .and_then(|i| u32::try_from(i).ok())
        == Some(cid);
    if clear_default {
        vm.parallel_clusters.default_cluster = None;
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `setDefaultCluster(cl = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates invalid or stopped cluster errors when `cl` is non-`NULL`.
pub fn eval_set_default_cluster(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let cl_arg = Vm::arg_by_tag_or_pos(args, "cl", 0).unwrap_or(&RVal::Null);
    if matches!(cl_arg, RVal::Null) {
        vm.parallel_clusters.default_cluster = None;
    } else {
        let _ = resolve_live_cluster_id(vm, Some(cl_arg))?;
        vm.parallel_clusters.default_cluster = Some(cl_arg.clone());
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `getDefaultCluster()` returning the registered default cluster or `NULL`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// Default cluster [`RVal`] or `NULL`.
///
/// # Errors
/// Infallible.
pub fn eval_get_default_cluster(vm: &Vm) -> FlowResult {
    Ok(EvalOutput::vis(
        vm.parallel_clusters
            .default_cluster
            .clone()
            .unwrap_or(RVal::Null),
    ))
}

/// Evaluates `clusterSetRNGStream(cl = NULL, iseed = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates invalid cluster or invalid `iseed` errors.
pub fn eval_cluster_set_rng_stream(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let iseed_opt = Vm::arg_by_tag_or_pos(args, "iseed", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));

    let mut base_rng = SessionRng::default();
    let s_i = if let Some(sv) = iseed_opt {
        to_int_vec(sv, warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .ok_or_else(|| rt_err("supplied 'iseed' is not a valid integer"))?
    } else {
        vm.sync_rng_from_global_seed()?;
        let s_word = u32::try_from(vm.rng.next_u64() & 0xFFFF_FFFF).unwrap_or(0);
        vm.publish_rng_to_global_seed();
        i32::from_ne_bytes(s_word.to_ne_bytes())
    };
    base_rng.set_seed(Some(s_i), Some(RngAlgorithm::LEcuyerCmrg), None, None);

    let mut cur_seed = base_rng.to_random_seed_ints();
    let _ = vm.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
        for (w_idx, worker) in rec.workers.iter_mut().enumerate() {
            if w_idx > 0 {
                cur_seed = step_cmrg_seed_ints(&cur_seed, false).unwrap_or_default();
            }
            worker.rng_seed = Some(cur_seed.clone());
        }
    });
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `clusterExport(cl = NULL, varlist, envir = .GlobalEnv)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates unbound variable or invalid `envir` errors.
pub fn eval_cluster_export(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let varlist_val = Vm::arg_by_tag_or_pos(args, "varlist", 1)
        .ok_or_else(|| rt_err("argument \"varlist\" is missing, with no default"))?;
    let src_env = match Vm::arg_by_tag_or_pos(args, "envir", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        None => Vm::GLOBAL_ENV,
        Some(RVal::Env(eid)) => *eid,
        Some(_) => return Err(rt_err("invalid 'envir' argument").into()),
    };

    let names = to_chr_vec(varlist_val)?;
    let mut exported = Vec::with_capacity(names.len());
    for nm_opt in names {
        let nm = nm_opt.ok_or_else(|| rt_err("NA in 'varlist'"))?;
        let val = vm.lookup_var(src_env, &nm, false)?;
        exported.push((nm, export_doc(vm, &val, env_id)));
    }

    let _ = vm.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
        for worker in &mut rec.workers {
            for (nm, doc) in &exported {
                worker.globals.insert(nm.clone(), doc.clone());
            }
        }
    });
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `.rook_cluster_evalq(cl, quoted_expr)` across all workers in parallel and persists state.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - `[cl, quoted_expr]`.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `list` of per-worker evaluation results [`FlowResult`].
///
/// # Errors
/// Propagates invalid cluster or `E1504` `ParallelWorkerFault`.
pub fn eval_cluster_evalq_intrinsic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, args.first().map(|(_, v)| v))?;
    let expr_doc = export_doc(vm, args.get(1).map_or(&RVal::Null, |(_, v)| v), env_id);
    let parent_ports = vm.domain_ports;

    let jobs: Vec<WorkerJobSpec> = vm
        .parallel_clusters
        .clusters
        .get(&cid)
        .map_or_default(|rec| {
            rec.workers
                .iter()
                .map(|w| WorkerJobSpec {
                    worker_id: w.rank,
                    parent_ports,
                    init_globals: w.globals.clone(),
                    rng_seed: w.rng_seed.clone(),
                    payload: WorkerTaskPayload::EvalQuoted {
                        expr_doc: expr_doc.clone(),
                    },
                    capture_state: true,
                })
                .collect()
        });

    let n_workers = jobs.len();
    let completed = execute_worker_jobs(jobs, n_workers > 1)?;
    let out_list = commit_cluster_results(vm, cid, n_workers, completed, env_id);
    Ok(EvalOutput::vis(RVal::list_with_names(out_list, None)))
}

/// Evaluates `clusterCall(cl = NULL, fun, ...)` across all workers in parallel and persists state.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `list` of per-worker return values [`FlowResult`].
///
/// # Errors
/// Propagates invalid cluster, unbound `fun`, or `E1504` `ParallelWorkerFault`.
pub fn eval_cluster_call(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let fun_raw = Vm::arg_by_tag_or_pos(args, "fun", 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"fun\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;
    let fun_doc = export_doc(vm, &fun_val, env_id);
    let call_docs = collect_extra_arg_docs(vm, args, &["cl", "fun"], &["cl", "fun"], env_id);
    let parent_ports = vm.domain_ports;

    let jobs: Vec<WorkerJobSpec> = vm
        .parallel_clusters
        .clusters
        .get(&cid)
        .map_or_default(|rec| {
            rec.workers
                .iter()
                .map(|w| WorkerJobSpec {
                    worker_id: w.rank,
                    parent_ports,
                    init_globals: w.globals.clone(),
                    rng_seed: w.rng_seed.clone(),
                    payload: WorkerTaskPayload::CallOnce {
                        fun_doc: fun_doc.clone(),
                        call_args: call_docs.clone(),
                    },
                    capture_state: true,
                })
                .collect()
        });

    let n_workers = jobs.len();
    let completed = execute_worker_jobs(jobs, n_workers > 1)?;
    let out_list = commit_cluster_results(vm, cid, n_workers, completed, env_id);
    Ok(EvalOutput::vis(RVal::list_with_names(out_list, None)))
}

/// Evaluates `clusterApply(cl = NULL, x, fun, ...)` and `clusterApplyLB(cl = NULL, x, fun, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `_load_balanced` - `true` for `clusterApplyLB`, `false` for `clusterApply`.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Result `list` [`FlowResult`].
///
/// # Errors
/// Propagates cluster, callable, or `E1504` `ParallelWorkerFault` errors.
pub fn eval_cluster_apply(
    vm: &mut Vm,
    _load_balanced: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cid = resolve_live_cluster_id(vm, Vm::arg_by_tag_or_pos(args, "cl", 0))?;
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 1)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let fun_raw = Vm::arg_by_tag_or_pos(args, "fun", 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"fun\" is missing, with no default"))?;
    let fun_val = vm.resolve_fun_arg(fun_raw, env_id)?;
    let extra_docs =
        collect_extra_arg_docs(vm, args, &["cl", "x", "fun"], &["cl", "x", "fun"], env_id);
    let elems = to_list_elems(x_val)?;
    let out = run_cluster_element_batches(
        vm,
        ClusterBatchReq {
            cid,
            elems: &elems,
            fun_val: &fun_val,
            extra_docs: &extra_docs,
            contiguous_splits: false,
            env_id,
        },
    )?;
    Ok(EvalOutput::vis(RVal::list_with_names(out, None)))
}

/// Request descriptor for [`run_cluster_element_batches`].
#[derive(Clone, Copy)]
pub(super) struct ClusterBatchReq<'a> {
    /// Target live cluster ID.
    pub(super) cid: u32,
    /// Sliced input elements to distribute.
    pub(super) elems: &'a [RVal],
    /// Resolved callable `FUN` / `fun`.
    pub(super) fun_val: &'a RVal,
    /// Serialized forwarded `...` arguments.
    pub(super) extra_docs: &'a [(Option<String>, RdsDocument)],
    /// `true` for contiguous `splitIndices` (`parLapply`), `false` for round-robin (`clusterApply*`).
    pub(super) contiguous_splits: bool,
    /// Caller lexical environment ID.
    pub(super) env_id: u32,
}

/// Shared cluster batch dispatcher powering `clusterApply`, `clusterApplyLB`, and `par*apply`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `req` - [`ClusterBatchReq`] batch specification.
///
/// # Returns
/// Ordered `Vec<RVal>` of evaluated results.
///
/// # Errors
/// Propagates `E1504` `ParallelWorkerFault` errors.
pub(super) fn run_cluster_element_batches(
    vm: &mut Vm,
    req: ClusterBatchReq<'_>,
) -> FlowResult<Vec<RVal>> {
    if req.elems.is_empty() {
        return Ok(Vec::new());
    }
    let fun_doc = export_doc(vm, req.fun_val, req.env_id);
    let elem_docs: Vec<RdsDocument> = req
        .elems
        .iter()
        .map(|el| export_doc(vm, el, req.env_id))
        .collect();

    let n_workers = vm
        .parallel_clusters
        .clusters
        .get(&req.cid)
        .map_or(1, |r| r.workers.len().max(1));
    let mut per_worker_items: Vec<Vec<(usize, RdsDocument)>> = vec![Vec::new(); n_workers];
    if req.contiguous_splits {
        for (w_idx, (st, en)) in compute_split_ranges(elem_docs.len(), n_workers)
            .into_iter()
            .enumerate()
        {
            for bucket in per_worker_items.iter_mut().skip(w_idx).take(1) {
                for (offset, d) in elem_docs
                    .iter()
                    .skip(st)
                    .take(en.saturating_sub(st))
                    .enumerate()
                {
                    bucket.push((st.saturating_add(offset), d.clone()));
                }
            }
        }
    } else {
        for (idx, d) in elem_docs.into_iter().enumerate() {
            let w_idx = idx.checked_rem(n_workers).unwrap_or(0);
            for bucket in per_worker_items.iter_mut().skip(w_idx).take(1) {
                bucket.push((idx, d.clone()));
            }
        }
    }

    let parent_ports = vm.domain_ports;
    let jobs: Vec<WorkerJobSpec> =
        vm.parallel_clusters
            .clusters
            .get(&req.cid)
            .map_or_default(|rec| {
                rec.workers
                    .iter()
                    .enumerate()
                    .filter_map(|(w_idx, w)| {
                        let items = per_worker_items.get(w_idx).cloned().unwrap_or_default();
                        (!items.is_empty()).then(|| WorkerJobSpec {
                            worker_id: w.rank,
                            parent_ports,
                            init_globals: w.globals.clone(),
                            rng_seed: w.rng_seed.clone(),
                            payload: WorkerTaskPayload::ApplyBatch {
                                fun_doc: fun_doc.clone(),
                                extra_args: req.extra_docs.to_vec(),
                                items,
                            },
                            capture_state: true,
                        })
                    })
                    .collect()
            });

    let completed = execute_worker_jobs(jobs.clone(), jobs.len() > 1)?;
    Ok(commit_cluster_results(
        vm,
        req.cid,
        req.elems.len(),
        completed,
        req.env_id,
    ))
}

/// Commits updated persistent worker globals/seeds for cluster `cid` and hydrates indexed results.
///
/// # Arguments
/// * `vm` - Parent [`Vm`] session.
/// * `cid` - Cluster ID.
/// * `out_len` - Output list length.
/// * `completed` - Completed worker results.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Ordered `Vec<RVal>` of length `out_len`.
pub(super) fn commit_cluster_results(
    vm: &mut Vm,
    cid: u32,
    out_len: usize,
    completed: Vec<WorkerJobResult>,
    env_id: u32,
) -> Vec<RVal> {
    let mut ordered = vec![RVal::Null; out_len];
    let mut worker_updates = Vec::with_capacity(completed.len());
    for job_out in completed {
        for (idx, doc) in job_out.outputs {
            let val = import_rds_doc_to_rval(vm, &doc, env_id).unwrap_or(RVal::Null);
            for dst in ordered.iter_mut().skip(idx).take(1) {
                dst.clone_from(&val);
            }
        }
        worker_updates.push((
            job_out.worker_slot,
            job_out.updated_globals,
            job_out.updated_seed,
        ));
    }
    let _ = vm.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
        for (slot, g, s) in worker_updates {
            for w in rec.workers.iter_mut().skip(slot).take(1) {
                w.globals.clone_from(&g);
                w.rng_seed.clone_from(&s);
            }
        }
    });
    ordered
}

/// Evaluates `print.SOCKcluster(x)` and `print.cluster(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Invisible `x`.
///
/// # Errors
/// Infallible.
pub fn eval_print_cluster(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let n_nodes = x.r_len_u64();
    let host_opt = if let RVal::List(lb) = &x
        && let Some(RVal::List(n0)) = lb.elems.first()
    {
        n0.elems
            .first()
            .and_then(|hv| to_chr_vec(hv).ok())
            .and_then(|v| v.first().cloned().flatten())
    } else {
        None
    };
    let host = host_opt.as_deref().unwrap_or("localhost");
    vm.emit_stdout_str(&format!(
        "socket cluster with {n_nodes} nodes on host '{host}'\n"
    ));
    Ok(EvalOutput::invis(x))
}
