// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-core `parallel::` worker clusters, `RDS`-isolated thread pools, and `L'Ecuyer-CMRG` streams.
//!
//! Implements R 4.6 `parallel::` primitives across hexagonal [`ParallelHostPort`], isolated `rayon`
//! worker [`Vm`] instances communicating via thread-safe [`rook_rt_io::RdsDocument`] snapshots,
//! reproducible $2^{127}$ `L'Ecuyer-CMRG` streams, and persistent `PSOCK` / `FORK` clusters.

/// Persistent `PSOCK` / `FORK` cluster lifecycle, state export, `clusterEvalQ`, and `RNG` streams.
///
pub mod cluster_arena;
/// `RDS`-isolated multi-thread worker execution (`mclapply`, `mcmapply`, `par*apply`, `clusterCall`).
///
pub mod exec_workers;

pub use cluster_arena::{
    eval_cluster_apply, eval_cluster_call, eval_cluster_evalq_intrinsic, eval_cluster_export,
    eval_cluster_set_rng_stream, eval_get_default_cluster, eval_make_cluster_builtin,
    eval_print_cluster, eval_set_default_cluster, eval_stop_cluster, resolve_live_cluster_id,
};
pub use exec_workers::{
    eval_mclapply_builtin, eval_mcmapply_builtin, eval_par_lapply_sapply, eval_par_matrix_apply,
};
pub use rook_eval_core::core_types::{
    ClusterWorkerNode, FixedParallelHostAdapter, OsParallelHostAdapter, PARALLEL_BUILTIN_NAMES,
    ParallelClusterArena, ParallelClusterRecord, ParallelHostPort, is_parallel_builtin,
};

use crate::sys_rds_builtins::export_rval_to_rds_doc;
use rook_core::{RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{combine_c, to_int_vec, to_lgl_vec};
use rook_eval_core::ports::VmDomainPorts;
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use rook_rt_io::{RdsDocument, RdsValue};
use rook_rt_stats::{RngCoreState, SessionRng};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Task payload dispatched to an isolated worker [`Vm`].
#[derive(Clone)]
pub(super) enum WorkerTaskPayload {
    /// Evaluate `FUN(elem, extra_args...)` for each `(task_idx, elem_doc)`.
    ApplyBatch {
        /// Serialized callable `FUN`.
        fun_doc: RdsDocument,
        /// Additional evaluated `...` arguments.
        extra_args: Vec<(Option<String>, RdsDocument)>,
        /// `(zero_based_output_slot, serialized_element)` pairs assigned to this worker.
        items: Vec<(usize, RdsDocument)>,
    },
    /// Evaluate `FUN(arg_1, arg_2, ..., MoreArgs...)` for each `(task_idx, tuple_docs)`.
    MapplyBatch {
        /// Serialized callable `FUN`.
        fun_doc: RdsDocument,
        /// Additional `MoreArgs` named/positional list elements.
        more_args: Vec<(Option<String>, RdsDocument)>,
        /// `(zero_based_output_slot, per_input_element_docs)` tuples assigned to this worker.
        tuples: Vec<(usize, Vec<RdsDocument>)>,
    },
    /// Evaluate a quoted R expression inside `.GlobalEnv` on a persistent cluster node (`clusterEvalQ`).
    EvalQuoted {
        /// Serialized language expression.
        expr_doc: RdsDocument,
    },
    /// Evaluate `fun(args...)` once on a persistent cluster node (`clusterCall`).
    CallOnce {
        /// Serialized callable `fun`.
        fun_doc: RdsDocument,
        /// Serialized call arguments.
        call_args: Vec<(Option<String>, RdsDocument)>,
    },
}

/// Complete `Send + Sync` job specification for one isolated worker [`Vm`] execution unit.
#[derive(Clone)]
pub(super) struct WorkerJobSpec {
    /// 1-based worker ID for `E1504` `ParallelWorkerFault` diagnostics.
    pub(super) worker_id: usize,
    /// Inherited parent [`VmDomainPorts`] installed on the isolated worker [`Vm`].
    pub(super) parent_ports: &'static VmDomainPorts,
    /// Initial `.GlobalEnv` bindings hydrated before task execution.
    pub(super) init_globals: BTreeMap<String, RdsDocument>,
    /// Optional `.Random.seed` state installed before task execution.
    pub(super) rng_seed: Option<Vec<RInteger>>,
    /// Payload to evaluate.
    pub(super) payload: WorkerTaskPayload,
    /// Whether to snapshot updated `.GlobalEnv` and `.Random.seed` back to persistent cluster state.
    pub(super) capture_state: bool,
}

/// `Send + Sync` output returned by one completed worker job.
pub(super) struct WorkerJobResult {
    /// 0-based cluster worker slot (`worker_id - 1`).
    pub(super) worker_slot: usize,
    /// Completed `(output_index, serialized_result)` pairs.
    pub(super) outputs: Vec<(usize, RdsDocument)>,
    /// Updated `.GlobalEnv` bindings when `capture_state` was requested.
    pub(super) updated_globals: BTreeMap<String, RdsDocument>,
    /// Updated `.Random.seed` when `capture_state` was requested.
    pub(super) updated_seed: Option<Vec<RInteger>>,
}

/// Formats an [`EvalFlow`] termination inside a worker into [`RookError::ParallelWorkerFault`] (`E1504`).
///
/// # Arguments
/// * `worker_id` - 1-based worker identifier.
/// * `flow` - Unhandled worker [`EvalFlow`].
///
/// # Returns
/// [`RookError::ParallelWorkerFault`].
pub(super) fn worker_flow_to_fault(worker_id: usize, flow: EvalFlow) -> RookError {
    let msg = match flow {
        EvalFlow::Error(e) => e.to_string(),
        EvalFlow::Return(_)
        | EvalFlow::TailCall(_)
        | EvalFlow::Break
        | EvalFlow::Next
        | EvalFlow::ExitingCatch { .. }
        | EvalFlow::RestartJump { .. }
        | EvalFlow::AbortToTopLevel => "unhandled top-level control flow in worker".to_owned(),
    };
    RookError::ParallelWorkerFault {
        worker_id: u32::try_from(worker_id).unwrap_or(0),
        message: msg,
    }
}

/// Partitions `1..=nx` into `min(nx, ncl)` balanced contiguous index chunks (`parallel::splitIndices`).
///
/// # Arguments
/// * `nx` - Number of tasks (`0` returns empty).
/// * `ncl` - Number of workers/chunks (`0` returns empty).
///
/// # Returns
/// Vector of 0-based `(start_inclusive, end_exclusive)` ranges covering `0..nx`.
#[must_use]
pub fn compute_split_ranges(nx: usize, ncl: usize) -> Vec<(usize, usize)> {
    if nx == 0 || ncl == 0 {
        return Vec::new();
    }
    if ncl == 1 {
        return vec![(0, nx)];
    }
    let mut buckets: Vec<Option<(usize, usize)>> = vec![None; ncl];
    for idx in 0..nx {
        let b = idx.saturating_mul(ncl).checked_div(nx).unwrap_or(0);
        for slot in buckets.iter_mut().skip(b).take(1) {
            *slot = Some(match *slot {
                None => (idx, idx.saturating_add(1)),
                Some((st, _)) => (st, idx.saturating_add(1)),
            });
        }
    }
    buckets.into_iter().flatten().collect()
}

/// Evaluates `splitIndices(nx, ncl)` returning a `list` of 1-based integer index vectors.
///
/// # Arguments
/// * `args` - Evaluated arguments.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// `list` of contiguous integer index chunks [`FlowResult`].
///
/// # Errors
/// Propagates integer coercion errors.
pub fn eval_split_indices(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let nx_v = Vm::arg_by_tag_or_pos(args, "nx", 0).unwrap_or(&RVal::Null);
    let ncl_v = Vm::arg_by_tag_or_pos(args, "ncl", 1).unwrap_or(&RVal::Null);
    let nx_i = to_int_vec(nx_v, warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(0);
    let ncl_i = to_int_vec(ncl_v, warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .unwrap_or(0);
    let nx = usize::try_from(nx_i).unwrap_or(0);
    let ncl = usize::try_from(ncl_i).unwrap_or(0);
    let chunks: Vec<RVal> = compute_split_ranges(nx, ncl)
        .into_iter()
        .map(|(st, en)| {
            let ints: Vec<RInteger> = (st..en)
                .map(|idx| {
                    RInteger::from_raw_abi(i32::try_from(idx.saturating_add(1)).unwrap_or(1))
                })
                .collect();
            RVal::int_vec(ints)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::list_with_names(chunks, None)))
}

/// Steps an `"L'Ecuyer-CMRG"` `.Random.seed` vector to the next stream ($2^{127}$) or substream ($2^{76}$).
///
/// # Arguments
/// * `seed_ints` - Source `.Random.seed` [`RInteger`] slice.
/// * `is_substream` - `true` for `nextRNGSubStream` ($2^{76}$), `false` for `nextRNGStream` ($2^{127}$).
///
/// # Returns
/// Stepped `.Random.seed` [`RInteger`] vector.
///
/// # Errors
/// Returns [`RookError::InvalidRngSeedState`] (`E1201`) if `seed_ints` is malformed or not `"L'Ecuyer-CMRG"`.
pub fn step_cmrg_seed_ints(
    seed_ints: &[RInteger],
    is_substream: bool,
) -> RookResult<Vec<RInteger>> {
    let mut rng_state = SessionRng::from_random_seed_ints(seed_ints)?;
    let RngCoreState::LEcuyerCmrg(ref cmrg) = rng_state.core else {
        return Err(RookError::InvalidRngSeedState {
            reason: "nextRNGStream/nextRNGSubStream requires an \"L'Ecuyer-CMRG\" .Random.seed"
                .to_owned(),
        });
    };
    let stepped = if is_substream {
        cmrg.next_substream()
    } else {
        cmrg.next_stream()
    };
    rng_state.core = RngCoreState::LEcuyerCmrg(stepped);
    Ok(rng_state.to_random_seed_ints())
}

/// Dispatches all `parallel::` builtins and `print.SOCKcluster` / `print.cluster`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates argument validation, `E1201` RNG seed, or `E1504` `ParallelWorkerFault` errors.
pub fn eval_parallel_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    if name == "getDefaultCluster" {
        return eval_get_default_cluster(vm);
    }
    if matches!(name, "print.SOCKcluster" | "print.cluster") {
        return eval_print_cluster(vm, args);
    }
    let mut warns = Vec::new();
    let out = match name {
        "detectCores" => eval_detect_cores(vm, args)?,
        "splitIndices" => eval_split_indices(args, &mut warns)?,
        "nextRNGStream" | "nextRNGSubStream" => {
            eval_next_rng_stream(name == "nextRNGSubStream", args, &mut warns)?
        }
        "mc.reset.stream" => eval_mc_reset_stream(vm)?,
        "mclapply" => eval_mclapply_builtin(vm, args, env_id, &mut warns)?,
        "mcmapply" => eval_mcmapply_builtin(vm, args, env_id, &mut warns)?,
        "makeCluster" | "makePSOCKcluster" | "makeForkCluster" => {
            eval_make_cluster_builtin(vm, name, args, &mut warns)?
        }
        "stopCluster" => eval_stop_cluster(vm, args, &mut warns)?,
        "setDefaultCluster" => eval_set_default_cluster(vm, args)?,
        "clusterSetRNGStream" => eval_cluster_set_rng_stream(vm, args, &mut warns)?,
        "clusterExport" => eval_cluster_export(vm, args, env_id)?,
        ".rook_cluster_evalq" => eval_cluster_evalq_intrinsic(vm, args, env_id)?,
        "clusterCall" => eval_cluster_call(vm, args, env_id)?,
        "clusterApply" | "clusterApplyLB" => {
            eval_cluster_apply(vm, name == "clusterApplyLB", args, env_id)?
        }
        "parLapply" | "parSapply" => {
            eval_par_lapply_sapply(vm, name == "parSapply", args, env_id, &mut warns)?
        }
        _ => eval_par_matrix_apply(vm, name, args, env_id, &mut warns)?,
    };
    vm.flush_warnings(warns, env_id)?;
    Ok(out)
}

/// Evaluates `detectCores(all.tests = FALSE, logical = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Detected core count `integer(1)` (`NA_integer_` if unknown).
///
/// # Errors
/// Propagates `all.tests` or `logical` coercion errors.
pub fn eval_detect_cores(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let all_tests = opt_parallel_bool(
        Vm::arg_by_tag_or_pos(args, "all.tests", 0),
        false,
        "all.tests",
    )?;
    let logical = opt_parallel_bool(Vm::arg_by_tag_or_pos(args, "logical", 1), true, "logical")?;
    let ri = vm
        .parallel_host
        .detect_cores(all_tests, logical)
        .and_then(|n| i32::try_from(n).ok())
        .and_then(RInteger::from_finite_i32)
        .unwrap_or(RInteger::NA);
    Ok(EvalOutput::vis(RVal::scalar_int(ri)))
}

/// Evaluates `nextRNGStream(seed)` or `nextRNGSubStream(seed)`.
///
/// # Arguments
/// * `is_substream` - `true` for `nextRNGSubStream`, `false` for `nextRNGStream`.
/// * `args` - Evaluated call arguments.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Stepped `.Random.seed` integer vector [`FlowResult`].
///
/// # Errors
/// Propagates `E1201` invalid RNG seed errors.
pub fn eval_next_rng_stream(
    is_substream: bool,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let seed_v = Vm::arg_by_tag_or_pos(args, "seed", 0).unwrap_or(&RVal::Null);
    let ints = to_int_vec(seed_v, warns)?;
    Ok(EvalOutput::vis(RVal::int_vec(step_cmrg_seed_ints(
        &ints,
        is_substream,
    )?)))
}

/// Evaluates `mc.reset.stream()` latching `.Random.seed` when `"L'Ecuyer-CMRG"` is active.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates `.Random.seed` synchronization errors.
pub fn eval_mc_reset_stream(vm: &mut Vm) -> FlowResult {
    vm.sync_rng_from_global_seed()?;
    vm.mc_stream_seed =
        matches!(vm.rng.core, RngCoreState::LEcuyerCmrg(_)).then(|| vm.rng.to_random_seed_ints());
    Ok(EvalOutput::invis(RVal::Null))
}

/// Generates `count` per-job `.Random.seed` vectors according to `mc_set_seed` and active `RNGkind()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `count` - Number of worker jobs.
/// * `mc_set_seed` - `mc.set.seed` flag.
///
/// # Returns
/// Vector of `count` optional `.Random.seed` integer vectors.
///
/// # Errors
/// Propagates `.Random.seed` synchronization errors.
pub(super) fn build_mc_worker_seeds(
    vm: &mut Vm,
    count: usize,
    mc_set_seed: bool,
) -> RookResult<Vec<Option<Vec<RInteger>>>> {
    vm.sync_rng_from_global_seed()?;
    if !mc_set_seed {
        return Ok(vec![Some(vm.rng.to_random_seed_ints()); count]);
    }
    if let RngCoreState::LEcuyerCmrg(_) = vm.rng.core {
        let mut cur_seed = vm
            .mc_stream_seed
            .clone()
            .unwrap_or_else(|| vm.rng.to_random_seed_ints());
        let mut seeds = Vec::with_capacity(count);
        for _ in 0..count {
            cur_seed = step_cmrg_seed_ints(&cur_seed, false).unwrap_or_default();
            seeds.push(Some(cur_seed.clone()));
        }
        vm.mc_stream_seed = Some(cur_seed);
        return Ok(seeds);
    }
    let base_u32 = u32::try_from(vm.rng.next_u64() & 0xFFFF_FFFF).unwrap_or(0);
    vm.publish_rng_to_global_seed();
    let mut seeds = Vec::with_capacity(count);
    for idx in 0..count {
        let offset = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
        let w_word = base_u32.wrapping_add(offset.wrapping_mul(0x9E37_79B9));
        let mut wrng = vm.rng.clone();
        wrng.set_seed(
            Some(i32::from_ne_bytes(w_word.to_ne_bytes())),
            None,
            None,
            None,
        );
        seeds.push(Some(wrng.to_random_seed_ints()));
    }
    Ok(seeds)
}

/// Extracts a scalar `bool` from `arg_opt`, returning `default` when absent/`NULL`/`MissingArg`.
///
/// # Arguments
/// * `arg_opt` - Optional argument [`RVal`].
/// * `default` - Default boolean value.
/// * `param_name` - Parameter label for diagnostics.
///
/// # Returns
/// Parsed boolean flag.
///
/// # Errors
/// Returns [`RookError::Runtime`] on `NA` or empty logical vector.
pub(super) fn opt_parallel_bool(
    arg_opt: Option<&RVal>,
    default: bool,
    param_name: &str,
) -> RookResult<bool> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default);
    };
    match to_lgl_vec(v)?.first().copied() {
        Some(RLogical::True) => Ok(true),
        Some(RLogical::False) => Ok(false),
        Some(RLogical::Na) | None => Err(rt_err(format!("invalid '{param_name}' argument"))),
    }
}

/// Finds a named argument `tag` in `args` and extracts a validated `bool` (or `default` when absent).
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Exact parameter tag name.
/// * `default` - Fallback boolean when omitted.
///
/// # Returns
/// Validated boolean flag.
///
/// # Errors
/// Returns [`RookError::Runtime`] on `NA` or empty logical vector.
pub(super) fn opt_tagged_bool(
    args: &[(Option<String>, RVal)],
    tag: &str,
    default: bool,
) -> RookResult<bool> {
    let found = args
        .iter()
        .find(|(t, _)| t.as_deref() == Some(tag))
        .map(|(_, v)| v);
    opt_parallel_bool(found, default, tag)
}

/// Validates a positive integer `mc.cores` argument (`>= 1`).
///
/// # Arguments
/// * `arg_opt` - Optional `mc.cores` [`RVal`].
/// * `default_cores` - Fallback core count when omitted.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Validated `mc.cores >= 1`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `mc.cores < 1` or `NA`.
pub(super) fn parse_mc_cores_arg(
    arg_opt: Option<&RVal>,
    default_cores: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<usize> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default_cores.max(1));
    };
    let cores_i = to_int_vec(v, warns)?
        .first()
        .copied()
        .and_then(RInteger::to_finite_i32)
        .filter(|&n| n >= 1)
        .ok_or_else(|| rt_err("'mc.cores' must be >= 1"))?;
    Ok(usize::try_from(cores_i).unwrap_or(1))
}

/// Simplifies a `list` of equal-length atomic results per R's `simplify2array` (`mcmapply`, `parSapply`).
///
/// # Arguments
/// * `elems` - Result elements.
/// * `names` - Optional outer element names.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Simplified atomic vector (`k == 1`), 2-D `k x n` matrix (`k > 1`), or unsimplified `list`.
pub(super) fn simplify_parallel_list(
    elems: Vec<RVal>,
    names: Option<Vec<Option<String>>>,
    warns: &mut Vec<&'static str>,
) -> RVal {
    let first_len = usize::try_from(elems.first().map_or(0, RVal::r_len_u64)).unwrap_or(0);
    let can_simplify = first_len >= 1
        && elems.iter().all(|e| {
            matches!(e, RVal::Atomic(_) | RVal::CompactSeq(..))
                && usize::try_from(e.r_len_u64()).unwrap_or(0) == first_len
        });
    if !can_simplify {
        return RVal::list_with_names(elems, names);
    }

    let n_outer = elems.len();
    if first_len == 1 {
        let pairs: Vec<(Option<String>, RVal)> = elems
            .into_iter()
            .enumerate()
            .map(|(i, v)| (names.as_ref().and_then(|n| n.get(i)).cloned().flatten(), v))
            .collect();
        return combine_c(&pairs, warns).unwrap_or(RVal::Null);
    }

    let row_names = elems
        .first()
        .and_then(RVal::attrs)
        .and_then(|a| a.names.clone());
    let pairs: Vec<(Option<String>, RVal)> = elems.into_iter().map(|v| (None, v)).collect();
    let mut flat = combine_c(&pairs, warns).unwrap_or(RVal::Null);
    let mut cow: u64 = 0;
    let _ = flat.attrs_mut(&mut cow).map(|at| {
        at.names = None;
        at.dim = Some(vec![first_len, n_outer]);
        if row_names.is_some() || names.is_some() {
            at.dimnames = Some(vec![row_names, names]);
        }
    });
    flat
}

/// Exports an [`RVal`] into a thread-safe [`RdsDocument`] snapshot (`NULL` fallback if unserializable).
///
/// # Arguments
/// * `vm` - Source [`Vm`] session.
/// * `val` - Value to snapshot.
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Thread-safe [`RdsDocument`].
pub(super) fn export_doc(vm: &mut Vm, val: &RVal, env_id: u32) -> RdsDocument {
    export_rval_to_rds_doc(vm, val, env_id).unwrap_or(RdsDocument {
        root: RdsValue::Null,
        envs: Vec::new(),
    })
}

/// Collects non-reserved named arguments and unconsumed unnamed positional arguments into [`RdsDocument`] pairs.
///
/// # Arguments
/// * `vm` - Source [`Vm`] session.
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `reserved` - All formal parameter names to skip when named.
/// * `primary_formals` - Positional formal parameter names (`skip_unnamed` = count not supplied by name).
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Serialized `(optional_tag, RdsDocument)` forwarding list.
pub(super) fn collect_extra_arg_docs(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    reserved: &[&str],
    primary_formals: &[&str],
    env_id: u32,
) -> Vec<(Option<String>, RdsDocument)> {
    let skip_unnamed = primary_formals
        .iter()
        .filter(|&&pf| !args.iter().any(|(t, _)| t.as_deref() == Some(pf)))
        .count();
    let mut unnamed_seen = 0_usize;
    let mut out = Vec::new();
    for (tag, val) in args {
        if let Some(t) = tag.as_deref().filter(|s| !s.is_empty()) {
            if !reserved.contains(&t) {
                out.push((Some(t.to_owned()), export_doc(vm, val, env_id)));
            }
        } else {
            unnamed_seen = unnamed_seen.saturating_add(1);
            if unnamed_seen > skip_unnamed {
                out.push((None, export_doc(vm, val, env_id)));
            }
        }
    }
    out
}

/// Snapshots all eager bindings in `vm`'s `.GlobalEnv` (excluding `.Random.seed`) into [`RdsDocument`]s.
///
/// # Arguments
/// * `vm` - Source [`Vm`] session.
///
/// # Returns
/// Map of binding names to thread-safe [`RdsDocument`] snapshots.
pub(super) fn snapshot_global_env_rds(vm: &mut Vm) -> BTreeMap<String, RdsDocument> {
    let pairs: Vec<(String, RVal)> = vm
        .envs
        .get(usize::try_from(Vm::GLOBAL_ENV).unwrap_or(2))
        .map_or_default(|slot| {
            slot.bindings
                .iter()
                .filter_map(|(k, vs)| {
                    if k.as_str() != ".Random.seed"
                        && let VarSlot::Eager(v) = vs
                    {
                        Some((k.clone(), v.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        });
    let mut out = BTreeMap::new();
    for (key, val) in pairs {
        out.insert(key, export_doc(vm, &val, Vm::GLOBAL_ENV));
    }
    out
}

/// Extracts 1-D row (`margin == 1`) or column (`margin == 2`) slices and axis labels from matrix `x_val`.
///
/// Sliced matrix row/column vectors paired with optional axis dimnames.
pub(super) type MatrixMarginSlices = (Vec<RVal>, Option<Vec<Option<String>>>);

/// Extracts row (`margin == 1`) or column (`margin == 2`) slice vectors and axis labels from a 2-D matrix.
///
/// # Arguments
/// * `x_val` - 2-D matrix [`RVal`].
/// * `margin` - `1` for rows, `2` for columns.
/// * `warns` - Subsetting warning accumulator.
///
/// # Returns
/// `(slice_vectors, axis_dimnames)`.
///
/// # Errors
/// Returns runtime error if `dim(x_val)` does not have length `2`.
pub(super) fn slice_matrix_along_margin(
    x_val: &RVal,
    margin: usize,
    warns: &mut Vec<&'static str>,
) -> FlowResult<MatrixMarginSlices> {
    let dims = x_val
        .attrs()
        .and_then(|a| a.dim.clone())
        .filter(|d| d.len() == 2)
        .ok_or_else(|| rt_err("dim(X) must have length 2"))?;
    let count = if margin == 1 {
        dims.first().copied().unwrap_or(0)
    } else {
        dims.get(1).copied().unwrap_or(0)
    };
    let axis_names = x_val
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(margin.saturating_sub(1)))
        .cloned()
        .flatten();
    let orth_names = x_val
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(usize::from(margin == 1)))
        .cloned()
        .flatten();

    let mut slices = Vec::with_capacity(count);
    for k in 1..=count {
        let k_ri = RVal::scalar_int(
            RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1)).unwrap_or(RInteger::ONE),
        );
        let subs = if margin == 1 {
            vec![k_ri, RVal::MissingArg]
        } else {
            vec![RVal::MissingArg, k_ri]
        };
        let mut slice_val = eval_subset_single(x_val, &subs, true, warns).unwrap_or(RVal::Null);
        if let Some(ref orth_nms) = orth_names {
            let mut cow: u64 = 0;
            let _ = slice_val
                .attrs_mut(&mut cow)
                .map(|at| at.names = Some(orth_nms.clone()));
        }
        slices.push(slice_val);
    }
    Ok((slices, axis_names))
}

/// Formats or simplifies the per-slice outputs of `parApply`, `parRapply`, or `parCapply`.
///
/// # Arguments
/// * `results` - Evaluated per-slice values.
/// * `axis_names` - Optional margin names.
/// * `simplify` - `simplify = TRUE` flag.
/// * `is_par_apply` - `true` for `parApply`, `false` for `parRapply`/`parCapply`.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Simplified or `list` [`RVal`].
///
/// # Errors
/// Propagates `combine_c` errors.
pub(super) fn finalize_matrix_apply_results(
    results: Vec<RVal>,
    axis_names: Option<Vec<Option<String>>>,
    simplify: bool,
    is_par_apply: bool,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    if !simplify {
        return Ok(RVal::list_with_names(results, axis_names));
    }
    if is_par_apply {
        return Ok(simplify_parallel_list(results, axis_names, warns));
    }
    let pairs: Vec<(Option<String>, RVal)> = results
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let tag = (v.r_len_u64() == 1)
                .then(|| {
                    axis_names
                        .as_ref()
                        .and_then(|n| n.get(i))
                        .cloned()
                        .flatten()
                })
                .flatten();
            (tag, v)
        })
        .collect();
    if pairs.is_empty() {
        Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Logical(Vec::new()),
            RAttrs::default(),
        ))))
    } else {
        Ok(combine_c(&pairs, warns)?)
    }
}
