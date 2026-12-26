// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Parallel host/cluster state and S4/RefClass descriptors (`rook-eval-core`).

pub use super::ns_arena::{
    DepVersionOp, DynLibDirective, ImportDirective, ImportFromSymbol, LoadedNamespace,
    LoadingNamespaceInput, NamespaceArena, NamespaceLifecycle, NamespaceSpec, PackageDepSpec,
    PackageManifest, PackageVersion, S3MethodDirective, SearchPathEntry, VIRTUAL_SYSTEM_LIB,
};
use crate::value::{ListBox, RAttrs, RVal};
use rook_core::RInteger;
use rook_rt_io::RdsDocument;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Intrinsic builtin names exported by `parallel::`.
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

/// Returns `true` when `name` is a `parallel::` intrinsic or `.rook_cluster_evalq`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` is handled by `parallel::`.
#[must_use]
pub fn is_parallel_builtin(name: &str) -> bool {
    name == ".rook_cluster_evalq" || PARALLEL_BUILTIN_NAMES.contains(&name)
}

/// Builtins exported by `grDevices::`.
pub const GRDEVICES_BUILTIN_NAMES: &[&str] = &[
    "colors",
    "colours",
    "rgb",
    "gray",
    "grey",
    "hsv",
    "hcl",
    "hcl.colors",
    "palette.colors",
    "palette",
    "col2rgb",
    "adjustcolor",
    "as.raster",
    "is.raster",
    "svg",
    "pdf",
    "png",
    "wasmCanvasDevice",
    "dev.cur",
    "dev.list",
    "dev.next",
    "dev.prev",
    "dev.set",
    "dev.off",
    "graphics.off",
    "dev.size",
    "dev.control",
    "recordPlot",
    "replayPlot",
];

/// Builtins exported by `graphics::`.
pub const GRAPHICS_PKG_BUILTIN_NAMES: &[&str] = &[
    "plot",
    "plot.new",
    "plot.window",
    "par",
    "plot.default",
    "plot.formula",
    "plot.lm",
    "points",
    "lines",
    "segments",
    "arrows",
    "abline",
    "rect",
    "polygon",
    "polypath",
    "text",
    "mtext",
    "title",
    "axis",
    "Axis",
    "box",
    "grid",
    "legend",
    "rasterImage",
    "strwidth",
    "strheight",
    "hist",
    "boxplot",
    "boxplot.default",
    "boxplot.formula",
    "barplot",
    "pie",
    "dotchart",
    "stripchart",
    "image",
    "contour",
    "filled.contour",
    "pairs",
    "matplot",
    "matlines",
    "matpoints",
    "curve",
    "qqnorm",
    "qqline",
    "qqplot",
    "layout",
    "layout.show",
    "split.screen",
    "screen",
    "erase.screen",
    "close.screen",
];

/// Builtins exported by `grid::`.
pub const GRID_BUILTIN_NAMES: &[&str] = &[
    "unit",
    "unit.c",
    "convertX",
    "convertY",
    "convertWidth",
    "convertHeight",
    "gpar",
    "get.gpar",
    "grid.layout",
    "viewport",
    "grid.newpage",
    "pushViewport",
    "popViewport",
    "upViewport",
    "downViewport",
    "seekViewport",
    "current.viewport",
    "current.vpTree",
    "grob",
    "gTree",
    "gList",
    "grid.draw",
    "pointsGrob",
    "grid.points",
    "linesGrob",
    "grid.lines",
    "segmentsGrob",
    "grid.segments",
    "rectGrob",
    "grid.rect",
    "circleGrob",
    "grid.circle",
    "polygonGrob",
    "grid.polygon",
    "textGrob",
    "grid.text",
    "rasterGrob",
    "grid.raster",
    "xaxisGrob",
    "grid.xaxis",
    "yaxisGrob",
    "grid.yaxis",
];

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
    /// * `_all_tests` - Platform probe flag.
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

/// Arena of active `parallel::` worker clusters and default cluster registration on `Vm`.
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
        let mut custom = BTreeMap::new();
        custom.insert(".rook_cluster_id".to_owned(), RVal::scalar_int(cid_int));
        self.clusters
            .insert(cid, ParallelClusterRecord { id: cid, workers });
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

/// Inheritance distance assigned to `"ANY"` during S4 multiple-dispatch scoring.
pub const S4_ANY_DISTANCE: usize = 10_000;

/// Active S4 method dispatch frame metadata supporting `callNextMethod()` and `callGeneric()`.
#[derive(Debug, Clone)]
pub struct S4ActiveContext {
    /// Active S4 generic function name (`.Generic`).
    pub generic: String,
    /// Ordered dispatch formal parameter names.
    pub param_names: Vec<String>,
    /// Formal signature of the currently executing S4 method (`.defined`).
    pub defined_sig: Vec<String>,
    /// Primary runtime class signature at the call site (`.target`).
    pub target_sig: Vec<String>,
    /// Remaining `(defined_sig, method_callable)` chain in strictly non-decreasing distance order.
    pub remaining_chain: Vec<(Vec<String>, RVal)>,
    /// Evaluated `(optional_tag, RVal)` arguments forwarded from the generic call site.
    pub forwarded_args: Vec<(Option<String>, RVal)>,
    /// Dynamic caller/search environment identifier.
    pub search_env: u32,
}

/// Registered S4 coercion entry (`setAs(from, to, def, replace)`).
#[derive(Debug, Clone)]
pub struct S4CoerceDef {
    /// Forward coercion callable `function(from) ...`.
    pub def_fn: RVal,
    /// Optional replacement coercion callable `function(from, value) ...`.
    pub replace_fn: Option<RVal>,
}

/// Field declaration inside a [`RefClassDef`] (`setRefClass`).
#[derive(Debug, Clone)]
pub enum RefFieldSpec {
    /// Value field constrained to `expected_class` (`"ANY"` when untyped).
    TypedClass(
        /// Required S4 / base class name.
        String,
    ),
    /// Computed accessor field backed by `makeActiveBinding` (`function(v) ...`).
    ActiveAccessor(
        /// Accessor closure definition.
        RVal,
    ),
}

/// Registered `ReferenceClasses` (`setRefClass`) schema stored on `Vm`.
#[derive(Debug, Clone)]
pub struct RefClassDef {
    /// Reference class name.
    pub name: String,
    /// Direct and inherited field specifications in declaration order.
    pub fields: BTreeMap<String, RefFieldSpec>,
    /// Direct superclass names (`contains`).
    pub contains: Vec<String>,
    /// Direct method table `(method_name -> closure_rval)` defined directly on this class.
    pub direct_methods: BTreeMap<String, RVal>,
    /// Merged direct and inherited method table `(method_name -> (defining_class, closure_rval))`.
    pub methods: BTreeMap<String, (String, RVal)>,
    /// Read-only field names locked after `$new(...)` construction via `$lock(...)`.
    pub locked_fields: BTreeSet<String>,
    /// Lexical environment in which `setRefClass` was called.
    pub defining_env: u32,
}

/// Returns `true` when `cls` is one of R's built-in base atomic or generic vector data classes
/// that carry a `.Data` slot when inherited via `contains`.
///
/// # Arguments
/// * `cls` - Class name to check.
///
/// # Returns
/// `true` for atomic/list vector storage classes.
#[must_use]
pub fn is_base_data_slot_class(cls: &str) -> bool {
    matches!(
        cls,
        "numeric" | "double" | "integer" | "logical" | "character" | "complex" | "raw" | "list"
    )
}
