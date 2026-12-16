// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Multi-core `parallel::` worker clusters and `L'Ecuyer-CMRG` stream engine.
//!
//! Implements clean-room R 4.6 `parallel::` primitives:
//! - Hexagonal [`ParallelHostPort`] (`detectCores(all.tests, logical)`) with [`OsParallelHostAdapter`]
//!   and virtualized [`FixedParallelHostAdapter`].
//! - Multi-core `mclapply` and `mcmapply` transferring thread-safe [`rook_rt::RdsDocument`] snapshots
//!   across isolated `rayon` worker [`Vm`] instances (zero shared mutable `Rc` state, running natively
//!   on Linux, macOS, and Windows `MSVC`!).
//! - Reproducible `L'Ecuyer-CMRG` stream stepping (`nextRNGStream`, `nextRNGSubStream`,
//!   `mc.reset.stream`, `clusterSetRNGStream`).
//! - Persistent `PSOCK` / `FORK` worker clusters (`makeCluster`, `makePSOCKcluster`,
//!   `makeForkCluster`, `stopCluster`, `setDefaultCluster`, `getDefaultCluster`, `clusterExport`,
//!   `clusterEvalQ`, `clusterCall`, `clusterApply`, `clusterApplyLB`, `parLapply`, `parSapply`,
//!   `parApply`, `parRapply`, `parCapply`, `splitIndices`).

use crate::coerce::{combine_c, to_chr_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::subset::eval_subset_single;
use crate::sys_rds_builtins::{export_rval_to_rds_doc, import_rds_doc_to_rval};
use crate::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use crate::vm::{VarSlot, Vm};
use rook_core::{RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_rt::{RdsDocument, RngAlgorithm, RngCoreState, SessionRng, slice_get_copy};
use std::collections::BTreeMap;
use std::rc::Rc;

#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

// =============================================================================
// 1. Hexagonal `ParallelHostPort` (`detectCores`)
// =============================================================================

/// Intrinsic builtin names exported by `parallel::` and dispatched by [`Vm::eval_parallel_builtin`].
pub const PARALLEL_BUILTIN_NAMES: &[&str] = &[
    "detectCores",
    "splitIndices",
    "nextRNGStream",
    "nextRNGSubStream",
    "mc.reset.stream",
    "mclapply",
    "mcmapply",
    "makeCluster",
    "makePSOCKcluster",
    "makeForkCluster",
    "stopCluster",
    "setDefaultCluster",
    "getDefaultCluster",
    "clusterSetRNGStream",
    "clusterExport",
    "clusterCall",
    "clusterApply",
    "clusterApplyLB",
    "parLapply",
    "parSapply",
    "parApply",
    "parRapply",
    "parCapply",
    "print.SOCKcluster",
    "print.cluster",
];

/// Returns `true` when `name` is handled by [`Vm::eval_parallel_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` is a `parallel::` intrinsic or `.rook_cluster_evalq`.
#[must_use]
pub fn is_parallel_builtin(name: &str) -> bool {
    name == ".rook_cluster_evalq" || PARALLEL_BUILTIN_NAMES.contains(&name)
}

/// Hexagonal port reporting logical and physical CPU core counts to `parallel::detectCores`.
pub trait ParallelHostPort {
    /// Queries available CPU core count.
    ///
    /// # Arguments
    /// * `all_tests` - Whether `all.tests = TRUE` platform fallback probes were requested.
    /// * `logical` - `true` for logical hardware threads, `false` for physical cores.
    ///
    /// # Returns
    /// `Some(count)` when known, or `None` (`NA_integer_` in R).
    fn detect_cores(&self, all_tests: bool, logical: bool) -> Option<usize>;
}

/// Production host [`ParallelHostPort`] querying `std::thread::available_parallelism()`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsParallelHostAdapter;

impl ParallelHostPort for OsParallelHostAdapter {
    /// Queries host parallelism via `std::thread::available_parallelism()`.
    ///
    /// # Arguments
    /// * `_all_tests` - Platform probe flag (unused; `available_parallelism` is authoritative).
    /// * `logical` - `true` for logical threads, `false` for physical core estimate (`ceil(n / 2)`).
    ///
    /// # Returns
    /// Positive core count wrapped in `Some`.
    fn detect_cores(&self, _all_tests: bool, logical: bool) -> Option<usize> {
        let n = std::thread::available_parallelism().map_or(1, core::num::NonZeroUsize::get);
        Some(if logical { n } else { n.div_ceil(2) })
    }
}

/// Deterministic virtualized [`ParallelHostPort`] for unit tests and in-memory sandboxes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FixedParallelHostAdapter {
    /// Logical hardware thread count (`None` -> `NA_integer_`).
    pub logical_cores: Option<usize>,
    /// Physical core count (`None` -> `NA_integer_`).
    pub physical_cores: Option<usize>,
}

impl FixedParallelHostAdapter {
    /// Constructs a [`FixedParallelHostAdapter`] with explicit `(logical_cores, physical_cores)`.
    ///
    /// # Arguments
    /// * `logical_cores` - Logical core count (`None` simulates unknown/`NA_integer_`).
    /// * `physical_cores` - Physical core count (`None` simulates unknown/`NA_integer_`).
    ///
    /// # Returns
    /// Configured [`FixedParallelHostAdapter`].
    #[must_use]
    pub const fn new(logical_cores: Option<usize>, physical_cores: Option<usize>) -> Self {
        Self {
            logical_cores,
            physical_cores,
        }
    }

    /// Constructs a single-core (`1` logical, `1` physical) deterministic adapter.
    ///
    /// # Returns
    /// Single-core [`FixedParallelHostAdapter`].
    #[must_use]
    pub const fn single_core() -> Self {
        Self {
            logical_cores: Some(1),
            physical_cores: Some(1),
        }
    }
}

impl ParallelHostPort for FixedParallelHostAdapter {
    /// Returns the configured logical or physical core count.
    ///
    /// # Arguments
    /// * `_all_tests` - Platform probe flag.
    /// * `logical` - `true` returns `self.logical_cores`, `false` returns `self.physical_cores`.
    ///
    /// # Returns
    /// Configured `Option<usize>`.
    fn detect_cores(&self, _all_tests: bool, logical: bool) -> Option<usize> {
        if logical {
            self.logical_cores
        } else {
            self.physical_cores
        }
    }
}

// =============================================================================
// 2. Persistent Worker Cluster Arena (`PSOCK` / `FORK`)
// =============================================================================

/// Persistent state for a single worker node inside a [`ParallelClusterRecord`].
#[derive(Debug, Clone)]
pub struct ClusterWorkerNode {
    /// 1-based worker rank (`1..=nnodes`).
    pub rank: usize,
    /// Hostname label (`"localhost"`, etc.).
    pub host: String,
    /// Persistent `.GlobalEnv` bindings serialized as thread-safe [`RdsDocument`] values.
    pub globals: BTreeMap<String, RdsDocument>,
    /// Persistent worker `.Random.seed` vector (`Some` after `clusterSetRNGStream` or RNG draw).
    pub rng_seed: Option<Vec<RInteger>>,
}

/// Live cluster entry stored in `Vm::parallel_clusters`.
#[derive(Debug, Clone)]
pub struct ParallelClusterRecord {
    /// Unique 1-based cluster handle ID.
    pub id: u32,
    /// Ordered worker nodes (`len >= 1`).
    pub workers: Vec<ClusterWorkerNode>,
}

/// Arena of active `parallel::` worker clusters and default cluster registration on [`Vm`].
#[derive(Debug, Clone, Default)]
pub struct ParallelClusterArena {
    /// Next 1-based cluster ID counter.
    pub next_cluster_id: u32,
    /// Live clusters keyed by `cluster_id`.
    pub clusters: BTreeMap<u32, ParallelClusterRecord>,
    /// Optional default cluster R object (`setDefaultCluster` / `getDefaultCluster`).
    pub default_cluster: Option<RVal>,
}

impl ParallelClusterArena {
    /// Allocates and registers a new cluster with `workers`, returning its S3 `"SOCKcluster"` [`RVal`].
    ///
    /// # Arguments
    /// * `workers` - Non-empty worker state vector.
    ///
    /// # Returns
    /// S3 `c("SOCKcluster", "cluster")` list [`RVal`] of `"SOCKnode"` entries.
    pub fn register_cluster(&mut self, workers: Vec<ClusterWorkerNode>) -> RVal {
        self.next_cluster_id = self.next_cluster_id.saturating_add(1);
        let cid = self.next_cluster_id;
        let cid_int =
            RInteger::from_finite_i32(i32::try_from(cid).unwrap_or(1)).unwrap_or(RInteger::ONE);
        let node_vals: Vec<RVal> = workers
            .iter()
            .map(|w| {
                let rank_i = RInteger::from_finite_i32(i32::try_from(w.rank).unwrap_or(1))
                    .unwrap_or(RInteger::ONE);
                RVal::List(Rc::new(ListBox {
                    elems: vec![
                        RVal::scalar_str(w.host.clone()),
                        RVal::scalar_int(rank_i),
                        RVal::scalar_int(cid_int),
                    ],
                    is_pairlist: false,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names: Some(vec![
                            Some("host".to_owned()),
                            Some("rank".to_owned()),
                            Some("cluster_id".to_owned()),
                        ]),
                        class: Some(vec!["SOCKnode".to_owned()]),
                        ..RAttrs::default()
                    },
                }))
            })
            .collect();

        self.clusters
            .insert(cid, ParallelClusterRecord { id: cid, workers });

        let mut custom = BTreeMap::new();
        custom.insert("cluster_id".to_owned(), RVal::scalar_int(cid_int));
        RVal::List(Rc::new(ListBox {
            elems: node_vals,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                class: Some(vec!["SOCKcluster".to_owned(), "cluster".to_owned()]),
                custom,
                ..RAttrs::default()
            },
        }))
    }
}

// =============================================================================
// 3. `splitIndices` & `L'Ecuyer-CMRG` Stream Helpers
// =============================================================================

/// Partitions `1..=nx` into `min(nx, ncl)` balanced contiguous 1-based index chunks (`parallel::splitIndices`).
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
    // Exact R `splitIndices(nx, ncl)` formula: element `i` (`0..nx`) belongs to bucket `floor(i * ncl / nx)`.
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

/// Steps an `"L'Ecuyer-CMRG"` `.Random.seed` integer vector to the next stream (`2^127`) or substream (`2^76`).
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

// =============================================================================
// 4. Thread-Safe `rayon` Worker Job Execution (Zero Shared `Rc`!)
// =============================================================================

/// Task payload dispatched to an isolated worker [`Vm`].
#[derive(Clone)]
enum WorkerTaskPayload {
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

/// Complete `Send + Sync` job specification for one worker execution unit.
#[derive(Clone)]
struct WorkerJobSpec {
    /// 1-based worker ID for `E1504` `ParallelWorkerFault` diagnostics.
    worker_id: usize,
    /// Initial `.GlobalEnv` bindings hydrated before task execution.
    init_globals: BTreeMap<String, RdsDocument>,
    /// Optional `.Random.seed` state installed before task execution.
    rng_seed: Option<Vec<RInteger>>,
    /// Payload to evaluate.
    payload: WorkerTaskPayload,
    /// Whether to snapshot updated `.GlobalEnv` and `.Random.seed` back to persistent cluster state.
    capture_state: bool,
}

/// `Send + Sync` output returned by one completed worker job.
struct WorkerJobResult {
    /// 0-based cluster worker slot (`worker_id - 1`).
    worker_slot: usize,
    /// Completed `(output_index, serialized_result)` pairs.
    outputs: Vec<(usize, RdsDocument)>,
    /// Updated `.GlobalEnv` bindings when `capture_state` was requested.
    updated_globals: BTreeMap<String, RdsDocument>,
    /// Updated `.Random.seed` when `capture_state` was requested.
    updated_seed: Option<Vec<RInteger>>,
}

/// Formats an [`EvalFlow`] termination inside a worker into a [`RookError::ParallelWorkerFault`] (`E1504`).
///
/// # Arguments
/// * `worker_id` - 1-based worker identifier.
/// * `flow` - Unhandled worker [`EvalFlow`].
///
/// # Returns
/// [`RookError::ParallelWorkerFault`].
fn worker_flow_to_fault(worker_id: usize, flow: EvalFlow) -> RookError {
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

/// Exports an [`RVal`] into a thread-safe [`RdsDocument`] snapshot (`NULL` fallback if unserializable).
///
/// # Arguments
/// * `vm` - Source [`Vm`].
/// * `val` - Value to snapshot.
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Thread-safe [`RdsDocument`].
fn export_doc(vm: &mut Vm, val: &RVal, env_id: u32) -> RdsDocument {
    export_rval_to_rds_doc(vm, val, env_id).unwrap_or(RdsDocument {
        root: rook_rt::RdsValue::Null,
        envs: Vec::new(),
    })
}

/// Collects non-reserved named arguments and unconsumed unnamed positional arguments into [`RdsDocument`] pairs.
///
/// # Arguments
/// * `vm` - Source [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `reserved` - All formal parameter names to skip when named.
/// * `primary_formals` - Positional formal parameter names (`skip_unnamed` = count not supplied by name).
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Serialized `(optional_tag, RdsDocument)` forwarding list.
fn collect_extra_arg_docs(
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
/// * `vm` - Source [`Vm`].
///
/// # Returns
/// Map of binding names to thread-safe [`RdsDocument`] snapshots.
fn snapshot_global_env_rds(vm: &mut Vm) -> BTreeMap<String, RdsDocument> {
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
        let doc = export_doc(vm, &val, Vm::GLOBAL_ENV);
        out.insert(key, doc);
    }
    out
}

/// Executes a single [`WorkerJobSpec`] inside a fresh isolated [`Vm`] instance.
///
/// # Arguments
/// * `job` - Thread-safe worker job specification.
///
/// # Returns
/// Completed [`WorkerJobResult`].
///
/// # Errors
/// Returns [`RookError::ParallelWorkerFault`] (`E1504`) if worker R evaluation raises an error.
#[allow(clippy::too_many_lines)]
fn run_isolated_worker_job(job: WorkerJobSpec) -> RookResult<WorkerJobResult> {
    let mut vm = Vm::with_in_memory_io(Vec::new());
    for (name, doc) in &job.init_globals {
        let hydrated = import_rds_doc_to_rval(&mut vm, doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
        vm.set_var(Vm::GLOBAL_ENV, name.clone(), hydrated);
    }
    if let Some(ref seed_ints) = job.rng_seed {
        vm.rng = SessionRng::from_random_seed_ints(seed_ints).unwrap_or_default();
        vm.publish_rng_to_global_seed();
    }

    let mut outputs = Vec::new();
    match job.payload {
        WorkerTaskPayload::ApplyBatch {
            fun_doc,
            extra_args,
            items,
        } => {
            let fun_val =
                import_rds_doc_to_rval(&mut vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let mut hydrated_extras = Vec::with_capacity(extra_args.len());
            for (tag, edoc) in &extra_args {
                let ev =
                    import_rds_doc_to_rval(&mut vm, edoc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                hydrated_extras.push((tag.clone(), ev));
            }
            for (out_idx, item_doc) in items {
                let elem = import_rds_doc_to_rval(&mut vm, &item_doc, Vm::GLOBAL_ENV)
                    .unwrap_or(RVal::Null);
                let mut call_args = Vec::with_capacity(hydrated_extras.len().saturating_add(1));
                call_args.push((None, elem));
                call_args.extend(hydrated_extras.clone());
                let res_val = vm
                    .invoke_evaluated_callable(fun_val.clone(), call_args, Vm::GLOBAL_ENV)
                    .map_err(|f| worker_flow_to_fault(job.worker_id, f))?
                    .value;
                outputs.push((out_idx, export_doc(&mut vm, &res_val, Vm::GLOBAL_ENV)));
            }
        }
        WorkerTaskPayload::MapplyBatch {
            fun_doc,
            more_args,
            tuples,
        } => {
            let fun_val =
                import_rds_doc_to_rval(&mut vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let mut hydrated_more = Vec::with_capacity(more_args.len());
            for (tag, mdoc) in &more_args {
                let mv =
                    import_rds_doc_to_rval(&mut vm, mdoc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                hydrated_more.push((tag.clone(), mv));
            }
            for (out_idx, tup_docs) in tuples {
                let mut call_args =
                    Vec::with_capacity(tup_docs.len().saturating_add(hydrated_more.len()));
                for tdoc in &tup_docs {
                    let tv =
                        import_rds_doc_to_rval(&mut vm, tdoc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                    call_args.push((None, tv));
                }
                call_args.extend(hydrated_more.clone());
                let res_val = vm
                    .invoke_evaluated_callable(fun_val.clone(), call_args, Vm::GLOBAL_ENV)
                    .map_err(|f| worker_flow_to_fault(job.worker_id, f))?
                    .value;
                outputs.push((out_idx, export_doc(&mut vm, &res_val, Vm::GLOBAL_ENV)));
            }
        }
        WorkerTaskPayload::EvalQuoted { expr_doc } => {
            let expr_val =
                import_rds_doc_to_rval(&mut vm, &expr_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let res_val = vm
                .eval_expr(&expr_val, Vm::GLOBAL_ENV)
                .map_err(|f| worker_flow_to_fault(job.worker_id, f))?
                .value;
            outputs.push((
                job.worker_id.saturating_sub(1),
                export_doc(&mut vm, &res_val, Vm::GLOBAL_ENV),
            ));
        }
        WorkerTaskPayload::CallOnce { fun_doc, call_args } => {
            let fun_val =
                import_rds_doc_to_rval(&mut vm, &fun_doc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
            let mut hydrated_args = Vec::with_capacity(call_args.len());
            for (tag, adoc) in &call_args {
                let av =
                    import_rds_doc_to_rval(&mut vm, adoc, Vm::GLOBAL_ENV).unwrap_or(RVal::Null);
                hydrated_args.push((tag.clone(), av));
            }
            let res_val = vm
                .invoke_evaluated_callable(fun_val, hydrated_args, Vm::GLOBAL_ENV)
                .map_err(|f| worker_flow_to_fault(job.worker_id, f))?
                .value;
            outputs.push((
                job.worker_id.saturating_sub(1),
                export_doc(&mut vm, &res_val, Vm::GLOBAL_ENV),
            ));
        }
    }

    let (updated_globals, updated_seed) = if job.capture_state {
        let _ = vm.sync_rng_from_global_seed();
        let g = snapshot_global_env_rds(&mut vm);
        let s = Some(vm.rng.to_random_seed_ints());
        (g, s)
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

/// Executes `jobs` across `rayon` worker threads when `parallel_threads && jobs.len() > 1` (or sequentially when `1` core / `wasm32`).
///
/// # Arguments
/// * `jobs` - Prepared worker job specifications.
/// * `parallel_threads` - Whether multi-threaded `rayon` execution is enabled.
///
/// # Returns
/// Completed [`WorkerJobResult`] vector in job order.
///
/// # Errors
/// Propagates the first [`RookError::ParallelWorkerFault`] encountered.
fn execute_worker_jobs(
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

    let mut out = Vec::with_capacity(raw_results.len());
    for res in raw_results {
        out.push(res?);
    }
    Ok(out)
}

// =============================================================================
// 5. `Vm` Builtin Dispatch for `parallel::`
// =============================================================================

/// Extracts `Some(&Rc<ListBox>)` when `val` is [`RVal::List`], or `None` for all other variants.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Optional reference to the underlying [`Rc<ListBox>`].
#[inline]
const fn as_list_rc(val: &RVal) -> Option<&Rc<ListBox>> {
    match val {
        RVal::List(rc) => Some(rc),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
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
fn opt_parallel_bool(arg_opt: Option<&RVal>, default: bool, param_name: &str) -> RookResult<bool> {
    let Some(v) = arg_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(default);
    };
    match to_lgl_vec(v)?.first().copied() {
        Some(RLogical::True) => Ok(true),
        Some(RLogical::False) => Ok(false),
        Some(RLogical::Na) | None => Err(rt_err(format!("invalid '{param_name}' argument"))),
    }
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
fn parse_mc_cores_arg(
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
        .ok_or_else(|| rt_err("'mc.cores' must be >= 1"))?;
    if cores_i < 1 {
        return Err(rt_err("'mc.cores' must be >= 1"));
    }
    Ok(usize::try_from(cores_i).unwrap_or(1))
}

/// Simplifies a `list` of equal-length atomic results per R's `simplify2array` (`sapply` / `mcmapply` / `parSapply`).
///
/// # Arguments
/// * `elems` - Result elements.
/// * `names` - Optional outer element names.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Simplified atomic vector (when common length `== 1`), 2-D `k x n` matrix (when common length `k > 1`),
/// or unsimplified `list` (when empty, heterogeneous lengths, or non-atomic).
fn simplify_parallel_list(
    elems: Vec<RVal>,
    names: Option<Vec<Option<String>>>,
    warns: &mut Vec<&'static str>,
) -> RVal {
    if elems.is_empty() {
        return RVal::list_with_names(elems, names);
    }
    let all_atomic = elems
        .iter()
        .all(|e| matches!(e, RVal::Atomic(_) | RVal::CompactSeq(..)));
    let first_len = usize::try_from(elems.first().map_or(0, RVal::r_len_u64)).unwrap_or(0);
    let same_len = first_len >= 1
        && elems
            .iter()
            .all(|e| usize::try_from(e.r_len_u64()).unwrap_or(0) == first_len);
    if !all_atomic || !same_len {
        return RVal::list_with_names(elems, names);
    }

    let n_outer = elems.len();
    if first_len == 1 {
        let pairs: Vec<(Option<String>, RVal)> = elems
            .into_iter()
            .enumerate()
            .map(|(i, v)| {
                let tag = names.as_ref().and_then(|n| n.get(i)).cloned().flatten();
                (tag, v)
            })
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

impl Vm {
    /// Replaces the session's [`ParallelHostPort`] adapter (for virtualized core-count testing).
    ///
    /// # Arguments
    /// * `port` - Boxed [`ParallelHostPort`] implementation.
    pub fn set_parallel_host(&mut self, port: Box<dyn ParallelHostPort>) {
        self.parallel_host = port;
    }

    /// Generates `count` per-job `.Random.seed` vectors according to `mc_set_seed` and active `RNGkind()`.
    ///
    /// When `mc_set_seed` is `true` and `self.rng` uses `"L'Ecuyer-CMRG"`, steps `self.mc_stream_seed`
    /// via $2^{127}$ `next_stream()` transitions so `mc.preschedule = FALSE` is bit-for-bit reproducible
    /// across arbitrary `mc.cores` counts!
    ///
    /// # Arguments
    /// * `count` - Number of worker jobs.
    /// * `mc_set_seed` - `mc.set.seed` flag.
    ///
    /// # Returns
    /// Vector of `count` optional `.Random.seed` integer vectors.
    ///
    /// # Errors
    /// Propagates `.Random.seed` synchronization errors.
    fn build_mc_worker_seeds(
        &mut self,
        count: usize,
        mc_set_seed: bool,
    ) -> RookResult<Vec<Option<Vec<RInteger>>>> {
        self.sync_rng_from_global_seed()?;
        if !mc_set_seed {
            let snap = self.rng.to_random_seed_ints();
            return Ok(vec![Some(snap); count]);
        }
        if let RngCoreState::LEcuyerCmrg(_) = self.rng.core {
            let mut cur_seed = match self.mc_stream_seed.clone() {
                Some(s) => s,
                None => self.rng.to_random_seed_ints(),
            };
            let mut seeds = Vec::with_capacity(count);
            for _ in 0..count {
                cur_seed = step_cmrg_seed_ints(&cur_seed, false).unwrap_or_default();
                seeds.push(Some(cur_seed.clone()));
            }
            self.mc_stream_seed = Some(cur_seed);
            return Ok(seeds);
        }
        // Non-CMRG active RNG with `mc.set.seed = TRUE`: derive distinct deterministic worker seeds
        let base_u32 = u32::try_from(self.rng.next_u64() & 0xFFFF_FFFF).unwrap_or(0);
        self.publish_rng_to_global_seed();
        let mut seeds = Vec::with_capacity(count);
        for idx in 0..count {
            let offset = u32::try_from(idx.saturating_add(1)).unwrap_or(1);
            let w_word = base_u32.wrapping_add(offset.wrapping_mul(0x9E37_79B9));
            let w_i32 = i32::from_ne_bytes(w_word.to_ne_bytes());
            let mut wrng = self.rng.clone();
            wrng.set_seed(Some(w_i32), None, None, None);
            seeds.push(Some(wrng.to_random_seed_ints()));
        }
        Ok(seeds)
    }

    /// Resolves a cluster argument (`cl` or `getDefaultCluster()` when `cl` is `NULL`/`MissingArg`) into its live `cluster_id`.
    ///
    /// # Arguments
    /// * `cl_opt` - Optional cluster argument [`RVal`].
    ///
    /// # Returns
    /// Validated `cluster_id` in `self.parallel_clusters.clusters`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if no valid live cluster is supplied or registered.
    fn resolve_live_cluster_id(&self, cl_opt: Option<&RVal>) -> RookResult<u32> {
        let candidate = match cl_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
            Some(v) => v,
            None => self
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
        let cid_val = candidate
            .attrs()
            .and_then(|a| a.custom.get("cluster_id"))
            .ok_or_else(|| rt_err("corrupt cluster handle"))?;
        let cid_i32 = to_int_vec(cid_val, &mut warns)?
            .first()
            .copied()
            .and_then(RInteger::to_finite_i32)
            .ok_or_else(|| rt_err("corrupt cluster handle"))?;
        let cid = u32::try_from(cid_i32).unwrap_or(0);
        if !self.parallel_clusters.clusters.contains_key(&cid) {
            return Err(rt_err("cluster has already been stopped"));
        }
        Ok(cid)
    }

    /// Dispatches all `parallel::` builtins and `print.SOCKcluster` / `print.cluster`.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates argument validation, `E1201` RNG seed, or `E1504` `ParallelWorkerFault` errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_parallel_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let out = match name {
            "detectCores" => {
                let all_tests = opt_parallel_bool(
                    Self::arg_by_tag_or_pos(args, "all.tests", 0),
                    false,
                    "all.tests",
                )?;
                let logical = opt_parallel_bool(
                    Self::arg_by_tag_or_pos(args, "logical", 1),
                    true,
                    "logical",
                )?;
                let ri = self
                    .parallel_host
                    .detect_cores(all_tests, logical)
                    .and_then(|n| i32::try_from(n).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA);
                EvalOutput::vis(RVal::scalar_int(ri))
            }
            "splitIndices" => {
                let nx_v = Self::arg_by_tag_or_pos(args, "nx", 0).unwrap_or(&RVal::Null);
                let ncl_v = Self::arg_by_tag_or_pos(args, "ncl", 1).unwrap_or(&RVal::Null);
                let nx_i = to_int_vec(nx_v, &mut warns)?
                    .first()
                    .copied()
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(0);
                let ncl_i = to_int_vec(ncl_v, &mut warns)?
                    .first()
                    .copied()
                    .and_then(RInteger::to_finite_i32)
                    .unwrap_or(0);
                let nx = usize::try_from(nx_i).unwrap_or(0);
                let ncl = usize::try_from(ncl_i).unwrap_or(0);
                let ranges = compute_split_ranges(nx, ncl);
                let chunks: Vec<RVal> = ranges
                    .into_iter()
                    .map(|(st, en)| {
                        let ints: Vec<RInteger> = (st..en)
                            .map(|idx| {
                                RInteger::from_raw_abi(
                                    i32::try_from(idx.saturating_add(1)).unwrap_or(1),
                                )
                            })
                            .collect();
                        RVal::int_vec(ints)
                    })
                    .collect();
                EvalOutput::vis(RVal::list_with_names(chunks, None))
            }
            "nextRNGStream" | "nextRNGSubStream" => {
                let seed_v = Self::arg_by_tag_or_pos(args, "seed", 0).unwrap_or(&RVal::Null);
                let ints = to_int_vec(seed_v, &mut warns)?;
                let stepped = step_cmrg_seed_ints(&ints, name == "nextRNGSubStream")?;
                EvalOutput::vis(RVal::int_vec(stepped))
            }
            "mc.reset.stream" => {
                self.sync_rng_from_global_seed()?;
                if matches!(self.rng.core, RngCoreState::LEcuyerCmrg(_)) {
                    self.mc_stream_seed = Some(self.rng.to_random_seed_ints());
                } else {
                    self.mc_stream_seed = None;
                }
                EvalOutput::invis(RVal::Null)
            }
            "mclapply" => self.eval_mclapply_builtin(args, env_id, &mut warns)?,
            "mcmapply" => self.eval_mcmapply_builtin(args, env_id, &mut warns)?,
            "makeCluster" | "makePSOCKcluster" | "makeForkCluster" => {
                self.eval_make_cluster_builtin(name, args, &mut warns)?
            }
            "stopCluster" => {
                let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
                self.parallel_clusters.clusters.remove(&cid);
                let clear_default = self
                    .parallel_clusters
                    .default_cluster
                    .as_ref()
                    .and_then(RVal::attrs)
                    .and_then(|a| a.custom.get("cluster_id"))
                    .and_then(|v| to_int_vec(v, &mut warns).ok())
                    .and_then(|v| v.first().copied())
                    .and_then(RInteger::to_finite_i32)
                    .and_then(|i| u32::try_from(i).ok())
                    == Some(cid);
                if clear_default {
                    self.parallel_clusters.default_cluster = None;
                }
                EvalOutput::invis(RVal::Null)
            }
            "setDefaultCluster" => {
                let cl_arg = Self::arg_by_tag_or_pos(args, "cl", 0).unwrap_or(&RVal::Null);
                if matches!(cl_arg, RVal::Null) {
                    self.parallel_clusters.default_cluster = None;
                } else {
                    let _ = self.resolve_live_cluster_id(Some(cl_arg))?;
                    self.parallel_clusters.default_cluster = Some(cl_arg.clone());
                }
                EvalOutput::invis(RVal::Null)
            }
            "getDefaultCluster" => EvalOutput::vis(
                self.parallel_clusters
                    .default_cluster
                    .clone()
                    .unwrap_or(RVal::Null),
            ),
            "clusterSetRNGStream" => self.eval_cluster_set_rng_stream(args, &mut warns)?,
            "clusterExport" => self.eval_cluster_export(args, env_id)?,
            ".rook_cluster_evalq" => self.eval_cluster_evalq_intrinsic(args, env_id)?,
            "clusterCall" => self.eval_cluster_call(args, env_id)?,
            "clusterApply" | "clusterApplyLB" => {
                self.eval_cluster_apply(name == "clusterApplyLB", args, env_id)?
            }
            "parLapply" | "parSapply" => {
                self.eval_par_lapply_sapply(name == "parSapply", args, env_id, &mut warns)?
            }
            "parApply" | "parRapply" | "parCapply" => {
                self.eval_par_matrix_apply(name, args, env_id, &mut warns)?
            }
            _ => {
                // "print.SOCKcluster" | "print.cluster"
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let n_nodes = x.r_len_u64();
                let host_opt = as_list_rc(&x)
                    .and_then(|lb| lb.elems.first())
                    .and_then(as_list_rc)
                    .and_then(|n0| n0.elems.first())
                    .and_then(|hv| to_chr_vec(hv).ok())
                    .and_then(|v| v.first().cloned().flatten());
                let host = host_opt.as_deref().unwrap_or("localhost");
                self.emit_stdout_str(&format!(
                    "socket cluster with {n_nodes} nodes on host '{host}'\n"
                ));
                EvalOutput::invis(x)
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }

    /// Evaluates `mclapply(X, FUN, ..., mc.preschedule = TRUE, mc.set.seed = TRUE, mc.cores = ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Result `list` [`EvalOutput`] preserving `names(X)`.
    ///
    /// # Errors
    /// Propagates argument or `E1504` `ParallelWorkerFault` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_mclapply_builtin(
        &mut self,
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
        let x_val = Self::arg_by_tag_or_pos(args, "X", 0)
            .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
        let fun_raw = Self::arg_by_tag_or_pos(args, "FUN", 1)
            .cloned()
            .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;

        let preschedule = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("mc.preschedule"))
                .map(|(_, v)| v),
            true,
            "mc.preschedule",
        )?;
        let set_seed = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("mc.set.seed"))
                .map(|(_, v)| v),
            true,
            "mc.set.seed",
        )?;
        let default_cores = self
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

        let extra_docs = collect_extra_arg_docs(self, args, MC_RESERVED, &["X", "FUN"], env_id);
        let elems = to_list_elems(x_val)?;
        let out_names = x_val.attrs().and_then(|a| a.names.clone());
        if elems.is_empty() {
            return Ok(EvalOutput::vis(RVal::list_with_names(
                Vec::new(),
                out_names,
            )));
        }

        let fun_doc = export_doc(self, &fun_val, env_id);
        let elem_docs: Vec<RdsDocument> = elems
            .iter()
            .map(|el| export_doc(self, el, env_id))
            .collect();
        let globals_snap = snapshot_global_env_rds(self);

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

        let seeds = self.build_mc_worker_seeds(chunks.len(), set_seed)?;
        let jobs: Vec<WorkerJobSpec> = chunks
            .into_iter()
            .enumerate()
            .map(|(j_idx, items)| WorkerJobSpec {
                worker_id: j_idx.saturating_add(1),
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
        let mut ordered = vec![RVal::Null; elems.len()];
        for job_out in completed {
            for (slot_idx, doc) in job_out.outputs {
                let val = import_rds_doc_to_rval(self, &doc, env_id).unwrap_or(RVal::Null);
                for dst in ordered.iter_mut().skip(slot_idx).take(1) {
                    dst.clone_from(&val);
                }
            }
        }
        Ok(EvalOutput::vis(RVal::list_with_names(ordered, out_names)))
    }

    /// Evaluates `mcmapply(FUN, ..., MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE, mc.preschedule = TRUE, mc.set.seed = TRUE, mc.cores = ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Simplified vector/matrix or `list` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates recycling or `E1504` `ParallelWorkerFault` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_mcmapply_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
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
        let fun_raw = Self::arg_by_tag_or_pos(args, "FUN", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;

        let simplify = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("SIMPLIFY"))
                .map(|(_, v)| v),
            true,
            "SIMPLIFY",
        )?;
        let use_names = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("USE.NAMES"))
                .map(|(_, v)| v),
            true,
            "USE.NAMES",
        )?;
        let preschedule = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("mc.preschedule"))
                .map(|(_, v)| v),
            true,
            "mc.preschedule",
        )?;
        let set_seed = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("mc.set.seed"))
                .map(|(_, v)| v),
            true,
            "mc.set.seed",
        )?;
        let mc_cores = parse_mc_cores_arg(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("mc.cores"))
                .map(|(_, v)| v),
            1,
            warns,
        )?;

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
                more_args_docs.push((tag, export_doc(self, el, env_id)));
            }
        }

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
            return Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None)));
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
                (first_in.typeof_str() == "character")
                    .then(|| to_chr_vec(first_in).unwrap_or_default())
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

        let mut all_tuples: Vec<(usize, Vec<RdsDocument>)> = Vec::with_capacity(max_len);
        for k in 0..max_len {
            let mut tup = Vec::with_capacity(input_lists.len());
            for lst in &input_lists {
                let el = lst
                    .get(k.checked_rem(lst.len()).unwrap_or(0))
                    .unwrap_or(&RVal::Null);
                tup.push(export_doc(self, el, env_id));
            }
            all_tuples.push((k, tup));
        }

        let fun_doc = export_doc(self, &fun_val, env_id);
        let globals_snap = snapshot_global_env_rds(self);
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

        let seeds = self.build_mc_worker_seeds(batches.len(), set_seed)?;
        let jobs: Vec<WorkerJobSpec> = batches
            .into_iter()
            .enumerate()
            .map(|(j_idx, tuples)| WorkerJobSpec {
                worker_id: j_idx.saturating_add(1),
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
        let mut ordered = vec![RVal::Null; max_len];
        for job_out in completed {
            for (slot_idx, doc) in job_out.outputs {
                let val = import_rds_doc_to_rval(self, &doc, env_id).unwrap_or(RVal::Null);
                for dst in ordered.iter_mut().skip(slot_idx).take(1) {
                    dst.clone_from(&val);
                }
            }
        }
        let final_val = if simplify {
            simplify_parallel_list(ordered, out_names, warns)
        } else {
            RVal::list_with_names(ordered, out_names)
        };
        Ok(EvalOutput::vis(final_val))
    }

    /// Evaluates `makeCluster`, `makePSOCKcluster`, and `makeForkCluster`.
    ///
    /// # Arguments
    /// * `name` - Cluster constructor name.
    /// * `args` - Evaluated arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// S3 `c("SOCKcluster", "cluster")` handle [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid `spec`/`names`/`nnodes` or unknown cluster `type`.
    fn eval_make_cluster_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let (spec_opt, is_fork) = match name {
            "makeForkCluster" => {
                let nn = Self::arg_by_tag_or_pos(args, "nnodes", 0);
                (nn, true)
            }
            "makePSOCKcluster" => {
                let nms = Self::arg_by_tag_or_pos(args, "names", 0);
                (nms, false)
            }
            _ => {
                let sp = Self::arg_by_tag_or_pos(args, "spec", 0);
                let ty = Self::arg_by_tag_or_pos(args, "type", 1)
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
                    other => {
                        return Err(rt_err(format!("unknown cluster type '{other}'")).into());
                    }
                };
                (sp, fork_flag)
            }
        };

        let hosts: Vec<String> =
            match spec_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
                None => {
                    let detected = self
                        .parallel_host
                        .detect_cores(false, true)
                        .unwrap_or(1)
                        .max(1);
                    vec!["localhost".to_owned(); detected]
                }
                Some(sv) if sv.typeof_str() == "character" => {
                    let chrs = to_chr_vec(sv).unwrap_or_default();
                    if chrs.is_empty() {
                        return Err(
                            rt_err("numeric 'names' must be >= 1 or non-empty character").into(),
                        );
                    }
                    chrs.into_iter()
                        .map(|c| c.unwrap_or_else(|| "localhost".to_owned()))
                        .collect()
                }
                Some(sv) => {
                    let n_i = to_int_vec(sv, warns)?
                        .first()
                        .copied()
                        .and_then(RInteger::to_finite_i32)
                        .ok_or_else(|| rt_err("numeric 'names' must be >= 1"))?;
                    if n_i < 1 {
                        return Err(rt_err("numeric 'names' must be >= 1").into());
                    }
                    let n = usize::try_from(n_i).unwrap_or(1);
                    vec!["localhost".to_owned(); n]
                }
            };

        let init_globals = if is_fork {
            snapshot_global_env_rds(self)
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
        let cl_val = self.parallel_clusters.register_cluster(workers);
        Ok(EvalOutput::vis(cl_val))
    }

    /// Evaluates `clusterSetRNGStream(cl = NULL, iseed = NULL)`.
    ///
    /// Assigns independent $2^{127}$-spaced `L'Ecuyer-CMRG` streams across all nodes in `cl`.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates invalid cluster or invalid `iseed` errors.
    fn eval_cluster_set_rng_stream(
        &mut self,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let iseed_opt = Self::arg_by_tag_or_pos(args, "iseed", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));

        let mut base_rng = SessionRng::default();
        if let Some(sv) = iseed_opt {
            let s_i = to_int_vec(sv, warns)?
                .first()
                .copied()
                .and_then(RInteger::to_finite_i32)
                .ok_or_else(|| rt_err("supplied 'iseed' is not a valid integer"))?;
            base_rng.set_seed(Some(s_i), Some(RngAlgorithm::LEcuyerCmrg), None, None);
        } else {
            self.sync_rng_from_global_seed()?;
            let s_word = u32::try_from(self.rng.next_u64() & 0xFFFF_FFFF).unwrap_or(0);
            self.publish_rng_to_global_seed();
            let s_i = i32::from_ne_bytes(s_word.to_ne_bytes());
            base_rng.set_seed(Some(s_i), Some(RngAlgorithm::LEcuyerCmrg), None, None);
        }

        let mut cur_seed = base_rng.to_random_seed_ints();
        let _ = self.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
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
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates unbound variable or invalid `envir` errors.
    fn eval_cluster_export(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let varlist_val = Self::arg_by_tag_or_pos(args, "varlist", 1)
            .ok_or_else(|| rt_err("argument \"varlist\" is missing, with no default"))?;
        let src_env = match Self::arg_by_tag_or_pos(args, "envir", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            None => Self::GLOBAL_ENV,
            Some(RVal::Env(eid)) => *eid,
            Some(_) => return Err(rt_err("invalid 'envir' argument").into()),
        };

        let names = to_chr_vec(varlist_val)?;
        let mut exported = Vec::with_capacity(names.len());
        for nm_opt in names {
            let nm = nm_opt.ok_or_else(|| rt_err("NA in 'varlist'"))?;
            let val = self.lookup_var(src_env, &nm, false)?;
            let doc = export_doc(self, &val, env_id);
            exported.push((nm, doc));
        }

        let _ = self.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
            for worker in &mut rec.workers {
                for (nm, doc) in &exported {
                    worker.globals.insert(nm.clone(), doc.clone());
                }
            }
        });
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `.rook_cluster_evalq(cl, quoted_expr)` across all workers in parallel and persists worker state.
    ///
    /// # Arguments
    /// * `args` - `[cl, quoted_expr]`.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// `list` of per-worker evaluation results [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid cluster or `E1504` `ParallelWorkerFault`.
    fn eval_cluster_evalq_intrinsic(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let cid = self.resolve_live_cluster_id(args.first().map(|(_, v)| v))?;
        let expr_val = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let expr_doc = export_doc(self, expr_val, env_id);

        let jobs: Vec<WorkerJobSpec> =
            self.parallel_clusters
                .clusters
                .get(&cid)
                .map_or_default(|rec| {
                    rec.workers
                        .iter()
                        .map(|w| WorkerJobSpec {
                            worker_id: w.rank,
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
        let out_list = self.commit_cluster_results(cid, n_workers, completed, env_id);
        Ok(EvalOutput::vis(RVal::list_with_names(out_list, None)))
    }

    /// Evaluates `clusterCall(cl = NULL, fun, ...)` across all workers in parallel and persists worker state.
    ///
    /// # Arguments
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// `list` of per-worker return values [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid cluster, unbound `fun`, or `E1504` `ParallelWorkerFault`.
    fn eval_cluster_call(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let fun_raw = Self::arg_by_tag_or_pos(args, "fun", 1)
            .cloned()
            .ok_or_else(|| rt_err("argument \"fun\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;
        let fun_doc = export_doc(self, &fun_val, env_id);
        let call_docs = collect_extra_arg_docs(self, args, &["cl", "fun"], &["cl", "fun"], env_id);

        let jobs: Vec<WorkerJobSpec> =
            self.parallel_clusters
                .clusters
                .get(&cid)
                .map_or_default(|rec| {
                    rec.workers
                        .iter()
                        .map(|w| WorkerJobSpec {
                            worker_id: w.rank,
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
        let out_list = self.commit_cluster_results(cid, n_workers, completed, env_id);
        Ok(EvalOutput::vis(RVal::list_with_names(out_list, None)))
    }

    /// Commits updated persistent worker globals/seeds for cluster `cid` and hydrates indexed results.
    ///
    /// # Arguments
    /// * `cid` - Cluster ID.
    /// * `out_len` - Output list length.
    /// * `completed` - Completed worker results.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Ordered `Vec<RVal>` of length `out_len`.
    fn commit_cluster_results(
        &mut self,
        cid: u32,
        out_len: usize,
        completed: Vec<WorkerJobResult>,
        env_id: u32,
    ) -> Vec<RVal> {
        let mut ordered = vec![RVal::Null; out_len];
        let mut worker_updates = Vec::with_capacity(completed.len());
        for job_out in completed {
            for (idx, doc) in job_out.outputs {
                let val = import_rds_doc_to_rval(self, &doc, env_id).unwrap_or(RVal::Null);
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
        let _ = self.parallel_clusters.clusters.get_mut(&cid).map(|rec| {
            for (slot, g, s) in worker_updates {
                for w in rec.workers.iter_mut().skip(slot).take(1) {
                    w.globals.clone_from(&g);
                    w.rng_seed.clone_from(&s);
                }
            }
        });
        ordered
    }

    /// Shared cluster batch dispatcher powering `clusterApply`, `clusterApplyLB`, and `parLapply`.
    ///
    /// # Arguments
    /// * `cid` - Target cluster ID.
    /// * `elems` - Input elements.
    /// * `fun_val` - Resolved callable `fun`.
    /// * `extra_docs` - Serialized `...` arguments.
    /// * `contiguous_splits` - `true` for `parLapply` (`splitIndices`), `false` for round-robin `clusterApply`/`clusterApplyLB`.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Ordered `Vec<RVal>` of evaluated results.
    ///
    /// # Errors
    /// Propagates `E1504` `ParallelWorkerFault` errors.
    fn run_cluster_element_batches(
        &mut self,
        cid: u32,
        elems: &[RVal],
        fun_val: &RVal,
        extra_docs: &[(Option<String>, RdsDocument)],
        contiguous_splits: bool,
        env_id: u32,
    ) -> FlowResult<Vec<RVal>> {
        if elems.is_empty() {
            return Ok(Vec::new());
        }
        let fun_doc = export_doc(self, fun_val, env_id);
        let elem_docs: Vec<RdsDocument> = elems
            .iter()
            .map(|el| export_doc(self, el, env_id))
            .collect();

        let n_workers = self
            .parallel_clusters
            .clusters
            .get(&cid)
            .map_or(1, |r| r.workers.len().max(1));
        let mut per_worker_items: Vec<Vec<(usize, RdsDocument)>> = vec![Vec::new(); n_workers];
        if contiguous_splits {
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

        let jobs: Vec<WorkerJobSpec> =
            self.parallel_clusters
                .clusters
                .get(&cid)
                .map_or_default(|rec| {
                    rec.workers
                        .iter()
                        .enumerate()
                        .filter_map(|(w_idx, w)| {
                            let items = per_worker_items.get(w_idx).cloned().unwrap_or_default();
                            if items.is_empty() {
                                return None;
                            }
                            Some(WorkerJobSpec {
                                worker_id: w.rank,
                                init_globals: w.globals.clone(),
                                rng_seed: w.rng_seed.clone(),
                                payload: WorkerTaskPayload::ApplyBatch {
                                    fun_doc: fun_doc.clone(),
                                    extra_args: extra_docs.to_vec(),
                                    items,
                                },
                                capture_state: true,
                            })
                        })
                        .collect()
                });

        let run_parallel = jobs.len() > 1;
        let completed = execute_worker_jobs(jobs, run_parallel)?;
        Ok(self.commit_cluster_results(cid, elems.len(), completed, env_id))
    }

    /// Evaluates `clusterApply(cl = NULL, x, fun, ...)` and `clusterApplyLB(cl = NULL, x, fun, ...)`.
    ///
    /// # Arguments
    /// * `_load_balanced` - `true` for `clusterApplyLB`, `false` for `clusterApply`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Result `list` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates cluster, callable, or `E1504` `ParallelWorkerFault` errors.
    fn eval_cluster_apply(
        &mut self,
        _load_balanced: bool,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let x_val = Self::arg_by_tag_or_pos(args, "x", 1)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let fun_raw = Self::arg_by_tag_or_pos(args, "fun", 2)
            .cloned()
            .ok_or_else(|| rt_err("argument \"fun\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;
        let extra_docs =
            collect_extra_arg_docs(self, args, &["cl", "x", "fun"], &["cl", "x", "fun"], env_id);
        let elems = to_list_elems(x_val)?;
        let out =
            self.run_cluster_element_batches(cid, &elems, &fun_val, &extra_docs, false, env_id)?;
        Ok(EvalOutput::vis(RVal::list_with_names(out, None)))
    }

    /// Evaluates `parLapply(cl = NULL, X, fun, ...)` and `parSapply(cl = NULL, X, FUN, ..., simplify = TRUE, USE.NAMES = TRUE)`.
    ///
    /// # Arguments
    /// * `is_sapply` - `true` for `parSapply`, `false` for `parLapply`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// `list` (for `parLapply`) or simplified vector/matrix/`list` (for `parSapply`) [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates cluster, callable, or `E1504` `ParallelWorkerFault` errors.
    fn eval_par_lapply_sapply(
        &mut self,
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
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let x_val = Self::arg_by_tag_or_pos(args, "X", 1)
            .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
        let fun_tag = if is_sapply { "FUN" } else { "fun" };
        let fun_raw = Self::arg_by_tag_or_pos(args, fun_tag, 2)
            .or_else(|| Self::arg_by_tag_or_pos(args, "FUN", 2))
            .cloned()
            .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;

        let simplify = if is_sapply {
            opt_parallel_bool(
                args.iter()
                    .find(|(t, _)| t.as_deref() == Some("simplify"))
                    .map(|(_, v)| v),
                true,
                "simplify",
            )?
        } else {
            false
        };
        let use_names = if is_sapply {
            opt_parallel_bool(
                args.iter()
                    .find(|(t, _)| t.as_deref() == Some("USE.NAMES"))
                    .map(|(_, v)| v),
                true,
                "USE.NAMES",
            )?
        } else {
            true
        };

        let prim_formals: &[&str] = if is_sapply {
            &["cl", "X", "FUN"]
        } else {
            &["cl", "X", "fun"]
        };
        let extra_docs = collect_extra_arg_docs(self, args, PAR_L_RESERVED, prim_formals, env_id);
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

        let results =
            self.run_cluster_element_batches(cid, &elems, &fun_val, &extra_docs, true, env_id)?;
        let final_val = if is_sapply && simplify {
            simplify_parallel_list(results, out_names, warns)
        } else {
            RVal::list_with_names(results, out_names)
        };
        Ok(EvalOutput::vis(final_val))
    }

    /// Evaluates `parApply(cl = NULL, X, MARGIN, FUN, ..., simplify = TRUE)`,
    /// `parRapply(cl = NULL, x, FUN, ...)`, and `parCapply(cl = NULL, x, FUN, ...)`.
    ///
    /// # Arguments
    /// * `name` - `"parApply"`, `"parRapply"`, or `"parCapply"`.
    /// * `args` - Evaluated arguments.
    /// * `env_id` - Caller environment ID.
    /// * `warns` - Warning accumulator.
    ///
    /// # Returns
    /// Simplified vector/matrix or `list` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-matrix `X`, invalid `MARGIN`, or `E1504` `ParallelWorkerFault` errors.
    #[allow(clippy::too_many_lines)]
    fn eval_par_matrix_apply(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult {
        const PAR_M_RESERVED: &[&str] =
            &["cl", "X", "x", "MARGIN", "FUN", "simplify", "chunk.size"];
        let cid = self.resolve_live_cluster_id(Self::arg_by_tag_or_pos(args, "cl", 0))?;
        let is_par_apply = name == "parApply";
        let x_tag = if is_par_apply { "X" } else { "x" };
        let x_val = Self::arg_by_tag_or_pos(args, x_tag, 1)
            .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;

        let (margin, fun_pos, prim_formals): (usize, usize, &[&str]) = if is_par_apply {
            let mv = Self::arg_by_tag_or_pos(args, "MARGIN", 2)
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
                3_usize,
                &["cl", "X", "MARGIN", "FUN"],
            )
        } else if name == "parRapply" {
            (1_usize, 2_usize, &["cl", "x", "FUN"])
        } else {
            (2_usize, 2_usize, &["cl", "x", "FUN"])
        };

        let fun_raw = Self::arg_by_tag_or_pos(args, "FUN", fun_pos)
            .cloned()
            .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
        let fun_val = self.resolve_fun_arg(fun_raw, env_id)?;
        let simplify = opt_parallel_bool(
            args.iter()
                .find(|(t, _)| t.as_deref() == Some("simplify"))
                .map(|(_, v)| v),
            true,
            "simplify",
        )?;

        let dims = x_val
            .attrs()
            .and_then(|a| a.dim.clone())
            .filter(|d| d.len() == 2)
            .ok_or_else(|| rt_err("dim(X) must have length 2"))?;
        let nr = slice_get_copy(&dims, 0, 0);
        let nc = slice_get_copy(&dims, 1, 0);
        let count = if margin == 1 { nr } else { nc };
        let axis_names = x_val
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(margin.saturating_sub(1)))
            .cloned()
            .flatten();

        let extra_docs = collect_extra_arg_docs(self, args, PAR_M_RESERVED, prim_formals, env_id);

        let orth_ax = usize::from(margin == 1);
        let orth_names = x_val
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(orth_ax))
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

        let results =
            self.run_cluster_element_batches(cid, &slices, &fun_val, &extra_docs, true, env_id)?;
        let out = if simplify {
            if is_par_apply {
                simplify_parallel_list(results, axis_names, warns)
            } else {
                // `parRapply` / `parCapply` concatenate chunk `apply` results via `c(...)`
                let pairs: Vec<(Option<String>, RVal)> = results
                    .into_iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let tag = if v.r_len_u64() == 1 {
                            axis_names
                                .as_ref()
                                .and_then(|n| n.get(i))
                                .cloned()
                                .flatten()
                        } else {
                            None
                        };
                        (tag, v)
                    })
                    .collect();
                if pairs.is_empty() {
                    RVal::Atomic(Rc::new(VecBox::new(
                        AtomicStorage::Logical(Vec::new()),
                        RAttrs::default(),
                    )))
                } else {
                    combine_c(&pairs, warns)?
                }
            }
        } else {
            RVal::list_with_names(results, axis_names)
        };
        Ok(EvalOutput::vis(out))
    }
}
