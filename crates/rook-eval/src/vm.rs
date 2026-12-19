// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x virtual machine, lexical environments, lazy promises, conditions, and special forms (`rook-eval::vm`).
//!
//! Coordinates homoiconic evaluation, 3-pass R argument matching with variadic `...`, lazy promise
//! memoization with cycle detection, zero-copy single-owner subassignment, `on.exit` LIFO/FIFO
//! queues, `tryCatch`/`withCallingHandlers`/`withRestarts`, and call-stack introspection.

use crate::coerce::{to_chr_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, FastExecStack, is_eager_safe_raw_arg,
    is_guarded_base_primitive, match_strict_args, try_eval_pure_call_arg,
    try_upgrade_self_plan_with_kernels,
};
use crate::hooks_srcref::{
    FinalizerTarget, PendingFinalizerCall, RegisteredFinalizer, WeakRefSlot,
};
use crate::oop::{
    S3DispatchEpoch, S3MethodCache, S4ClassDef, S4DispatchEpoch, S4GenericDef, is_s3_dotted_binding,
};
use crate::s4_mop::{RefClassDef, RefFieldSpec, S4ActiveContext, S4CoerceDef};
use crate::subset::{apply_subassign_double, apply_subassign_single, match_name_index};
use crate::value::{
    AtomicStorage, ClosureVal, EvalFlow, EvalOutput, ExtPtrBox, FlowResult, FormalSpec, LangCall,
    RAttrs, RVal, S4Box, TailCallTarget, ValidatedTailCall, rt_err,
};
use rook_core::{ActiveBindingId, PointerWidth, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Generational handle to a lexical [`EnvSlot`] in [`Vm::envs`], detecting stale `ABA` slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct EnvGenId {
    /// Zero-based arena slot index in `Vm::envs`.
    pub slot: u32,
    /// Monotonic slot generation counter at allocation time.
    pub generation: u32,
}

impl EnvGenId {
    /// Constructs a new [`EnvGenId`] from `slot` and `generation`.
    ///
    /// # Arguments
    /// * `slot` - Zero-based arena slot index.
    /// * `generation` - Slot generation counter.
    ///
    /// # Returns
    /// Typed [`EnvGenId`].
    #[must_use]
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    /// Converts `self.slot` into a `usize` slice index without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.slot).unwrap_or(usize::MAX)
    }
}

/// Generational handle to a lazy [`PromiseEntry`] in [`Vm::promises`], detecting stale `ABA` slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct PromiseGenId {
    /// Zero-based arena slot index in `Vm::promises`.
    pub slot: u32,
    /// Monotonic slot generation counter at allocation time.
    pub generation: u32,
}

impl PromiseGenId {
    /// Constructs a new [`PromiseGenId`] from `slot` and `generation`.
    ///
    /// # Arguments
    /// * `slot` - Zero-based arena slot index.
    /// * `generation` - Slot generation counter.
    ///
    /// # Returns
    /// Typed [`PromiseGenId`].
    #[must_use]
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    /// Converts `self.slot` into a `usize` slice index without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.slot).unwrap_or(usize::MAX)
    }
}

/// Binding stored inside an [`EnvSlot`] frame.
#[derive(Debug, Clone)]
pub enum VarSlot {
    /// Already-evaluated R value.
    Eager(
        /// Stored [`RVal`].
        RVal,
    ),
    /// Lazy promise thunk (`pid` into `Vm::promises`).
    Promise {
        /// Promise table index.
        pid: u32,
        /// `true` when created from a formal parameter's default expression (`missing()` stays `TRUE`).
        is_default: bool,
    },
    /// Unsupplied formal parameter with no default (`missing()` is `TRUE`; forcing errors).
    Missing,
    /// Variadic `...` list of `(optional_tag, promise_id)` entries.
    Dots(
        /// Ordered variadic promise entries.
        Vec<(Option<String>, u32)>,
    ),
    /// Active binding invoking `func()` on read (`0` args) and `func(rhs)` on write (`1` arg).
    ActiveBinding {
        /// Monotonic active binding identifier.
        id: ActiveBindingId,
        /// Callable (`Closure` or `Builtin`) invoked on variable read and assignment.
        func: RVal,
        /// `true` when locked via `lockBinding` or `lockEnvironment(..., bindings = TRUE)`.
        locked: bool,
    },
}

/// Lexical environment frame in `Vm::envs`.
#[derive(Debug, Clone)]
pub struct EnvSlot {
    /// Optional lexical enclosing parent environment (`None` only for `emptyenv()`).
    pub parent: Option<u32>,
    /// Symbol-to-[`VarSlot`] map.
    pub bindings: BTreeMap<String, VarSlot>,
    /// When `true`, user-initiated mutations or deletions raise [`RookError::NamespaceSealedMutation`] (`E1404`).
    pub is_sealed: bool,
    /// When `true` (`lockEnvironment`), adding or removing bindings in this frame is prohibited.
    pub is_locked: bool,
    /// Set of binding names locked via `lockBinding` or `lockEnvironment(..., bindings = TRUE)`.
    pub locked_bindings: BTreeSet<String>,
    /// Optional R attributes attached directly to this environment (`class`, custom attributes).
    pub env_attrs: RAttrs,
    /// Optional canonical display name returned by `environmentName()` (`"R_GlobalEnv"`, `"base"`, `"package:stats"`, etc.).
    pub label: Option<String>,
}

/// Call-site actual argument representation passed into [`Vm::bind_and_exec_closure`].
#[derive(Debug, Clone)]
enum SuppliedActual {
    /// Explicitly empty argument slot (`f(, 2L)`).
    ExplicitMissing,
    /// Pre-evaluated pure actual bound directly to [`VarSlot::Eager`] with zero [`PromiseEntry`] allocation.
    Eager(
        /// Already-evaluated [`RVal`].
        RVal,
    ),
    /// Lazy promise thunk index in `Vm::promises`.
    Promise(
        /// Promise table index.
        u32,
    ),
}

/// Evaluation lifecycle of a lazy [`PromiseEntry`].
#[derive(Debug, Clone)]
pub enum PromiseStatus {
    /// Thunk has never been forced.
    Unevaluated,
    /// Thunk is currently on the evaluation stack (cycle guard).
    UnderEvaluation,
    /// Thunk has completed and memoized its value.
    Evaluated(
        /// Memoized [`RVal`].
        RVal,
    ),
}

/// Lazy promise thunk pairing unevaluated expression, evaluation environment, and [`PromiseStatus`].
#[derive(Debug, Clone)]
pub struct PromiseEntry {
    /// Unevaluated homoiconic expression.
    pub expr: RVal,
    /// Environment id in which `expr` is evaluated when forced.
    pub env_id: u32,
    /// Current lifecycle state.
    pub state: PromiseStatus,
}

/// Active S3 method metadata attached to a [`CallFrame`] for `NextMethod`.
#[derive(Debug, Clone)]
pub struct S3ActiveContext {
    /// Generic name (`.Generic`).
    pub generic: String,
    /// Current method name (`.Method`).
    pub method_name: String,
    /// Remaining class tail starting at the current method's class (`.Class`).
    pub remaining_classes: Vec<String>,
    /// Evaluated `(optional_tag, RVal)` arguments forwarded across `UseMethod`/`NextMethod`.
    pub forwarded_args: Vec<(Option<String>, RVal)>,
    /// Originating caller/generic environment id for method lookup.
    pub search_env: u32,
}

/// Active closure call-stack activation record (`sys.frame`, `sys.call`, `on.exit`, `Recall`).
#[derive(Debug, Clone)]
pub struct CallFrame {
    /// Frame environment id in `Vm::envs`.
    pub env_id: u32,
    /// Dynamic caller frame number (`0` for `.GlobalEnv`, `1..=N` for enclosing active closures).
    pub caller_frame_num: usize,
    /// Invoked closure [`RVal`].
    pub func: RVal,
    /// Original call expression (`sys.call`).
    pub call_expr: RVal,
    /// Registered `on.exit` unevaluated expressions.
    pub on_exit: Vec<RVal>,
    /// Optional S3 dispatch context for `NextMethod`.
    pub s3_ctx: Option<S3ActiveContext>,
    /// Optional S4 dispatch context for `callNextMethod` and `callGeneric`.
    pub s4_ctx: Option<S4ActiveContext>,
    /// Optional `"srcref"` provenance attached to this call frame (`options(keep.source = TRUE)`).
    pub srcref: Option<RVal>,
}

/// Condition handler stack entry (`tryCatch` exiting vs `withCallingHandlers` in-place).
#[derive(Debug, Clone)]
pub enum HandlerEntry {
    /// Exiting `tryCatch` handler frame.
    Exiting {
        /// Unique handler frame id.
        id: u32,
        /// Condition class -> handler function map.
        handlers: BTreeMap<String, RVal>,
    },
    /// In-place `withCallingHandlers` handler frame.
    Calling {
        /// Condition class -> handler function map.
        handlers: BTreeMap<String, RVal>,
        /// Registration environment id.
        env_id: u32,
    },
}

/// Active restart entry established by `withRestarts` (or `warning` / `message` mufflers).
#[derive(Debug, Clone)]
pub struct RestartEntry {
    /// Unique restart target id.
    pub id: u32,
    /// Restart name (e.g. `"muffleWarning"`, `"muffleMessage"`, `"use_fallback"`).
    pub name: String,
    /// Optional restart handler closure (`None` for built-in silent muffle restarts).
    pub handler_fn: Option<RVal>,
}

/// Runtime tracking record for a registered AOT [`rook_rt::NativeKernelEntry`].
#[derive(Debug, Clone)]
pub struct RegisteredNativeKernel {
    /// Immutable C-ABI kernel descriptor metadata.
    pub entry: rook_rt::NativeKernelEntry,
    /// `ClosureVal::id` bound on initial `.GlobalEnv` definition (`None` before definition).
    pub bound_closure_id: Option<u32>,
    /// `true` once the `.GlobalEnv` binding has been overwritten or removed.
    pub shadowed: bool,
}

/// Default maximum nested closure/fast-plan call depth (`options(expressions = 5000)`).
/// Default maximum closure recursion ceiling on 64-bit native targets (`5000`).
pub const DEFAULT_MAX_RECURSION_DEPTH: usize = 5000;

/// Safe host-frame recursion ceiling on WebAssembly targets (`1024`; heap-backed `FastExecStack`
/// self-recursion supports `> 1,000,000` R frames without consuming WASM call-stack frames).
pub const WASM_MAX_HOST_RECURSION_DEPTH: usize = 1024;

/// Selects the default host-frame recursion limit for `arch` (`std::env::consts::ARCH`).
///
/// # Arguments
/// * `arch` - Compile-time or runtime architecture identifier (`"wasm32"`, `"wasm64"`, `"aarch64"`, `"x86_64"`).
///
/// # Returns
/// [`WASM_MAX_HOST_RECURSION_DEPTH`] on WebAssembly architectures, [`DEFAULT_MAX_RECURSION_DEPTH`] otherwise.
#[must_use]
pub const fn default_max_recursion_depth_for_arch(arch: &str) -> usize {
    if arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64") {
        WASM_MAX_HOST_RECURSION_DEPTH
    } else {
        DEFAULT_MAX_RECURSION_DEPTH
    }
}

/// Selects the default [`crate::temporal::ClockPort`] for `(arch, os)` (`std::env::consts::{ARCH, OS}`).
///
/// Freestanding WebAssembly (`(wasm32|wasm64, unknown)`) uses [`crate::temporal::FixedClockAdapter`]
/// because `std::time::Instant::now()` panics without a host OS or `WASI` clock.
///
/// # Arguments
/// * `arch` - Target CPU architecture identifier.
/// * `os` - Target operating system identifier.
///
/// # Returns
/// Boxed [`crate::temporal::ClockPort`].
#[must_use]
pub fn default_clock_for_target(arch: &str, os: &str) -> Box<dyn crate::temporal::ClockPort> {
    if (arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64"))
        && !os.eq_ignore_ascii_case("wasi")
    {
        Box::new(crate::temporal::FixedClockAdapter::new(
            crate::temporal::ClockSnapshot {
                wall_epoch_seconds: 1_700_000_000.0,
                user_cpu_secs: 0.0,
                sys_cpu_secs: 0.0,
                elapsed_secs: 0.0,
            },
            0.001,
        ))
    } else {
        Box::new(crate::temporal::SystemClockAdapter::new())
    }
}

/// Minimum live environment/promise threshold before automatic mark-sweep collection runs.
pub const MIN_GC_THRESHOLD: usize = 4096;

/// Maximum number of reusable [`FastExecStack`] slabs retained in [`Vm::fast_stack_pool`].
const MAX_POOLED_FAST_STACKS: usize = 8;

/// Complete R 4.x execution state for scripts and REPL sessions.
pub struct Vm {
    /// Arena of lexical environments (`0 = emptyenv`, `1 = baseenv`, `2 = .GlobalEnv`).
    pub envs: Vec<EnvSlot>,
    /// Free-list of reclaimed `envs` indices (`>= 3`) available for `O(1)` reuse.
    pub free_env_ids: Vec<u32>,
    /// Liveness bitmap tracking occupied vs swept entries in `envs`.
    pub live_env_bitmap: Vec<bool>,
    /// Per-slot generation counters incremented whenever an `envs` slot is swept or recycled.
    pub env_generations: Vec<u32>,
    /// Arena of lazy promises.
    pub promises: Vec<PromiseEntry>,
    /// Free-list of reclaimed `promises` indices available for `O(1)` reuse.
    pub free_promise_ids: Vec<u32>,
    /// Liveness bitmap tracking occupied vs swept entries in `promises`.
    pub live_promise_bitmap: Vec<bool>,
    /// Per-slot generation counters incremented whenever a `promises` slot is swept.
    pub promise_generations: Vec<u32>,
    /// Adaptive live allocation threshold triggering automatic mark-sweep GC.
    pub next_gc_threshold: usize,
    /// Total number of mark-sweep garbage collections completed in this session.
    pub gc_collections: u64,
    /// Temporary `RVal` root buffer pinning in-flight fast-plan registers across dynamic calls.
    pub gc_pinned_rvals: Vec<RVal>,
    /// Reusable pool of contiguous [`FastExecStack`] slabs.
    pub fast_stack_pool: Vec<FastExecStack>,
    /// Number of currently executing [`Vm::exec_fast_plan`] stack activations.
    pub active_fast_plans: usize,
    /// Maximum allowed closure / fast-plan recursion depth (`options(expressions)`).
    pub max_recursion_depth: usize,
    /// Active closure call stack (`sys.nframe() == call_stack.len()`).
    pub call_stack: Vec<CallFrame>,
    /// Condition handler stack.
    pub handler_stack: Vec<HandlerEntry>,
    /// Active restart stack.
    pub restart_stack: Vec<RestartEntry>,
    /// Next unique handler/restart/closure id counter.
    pub next_id: u32,
    /// S3 `registerS3method` table keyed by `(generic, class)`.
    pub s3_registry: BTreeMap<(String, String), RVal>,
    /// S4 class registry keyed by class name.
    pub s4_classes: BTreeMap<String, S4ClassDef>,
    /// S4 generic & method registry keyed by generic name.
    pub s4_generics: BTreeMap<String, S4GenericDef>,
    /// S4 `setAs` coercion registry keyed by `(from_class, to_class)`.
    pub s4_coercions: BTreeMap<(String, String), S4CoerceDef>,
    /// `ReferenceClasses` (`setRefClass`) registry keyed by class name.
    pub ref_classes: BTreeMap<String, RefClassDef>,
    /// Pending [`S4ActiveContext`] consumed upon entering the next S4 closure frame.
    pub pending_s4_ctx: Option<S4ActiveContext>,
    /// Count of Copy-On-Modify vector/list/call clones performed (`.rook_cow_copies()`).
    pub cow_copies: u64,
    /// Monotonic guard epoch incremented whenever a guarded `base` operator/primitive is shadowed.
    pub base_guard_epoch: BaseGuardEpoch,
    /// Monotonic S3 dispatch epoch incremented whenever `registerS3method` or a dotted binding changes.
    pub s3_dispatch_epoch: S3DispatchEpoch,
    /// Monotonic S4 dispatch epoch incremented whenever `setClass`, `setGeneric`, or `setMethod` runs.
    pub s4_dispatch_epoch: S4DispatchEpoch,
    /// Stack of active `.Generic` names for native `RVal::Builtin` S3 group methods (`Ops.*`, `Math.*`, `Summary.*`).
    pub builtin_s3_generic_stack: Vec<String>,
    /// Epoch-guarded inline S3 `UseMethod` and `Ops`/`Math`/`Summary` dispatch cache.
    pub s3_cache: S3MethodCache,
    /// Registered compiled `@rook_fn_*` native machine-code kernels indexed by [`rook_rt::KernelId`].
    pub native_kernels: Vec<RegisteredNativeKernel>,
    /// Lookup map from R `.GlobalEnv` function name to `(KernelId, arity)`.
    pub native_kernel_by_name: BTreeMap<String, (rook_rt::KernelId, u16)>,
    /// Registered clean-room `.RookCall` foreign C-ABI callables keyed by symbol name.
    pub foreign_callables: BTreeMap<String, rook_rt::ForeignCallable>,
    /// Trailing CLI arguments returned by `commandArgs(trailingOnly = TRUE)`.
    pub trailing_args: Vec<String>,
    /// Hexagonal wall-clock and process CPU/elapsed timer port (`Sys.Date`, `Sys.time`, `proc.time`).
    pub clock: Box<dyn crate::temporal::ClockPort>,
    /// Per-session R 4.6 runtime options table (`options()`, `getOption()`).
    pub options: BTreeMap<String, RVal>,
    /// Per-session LRU compiled regular-expression pattern cache (`grep*`, `*sub`, `*regexpr`, `*regexec`, `strsplit`).
    pub regex_cache: rook_rt::RegexCache,
    /// Per-session virtualized locale and `UCA` collation state (`Sys.getlocale`, `Sys.setlocale`, `sort`, `order`).
    pub locale: rook_rt::SessionLocaleState,
    /// Per-session deterministic `PRNG` engine synchronized with `.GlobalEnv$.Random.seed`.
    pub rng: rook_rt::SessionRng,
    /// Fitted piecewise-linear/constant interpolants created by `approxfun()`.
    pub approxfun_models: Vec<rook_rt::ApproxInterpolant>,
    /// Fitted cubic spline interpolants created by `splinefun()`.
    pub splinefun_models: Vec<rook_rt::CubicSplineModel>,
    /// Hexagonal host I/O ports (`VfsPort`, `EnvVarPort`, `IoClockPort`, `SocketPort`, `ProcessSpawnPort`).
    pub io_host: rook_rt::HostIoBundle,
    /// Generational R connection table (`stdin`, `stdout`, `stderr`, files, memory, archives, sockets).
    pub connections: rook_rt::ConnectionTable,
    /// Stack of active `sink(..., type = "output")` and `capture.output` diversions.
    pub output_sinks: Vec<crate::conn_builtins::OutputSinkEntry>,
    /// Optional active `sink(..., type = "message")` connection handle.
    pub message_sink: Option<rook_core::ConnectionId>,
    /// Loaded R 4.6 namespaces, manifests, export tables, `.libPaths()`, and dynamic `search()` graph.
    pub namespaces: crate::namespace::NamespaceArena,
    /// Hexagonal dynamic shared-library loader (`dyn.load`, `dyn.unload`, `dlsym`).
    pub dynlib_port: Box<dyn rook_rt::DynLibPort>,
    /// Ordered list of active dynamic libraries loaded via `dyn.load()`.
    pub loaded_dlls: Vec<rook_rt::LoadedDllRecord>,
    /// Session `ExternalPtr` table running deterministic C finalizers on drop or clear.
    pub ffi_extptrs: crate::ffi_eval::FfiExtPtrTable,
    /// Target pointer width (`Bits64` on native 64-bit hosts, `Bits32` on `wasm32`) enforcing `E0906`.
    pub pointer_width: PointerWidth,
    /// Active R 4.0–4.6 language standard governing runtime syntax, builtins, and `R.version` metadata.
    pub lang_version: rook_core::RLanguageVersion,
    /// Extensible `AltRep` virtual vector class registry (`CompactArithSeq`, `ConstantRep`, `DeferredCoerce`, `SliceView`, custom).
    pub altrep_registry: rook_rt::AltRepRegistry,
    /// Next 1-based raw [`ActiveBindingId`] counter.
    pub next_active_binding_raw: u32,
    /// Ephemeron weak-reference table traced during mark-sweep garbage collection.
    pub weakrefs: Vec<WeakRefSlot>,
    /// Registered R `reg.finalizer` entries monitored during mark-sweep garbage collection.
    pub finalizers: Vec<RegisteredFinalizer>,
    /// Post-sweep R finalizer execution queue (drained strictly after arena sweeping completes).
    pub pending_finalizers: Vec<PendingFinalizerCall>,
    /// Hexagonal CPU core discovery port (`parallel::detectCores`).
    pub parallel_host: Box<dyn crate::parallel::ParallelHostPort>,
    /// Active `parallel::` worker cluster handles (`PSOCK` / `FORK`) and default cluster.
    pub parallel_clusters: crate::parallel::ParallelClusterArena,
    /// Master `L'Ecuyer-CMRG` parallel stream seed advanced by `mclapply` / `mcmapply` / `mc.reset.stream`.
    pub mc_stream_seed: Option<Vec<RInteger>>,
    /// Session graphics device manager (`svg`, `pdf`, `png`, `wasmCanvasDevice`, `palette`, `dev.*`).
    pub graphics_mgr: rook_rt::GraphicsDeviceManager,
    /// Display-list snapshots captured via `recordPlot()` for `replayPlot()`.
    pub recorded_plots: Vec<rook_rt::RecordedPlot>,
    /// Interactive session command history (`history()`, `savehistory()`, `loadhistory()`).
    pub command_history: Vec<String>,
    /// Interactive step debugger, function tracer, and unhandled-error `traceback` state.
    pub debugger: crate::debugger::DebuggerState,
    /// Sampling/deterministic CPU (`Rprof`), memory (`Rprofmem`), and `tracemem` profiler state.
    pub profiler: crate::profiler::ProfilerState,
    /// Captured standard output buffer (`print`, `cat`).
    pub stdout: String,
}

impl Default for Vm {
    /// Constructs a fresh [`Vm`] initialized with `emptyenv()`, `baseenv()`, and `.GlobalEnv`.
    ///
    /// # Returns
    /// Initialized [`Vm`].
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl Vm {
    /// `emptyenv()` slot index.
    pub const EMPTY_ENV: u32 = 0;
    /// `baseenv()` slot index.
    pub const BASE_ENV: u32 = 1;
    /// `.GlobalEnv` slot index.
    pub const GLOBAL_ENV: u32 = 2;

    /// Constructs a new [`Vm`] with `trailing_args` for `commandArgs()`.
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized [`Vm`].
    #[must_use]
    pub fn new(trailing_args: Vec<String>) -> Self {
        Self::with_host_io(
            trailing_args,
            rook_rt::HostIoBundle::for_target(std::env::consts::ARCH, std::env::consts::OS),
        )
    }

    /// Constructs a deterministic [`Vm`] backed by [`rook_rt::HostIoBundle::in_memory`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized virtualized [`Vm`].
    #[must_use]
    pub fn with_in_memory_io(trailing_args: Vec<String>) -> Self {
        let mut vm = Self::with_host_io(trailing_args, rook_rt::HostIoBundle::in_memory());
        vm.dynlib_port = Box::new(rook_rt::InMemoryDynLibAdapter::new());
        vm.parallel_host = Box::new(crate::parallel::FixedParallelHostAdapter::single_core());
        vm
    }

    /// Constructs a [`Vm`] injected with an explicit [`rook_rt::HostIoBundle`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    /// * `io_host` - Hexagonal I/O port bundle.
    ///
    /// # Returns
    /// Initialized [`Vm`].
    #[must_use]
    pub fn with_host_io(trailing_args: Vec<String>, io_host: rook_rt::HostIoBundle) -> Self {
        let host_pointer_width = PointerWidth::host();
        let mut vm = Self {
            envs: vec![
                EnvSlot {
                    parent: None,
                    bindings: BTreeMap::new(),
                    is_sealed: true,
                    is_locked: true,
                    locked_bindings: BTreeSet::new(),
                    env_attrs: RAttrs::default(),
                    label: Some("R_EmptyEnv".to_owned()),
                },
                EnvSlot {
                    parent: Some(Self::EMPTY_ENV),
                    bindings: BTreeMap::new(),
                    is_sealed: false,
                    is_locked: false,
                    locked_bindings: BTreeSet::new(),
                    env_attrs: RAttrs::default(),
                    label: Some("base".to_owned()),
                },
                EnvSlot {
                    parent: Some(Self::BASE_ENV),
                    bindings: BTreeMap::new(),
                    is_sealed: false,
                    is_locked: false,
                    locked_bindings: BTreeSet::new(),
                    env_attrs: RAttrs::default(),
                    label: Some("R_GlobalEnv".to_owned()),
                },
            ],
            free_env_ids: Vec::new(),
            live_env_bitmap: vec![true, true, true],
            env_generations: vec![0, 0, 0],
            promises: Vec::new(),
            free_promise_ids: Vec::new(),
            live_promise_bitmap: Vec::new(),
            promise_generations: Vec::new(),
            next_gc_threshold: MIN_GC_THRESHOLD,
            gc_collections: 0,
            gc_pinned_rvals: Vec::new(),
            fast_stack_pool: Vec::new(),
            active_fast_plans: 0,
            max_recursion_depth: default_max_recursion_depth_for_arch(std::env::consts::ARCH),
            call_stack: Vec::new(),
            handler_stack: Vec::new(),
            restart_stack: Vec::new(),
            next_id: 1,
            s3_registry: BTreeMap::new(),
            s4_classes: BTreeMap::new(),
            s4_generics: BTreeMap::new(),
            s4_coercions: BTreeMap::new(),
            ref_classes: BTreeMap::new(),
            pending_s4_ctx: None,
            cow_copies: 0,
            base_guard_epoch: BaseGuardEpoch::INITIAL,
            s3_dispatch_epoch: S3DispatchEpoch::INITIAL,
            s4_dispatch_epoch: S4DispatchEpoch::INITIAL,
            builtin_s3_generic_stack: Vec::new(),
            s3_cache: S3MethodCache::default(),
            native_kernels: Vec::new(),
            native_kernel_by_name: BTreeMap::new(),
            foreign_callables: BTreeMap::new(),
            trailing_args,
            clock: default_clock_for_target(std::env::consts::ARCH, std::env::consts::OS),
            options: crate::base_utils::default_session_options(),
            regex_cache: rook_rt::RegexCache::default(),
            locale: rook_rt::SessionLocaleState::default(),
            rng: rook_rt::SessionRng::default(),
            approxfun_models: Vec::new(),
            splinefun_models: Vec::new(),
            io_host,
            connections: rook_rt::ConnectionTable::new(),
            output_sinks: Vec::new(),
            message_sink: None,
            namespaces: crate::namespace::NamespaceArena::default(),
            dynlib_port: rook_rt::default_host_dynlib_port(),
            loaded_dlls: Vec::new(),
            ffi_extptrs: crate::ffi_eval::FfiExtPtrTable::new(),
            pointer_width: host_pointer_width,
            lang_version: rook_core::RLanguageVersion::R4_6,
            altrep_registry: rook_rt::AltRepRegistry::new(),
            next_active_binding_raw: 1,
            weakrefs: Vec::new(),
            finalizers: Vec::new(),
            pending_finalizers: Vec::new(),
            parallel_host: Box::new(crate::parallel::OsParallelHostAdapter),
            parallel_clusters: crate::parallel::ParallelClusterArena::default(),
            mc_stream_seed: None,
            graphics_mgr: rook_rt::GraphicsDeviceManager::new(),
            recorded_plots: Vec::new(),
            command_history: Vec::new(),
            debugger: crate::debugger::DebuggerState::default(),
            profiler: crate::profiler::ProfilerState::default(),
            stdout: String::new(),
        };
        vm.populate_base_env();
        crate::linalg_sparse_builtins::register_builtin_sparse_s4_classes(&mut vm);
        vm.init_default_namespaces();
        vm
    }

    /// Returns `true` when closures must execute through full [`CallFrame`] frames rather than `FastPlan`.
    ///
    /// # Returns
    /// `true` when step debugging, function tracing, `Rprof` CPU profiling, or `options(error = ...)` is active.
    #[must_use]
    pub fn requires_slow_closure_frames(&self) -> bool {
        self.debugger.requires_frame_hooks()
            || self.profiler.is_cpu_active()
            || self.options.contains_key("error")
    }

    /// Captures an unhandled error traceback frame on the cold error path of `exec_fast_plan`.
    ///
    /// # Arguments
    /// * `cl` - Faulting [`ClosureVal`].
    /// * `full_call` - Call expression.
    /// * `caller_env` - Caller environment id.
    fn record_fast_plan_error_frame(
        &mut self,
        cl: &Rc<ClosureVal>,
        full_call: &RVal,
        caller_env: u32,
    ) {
        if self.debugger.error_snapshot_captured || self.has_active_exiting_error_handler() {
            return;
        }
        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let frame_srcref = full_call
            .attrs()
            .and_then(|a| a.custom.get("srcref").cloned())
            .or_else(|| cl.attrs.custom.get("srcref").cloned());
        self.call_stack.push(CallFrame {
            env_id: caller_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: full_call.clone(),
            on_exit: Vec::new(),
            s3_ctx: None,
            s4_ctx: None,
            srcref: frame_srcref,
        });
        let _ = self.on_unhandled_error(caller_env);
        let _ = self.call_stack.pop();
    }

    /// Returns the current speculative [`BaseGuardEpoch`] counter.
    ///
    /// # Returns
    /// Current [`BaseGuardEpoch`].
    #[must_use]
    pub const fn base_guard_epoch(&self) -> BaseGuardEpoch {
        self.base_guard_epoch
    }

    /// Returns the current [`S3DispatchEpoch`] counter.
    ///
    /// # Returns
    /// Current [`S3DispatchEpoch`].
    #[must_use]
    pub const fn s3_dispatch_epoch(&self) -> S3DispatchEpoch {
        self.s3_dispatch_epoch
    }

    /// Returns the current [`S4DispatchEpoch`] counter.
    ///
    /// # Returns
    /// Current [`S4DispatchEpoch`].
    #[must_use]
    pub const fn s4_dispatch_epoch(&self) -> S4DispatchEpoch {
        self.s4_dispatch_epoch
    }

    /// Registers a validated AOT [`rook_rt::NativeKernelEntry`] in `self.native_kernels`.
    ///
    /// # Arguments
    /// * `entry` - Validated native kernel descriptor.
    ///
    /// # Returns
    /// Assigned [`rook_rt::KernelId`].
    pub fn register_native_kernel(
        &mut self,
        entry: rook_rt::NativeKernelEntry,
    ) -> rook_rt::KernelId {
        let kid =
            rook_rt::KernelId::from_raw(u32::try_from(self.native_kernels.len()).unwrap_or(0));
        let arity = entry.arity;
        let name = entry.symbol_name.clone();
        let bound_closure_id = self
            .envs
            .get(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
            .and_then(|env| match env.bindings.get(&name) {
                Some(VarSlot::Eager(RVal::Closure(cl))) => Some(cl.id),
                _ => None,
            });
        self.native_kernels.push(RegisteredNativeKernel {
            entry,
            bound_closure_id,
            shadowed: false,
        });
        self.native_kernel_by_name.insert(name, (kid, arity));
        kid
    }

    /// Attempts to execute a registered `@rook_fn_*` native machine-code kernel when
    /// `BaseGuardEpoch::INITIAL`, `S3DispatchEpoch::INITIAL`, `.GlobalEnv` closure identity,
    /// `!is_object()`, and `NativeKernelSig` shape/type guards all hold.
    ///
    /// # Arguments
    /// * `kernel_id` - Registered [`rook_rt::KernelId`].
    /// * `args` - Evaluated positional actuals.
    ///
    /// # Returns
    /// `Some(RVal)` when executed natively, or `None` to deoptimize cleanly to bytecode/AST fallback.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn try_invoke_native_kernel(
        &self,
        kernel_id: rook_rt::KernelId,
        args: &[RVal],
    ) -> Option<RVal> {
        use rook_rt::{NativeKernelSig, NativeParamAbi as P, NativeRetAbi as R};

        let rec = self.native_kernels.get(kernel_id.index())?;
        if rec.shadowed
            || self.base_guard_epoch.raw() != rec.entry.required_base_epoch
            || self.s3_dispatch_epoch != S3DispatchEpoch::INITIAL
            || usize::from(rec.entry.arity) != args.len()
            || args.iter().any(RVal::is_object)
        {
            return None;
        }
        let _ = rec.bound_closure_id?;
        let cur_ok = self
            .envs
            .get(usize::try_from(Self::GLOBAL_ENV).unwrap_or(2))
            .and_then(|env| env.bindings.get(&rec.entry.symbol_name))
            .is_some_and(|slot| matches!(slot, VarSlot::Eager(RVal::Closure(_))));
        if !cur_ok {
            return None;
        }

        let fn_ptr = rec.entry.fn_ptr;
        let h = rec.entry.sig_hash;
        if h == NativeKernelSig::new(vec![P::I32], R::I32).sig_hash() {
            let a0 = args
                .first()
                .and_then(crate::fast_scalar::literal_finite_i32)?;
            // SAFETY: `rec.entry` was validated against `(i32) -> i32` `extern "C"` signature.
            let f = unsafe {
                core::mem::transmute::<*const (), unsafe extern "C" fn(i32) -> i32>(fn_ptr)
            };
            // SAFETY: Pure `i32` value argument satisfies C-ABI preconditions.
            let out = unsafe { f(a0) };
            return Some(RVal::scalar_int(RInteger::from_raw_abi(out)));
        }
        if h == NativeKernelSig::new(vec![P::I32, P::I32], R::I32).sig_hash() {
            let a0 = args
                .first()
                .and_then(crate::fast_scalar::literal_finite_i32)?;
            let a1 = args
                .get(1)
                .and_then(crate::fast_scalar::literal_finite_i32)?;
            // SAFETY: `rec.entry` was validated against `(i32, i32) -> i32` `extern "C"` signature.
            let f = unsafe {
                core::mem::transmute::<*const (), unsafe extern "C" fn(i32, i32) -> i32>(fn_ptr)
            };
            // SAFETY: Pure `i32` value arguments satisfy C-ABI preconditions.
            let out = unsafe { f(a0, a1) };
            return Some(RVal::scalar_int(RInteger::from_raw_abi(out)));
        }
        if h == NativeKernelSig::new(vec![P::F64], R::F64).sig_hash() {
            let a0 = args
                .first()
                .and_then(crate::fast_scalar::literal_scalar_f64)?
                .to_f64();
            // SAFETY: `rec.entry` was validated against `(f64) -> f64` `extern "C"` signature.
            let f = unsafe {
                core::mem::transmute::<*const (), unsafe extern "C" fn(f64) -> f64>(fn_ptr)
            };
            // SAFETY: Pure `f64` value argument satisfies C-ABI preconditions.
            let out = unsafe { f(a0) };
            return Some(RVal::scalar_dbl(rook_core::RDouble::from_f64(out)));
        }
        if h == NativeKernelSig::new(vec![P::F64, P::F64], R::F64).sig_hash() {
            let a0 = args
                .first()
                .and_then(crate::fast_scalar::literal_scalar_f64)?
                .to_f64();
            let a1 = args
                .get(1)
                .and_then(crate::fast_scalar::literal_scalar_f64)?
                .to_f64();
            // SAFETY: `rec.entry` was validated against `(f64, f64) -> f64` `extern "C"` signature.
            let f = unsafe {
                core::mem::transmute::<*const (), unsafe extern "C" fn(f64, f64) -> f64>(fn_ptr)
            };
            // SAFETY: Pure `f64` value arguments satisfy C-ABI preconditions.
            let out = unsafe { f(a0, a1) };
            return Some(RVal::scalar_dbl(rook_core::RDouble::from_f64(out)));
        }

        let is_slice_1 = h == NativeKernelSig::new(vec![P::F64SliceRef], R::F64SliceMut).sig_hash();
        let is_slice_2 = h
            == NativeKernelSig::new(vec![P::F64SliceRef, P::F64SliceRef], R::F64SliceMut)
                .sig_hash();
        let is_slice_3 = h
            == NativeKernelSig::new(
                vec![P::F64SliceRef, P::F64SliceRef, P::F64SliceRef],
                R::F64SliceMut,
            )
            .sig_hash();
        if is_slice_1 || is_slice_2 || is_slice_3 {
            let mut slices = Vec::with_capacity(args.len());
            for arg in args {
                let RVal::Atomic(vb) = arg else { return None };
                let AtomicStorage::Double(ds) = &vb.storage else {
                    return None;
                };
                if !vb.attrs.is_completely_empty() || !vb.all_finite_or_no_na || ds.is_empty() {
                    return None;
                }
                slices.push(ds.as_slice());
            }
            let n = slices.first().map_or(0, |s| s.len());
            if slices.iter().any(|s| s.len() != n) {
                return None;
            }
            let ptrs: Vec<*mut u8> = slices
                .iter()
                .map(|s| rook_rt::abi::alloc_f64_kernel_buf_from_rdouble(s, true))
                .collect();
            let p0 = ptrs.first().copied().unwrap_or(core::ptr::null_mut());
            let p1 = ptrs.get(1).copied().unwrap_or(core::ptr::null_mut());
            let p2 = ptrs.get(2).copied().unwrap_or(core::ptr::null_mut());
            let ret_ptr = if is_slice_1 {
                // SAFETY: `rec.entry` matched `(ptr) -> ptr` SIMD kernel signature.
                let f = unsafe {
                    core::mem::transmute::<*const (), unsafe extern "C" fn(*mut u8) -> *mut u8>(
                        fn_ptr,
                    )
                };
                // SAFETY: `p0` is a tracked 8-byte-aligned buffer of length `n`.
                unsafe { f(p0) }
            } else if is_slice_2 {
                // SAFETY: `rec.entry` matched `(ptr, ptr) -> ptr` SIMD kernel signature.
                let f = unsafe {
                    core::mem::transmute::<
                        *const (),
                        unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8,
                    >(fn_ptr)
                };
                // SAFETY: `p0`, `p1` are tracked 8-byte-aligned buffers of length `n`.
                unsafe { f(p0, p1) }
            } else {
                // SAFETY: `rec.entry` matched `(ptr, ptr, ptr) -> ptr` SIMD kernel signature.
                let f = unsafe {
                    core::mem::transmute::<
                        *const (),
                        unsafe extern "C" fn(*mut u8, *mut u8, *mut u8) -> *mut u8,
                    >(fn_ptr)
                };
                // SAFETY: `p0`, `p1`, `p2` are tracked 8-byte-aligned buffers of length `n`.
                unsafe { f(p0, p1, p2) }
            };
            let out_opt = rook_rt::abi::take_f64_kernel_buf_to_rdouble(ret_ptr);
            for p in ptrs {
                if p != ret_ptr {
                    rook_rt::abi::rook_rt_release(p);
                }
            }
            let (out_vec, out_no_na) = out_opt?;
            return Some(RVal::dbl_vec_with_no_na(out_vec, out_no_na));
        }
        if h == NativeKernelSig::new(vec![P::SexpVal, P::SexpVal], R::F64SliceMut).sig_hash() {
            let [RVal::Atomic(la), RVal::Atomic(ra)] = args else {
                return None;
            };
            let (AtomicStorage::Double(lds), AtomicStorage::Double(rds)) =
                (&la.storage, &ra.storage)
            else {
                return None;
            };
            let (Some([nr0, nc0]), Some([nr1, nc1])) =
                (la.attrs.dim.as_deref(), ra.attrs.dim.as_deref())
            else {
                return None;
            };
            if !la.all_finite_or_no_na
                || !ra.all_finite_or_no_na
                || *nr0 == 0
                || nr0 != nc0
                || nr1 != nc1
                || nr0 != nr1
                || la.attrs.dimnames.is_some()
                || ra.attrs.dimnames.is_some()
                || !la.attrs.custom.is_empty()
                || !ra.attrs.custom.is_empty()
            {
                return None;
            }
            let p0 = rook_rt::abi::alloc_f64_kernel_buf_from_rdouble(lds, true);
            let p1 = rook_rt::abi::alloc_f64_kernel_buf_from_rdouble(rds, true);
            // SAFETY: `rec.entry` matched `(ptr, ptr) -> ptr` square DGEMM kernel signature.
            let f = unsafe {
                core::mem::transmute::<*const (), unsafe extern "C" fn(*mut u8, *mut u8) -> *mut u8>(
                    fn_ptr,
                )
            };
            // SAFETY: `p0`, `p1` are tracked 8-byte-aligned square `f64` matrix buffers.
            let ret_ptr = unsafe { f(p0, p1) };
            let out_opt = rook_rt::abi::take_f64_kernel_buf_to_rdouble(ret_ptr);
            if p0 != ret_ptr {
                rook_rt::abi::rook_rt_release(p0);
            }
            if p1 != ret_ptr {
                rook_rt::abi::rook_rt_release(p1);
            }
            let (out_vec, out_no_na) = out_opt?;
            let attrs = crate::value::RAttrs {
                dim: Some(vec![*nr0, *nc0]),
                ..crate::value::RAttrs::default()
            };
            return Some(RVal::Atomic(Rc::new(crate::value::VecBox::with_no_na(
                AtomicStorage::Double(out_vec),
                attrs,
                out_no_na,
            ))));
        }
        None
    }

    /// Allocates a fresh monotonic identifier.
    ///
    /// # Returns
    /// Unique `u32` id.
    pub const fn fresh_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Returns the total number of completed mark-sweep garbage collections.
    ///
    /// # Returns
    /// Cumulative GC collection count.
    #[must_use]
    pub const fn gc_collections(&self) -> u64 {
        self.gc_collections
    }

    /// Configures the maximum nested closure/recursion evaluation depth (`>= 1`).
    ///
    /// # Arguments
    /// * `limit` - Maximum active frame depth before [`RookError::RecursionDepthExceeded`] triggers.
    pub fn set_max_recursion_depth(&mut self, limit: usize) {
        self.max_recursion_depth = limit.max(1);
    }

    /// Overrides the target [`PointerWidth`] (`Bits64` vs `Bits32`) enforced on vector allocations.
    ///
    /// # Arguments
    /// * `width` - Target [`PointerWidth`].
    pub const fn set_pointer_width(&mut self, width: PointerWidth) {
        self.pointer_width = width;
    }

    /// Returns shared [`RAttrs`] attached to environment `eid`, if `eid` is valid.
    ///
    /// # Arguments
    /// * `eid` - Environment slot index in `self.envs`.
    ///
    /// # Returns
    /// Optional `&RAttrs`.
    #[must_use]
    pub fn env_attrs(&self, eid: u32) -> Option<&RAttrs> {
        usize::try_from(eid)
            .ok()
            .and_then(|i| self.envs.get(i))
            .map(|e| &e.env_attrs)
    }

    /// Returns mutable [`RAttrs`] attached to environment `eid`, enforcing sealed namespace protection.
    ///
    /// # Arguments
    /// * `eid` - Environment slot index in `self.envs`.
    ///
    /// # Returns
    /// Mutable `&mut RAttrs`.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if `eid` is sealed, or runtime error if invalid.
    pub fn env_attrs_mut(&mut self, eid: u32) -> RookResult<&mut RAttrs> {
        self.check_env_mutable(eid, "<attributes>")?;
        let idx = usize::try_from(eid).unwrap_or(usize::MAX);
        self.envs
            .get_mut(idx)
            .map(|e| &mut e.env_attrs)
            .ok_or_else(|| rt_err("invalid environment"))
    }

    /// Returns shared [`RAttrs`] attached to `val` (resolving [`EnvSlot::env_attrs`] for [`RVal::Env`]).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// Optional `&RAttrs`.
    #[must_use]
    pub fn val_attrs<'a>(&'a self, val: &'a RVal) -> Option<&'a RAttrs> {
        if let RVal::Env(eid) = val {
            self.env_attrs(*eid)
        } else {
            val.attrs()
        }
    }

    /// Returns `true` when R's `is.object(val)` holds (including classed [`RVal::Env`] instances such as `"srcfile"`).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// `true` iff `val` is [`RVal::S4`] or carries a non-empty `class` attribute.
    #[must_use]
    pub fn val_is_object(&self, val: &RVal) -> bool {
        if matches!(val, RVal::S4(_)) {
            return true;
        }
        self.val_attrs(val)
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| !c.is_empty())
    }

    /// Overrides the live-slot threshold triggering the next automatic [`Self::collect_garbage`] cycle.
    ///
    /// # Arguments
    /// * `threshold` - Next GC trigger threshold (`>= 4`).
    pub fn set_next_gc_threshold(&mut self, threshold: usize) {
        self.next_gc_threshold = threshold.max(4);
    }

    /// Acquires a cleared [`FastExecStack`] slab from `self.fast_stack_pool` (or allocates a fresh one).
    ///
    /// # Returns
    /// Empty [`FastExecStack`] with retained heap capacity when pooled.
    #[must_use]
    pub fn acquire_fast_stack(&mut self) -> FastExecStack {
        let mut stack = self.fast_stack_pool.pop().unwrap_or_default();
        stack.clear();
        stack
    }

    /// Clears `stack` and returns it to `self.fast_stack_pool` if below `MAX_POOLED_FAST_STACKS`.
    ///
    /// # Arguments
    /// * `stack` - Completed [`FastExecStack`] slab.
    pub fn release_fast_stack(&mut self, mut stack: FastExecStack) {
        stack.clear();
        if self.fast_stack_pool.len() < MAX_POOLED_FAST_STACKS {
            self.fast_stack_pool.push(stack);
        }
    }

    /// Allocates a new lexical environment with `parent`, reusing swept `free_env_ids` slots in `O(1)`.
    ///
    /// # Arguments
    /// * `parent` - Optional enclosing environment id.
    ///
    /// # Returns
    /// Newly allocated environment id.
    pub fn alloc_env(&mut self, parent: Option<u32>) -> u32 {
        if let Some(reused) = self.free_env_ids.pop() {
            let idx = usize::try_from(reused).unwrap_or(0);
            let _ = self.envs.get_mut(idx).map(|slot| {
                slot.parent = parent;
                slot.bindings.clear();
                slot.is_sealed = false;
                slot.is_locked = false;
                slot.locked_bindings.clear();
                slot.env_attrs = RAttrs::default();
                slot.label = None;
            });
            let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = true);
            return reused;
        }
        let id = u32::try_from(self.envs.len()).unwrap_or(u32::MAX);
        self.envs.push(EnvSlot {
            parent,
            bindings: BTreeMap::new(),
            is_sealed: false,
            is_locked: false,
            locked_bindings: BTreeSet::new(),
            env_attrs: RAttrs::default(),
            label: None,
        });
        self.live_env_bitmap.push(true);
        self.env_generations.push(0);
        id
    }

    /// Captures the current generational [`EnvGenId`] for a live `slot` (`None` if out-of-bounds or freed).
    ///
    /// # Arguments
    /// * `slot` - Environment arena slot index.
    ///
    /// # Returns
    /// `Some(EnvGenId)` when `slot` is live, else `None`.
    #[must_use]
    pub fn env_gen_id(&self, slot: u32) -> Option<EnvGenId> {
        let idx = usize::try_from(slot).unwrap_or(usize::MAX);
        if !self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
            return None;
        }
        let cur_gen = self.env_generations.get(idx).copied().unwrap_or(0);
        Some(EnvGenId::new(slot, cur_gen))
    }

    /// Resolves a generational [`EnvGenId`] into its live [`EnvSlot`] (`None` if swept or `ABA`-reused).
    ///
    /// # Arguments
    /// * `id` - Generational environment handle.
    ///
    /// # Returns
    /// `Some(&EnvSlot)` when `id` matches the active slot generation, else `None`.
    #[must_use]
    pub fn resolve_env_gen(&self, id: EnvGenId) -> Option<&EnvSlot> {
        let idx = id.index();
        if !self.live_env_bitmap.get(idx).copied().unwrap_or(false)
            || self.env_generations.get(idx).copied() != Some(id.generation)
        {
            return None;
        }
        self.envs.get(idx)
    }

    /// Immediately reclaims an unreachable ephemeral `env_id` (`>= 3`) onto `free_env_ids` in `O(1)`.
    ///
    /// # Arguments
    /// * `env_id` - Ephemeral call-frame environment id proven non-escaping.
    pub fn recycle_ephemeral_env(&mut self, env_id: u32) {
        if env_id > Self::GLOBAL_ENV {
            let idx = usize::try_from(env_id).unwrap_or(usize::MAX);
            if self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
                let _ = self.envs.get_mut(idx).map(|slot| {
                    slot.parent = None;
                    slot.bindings.clear();
                    slot.is_sealed = false;
                    slot.is_locked = false;
                    slot.locked_bindings.clear();
                    slot.env_attrs = RAttrs::default();
                    slot.label = None;
                });
                let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = false);
                let _ = self
                    .env_generations
                    .get_mut(idx)
                    .map(|g| *g = g.saturating_add(1));
                self.free_env_ids.push(env_id);
            }
        }
    }

    /// Allocates a [`PromiseEntry`] with `state`, reusing swept `free_promise_ids` slots in `O(1)`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated or value expression.
    /// * `env_id` - Evaluation environment id.
    /// * `state` - Initial [`PromiseStatus`].
    ///
    /// # Returns
    /// Promise table id.
    fn alloc_promise_with_state(&mut self, expr: RVal, env_id: u32, state: PromiseStatus) -> u32 {
        if let Some(reused) = self.free_promise_ids.pop() {
            let idx = usize::try_from(reused).unwrap_or(0);
            let _ = self.promises.get_mut(idx).map(|slot| {
                slot.expr = expr;
                slot.env_id = env_id;
                slot.state = state;
            });
            let _ = self
                .live_promise_bitmap
                .get_mut(idx)
                .map(|live| *live = true);
            return reused;
        }
        let pid = u32::try_from(self.promises.len()).unwrap_or(u32::MAX);
        self.promises.push(PromiseEntry {
            expr,
            env_id,
            state,
        });
        self.live_promise_bitmap.push(true);
        self.promise_generations.push(0);
        pid
    }

    /// Captures the current generational [`PromiseGenId`] for a live `slot` (`None` if out-of-bounds or swept).
    ///
    /// # Arguments
    /// * `slot` - Promise arena slot index.
    ///
    /// # Returns
    /// `Some(PromiseGenId)` when `slot` is live, else `None`.
    #[must_use]
    pub fn promise_gen_id(&self, slot: u32) -> Option<PromiseGenId> {
        let idx = usize::try_from(slot).unwrap_or(usize::MAX);
        if !self.live_promise_bitmap.get(idx).copied().unwrap_or(false) {
            return None;
        }
        let cur_gen = self.promise_generations.get(idx).copied().unwrap_or(0);
        Some(PromiseGenId::new(slot, cur_gen))
    }

    /// Resolves a generational [`PromiseGenId`] into its live [`PromiseEntry`] (`None` if swept or `ABA`-reused).
    ///
    /// # Arguments
    /// * `id` - Generational promise handle.
    ///
    /// # Returns
    /// `Some(&PromiseEntry)` when `id` matches the active slot generation, else `None`.
    #[must_use]
    pub fn resolve_promise_gen(&self, id: PromiseGenId) -> Option<&PromiseEntry> {
        let idx = id.index();
        if !self.live_promise_bitmap.get(idx).copied().unwrap_or(false)
            || self.promise_generations.get(idx).copied() != Some(id.generation)
        {
            return None;
        }
        self.promises.get(idx)
    }

    /// Allocates a lazy [`PromiseEntry`] for `(expr, env_id)`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated expression.
    /// * `env_id` - Evaluation environment id.
    ///
    /// # Returns
    /// Promise table id.
    pub fn alloc_promise(&mut self, expr: RVal, env_id: u32) -> u32 {
        self.alloc_promise_with_state(expr, env_id, PromiseStatus::Unevaluated)
    }

    /// Forces promise `pid`, detecting `UnderEvaluation` cycles and memoizing the result.
    ///
    /// # Arguments
    /// * `pid` - Promise table index.
    ///
    /// # Returns
    /// Forced [`RVal`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on recursive default promise cycles or inner evaluation errors.
    pub fn force_promise(&mut self, pid: u32) -> FlowResult<RVal> {
        let idx = usize::try_from(pid).unwrap_or(usize::MAX);
        let Some(entry) = self.promises.get(idx).cloned() else {
            return Err(rt_err("invalid promise handle").into());
        };
        match entry.state {
            PromiseStatus::Evaluated(v) => Ok(v),
            PromiseStatus::UnderEvaluation => Err(rt_err(
                "promise already under evaluation: recursive default argument reference or earlier problems?",
            )
            .into()),
            PromiseStatus::Unevaluated => {
                let _ = self
                    .promises
                    .get_mut(idx)
                    .map(|slot| slot.state = PromiseStatus::UnderEvaluation);
                let eval_res = self.eval_expr(&entry.expr, entry.env_id);
                match eval_res {
                    Ok(out) => {
                        let v = out.value;
                        let _ = self
                            .promises
                            .get_mut(idx)
                            .map(|slot| slot.state = PromiseStatus::Evaluated(v.clone()));
                        Ok(v)
                    }
                    Err(flow) => {
                        let _ = self
                            .promises
                            .get_mut(idx)
                            .map(|slot| slot.state = PromiseStatus::Unevaluated);
                        Err(flow)
                    }
                }
            }
        }
    }

    /// Sets `name <- Eager(val)` in `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `name` - Variable symbol name.
    /// * `val` - Value to bind.
    pub fn set_var(&mut self, env_id: u32, name: String, mut val: RVal) {
        if env_id != Self::BASE_ENV
            && is_guarded_base_primitive(&name)
            && matches!(val, RVal::Closure(_) | RVal::Builtin(_))
        {
            self.base_guard_epoch.bump();
        }
        if env_id == Self::GLOBAL_ENV {
            if let RVal::Closure(ref mut cl) = val {
                if let Some(rec) = self
                    .native_kernel_by_name
                    .get(&name)
                    .and_then(|&(kid, _)| self.native_kernels.get_mut(kid.index()))
                {
                    match rec.bound_closure_id {
                        None if !rec.shadowed => rec.bound_closure_id = Some(cl.id),
                        Some(prev) if prev == cl.id => {}
                        _ => rec.shadowed = true,
                    }
                }
                try_upgrade_self_plan_with_kernels(
                    cl,
                    &name,
                    self.base_guard_epoch,
                    &self.native_kernel_by_name,
                );
            } else if let Some(rec) = self
                .native_kernel_by_name
                .get(&name)
                .and_then(|&(kid, _)| self.native_kernels.get_mut(kid.index()))
            {
                rec.shadowed = true;
            }
        }
        let idx = usize::try_from(env_id).unwrap_or(usize::MAX);
        let s3_dotted = env_id != Self::BASE_ENV && is_s3_dotted_binding(&name);
        let new_is_callable = matches!(val, RVal::Closure(_) | RVal::Builtin(_));
        let mut bump_s3 = s3_dotted && new_is_callable;
        let prev_opt = self
            .envs
            .get_mut(idx)
            .and_then(|env| env.bindings.insert(name, VarSlot::Eager(val)));
        if s3_dotted
            && prev_opt.is_some_and(|prev| {
                matches!(
                    prev,
                    VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_)) | VarSlot::Promise { .. }
                )
            })
        {
            bump_s3 = true;
        }
        if bump_s3 {
            self.s3_dispatch_epoch.bump();
        }
    }

    /// Returns `true` when `name` is bound directly in `env_id` as a [`VarSlot::ActiveBinding`].
    ///
    /// # Arguments
    /// * `env_id` - Environment slot index.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// `true` iff `env_id` holds an active binding for `name`.
    #[must_use]
    pub fn is_active_binding_in_env(&self, env_id: u32, name: &str) -> bool {
        usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.bindings.get(name))
            .is_some_and(|slot| matches!(slot, VarSlot::ActiveBinding { .. }))
    }

    /// Validates that `name` in `env_id` is neither in a sealed namespace (`E1404`), nor a locked
    /// binding, nor a new binding added to a locked environment.
    ///
    /// # Arguments
    /// * `env_id` - Target environment slot index.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// `Ok(())` when `name` may be modified or inserted in `env_id`.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) or [`RookError::Runtime`] on locked frames/bindings.
    pub fn check_binding_writable(&self, env_id: u32, name: &str) -> RookResult<()> {
        self.check_env_mutable(env_id, name)?;
        if let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) {
            if env.locked_bindings.contains(name)
                || matches!(
                    env.bindings.get(name),
                    Some(VarSlot::ActiveBinding { locked: true, .. })
                )
            {
                return Err(rt_err(format!(
                    "cannot change value of locked binding for '{name}'"
                )));
            }
            if !env.bindings.contains_key(name) && env.is_locked {
                return Err(rt_err("cannot add bindings to a locked environment"));
            }
        }
        Ok(())
    }

    /// Writes `val` to `name` in `env_id`, enforcing sealed namespaces (`E1404`), locked
    /// environments/bindings, and invoking active bindings (`func(val)`) with 1 argument!
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `name` - Variable symbol name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates lock violations or active-binding callback errors.
    pub fn write_var_checked(&mut self, env_id: u32, name: String, val: RVal) -> FlowResult<()> {
        self.check_binding_writable(env_id, &name)?;
        let active_cb = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| match e.bindings.get(&name) {
                Some(VarSlot::ActiveBinding { func, .. }) => Some(func.clone()),
                _ => None,
            });
        if let Some(cb) = active_cb {
            let _ = self.invoke_evaluated_callable(cb, vec![(None, val)], env_id)?;
            return Ok(());
        }
        self.set_var(env_id, name, val);
        Ok(())
    }

    /// Performs user-level super-assignment `<<-` starting from `parent(start_env)` (enforcing `E1404` on sealed namespaces).
    ///
    /// # Arguments
    /// * `start_env` - Current environment id.
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if the owning enclosing namespace is sealed.
    pub fn super_set_var_checked(
        &mut self,
        start_env: u32,
        name: String,
        val: RVal,
    ) -> FlowResult<()> {
        let first_parent = usize::try_from(start_env)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.parent);
        self.super_set_from_parent_checked(first_parent, name, val)
    }

    /// Walks `cur` along lexical parents, enforcing `E1404` if a sealed namespace owns `name` and
    /// falling back to `.GlobalEnv` before sealed attached `search()` environments.
    ///
    /// # Arguments
    /// * `cur` - First candidate enclosing environment id (`parent(frame_env)`).
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) when mutating a sealed binding.
    pub fn super_set_from_parent_checked(
        &mut self,
        cur: Option<u32>,
        name: String,
        val: RVal,
    ) -> FlowResult<()> {
        let target_eid = cur.map_or(Self::GLOBAL_ENV, |p| {
            self.find_binding_env_for_super_or_inherits(p, &name)
        });
        self.write_var_checked(target_eid, name, val)
    }

    /// Performs super-assignment `<<-` starting from the parent of `start_env` (falling back to `.GlobalEnv`).
    ///
    /// # Arguments
    /// * `start_env` - Current environment id.
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    pub fn super_set_var(&mut self, start_env: u32, name: String, val: RVal) {
        let _ = self.super_set_var_checked(start_env, name, val);
    }

    /// Finds the environment id along the parent chain that owns `name` (`super_search = true` starts at parent).
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Variable name.
    /// * `super_search` - When `true`, starts at `parent(start_env)` and falls back to `.GlobalEnv`.
    ///
    /// # Returns
    /// Owning environment id.
    #[must_use]
    pub fn find_binding_env(&self, start_env: u32, name: &str, super_search: bool) -> u32 {
        let mut cur = if super_search {
            usize::try_from(start_env)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.parent)
        } else {
            Some(start_env)
        };
        if super_search {
            let Some(p) = cur else {
                return Self::GLOBAL_ENV;
            };
            return self.find_binding_env_for_super_or_inherits(p, name);
        }
        while let Some(eid) = cur {
            let idx = usize::try_from(eid).unwrap_or(usize::MAX);
            if let Some(env) = self.envs.get(idx) {
                if env.bindings.contains_key(name) {
                    return eid;
                }
                cur = env.parent;
            } else {
                break;
            }
        }
        start_env
    }

    /// Checks `missing(name)` in `env_id` without forcing promises!
    ///
    /// # Arguments
    /// * `env_id` - Frame environment id.
    /// * `name` - Formal parameter symbol name.
    ///
    /// # Returns
    /// `true` iff `name` is missing in `env_id`.
    #[must_use]
    pub fn is_var_missing(&self, env_id: u32, name: &str) -> bool {
        let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) else {
            return false;
        };
        match env.bindings.get(name) {
            Some(VarSlot::Missing) => true,
            Some(VarSlot::Dots(d)) => d.is_empty(),
            Some(VarSlot::Promise { pid, is_default }) => {
                if *is_default {
                    return true;
                }
                if let Some(PromiseEntry {
                    expr: RVal::Symbol(outer_sym),
                    env_id: p_env,
                    ..
                }) = usize::try_from(*pid)
                    .ok()
                    .and_then(|i| self.promises.get(i))
                    && *p_env != env_id
                {
                    return self.is_var_missing(*p_env, outer_sym);
                }
                false
            }
            Some(VarSlot::Eager(_) | VarSlot::ActiveBinding { .. }) | None => false,
        }
    }

    /// Looks up a callable (`Closure` or `Builtin`) without side effects if already eager (`None` if unbound).
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `name` - Function name.
    ///
    /// # Returns
    /// `Some(RVal)` when an eager callable binding exists along the lexical chain.
    #[must_use]
    pub fn lookup_callable_opt(&self, env_id: u32, name: &str) -> Option<RVal> {
        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let env = usize::try_from(eid).ok().and_then(|i| self.envs.get(i))?;
            if let Some(VarSlot::Eager(v)) = env.bindings.get(name)
                && matches!(v, RVal::Closure(_) | RVal::Builtin(_))
            {
                return Some(v.clone());
            }
            cur = env.parent;
        }
        None
    }

    /// Resolves `name` starting at `env_id`, forcing promises and optionally filtering to callables.
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `name` - Symbol name (including `..1`, `..2`, `.GlobalEnv`).
    /// * `callable_only` - When `true`, skips non-function bindings (R's callable lookup rule!).
    ///
    /// # Returns
    /// Resolved [`RVal`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `name` is unbound or missing with no default.
    pub fn lookup_var(&mut self, env_id: u32, name: &str, callable_only: bool) -> FlowResult<RVal> {
        if name == ".GlobalEnv" {
            return Ok(RVal::Env(Self::GLOBAL_ENV));
        }
        if let Some(num_str) = name.strip_prefix("..")
            && !num_str.is_empty()
            && num_str.chars().all(|c| c.is_ascii_digit())
            && let Ok(pos1) = num_str.parse::<usize>()
        {
            return self.eval_dot_elt(env_id, pos1);
        }

        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let slot_opt = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.bindings.get(name).cloned());
            let parent_opt = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.parent);
            if let Some(slot) = slot_opt {
                match slot {
                    VarSlot::Missing => {
                        return Err(rt_err(format!(
                            "argument \"{name}\" is missing, with no default"
                        ))
                        .into());
                    }
                    VarSlot::Dots(_) => {
                        return Err(rt_err("'...' used in an incorrect context").into());
                    }
                    VarSlot::Eager(v) => {
                        if !callable_only || matches!(v, RVal::Closure(_) | RVal::Builtin(_)) {
                            return Ok(v);
                        }
                    }
                    VarSlot::Promise { pid, .. } => {
                        let forced = self.force_promise(pid)?;
                        if !callable_only || matches!(forced, RVal::Closure(_) | RVal::Builtin(_)) {
                            return Ok(forced);
                        }
                    }
                    VarSlot::ActiveBinding { func, .. } => {
                        let computed = self.invoke_evaluated_callable(func, Vec::new(), eid)?.value;
                        if !callable_only || matches!(computed, RVal::Closure(_) | RVal::Builtin(_))
                        {
                            return Ok(computed);
                        }
                    }
                }
            }
            cur = parent_opt;
        }
        Err(rt_err(format!("object '{name}' not found")).into())
    }

    /// Forces and returns the 1-based `n`-th `...` element (`...elt(n)` / `..N`).
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `n_one_based` - 1-based variadic index.
    ///
    /// # Returns
    /// Forced `n`-th variadic argument [`RVal`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `...` is out of scope or `n` is out of bounds.
    pub fn eval_dot_elt(&mut self, env_id: u32, n_one_based: usize) -> FlowResult<RVal> {
        let dots = self.find_dots(env_id)?;
        if n_one_based == 0 || n_one_based > dots.len() {
            return Err(rt_err("the ... list contains fewer elements than requested").into());
        }
        let (_, pid) = dots
            .get(n_one_based.saturating_sub(1))
            .cloned()
            .unwrap_or((None, u32::MAX));
        self.force_promise(pid)
    }

    /// Locates the nearest `...` binding along `env_id`'s lexical chain without forcing promises.
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    ///
    /// # Returns
    /// Ordered `(optional_tag, promise_id)` pairs.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `...` is not bound in any enclosing frame.
    pub fn find_dots(&self, env_id: u32) -> FlowResult<Vec<(Option<String>, u32)>> {
        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if let Some(VarSlot::Dots(d)) = env.bindings.get("...") {
                return Ok(d.clone());
            }
            cur = env.parent;
        }
        Err(rt_err("'...' used in an incorrect context").into())
    }

    /// Forces all `...` promises in `env_id` into `(Option<String>, RVal)` pairs.
    ///
    /// # Arguments
    /// * `env_id` - Environment id.
    ///
    /// # Returns
    /// Forced `(tag, RVal)` vector.
    ///
    /// # Errors
    /// Propagates missing `...` or promise forcing errors.
    pub fn expand_dots_values(&mut self, env_id: u32) -> FlowResult<Vec<(Option<String>, RVal)>> {
        let dots = self.find_dots(env_id)?;
        let mut out = Vec::with_capacity(dots.len());
        for (tag, pid) in dots {
            out.push((tag, self.force_promise(pid)?));
        }
        Ok(out)
    }

    /// Signals a list of static R warning strings in `env_id`.
    ///
    /// # Arguments
    /// * `warns` - Warning messages.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` unless a handler performs a non-local transfer.
    ///
    /// # Errors
    /// Propagates non-local handler jumps (`tryCatch`, `invokeRestart`, `stop`).
    pub fn flush_warnings(&mut self, warns: Vec<&'static str>, env_id: u32) -> FlowResult<()> {
        for msg in warns {
            self.signal_warning(msg, env_id)?;
        }
        Ok(())
    }

    /// Signals an R `warning` condition wrapped in a `"muffleWarning"` restart.
    ///
    /// # Arguments
    /// * `msg` - Warning message.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when muffled or unhandled.
    ///
    /// # Errors
    /// Propagates exiting handler jumps or errors thrown by calling handlers.
    pub fn signal_warning(&mut self, msg: &str, env_id: u32) -> FlowResult<()> {
        let cond = Self::make_condition_obj(
            msg,
            vec![
                "simpleWarning".to_owned(),
                "warning".to_owned(),
                "condition".to_owned(),
            ],
        );
        let rid = self.fresh_id();
        self.restart_stack.push(RestartEntry {
            id: rid,
            name: "muffleWarning".to_owned(),
            handler_fn: None,
        });
        let res = self.signal_condition(cond, false, env_id);
        let _ = self.restart_stack.pop();
        match res {
            Ok(()) => Ok(()),
            Err(EvalFlow::RestartJump { restart_id, .. }) if restart_id == rid => Ok(()),
            Err(other) => Err(other),
        }
    }

    /// Signals an R `message` condition wrapped in a `"muffleMessage"` restart.
    ///
    /// # Arguments
    /// * `msg` - Message text (with trailing `\n` per R `simpleMessage` convention).
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` when muffled or printed.
    ///
    /// # Errors
    /// Propagates exiting handler jumps or errors thrown by calling handlers.
    pub fn signal_message(&mut self, msg: &str, env_id: u32) -> FlowResult<()> {
        let with_nl = if msg.ends_with('\n') {
            msg.to_owned()
        } else {
            format!("{msg}\n")
        };
        let cond = Self::make_condition_obj(
            with_nl,
            vec![
                "simpleMessage".to_owned(),
                "message".to_owned(),
                "condition".to_owned(),
            ],
        );
        let rid = self.fresh_id();
        self.restart_stack.push(RestartEntry {
            id: rid,
            name: "muffleMessage".to_owned(),
            handler_fn: None,
        });
        let res = self.signal_condition(cond, false, env_id);
        let _ = self.restart_stack.pop();
        match res {
            Ok(()) => Ok(()),
            Err(EvalFlow::RestartJump { restart_id, .. }) if restart_id == rid => Ok(()),
            Err(other) => Err(other),
        }
    }

    /// Signals a structured condition object across `withCallingHandlers` and `tryCatch` frames.
    ///
    /// # Arguments
    /// * `cond` - Condition `list` object.
    /// * `is_error` - Whether unhandled completion must abort with `EvalFlow::Error`.
    /// * `env_id` - Signal site environment id.
    ///
    /// # Returns
    /// `Ok(())` for unhandled non-error conditions.
    ///
    /// # Errors
    /// Returns [`EvalFlow::ExitingCatch`], [`EvalFlow::RestartJump`], or [`EvalFlow::Error`].
    pub fn signal_condition(&mut self, cond: RVal, is_error: bool, env_id: u32) -> FlowResult<()> {
        let cond_classes = self.class_of(&cond);
        let mut popped = Vec::with_capacity(self.handler_stack.len());
        while let Some(entry) = self.handler_stack.pop() {
            match &entry {
                HandlerEntry::Exiting { id, handlers } => {
                    for cls in &cond_classes {
                        if let Some(hfn) = handlers.get(cls).cloned() {
                            let hid = *id;
                            self.handler_stack.push(entry);
                            self.handler_stack.extend(popped.into_iter().rev());
                            return Err(EvalFlow::ExitingCatch {
                                handler_id: hid,
                                handler_fn: hfn,
                                condition: cond,
                            });
                        }
                    }
                    popped.push(entry);
                }
                HandlerEntry::Calling {
                    handlers,
                    env_id: h_env,
                } => {
                    let h_env_val = *h_env;
                    let matched_fn = cond_classes
                        .iter()
                        .find_map(|cls| handlers.get(cls).cloned());
                    popped.push(entry);
                    if let Some(hfn) = matched_fn {
                        let call_res = self.invoke_evaluated_callable(
                            hfn,
                            vec![(None, cond.clone())],
                            h_env_val,
                        );
                        if let Err(err_flow) = call_res {
                            self.handler_stack.extend(popped.into_iter().rev());
                            return Err(err_flow);
                        }
                    }
                }
            }
        }
        self.handler_stack.extend(popped.into_iter().rev());
        let _ = env_id;
        if is_error {
            self.on_unhandled_error(env_id)?;
            let msg = Self::extract_condition_message(&cond);
            return Err(rt_err(if msg.is_empty() {
                "error condition signaled".to_owned()
            } else {
                msg
            })
            .into());
        }
        if cond_classes.iter().any(|c| c == "message") {
            let msg = Self::extract_condition_message(&cond);
            let _ = self.emit_message_str(&msg);
        } else if cond_classes.iter().any(|c| c == "warning") {
            let msg = Self::extract_condition_message(&cond);
            let _ = self.emit_message_str(&format!("Warning message:\n{msg}\n"));
        }
        Ok(())
    }

    /// Coerces an `if`/`while` condition [`RVal`] to a strict scalar `bool` (R 4.2+ length-1 rule).
    ///
    /// # Arguments
    /// * `cond` - Evaluated condition [`RVal`].
    ///
    /// # Returns
    /// `true` or `false`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on length `0`, length `> 1`, `NA`, or unconvertible types.
    pub fn eval_scalar_cond(&self, cond: &RVal) -> FlowResult<bool> {
        let lgls = to_lgl_vec(cond)?;
        if lgls.is_empty() {
            return Err(rt_err("argument is of length zero").into());
        }
        if lgls.len() > 1 {
            return Err(rt_err("the condition has length > 1").into());
        }
        match lgls.first().copied().unwrap_or(RLogical::Na) {
            RLogical::True => Ok(true),
            RLogical::False => Ok(false),
            RLogical::Na => Err(rt_err("missing value where TRUE/FALSE needed").into()),
        }
    }

    /// Evaluates any homoiconic [`RVal`] in `env_id`.
    ///
    /// # Arguments
    /// * `expr` - Expression or self-evaluating literal [`RVal`].
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`] pairing result value and visibility.
    ///
    /// # Errors
    /// Propagates structured control transfers (`Return`, `Break`, `Next`, `ExitingCatch`, `RestartJump`, `Error`).
    pub fn eval_expr(&mut self, expr: &RVal, env_id: u32) -> FlowResult {
        match expr {
            RVal::Symbol(s) => {
                if s.is_empty() {
                    return Err(rt_err("attempt to use zero-length variable name").into());
                }
                Ok(EvalOutput::vis(self.lookup_var(env_id, s, false)?))
            }
            RVal::MissingArg => Err(rt_err("argument is missing, with no default").into()),
            RVal::Call(lc) => self.eval_call(expr, lc, env_id),
            RVal::Null
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Ok(EvalOutput::vis(expr.clone())),
        }
    }

    /// Evaluates a [`LangCall`] (`special forms` first, then general callable invocation).
    ///
    /// # Arguments
    /// * `full_call_val` - Full [`RVal::Call`] for `sys.call()`.
    /// * `lc` - [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows.
    #[allow(clippy::too_many_lines)]
    fn eval_call(&mut self, full_call_val: &RVal, lc: &LangCall, env_id: u32) -> FlowResult {
        if let RVal::Symbol(op) = &lc.head {
            match op.as_str() {
                "{" => return self.eval_brace_block_special(lc, env_id),
                "(" => {
                    let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let out = self.eval_expr(inner, env_id)?;
                    return Ok(EvalOutput::vis(out.value));
                }
                "if" => {
                    let c_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let t_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                    let c_val = self.eval_expr(c_expr, env_id)?.value;
                    if self.eval_scalar_cond(&c_val)? {
                        return self.eval_expr(t_expr, env_id);
                    }
                    if let Some((_, e_expr)) = lc.args.get(2) {
                        return self.eval_expr(e_expr, env_id);
                    }
                    return Ok(EvalOutput::invis(RVal::Null));
                }
                "while" => return self.eval_while_loop_special(&lc.args, env_id),
                "repeat" => return self.eval_repeat_loop_special(&lc.args, env_id),
                "for" => {
                    self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
                    let loop_res = self.eval_for_loop(&lc.args, env_id);
                    self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
                    return loop_res;
                }
                "break" => return Err(EvalFlow::Break),
                "next" => return Err(EvalFlow::Next),
                "return" => {
                    let val = if let Some((_, a0)) = lc.args.first() {
                        self.eval_expr(a0, env_id)?
                    } else {
                        EvalOutput::vis(RVal::Null)
                    };
                    return Err(EvalFlow::Return(val));
                }
                "function" => return Ok(self.eval_function_def(&lc.args, env_id)),
                "<-" | ":=" | "=" => {
                    return self.eval_assignment(&lc.args, false, env_id);
                }
                "<<-" => {
                    return self.eval_assignment(&lc.args, true, env_id);
                }
                "&&" | "||" => return self.eval_short_circuit_logic(op, &lc.args, env_id),
                "%|%" | "%||%"
                    if self
                        .lookup_var(env_id, op, true)
                        .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == *op)) =>
                {
                    if !self
                        .lang_version
                        .supports(rook_core::RLanguageVersion::R4_4)
                    {
                        return Err(EvalFlow::Error(
                            rook_error::RookError::FeatureRequiresNewerRVersion {
                                feature: "null-coalescing operator '%||%'",
                                required: rook_core::RLanguageVersion::R4_4,
                                selected: self.lang_version,
                                span: rook_core::Span::point(
                                    rook_core::FileId::MIN,
                                    rook_core::BytePos::ZERO,
                                ),
                            },
                        ));
                    }
                    let lhs_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let lhs_val = self.eval_expr(lhs_e, env_id)?.value;
                    if matches!(lhs_val, RVal::Null) {
                        let rhs_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                        return self.eval_expr(rhs_e, env_id);
                    }
                    return Ok(EvalOutput::vis(lhs_val));
                }
                "~" => {
                    return Ok(EvalOutput::vis(Self::build_formula_call_val(
                        full_call_val,
                        env_id,
                    )));
                }
                "::" | ":::" => return self.eval_namespace_access(op == ":::", &lc.args),
                "$" => return self.eval_dollar_op(&lc.args, env_id),
                "@" => return self.eval_slot_op(&lc.args, env_id),
                "quote" => {
                    let q = lc.args.first().map_or(RVal::MissingArg, |(_, v)| v.clone());
                    return Ok(EvalOutput::vis(q));
                }
                "expression" => {
                    return Ok(EvalOutput::vis(Self::build_expression_vec_val(&lc.args)));
                }
                "substitute" => return self.eval_substitute_special(&lc.args, env_id),
                "bquote" => return self.eval_bquote_special(&lc.args, env_id),
                "missing" => return self.eval_missing_special(&lc.args, env_id),
                "on.exit" => return self.eval_on_exit_special(&lc.args, env_id),
                "switch" => return self.eval_switch_special(&lc.args, env_id),
                "tryCatch" => return self.eval_try_catch_special(&lc.args, env_id),
                "withCallingHandlers" => {
                    return self.eval_with_calling_handlers(&lc.args, env_id);
                }
                "withRestarts" => return self.eval_with_restarts(&lc.args, env_id),
                "suppressWarnings" => return self.eval_suppress(&lc.args, true, env_id),
                "suppressMessages" => return self.eval_suppress(&lc.args, false, env_id),
                "evalq" => return self.eval_evalq_special(&lc.args, env_id),
                "local" => return self.eval_local_special(&lc.args, env_id),
                "withVisible" => return self.eval_with_visible_special(&lc.args, env_id),
                "delayedAssign" => return self.eval_delayed_assign(&lc.args, env_id),
                "declare"
                    if self
                        .lookup_var(env_id, "declare", true)
                        .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "declare")) =>
                {
                    return self.eval_declare_special(&lc.args, env_id);
                }
                "?" if self
                    .lookup_var(env_id, "?", true)
                    .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "?")) =>
                {
                    return self.eval_question_help_special(lc, env_id);
                }
                _ => {}
            }
            if let Some(nse_res) = self.try_eval_nse_named_builtin_call(op, lc, env_id) {
                return nse_res;
            }
        }

        let callee = match &lc.head {
            RVal::Symbol(fname) => self.lookup_var(env_id, fname, true)?,
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => self.eval_expr(&lc.head, env_id)?.value,
        };
        self.invoke_raw_call(&callee, &lc.args, full_call_val, env_id)
    }

    /// Evaluates `{ ... }` statement blocks with `srcref` debugger stepping.
    ///
    /// # Arguments
    /// * `lc` - Block [`LangCall`] node.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`] of the final statement (or visible `NULL` when empty).
    ///
    /// # Errors
    /// Propagates statement evaluation or debugger flows.
    #[inline(never)]
    fn eval_brace_block_special(&mut self, lc: &LangCall, env_id: u32) -> FlowResult {
        let block_srs: Option<Vec<RVal>> = lc.attrs.custom.get("srcref").and_then(|v| {
            if let RVal::List(lb) = v {
                Some(lb.elems.clone())
            } else {
                None
            }
        });
        let mut last = EvalOutput::vis(RVal::Null);
        for (idx, (_, stmt)) in lc.args.iter().enumerate() {
            let stmt_sr = block_srs
                .as_ref()
                .and_then(|v| v.get(idx.saturating_add(1)))
                .or_else(|| stmt.attrs().and_then(|a| a.custom.get("srcref")));
            self.on_block_statement_step(idx.saturating_add(1), stmt, stmt_sr, env_id)?;
            let _ = core::mem::replace(&mut last.value, RVal::Null);
            last = self.eval_expr(stmt, env_id)?;
        }
        Ok(last)
    }

    /// Evaluates `while (cond) body` loops.
    ///
    /// # Arguments
    /// * `args` - `[cond_expr, body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates condition or body evaluation flows.
    #[inline(never)]
    fn eval_while_loop_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let c_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
        let loop_res: FlowResult = (|| {
            loop {
                let c_val = self.eval_expr(c_expr, env_id)?.value;
                if !self.eval_scalar_cond(&c_val)? {
                    break;
                }
                self.on_loop_body_step_probe(b_expr, env_id)?;
                match self.eval_expr(b_expr, env_id) {
                    Ok(_) | Err(EvalFlow::Next) => {}
                    Err(EvalFlow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            Ok(EvalOutput::invis(RVal::Null))
        })();
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
        loop_res
    }

    /// Evaluates `repeat body` loops.
    ///
    /// # Arguments
    /// * `args` - `[body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `NULL` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates body evaluation flows.
    #[inline(never)]
    fn eval_repeat_loop_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let b_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_add(1);
        let loop_res: FlowResult = (|| {
            loop {
                self.on_loop_body_step_probe(b_expr, env_id)?;
                match self.eval_expr(b_expr, env_id) {
                    Ok(_) | Err(EvalFlow::Next) => {}
                    Err(EvalFlow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            Ok(EvalOutput::invis(RVal::Null))
        })();
        self.debugger.loop_depth = self.debugger.loop_depth.saturating_sub(1);
        loop_res
    }

    /// Constructs a `"formula"`-classed language object capturing `.Environment = env_id`.
    ///
    /// # Arguments
    /// * `full_call_val` - Full `~` [`RVal::Call`].
    /// * `env_id` - Capturing lexical environment id.
    ///
    /// # Returns
    /// Formula [`RVal`].
    #[inline(never)]
    fn build_formula_call_val(full_call_val: &RVal, env_id: u32) -> RVal {
        let mut f_val = full_call_val.clone();
        let mut dummy: u64 = 0;
        let _ = f_val.attrs_mut(&mut dummy).map(|at| {
            at.class = Some(vec!["formula".to_owned()]);
            at.custom
                .insert(".Environment".to_owned(), RVal::Env(env_id));
        });
        f_val
    }

    /// Constructs an unevaluated `expression(...)` vector [`RVal::List`].
    ///
    /// # Arguments
    /// * `args` - Raw `(optional_tag, RVal)` expressions.
    ///
    /// # Returns
    /// Expression vector [`RVal`].
    #[inline(never)]
    fn build_expression_vec_val(args: &[(Option<String>, RVal)]) -> RVal {
        let elems = args.iter().map(|(_, v)| v.clone()).collect();
        RVal::List(Rc::new(crate::value::ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: true,
            attrs: crate::value::RAttrs::default(),
        }))
    }

    /// Evaluates `withVisible(expr)` returning `list(value = ..., visible = ...)`.
    ///
    /// # Arguments
    /// * `args` - `[expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Named list [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates inner expression evaluation flows.
    #[inline(never)]
    fn eval_with_visible_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let out = self.eval_expr(e, env_id)?;
        Ok(EvalOutput::vis(RVal::list_with_names(
            vec![out.value, RVal::scalar_bool(out.visible)],
            Some(vec![Some("value".to_owned()), Some("visible".to_owned())]),
        )))
    }

    /// Dispatches non-standard evaluation (NSE) stdlib builtins (`help`, `trace`, `library`,
    /// `with`/`subset`, `curve`, `lm`/`glm` data-masked arguments, `gaussian` link symbols,
    /// `system.time`, `capture.output`, `save`, and `textConnection`) outside [`Self::eval_call`]'s
    /// hot recursion stack frame.
    ///
    /// # Arguments
    /// * `op` - Callee symbol name.
    /// * `lc` - Full [`LangCall`] payload.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Some(FlowResult)` when `op` matched an unshadowed NSE builtin, otherwise `None`.
    #[inline(never)]
    #[allow(clippy::too_many_lines)]
    fn try_eval_nse_named_builtin_call(
        &mut self,
        op: &str,
        lc: &LangCall,
        env_id: u32,
    ) -> Option<FlowResult> {
        if matches!(op, "help" | "example")
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some((|| {
                let mut eval_args = Vec::with_capacity(lc.args.len());
                let mut char_only = false;
                for (tag, expr) in &lc.args {
                    if tag.as_deref() == Some("character.only") {
                        let cv = self.eval_expr(expr, env_id)?.value;
                        char_only = self.eval_scalar_cond(&cv)?;
                    }
                }
                for (idx, (tag, expr)) in lc.args.iter().enumerate() {
                    let is_topic_slot = idx == 0 && tag.as_deref().is_none_or(|t| t == "topic");
                    if is_topic_slot
                        && !char_only
                        && let RVal::Symbol(sym) = expr
                    {
                        eval_args.push((tag.clone(), RVal::scalar_str(sym.clone())));
                    } else if matches!(expr, RVal::MissingArg) {
                        eval_args.push((tag.clone(), RVal::MissingArg));
                    } else {
                        eval_args.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
                    }
                }
                self.eval_help_rd_builtin(op, &eval_args, env_id)
            })());
        }
        if matches!(op, "trace" | "untrace")
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some((|| {
                let mut eval_args = Vec::with_capacity(lc.args.len());
                for (idx, (tag, expr)) in lc.args.iter().enumerate() {
                    let is_what_slot = idx == 0 && tag.as_deref().is_none_or(|t| t == "what");
                    if is_what_slot && let RVal::Symbol(sym) = expr {
                        let resolved = match self.lookup_var(env_id, sym, false) {
                            Ok(v) if v.typeof_str() == "character" => v,
                            _ => RVal::scalar_str(sym.clone()),
                        };
                        eval_args.push((tag.clone(), resolved));
                    } else if matches!(expr, RVal::MissingArg) {
                        eval_args.push((tag.clone(), RVal::MissingArg));
                    } else {
                        eval_args.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
                    }
                }
                self.eval_debugger_builtin(op, &eval_args, env_id)
            })());
        }
        if matches!(op, "library" | "require" | "detach")
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some(self.eval_nse_package_call(op, &lc.args, env_id));
        }
        if matches!(op, "with" | "within" | "subset" | "transform")
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some(self.eval_dataframe_nse_special(op, &lc.args, env_id));
        }
        if op == "curve"
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "curve"))
        {
            return Some(self.eval_curve_nse_special(&lc.args, env_id));
        }
        if matches!(
            op,
            "xtabs"
                | "aggregate"
                | "lm"
                | "glm"
                | "model.frame"
                | "t.test"
                | "wilcox.test"
                | "var.test"
        ) && lc
            .args
            .iter()
            .any(|(t, _)| matches!(t.as_deref(), Some("subset" | "weights" | "offset")))
            && self
                .lookup_var(env_id, op, true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some((|| {
                let mut eval_args = Vec::with_capacity(lc.args.len());
                for (t, a_expr) in &lc.args {
                    if !matches!(t.as_deref(), Some("subset" | "weights" | "offset")) {
                        eval_args.push((t.clone(), self.eval_expr(a_expr, env_id)?.value));
                    }
                }
                let data_pos = if op == "glm" { 2 } else { 1 };
                let data_val = Self::arg_by_tag_or_pos(&eval_args, "data", data_pos);
                let mask_env =
                    data_val.map_or(env_id, |dv| self.populate_data_mask_env(dv, env_id));
                for (t, a_expr) in &lc.args {
                    if matches!(t.as_deref(), Some("subset" | "weights" | "offset")) {
                        let masked_v = self.eval_expr(a_expr, mask_env)?.value;
                        eval_args.push((t.clone(), masked_v));
                    }
                }
                self.call_builtin_ext(op, eval_args, env_id)
            })());
        }
        if matches!(
            op,
            "gaussian"
                | "binomial"
                | "poisson"
                | "Gamma"
                | "quasi"
                | "quasibinomial"
                | "quasipoisson"
        ) && lc.args.iter().any(|(_, a)| {
            matches!(
                a,
                RVal::Symbol(s)
                    if matches!(
                        s.as_str(),
                        "identity"
                            | "log"
                            | "inverse"
                            | "logit"
                            | "probit"
                            | "cloglog"
                            | "sqrt"
                            | "constant"
                            | "mu"
                    )
            )
        }) && self
            .lookup_var(env_id, op, true)
            .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == op))
        {
            return Some((|| {
                let mut eval_args = Vec::with_capacity(lc.args.len());
                for (t, a_expr) in &lc.args {
                    let val = match a_expr {
                        RVal::Symbol(s)
                            if matches!(
                                s.as_str(),
                                "identity"
                                    | "log"
                                    | "inverse"
                                    | "logit"
                                    | "probit"
                                    | "cloglog"
                                    | "sqrt"
                                    | "constant"
                                    | "mu"
                            ) =>
                        {
                            RVal::scalar_str(s.clone())
                        }
                        RVal::Null
                        | RVal::MissingArg
                        | RVal::Symbol(_)
                        | RVal::Atomic(_)
                        | RVal::CompactSeq(..)
                        | RVal::AltRep(_)
                        | RVal::List(_)
                        | RVal::Call(_)
                        | RVal::Closure(_)
                        | RVal::Builtin(_)
                        | RVal::Env(_)
                        | RVal::S4(_)
                        | RVal::ExternalPtr(_)
                        | RVal::WeakRef(_) => self.eval_expr(a_expr, env_id)?.value,
                    };
                    eval_args.push((t.clone(), val));
                }
                self.call_builtin_ext(op, eval_args, env_id)
            })());
        }
        if op == "system.time"
            && self
                .lookup_var(env_id, "system.time", true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "system.time"))
        {
            return Some(self.eval_system_time_special(&lc.args, env_id));
        }
        if op == "capture.output"
            && self
                .lookup_var(env_id, "capture.output", true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "capture.output"))
        {
            return Some(self.eval_capture_output_special(&lc.args, env_id));
        }
        if op == "save"
            && self
                .lookup_var(env_id, "save", true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "save"))
        {
            return Some(self.eval_save_special(&lc.args, env_id));
        }
        if op == "textConnection"
            && let Some((first_tag, RVal::Symbol(sym_name))) = lc.args.first()
            && first_tag.as_deref().is_none_or(|t| t == "object")
            && self
                .lookup_var(env_id, "textConnection", true)
                .is_ok_and(|v| matches!(v, RVal::Builtin(b) if b == "textConnection"))
        {
            return Some((|| {
                let mut rest_eval = Vec::with_capacity(lc.args.len());
                for (idx, (tag, expr)) in lc.args.iter().enumerate() {
                    if idx == 0 {
                        rest_eval.push((None, RVal::Null));
                    } else {
                        rest_eval.push((tag.clone(), self.eval_expr(expr, env_id)?.value));
                    }
                }
                let open_mode = crate::conn_builtins::opt_str_arg(&rest_eval, "open", 1, "r")?;
                let first_val = if open_mode.starts_with('w') || open_mode.starts_with('a') {
                    RVal::scalar_str(sym_name.clone())
                } else {
                    self.eval_expr(&RVal::Symbol(sym_name.clone()), env_id)?
                        .value
                };
                let _ = rest_eval.first_mut().map(|slot0| slot0.1 = first_val);
                self.eval_conn_builtin("textConnection", &rest_eval, env_id)
            })());
        }
        None
    }

    /// Evaluates `for (var in seq) body` with `O(1)` `CompactSeqDesc` iteration and empty-seq `NULL` binding!
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var), seq_expr, body_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates non-loop control transfers.
    fn eval_for_loop(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, RVal::Symbol(vname))) = args.first() else {
            return Err(rt_err("invalid 'for' loop variable").into());
        };
        let seq_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let body_expr = args.get(2).map_or(&RVal::Null, |(_, v)| v);
        let snap = self.eval_expr(seq_expr, env_id)?.value;

        if snap.r_len_u64() == 0 {
            self.set_var(env_id, vname.clone(), RVal::Null);
            return Ok(EvalOutput::invis(RVal::Null));
        }

        // O(1) CompactSeq iteration without allocating a heap vector!
        if let RVal::CompactSeq(seq, mode, _) = snap {
            for k in 0..seq.len {
                let raw_v = seq.get_zero_based(k).unwrap_or(0);
                let elem = match mode {
                    crate::value::CompactSeqMode::Integer => {
                        if let Ok(v32) = i32::try_from(raw_v)
                            && let Some(ri) = RInteger::from_finite_i32(v32)
                        {
                            RVal::scalar_int(ri)
                        } else {
                            RVal::scalar_dbl(rook_core::RDouble::from_f64(
                                rook_rt::seq::i64_to_f64_approx(raw_v),
                            ))
                        }
                    }
                    crate::value::CompactSeqMode::Double => RVal::scalar_dbl(
                        rook_core::RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(raw_v)),
                    ),
                };
                self.set_var(env_id, vname.clone(), elem);
                self.on_loop_body_step_probe(body_expr, env_id)?;
                match self.eval_expr(body_expr, env_id) {
                    Ok(_) | Err(EvalFlow::Next) => {}
                    Err(EvalFlow::Break) => break,
                    Err(other) => return Err(other),
                }
            }
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let elems = to_list_elems(&snap).unwrap_or_default();
        for elem in elems {
            self.set_var(env_id, vname.clone(), elem);
            self.on_loop_body_step_probe(body_expr, env_id)?;
            match self.eval_expr(body_expr, env_id) {
                Ok(_) | Err(EvalFlow::Next) => {}
                Err(EvalFlow::Break) => break,
                Err(other) => return Err(other),
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `function(formals_pairlist, body)` into a [`RVal::Closure`].
    ///
    /// # Arguments
    /// * `args` - `[formals_pairlist, body_expr]`.
    /// * `env_id` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Visible [`RVal::Closure`].
    fn eval_function_def(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> EvalOutput {
        let mut params = Vec::new();
        if let Some((_, RVal::List(lb))) = args.first() {
            for (i, def_expr) in lb.elems.iter().enumerate() {
                let pname = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .and_then(Option::as_deref)
                    .unwrap_or("")
                    .to_owned();
                let is_dots = pname == "...";
                let default_expr = if matches!(def_expr, RVal::MissingArg) {
                    None
                } else {
                    Some(def_expr.clone())
                };
                params.push(FormalSpec {
                    name: pname,
                    default_expr,
                    is_dots,
                });
            }
        }
        let body = args.get(1).map_or(RVal::Null, |(_, b)| b.clone());
        let id = self.fresh_id();
        let fallback_gen = EnvGenId::new(env_id, 0);
        let env_gen = self.env_gen_id(env_id).unwrap_or(fallback_gen);
        let upvals = self.resolve_lexical_upvalues(env_id, &params, &body);
        let mut cl_val = ClosureVal::new_with_upvalues(
            id,
            params,
            body,
            env_gen,
            self.base_guard_epoch,
            &upvals,
        );
        if self.base_guard_epoch != BaseGuardEpoch::INITIAL
            && let Some(ref plan) = cl_val.fast_plan
            && self.is_any_guarded_sym_shadowed(env_id, &plan.guarded_syms)
        {
            cl_val.fast_plan = None;
        }
        if let Some((_, sr_arg)) = args.get(2)
            && !matches!(sr_arg, RVal::Null | RVal::MissingArg)
        {
            cl_val
                .attrs
                .custom
                .insert("srcref".to_owned(), sr_arg.clone());
        }
        EvalOutput::vis(RVal::Closure(Rc::new(cl_val)))
    }

    /// Evaluates scalar short-circuit `&&` and `||` (Kleene short-circuit: RHS skipped when determined!).
    ///
    /// # Arguments
    /// * `op` - `"&&"` or `"||"`.
    /// * `args` - `[lhs_expr, rhs_expr]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on non-scalar logical operands (`length != 1`).
    fn eval_short_circuit_logic(
        &mut self,
        op: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let l_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let r_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let lv = to_lgl_vec(&self.eval_expr(l_expr, env_id)?.value)?;
        if lv.len() != 1 {
            return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
        }
        let a = lv.first().copied().unwrap_or(RLogical::Na);
        if op == "&&" && a == RLogical::False {
            return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::False)));
        }
        if op == "||" && a == RLogical::True {
            return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::True)));
        }
        let rv = to_lgl_vec(&self.eval_expr(r_expr, env_id)?.value)?;
        if rv.len() != 1 {
            return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
        }
        let b = rv.first().copied().unwrap_or(RLogical::Na);
        let res = if op == "&&" {
            a.kleene_and(b)
        } else {
            a.kleene_or(b)
        };
        Ok(EvalOutput::vis(RVal::scalar_lgl(res)))
    }

    /// Evaluates `base$field` (S3 `$.<cls>` internal generic, exact on `Env`, partial prefix on `List`, error on atomic!).
    ///
    /// # Arguments
    /// * `args` - `[base_expr, field_sym_or_str]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Extracted [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `$` is applied to an unclassed atomic vector.
    fn eval_dollar_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let base_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let field_name = match args.get(1).map(|(_, v)| v) {
            Some(RVal::Symbol(s)) => s.clone(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
            None => String::new(),
        };
        let base = self.eval_expr(base_expr, env_id)?.value;

        if let RVal::S4(ref s4) = base {
            if let Some(out) = self.try_dispatch_s4_direct(
                "$",
                &[base.clone(), RVal::scalar_str(field_name.clone())],
                vec![
                    (None, base.clone()),
                    (None, RVal::scalar_str(field_name.clone())),
                ],
                None,
                env_id,
            )? {
                return Ok(out);
            }
            if self.ref_classes.contains_key(&s4.class_name) {
                return self.eval_ref_class_dollar(&base, &field_name);
            }
        }

        if self.val_is_object(&base)
            && !matches!(base, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("$", None, &base, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "$".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![(None, base), (None, RVal::scalar_str(field_name))],
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        match base {
            RVal::Null => Ok(EvalOutput::vis(RVal::Null)),
            RVal::Env(eid) => {
                // Exact match ONLY, no inheritance (`inherits = FALSE`)!
                let has_exact = usize::try_from(eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .is_some_and(|e| e.bindings.contains_key(&field_name));
                if has_exact {
                    Ok(EvalOutput::vis(self.lookup_var(eid, &field_name, false)?))
                } else {
                    Ok(EvalOutput::vis(RVal::Null))
                }
            }
            RVal::List(lb) => {
                if let Some(elem) = lb
                    .attrs
                    .names
                    .as_deref()
                    .and_then(|nms| match_name_index(nms, &field_name, false))
                    .and_then(|pos| lb.elems.get(pos))
                {
                    return Ok(EvalOutput::vis(elem.clone()));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("$ operator is invalid for atomic vectors").into()),
        }
    }

    /// Evaluates `obj@slot` S4 slot extraction.
    ///
    /// # Arguments
    /// * `args` - `[obj_expr, slot_sym]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Slot value [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `obj` is not S4 or `slot` does not exist.
    fn eval_slot_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let obj_expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let sname = match args.get(1).map(|(_, v)| v) {
            Some(RVal::Symbol(s)) => s.clone(),
            Some(v) => to_chr_vec(v)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default(),
            None => String::new(),
        };
        let obj = self.eval_expr(obj_expr, env_id)?.value;
        if let RVal::S4(s4) = obj {
            let Some(val) = s4.slots.get(&sname) else {
                return Err(rt_err(format!("no slot of name \"{sname}\" for this object")).into());
            };
            return Ok(EvalOutput::vis(val.clone()));
        }
        if obj.is_object() {
            if let Some((mname, mfn, rem)) = self.find_s3_op_or_group("@", None, &obj, env_id) {
                let ctx = S3ActiveContext {
                    generic: "@".to_owned(),
                    method_name: mname,
                    remaining_classes: rem,
                    forwarded_args: vec![(None, obj), (None, RVal::scalar_str(sname))],
                    search_env: env_id,
                };
                return self.invoke_s3_method_with_ctx(mfn, ctx);
            }
            if self.class_of(&obj).iter().any(|c| c == "S7_object") {
                let Some(val) = obj.attrs().and_then(|a| a.custom.get(&sname)).cloned() else {
                    return Err(rt_err(format!(
                        "no property of name \"{sname}\" for this S7 object"
                    ))
                    .into());
                };
                return Ok(EvalOutput::vis(val));
            }
        }
        Err(rt_err("trying to get slot from an object of a basic class").into())
    }

    /// Evaluates `<-` / `<<-` including single-owner zero-copy mutations and GNU R's nested replacement rule.
    ///
    /// # Arguments
    /// * `args` - `[lhs_target, rhs_expr]`.
    /// * `is_super` - `true` for `<<-`, `false` for `<-`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Invisible `rhs` value (`EvalOutput::invis(rhs)`).
    ///
    /// # Errors
    /// Propagates evaluation or invalid-target errors.
    fn eval_assignment(
        &mut self,
        args: &[(Option<String>, RVal)],
        is_super: bool,
        env_id: u32,
    ) -> FlowResult {
        let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs_expr = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let rhs_val = self.eval_expr(rhs_expr, env_id)?.value;
        self.assign_to_target(lhs, rhs_val.clone(), is_super, env_id)?;
        Ok(EvalOutput::invis(rhs_val))
    }

    /// Recursively assigns `rhs_val` into `lhs` (`Symbol`, string name, or complex replacement `Call`).
    ///
    /// # Arguments
    /// * `lhs` - Target expression.
    /// * `rhs_val` - Already-evaluated RHS value.
    /// * `is_super` - `true` for `<<-` at the base variable binding.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// `Ok(())` once the base binding or environment is mutated.
    ///
    /// # Errors
    /// Propagates setter or invalid-LHS errors.
    #[allow(clippy::too_many_lines)]
    fn assign_to_target(
        &mut self,
        lhs: &RVal,
        rhs_val: RVal,
        is_super: bool,
        env_id: u32,
    ) -> FlowResult<()> {
        match lhs {
            RVal::Symbol(name) => {
                if is_super {
                    self.super_set_var_checked(env_id, name.clone(), rhs_val)?;
                } else {
                    self.write_var_checked(env_id, name.clone(), rhs_val)?;
                }
                Ok(())
            }
            RVal::Atomic(vb) => {
                if let AtomicStorage::Character(chrs) = &vb.storage
                    && let [Some(name)] = chrs.as_slice()
                {
                    if is_super {
                        self.super_set_var_checked(env_id, name.clone(), rhs_val)?;
                    } else {
                        self.write_var_checked(env_id, name.clone(), rhs_val)?;
                    }
                    return Ok(());
                }
                Err(rt_err("invalid (do_set) left-hand side to assignment").into())
            }
            RVal::Call(lc) => {
                let RVal::Symbol(ref fn_name) = lc.head else {
                    return Err(rt_err("invalid function in complex assignment").into());
                };
                let Some((_, inner_target)) = lc.args.first() else {
                    return Err(rt_err("invalid complex assignment target").into());
                };
                let extra_raw = lc.args.get(1..).unwrap_or_default();

                // Environment / ReferenceClass `env$key <- rhs` and `env[[key]] <- rhs` mutate `Env` directly without rebinding `env`!
                if fn_name == "$" || fn_name == "[[" {
                    let recv = self.eval_expr(inner_target, env_id)?.value;
                    if fn_name == "$"
                        && let RVal::S4(ref s4) = recv
                        && self.ref_classes.contains_key(&s4.class_name)
                        && !self.has_s4_method_for_receiver("$<-", &recv)
                    {
                        let key = match extra_raw.first().map(|(_, v)| v) {
                            Some(RVal::Symbol(s)) => s.clone(),
                            Some(v) => to_chr_vec(v)?
                                .first()
                                .cloned()
                                .flatten()
                                .unwrap_or_default(),
                            None => String::new(),
                        };
                        self.assign_ref_class_field(&recv, &key, rhs_val)?;
                        return Ok(());
                    }
                    if let RVal::Env(eid) = recv {
                        let has_env_s3_setter = self.val_is_object(&recv)
                            && self
                                .find_s3_op_or_group(&format!("{fn_name}<-"), None, &recv, env_id)
                                .is_some();
                        if !has_env_s3_setter {
                            let key = if fn_name == "$" {
                                match extra_raw.first().map(|(_, v)| v) {
                                    Some(RVal::Symbol(s)) => s.clone(),
                                    Some(v) => to_chr_vec(v)?
                                        .first()
                                        .cloned()
                                        .flatten()
                                        .unwrap_or_default(),
                                    None => String::new(),
                                }
                            } else {
                                let kv = extra_raw
                                    .first()
                                    .map(|(_, expr)| self.eval_expr(expr, env_id).map(|o| o.value))
                                    .transpose()?
                                    .unwrap_or(RVal::Null);
                                if kv.typeof_str() != "character" || kv.r_len_u64() != 1 {
                                    return Err(
                                        rt_err("wrong args for environment subassignment").into()
                                    );
                                }
                                to_chr_vec(&kv)
                                    .unwrap_or_default()
                                    .first()
                                    .cloned()
                                    .flatten()
                                    .filter(|s| !s.is_empty())
                                    .ok_or_else(|| {
                                        rt_err("wrong args for environment subassignment")
                                    })?
                            };
                            self.write_var_checked(eid, key, rhs_val)?;
                            return Ok(());
                        }
                    }
                }

                // Single-owner zero-copy in-place fast path when `inner_target` is a plain `Symbol`!
                if let RVal::Symbol(var_name) = inner_target
                    && matches!(fn_name.as_str(), "[" | "[[" | "$" | "@")
                {
                    let target_env = self.find_binding_env(env_id, var_name, is_super);
                    self.check_binding_writable(target_env, var_name)?;
                    if !self.is_active_binding_in_env(target_env, var_name) {
                        // Force if currently a promise before taking unique ownership
                        let current_peek = self.lookup_var(target_env, var_name, false)?;
                        let setter_name = format!("{fn_name}<-");
                        let has_custom_s4_setter = matches!(current_peek, RVal::S4(_))
                            && self.has_s4_method_for_receiver(&setter_name, &current_peek);
                        let s3_setter = if self.val_is_object(&current_peek)
                            && !matches!(current_peek, RVal::S4(_))
                        {
                            self.find_s3_op_or_group(&setter_name, None, &current_peek, env_id)
                        } else {
                            None
                        };
                        let is_builtin_df_setter = s3_setter.as_ref().is_some_and(|(_, mfn, _)| {
                            matches!(
                                mfn,
                                RVal::Builtin(b)
                                    if matches!(
                                        b.as_str(),
                                        "$<-.data.frame" | "[[<-.data.frame" | "[<-.data.frame"
                                    )
                            )
                        });
                        let has_custom_s3_setter =
                            (s3_setter.is_some() && !is_builtin_df_setter) || has_custom_s4_setter;
                        drop(current_peek);

                        if !has_custom_s3_setter {
                            // Evaluate extra arguments BEFORE taking `var_name` out of its env slot!
                            let eval_extras: Vec<RVal> = if fn_name == "$" || fn_name == "@" {
                                let key = match extra_raw.first().map(|(_, v)| v) {
                                    Some(RVal::Symbol(s)) => s.clone(),
                                    Some(v) => to_chr_vec(&self.eval_expr(v, env_id)?.value)?
                                        .first()
                                        .cloned()
                                        .flatten()
                                        .unwrap_or_default(),
                                    None => String::new(),
                                };
                                vec![RVal::scalar_str(key)]
                            } else {
                                let mut ex = Vec::with_capacity(extra_raw.len());
                                for (_, ea) in extra_raw {
                                    if matches!(ea, RVal::MissingArg) {
                                        ex.push(RVal::MissingArg);
                                    } else {
                                        ex.push(self.eval_expr(ea, env_id)?.value);
                                    }
                                }
                                ex
                            };

                            // Take `var_name` out of `target_env` so `Rc::strong_count == 1` when unaliased!
                            let mut owned_val = self
                                .take_eager_var(target_env, var_name)
                                .unwrap_or(RVal::Null);
                            let old_addr = owned_val.tracemem_addr();
                            let prev_cow = self.cow_copies;
                            let mut warns = Vec::new();
                            let mut res_err: Option<EvalFlow> = None;
                            if is_builtin_df_setter {
                                let df_res = if fn_name == "[" {
                                    crate::dataframe::subassign_single_data_frame_in_place(
                                        &mut owned_val,
                                        &eval_extras,
                                        &rhs_val,
                                        &mut self.cow_copies,
                                    )
                                } else {
                                    let idx0 = eval_extras.first().unwrap_or(&RVal::Null);
                                    crate::dataframe::assign_column_in_place(
                                        &mut owned_val,
                                        idx0,
                                        &rhs_val,
                                        &mut self.cow_copies,
                                    )
                                };
                                if let Err(e) = df_res {
                                    res_err = Some(e.into());
                                }
                            } else {
                                match fn_name.as_str() {
                                    "[" => {
                                        if let Err(e) = apply_subassign_single(
                                            &mut owned_val,
                                            &eval_extras,
                                            &rhs_val,
                                            &mut self.cow_copies,
                                            &mut warns,
                                        ) {
                                            res_err = Some(e.into());
                                        }
                                    }
                                    "[[" | "$" => {
                                        let idx0 = eval_extras.first().unwrap_or(&RVal::Null);
                                        if let Err(e) = apply_subassign_double(
                                            &mut owned_val,
                                            idx0,
                                            &rhs_val,
                                            &mut self.cow_copies,
                                            &mut warns,
                                        ) {
                                            res_err = Some(e.into());
                                        }
                                    }
                                    _ => {
                                        let sname = eval_extras
                                            .first()
                                            .and_then(|v| to_chr_vec(v).ok())
                                            .and_then(|v| v.first().cloned().flatten())
                                            .unwrap_or_default();
                                        if let Err(e) = self.apply_s4_slot_assign(
                                            &mut owned_val,
                                            &sname,
                                            rhs_val,
                                        ) {
                                            res_err = Some(e);
                                        }
                                    }
                                }
                            }
                            if self.cow_copies > prev_cow {
                                self.on_cow_copy_observed(old_addr, &owned_val, lhs);
                            }
                            self.set_var(target_env, var_name.clone(), owned_val);
                            if let Some(err) = res_err {
                                return Err(err);
                            }
                            self.flush_warnings(warns, env_id)?;
                            return Ok(());
                        }
                    }
                }

                // General GNU R nested / setter-function replacement:
                // 1. Evaluate `cur_inner <- eval(inner_target)`
                // 2. Call `<fn_name><-(cur_inner, extra_args..., value = rhs_val)`
                // 3. Recursively `assign_to_target(inner_target, updated_inner)`
                let cur_inner = self.eval_expr(inner_target, env_id)?.value;
                let old_addr = cur_inner.tracemem_addr();
                let prev_cow = self.cow_copies;
                let setter_sym = format!("{fn_name}<-");
                let setter_fn = self.lookup_var(env_id, &setter_sym, true)?;
                let mut setter_args = Vec::with_capacity(extra_raw.len().saturating_add(2));
                setter_args.push((None, cur_inner));
                if fn_name == "$" || fn_name == "@" {
                    let key = match extra_raw.first().map(|(_, v)| v) {
                        Some(RVal::Symbol(s)) => RVal::scalar_str(s.clone()),
                        Some(other) => other.clone(),
                        None => RVal::scalar_str(""),
                    };
                    setter_args.push((None, key));
                } else {
                    for (t, ea) in extra_raw {
                        if matches!(ea, RVal::MissingArg) {
                            setter_args.push((t.clone(), RVal::MissingArg));
                        } else {
                            setter_args.push((t.clone(), self.eval_expr(ea, env_id)?.value));
                        }
                    }
                }
                setter_args.push((Some("value".to_owned()), rhs_val));
                let updated = self
                    .invoke_evaluated_callable(setter_fn, setter_args, env_id)?
                    .value;
                if self.cow_copies > prev_cow {
                    self.on_cow_copy_observed(old_addr, &updated, lhs);
                }
                self.assign_to_target(inner_target, updated, is_super, env_id)
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                Err(rt_err("invalid (do_set) left-hand side to assignment").into())
            }
        }
    }

    /// Removes `name` from `env_id` (promoting forced promises to eager) so single-owner `Rc` has `strong_count == 1`.
    ///
    /// # Arguments
    /// * `env_id` - Owning environment id.
    /// * `name` - Variable name.
    ///
    /// # Returns
    /// Uniquely detached [`RVal`].
    ///
    /// # Errors
    /// Propagates missing-variable or promise errors.
    fn take_eager_var(&mut self, env_id: u32, name: &str) -> FlowResult<RVal> {
        let taken = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get_mut(i))
            .and_then(|env| {
                matches!(env.bindings.get(name), Some(VarSlot::Eager(_)))
                    .then(|| env.bindings.remove(name))
                    .flatten()
            });
        if let Some(VarSlot::Eager(v)) = taken {
            return Ok(v);
        }
        self.lookup_var(env_id, name, false)
    }

    /// Mutates S4 slot `sname` on `target` after validating declared slot class.
    ///
    /// # Arguments
    /// * `target` - Mutable [`RVal::S4`].
    /// * `sname` - Slot name.
    /// * `val` - New slot value.
    ///
    /// # Returns
    /// `Ok(())` on valid assignment.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on non-S4 objects, unknown slots, or invalid slot types.
    pub fn apply_s4_slot_assign(
        &mut self,
        target: &mut RVal,
        sname: &str,
        val: RVal,
    ) -> FlowResult<()> {
        if !matches!(target, RVal::S4(_)) && self.class_of(target).iter().any(|c| c == "S7_object")
        {
            let _ = target.attrs_mut(&mut self.cow_copies).map(|attrs| {
                attrs.custom.insert(sname.to_owned(), val);
            });
            return Ok(());
        }
        let RVal::S4(rc) = target else {
            return Err(rt_err("object is not an S4 instance").into());
        };
        let class_name = rc.class_name.clone();
        let Some(schema) = self.s4_all_slots(&class_name) else {
            return Err(rt_err("unknown S4 class").into());
        };
        let Some(expected_cls) = schema.get(sname) else {
            return Err(rt_err(format!("'{sname}' is not a slot in class '{class_name}'")).into());
        };
        if !self.s4_value_matches_class(&val, expected_cls) {
            return Err(rt_err(format!(
                "assignment of an object of class '{}' is not valid for slot '{sname}'",
                self.class_of(&val)
                    .first()
                    .map_or("unknown", String::as_str)
            ))
            .into());
        }
        if Rc::strong_count(rc) > 1 {
            self.cow_copies = self.cow_copies.saturating_add(1);
        }
        let s4: &mut S4Box = Rc::make_mut(rc);
        s4.slots.insert(sname.to_owned(), val);
        Ok(())
    }

    /// Evaluates `substitute(expr, env)` (`NO` substitution when `env` is `.GlobalEnv`!).
    ///
    /// # Arguments
    /// * `args` - `[expr, optional_env]`.
    /// * `env_id` - Active caller environment id.
    ///
    /// # Returns
    /// Substituted homoiconic [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid `env` argument errors.
    fn eval_substitute_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let expr = args.first().map_or(&RVal::Null, |(_, v)| v);
        let sub_target = if let Some((_, e_arg)) = args.get(1) {
            self.eval_expr(e_arg, env_id)?.value
        } else {
            RVal::Env(env_id)
        };
        if sub_target == RVal::Env(Self::GLOBAL_ENV) {
            return Ok(EvalOutput::vis(expr.clone()));
        }
        Ok(EvalOutput::vis(self.substitute_walk(expr, &sub_target)))
    }

    /// Walks `expr` performing `substitute` against `sub_target` (`Env` or named `List`) without forcing promises!
    ///
    /// # Arguments
    /// * `expr` - Expression node.
    /// * `sub_target` - Non-global [`RVal::Env`] or [`RVal::List`].
    ///
    /// # Returns
    /// Substituted [`RVal`].
    fn substitute_walk(&self, expr: &RVal, sub_target: &RVal) -> RVal {
        match expr {
            RVal::Symbol(s) => match sub_target {
                RVal::Env(eid) => {
                    let Some(env) = usize::try_from(*eid).ok().and_then(|i| self.envs.get(i))
                    else {
                        return expr.clone();
                    };
                    match env.bindings.get(s) {
                        Some(VarSlot::Eager(v)) => v.clone(),
                        Some(VarSlot::Promise { pid, .. }) => usize::try_from(*pid)
                            .ok()
                            .and_then(|i| self.promises.get(i))
                            .map_or(expr, |p| &p.expr)
                            .clone(),
                        Some(VarSlot::Missing) => RVal::Symbol(String::new()),
                        Some(VarSlot::Dots(_) | VarSlot::ActiveBinding { .. }) | None => {
                            expr.clone()
                        }
                    }
                }
                RVal::List(lb) => {
                    if let Some(val) = lb
                        .attrs
                        .names
                        .as_ref()
                        .and_then(|nms| nms.iter().position(|n| n.as_deref() == Some(s.as_str())))
                        .and_then(|pos| lb.elems.get(pos))
                    {
                        return val.clone();
                    }
                    expr.clone()
                }
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Atomic(_)
                | RVal::CompactSeq(..)
                | RVal::AltRep(_)
                | RVal::Call(_)
                | RVal::Closure(_)
                | RVal::Builtin(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_)
                | RVal::WeakRef(_) => expr.clone(),
            },
            RVal::Call(lc) => {
                let new_head = self.substitute_walk(&lc.head, sub_target);
                let mut new_args = Vec::with_capacity(lc.args.len());
                for (tag, a) in &lc.args {
                    if matches!(a, RVal::Symbol(sym) if sym == "...")
                        && let RVal::Env(eid) = sub_target
                        && let Some(env) = usize::try_from(*eid).ok().and_then(|i| self.envs.get(i))
                        && let Some(VarSlot::Dots(dots)) = env.bindings.get("...")
                    {
                        new_args.extend(dots.iter().filter_map(|(dtag, dpid)| {
                            usize::try_from(*dpid)
                                .ok()
                                .and_then(|i| self.promises.get(i))
                                .map(|p| (dtag.clone(), p.expr.clone()))
                        }));
                        continue;
                    }
                    new_args.push((tag.clone(), self.substitute_walk(a, sub_target)));
                }
                RVal::make_call(new_head, new_args)
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => expr.clone(),
        }
    }

    /// Evaluates `bquote(expr, where = parent.frame(), splice = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Quasiquoted [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates errors inside `.()` / `..()` unquotes.
    fn eval_bquote_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, expr)) = args.first() else {
            return Err(rt_err("argument 'expr' is missing").into());
        };
        let mut where_env = env_id;
        let mut splice = false;
        for (idx, (tag, val_expr)) in args.iter().enumerate().skip(1) {
            let v = self.eval_expr(val_expr, env_id)?.value;
            match tag.as_deref() {
                Some("where") => {
                    if let RVal::Env(eid) = v {
                        where_env = eid;
                    }
                }
                Some("splice") => {
                    splice = self.eval_scalar_cond(&v)?;
                }
                _ if idx == 1 => {
                    if let RVal::Env(eid) = v {
                        where_env = eid;
                    }
                }
                _ if idx == 2 => {
                    splice = self.eval_scalar_cond(&v)?;
                }
                _ => {}
            }
        }
        Ok(EvalOutput::vis(self.bquote_walk(expr, where_env, splice)?))
    }

    /// Recursive walker for `bquote` supporting `.(x)` and `..(x)` splicing.
    ///
    /// # Arguments
    /// * `expr` - Template [`RVal`].
    /// * `where_env` - Unquote evaluation environment id.
    /// * `splice` - Whether `..()` splices list elements.
    ///
    /// # Returns
    /// Instantiated [`RVal`].
    ///
    /// # Errors
    /// Propagates evaluation errors from unquoted sub-expressions.
    fn bquote_walk(&mut self, expr: &RVal, where_env: u32, splice: bool) -> FlowResult<RVal> {
        let RVal::Call(lc) = expr else {
            return Ok(expr.clone());
        };
        if let RVal::Symbol(ref h) = lc.head
            && h == "."
            && lc.args.len() == 1
        {
            let sub = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            return Ok(self.eval_expr(sub, where_env)?.value);
        }
        let new_head = self.bquote_walk(&lc.head, where_env, splice)?;
        let mut new_args = Vec::with_capacity(lc.args.len());
        for (tag, arg) in &lc.args {
            if splice
                && let RVal::Call(sub_lc) = arg
                && matches!(&sub_lc.head, RVal::Symbol(s) if s == "..")
                && sub_lc.args.len() == 1
            {
                let inner = sub_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let spliced_val = self.eval_expr(inner, where_env)?.value;
                let elems = to_list_elems(&spliced_val)?;
                let nms = spliced_val.attrs().and_then(|a| a.names.clone());
                for (i, el) in elems.into_iter().enumerate() {
                    let etag = nms
                        .as_ref()
                        .and_then(|n| n.get(i))
                        .cloned()
                        .flatten()
                        .filter(|s| !s.is_empty());
                    new_args.push((etag, el));
                }
                continue;
            }
            new_args.push((tag.clone(), self.bquote_walk(arg, where_env, splice)?));
        }
        Ok(RVal::make_call(new_head, new_args))
    }

    /// Evaluates `missing(var)` validating that `var` is a single symbol!
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var)]`.
    /// * `env_id` - Active frame environment id.
    ///
    /// # Returns
    /// Scalar logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] (`"invalid use of 'missing'"`) when argument is not a symbol!
    fn eval_missing_special(&self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        if args.len() != 1 {
            return Err(rt_err("'missing' requires 1 argument").into());
        }
        let Some((_, RVal::Symbol(vname))) = args.first() else {
            return Err(rt_err("invalid use of 'missing'").into());
        };
        let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) else {
            return Err(rt_err("invalid environment in 'missing'").into());
        };
        if !env.bindings.contains_key(vname) {
            return Err(rt_err("'missing' can only be used for arguments").into());
        }
        Ok(EvalOutput::vis(RVal::scalar_bool(
            self.is_var_missing(env_id, vname),
        )))
    }

    /// Evaluates `on.exit(expr = NULL, add = FALSE, after = TRUE)` on the active closure frame.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates errors from evaluating `add` / `after`.
    fn eval_on_exit_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let mut expr_opt: Option<RVal> = None;
        let mut add = false;
        let mut after = true;
        for (idx, (tag, val)) in args.iter().enumerate() {
            match tag.as_deref() {
                Some("expr") => expr_opt = Some(val.clone()),
                Some("add") => {
                    let v = self.eval_expr(val, env_id)?.value;
                    add = self.eval_scalar_cond(&v)?;
                }
                Some("after") => {
                    let v = self.eval_expr(val, env_id)?.value;
                    after = self.eval_scalar_cond(&v)?;
                }
                None if idx == 0 => expr_opt = Some(val.clone()),
                None if idx == 1 => {
                    let v = self.eval_expr(val, env_id)?.value;
                    add = self.eval_scalar_cond(&v)?;
                }
                None if idx == 2 => {
                    let v = self.eval_expr(val, env_id)?.value;
                    after = self.eval_scalar_cond(&v)?;
                }
                _ => {}
            }
        }
        if let Some(frame) = self.call_stack.last_mut() {
            if !add {
                frame.on_exit.clear();
            }
            if let Some(e) = expr_opt
                && !matches!(e, RVal::Null | RVal::MissingArg)
            {
                if after {
                    frame.on_exit.push(e);
                } else {
                    frame.on_exit.insert(0, e);
                }
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `switch(EXPR, ...)` supporting numeric positional OOB->`NULL` and character fallthrough!
    ///
    /// # Arguments
    /// * `args` - `[EXPR, arm1, arm2, ...]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Selected branch [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `EXPR` is missing or length != 1.
    fn eval_switch_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, expr0)) = args.first() else {
            return Err(rt_err("argument \"EXPR\" is missing").into());
        };
        let sel = self.eval_expr(expr0, env_id)?.value;
        if sel.r_len_u64() != 1 {
            return Err(rt_err("EXPR must be a length 1 vector").into());
        }
        let arms = args.get(1..).unwrap_or_default();

        if matches!(sel.typeof_str(), "character") {
            let chrs = to_chr_vec(&sel).unwrap_or_default();
            let key = chrs
                .first()
                .cloned()
                .flatten()
                .unwrap_or_else(|| "NA".to_owned());
            let matched_pos = arms
                .iter()
                .position(|(t, _)| t.as_deref() == Some(key.as_str()));
            if let Some(start_idx) = matched_pos {
                for (_, arm_expr) in arms.get(start_idx..).unwrap_or_default() {
                    if !matches!(arm_expr, RVal::MissingArg) {
                        return self.eval_expr(arm_expr, env_id);
                    }
                }
                return Ok(EvalOutput::vis(RVal::Null));
            }
            if let Some((_, def_expr)) = arms.iter().find(|(t, _)| t.is_none()) {
                return self.eval_expr(def_expr, env_id);
            }
            return Ok(EvalOutput::invis(RVal::Null));
        }

        let mut warns = Vec::new();
        let ints = to_int_vec(&sel, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let Some(k) = ints.first().and_then(|i| i.to_finite_i32()) else {
            return Ok(EvalOutput::invis(RVal::Null));
        };
        if k < 1 {
            return Ok(EvalOutput::invis(RVal::Null));
        }
        let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
        let Some((_, chosen)) = arms.get(zb) else {
            return Ok(EvalOutput::invis(RVal::Null));
        };
        if matches!(chosen, RVal::MissingArg) {
            return Ok(EvalOutput::vis(RVal::Null));
        }
        self.eval_expr(chosen, env_id)
    }

    /// Evaluates `tryCatch(expr, ..., finally = ...)` running `finally` on ALL normal & non-local exits!
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body or handler [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates uncaught non-local transfers after executing `finally`.
    fn eval_try_catch_special(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let mut finally_expr: Option<RVal> = None;
        let mut handlers = BTreeMap::new();
        for (tag, h_expr) in args.iter().skip(1) {
            match tag.as_deref() {
                Some("finally") => finally_expr = Some(h_expr.clone()),
                Some("expr") | None => {}
                Some(cls_name) => {
                    let hfn = self.eval_expr(h_expr, env_id)?.value;
                    handlers.insert(cls_name.to_owned(), hfn);
                }
            }
        }
        let hid = self.fresh_id();
        self.handler_stack.push(HandlerEntry::Exiting {
            id: hid,
            handlers: handlers.clone(),
        });
        let body_res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();

        let caught_res = match body_res {
            Err(EvalFlow::ExitingCatch {
                handler_id,
                handler_fn,
                condition,
            }) if handler_id == hid => {
                self.invoke_evaluated_callable(handler_fn, vec![(None, condition)], env_id)
            }
            Err(EvalFlow::Error(err)) => {
                let matched = ["simpleError", "error", "condition"]
                    .into_iter()
                    .find_map(|cls| handlers.get(cls).cloned());
                if let Some(hfn) = matched {
                    let cond = Self::rook_error_to_condition_obj(&err);
                    self.invoke_evaluated_callable(hfn, vec![(None, cond)], env_id)
                } else {
                    Err(EvalFlow::Error(err))
                }
            }
            other => other,
        };

        if let Some(fin) = finally_expr {
            let _ = self.eval_expr(&fin, env_id)?;
        }
        caught_res
    }

    /// Evaluates `withCallingHandlers(expr, class = fn, ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-local jumps or unhandled errors.
    fn eval_with_calling_handlers(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let mut handlers = BTreeMap::new();
        for (tag, h_expr) in args.iter().skip(1) {
            if let Some(cls_name) = tag {
                let hfn = self.eval_expr(h_expr, env_id)?.value;
                handlers.insert(cls_name.clone(), hfn);
            }
        }
        self.handler_stack.push(HandlerEntry::Calling {
            handlers: handlers.clone(),
            env_id,
        });
        let res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();
        if let Err(EvalFlow::Error(ref err)) = res {
            let matched = ["simpleError", "error", "condition"]
                .into_iter()
                .find_map(|cls| handlers.get(cls).cloned());
            if let Some(hfn) = matched {
                let cond = Self::rook_error_to_condition_obj(err);
                let _ = self.invoke_evaluated_callable(hfn, vec![(None, cond)], env_id)?;
            }
        }
        res
    }

    /// Converts a [`rook_error::RookError`] into an R `simpleError` condition list object.
    ///
    /// # Arguments
    /// * `err` - Originating [`rook_error::RookError`].
    ///
    /// # Returns
    /// `simpleError` [`RVal`] carrying `message` and `c("simpleError", "error", "condition")` class.
    #[must_use]
    pub fn rook_error_to_condition_obj(err: &rook_error::RookError) -> RVal {
        let msg = if let rook_error::RookError::Runtime { message, .. } = err {
            message.clone()
        } else {
            err.to_string()
        };
        Self::make_condition_obj(
            msg,
            vec![
                "simpleError".to_owned(),
                "error".to_owned(),
                "condition".to_owned(),
            ],
        )
    }

    /// Evaluates `withRestarts(expr, name = fn, ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body or invoked restart [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-local jumps not targeting this `withRestarts` frame.
    fn eval_with_restarts(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let base_depth = self.restart_stack.len();
        let mut my_restarts = Vec::new();
        for (tag, r_expr) in args.iter().skip(1) {
            if let Some(rname) = tag {
                let rfn = self.eval_expr(r_expr, env_id)?.value;
                let rid = self.fresh_id();
                self.restart_stack.push(RestartEntry {
                    id: rid,
                    name: rname.clone(),
                    handler_fn: Some(rfn.clone()),
                });
                my_restarts.push((rid, rfn));
            }
        }
        let res = self.eval_expr(body_expr, env_id);
        self.restart_stack.truncate(base_depth);
        match res {
            Err(EvalFlow::RestartJump {
                restart_id,
                args: r_args,
            }) => {
                if let Some((_, rfn)) = my_restarts.into_iter().find(|(id, _)| *id == restart_id) {
                    let tagged = r_args.into_iter().map(|v| (None, v)).collect();
                    return self.invoke_evaluated_callable(rfn, tagged, env_id);
                }
                Err(EvalFlow::RestartJump {
                    restart_id,
                    args: r_args,
                })
            }
            other => other,
        }
    }

    /// Evaluates `suppressWarnings(expr)` or `suppressMessages(expr)` via built-in muffle handler!
    ///
    /// # Arguments
    /// * `args` - `[expr]`.
    /// * `is_warning` - `true` for `suppressWarnings`, `false` for `suppressMessages`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Body [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates errors.
    fn eval_suppress(
        &mut self,
        args: &[(Option<String>, RVal)],
        is_warning: bool,
        env_id: u32,
    ) -> FlowResult {
        let Some((_, body_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let (cls, builtin_muffler) = if is_warning {
            ("warning", ".rook_muffle_warning")
        } else {
            ("message", ".rook_muffle_message")
        };
        let mut handlers = BTreeMap::new();
        handlers.insert(cls.to_owned(), RVal::Builtin(builtin_muffler.to_owned()));
        self.handler_stack
            .push(HandlerEntry::Calling { handlers, env_id });
        let res = self.eval_expr(body_expr, env_id);
        let _ = self.handler_stack.pop();
        res
    }

    /// Evaluates `evalq(expr, envir = parent.frame(), enclos = ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Evaluated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    fn eval_evalq_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, raw_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let envir_val = if let Some((_, e_arg)) = args
            .iter()
            .skip(1)
            .find(|(t, _)| t.as_deref() == Some("envir"))
            .or_else(|| args.get(1))
        {
            self.eval_expr(e_arg, env_id)?.value
        } else {
            RVal::Env(env_id)
        };
        let enclos_val = if let Some((_, enc_arg)) = args
            .iter()
            .skip(1)
            .find(|(t, _)| t.as_deref() == Some("enclos"))
            .or_else(|| args.get(2))
        {
            Some(self.eval_expr(enc_arg, env_id)?.value)
        } else {
            None
        };
        self.eval_in_envir_or_mask(raw_expr, &envir_val, enclos_val.as_ref(), env_id)
    }

    /// Evaluates `local(expr, envir = new.env(parent = parent.frame()))`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Evaluated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    fn eval_local_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, raw_expr)) = args.first() else {
            return Ok(EvalOutput::vis(RVal::Null));
        };
        let target_env = if let Some((_, e_arg)) = args.get(1) {
            let v = self.eval_expr(e_arg, env_id)?.value;
            let RVal::Env(eid) = v else {
                return Err(rt_err("invalid 'envir' argument").into());
            };
            eid
        } else {
            self.alloc_env(Some(env_id))
        };
        self.eval_expr(raw_expr, target_env)
    }

    /// Evaluates `delayedAssign(x, value, eval.env = ..., assign.env = ...)`.
    ///
    /// # Arguments
    /// * `args` - Call arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)`.
    ///
    /// # Errors
    /// Propagates argument errors.
    fn eval_delayed_assign(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let Some((_, x_expr)) = args.first() else {
            return Err(rt_err("missing 'x' in delayedAssign").into());
        };
        let x_val = self.eval_expr(x_expr, env_id)?.value;
        let name = to_chr_vec(&x_val)?
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid first argument"))?;
        let val_expr = args.get(1).map_or(RVal::Null, |(_, v)| v.clone());
        let mut eval_env = env_id;
        let mut assign_env = env_id;
        for (idx, (tag, a_expr)) in args.iter().enumerate().skip(2) {
            let v = self.eval_expr(a_expr, env_id)?.value;
            if let RVal::Env(eid) = v {
                match tag.as_deref() {
                    Some("eval.env") => eval_env = eid,
                    Some("assign.env") => assign_env = eid,
                    None if idx == 2 => eval_env = eid,
                    None if idx == 3 => assign_env = eid,
                    _ => {}
                }
            }
        }
        self.check_binding_writable(assign_env, &name)?;
        if is_guarded_base_primitive(&name) {
            self.base_guard_epoch.bump();
        }
        if is_s3_dotted_binding(&name) {
            self.s3_dispatch_epoch.bump();
        }
        let pid = self.alloc_promise(val_expr, eval_env);
        let idx = usize::try_from(assign_env).unwrap_or(usize::MAX);
        if let Some(env) = self.envs.get_mut(idx) {
            env.bindings.insert(
                name,
                VarSlot::Promise {
                    pid,
                    is_default: false,
                },
            );
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `expr` inside either an [`RVal::Env`] or a `list` data mask backed by `enclos`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated R object.
    /// * `envir` - Target `Env` or `List` data mask.
    /// * `enclos` - Optional enclosure `Env` when `envir` is a `List`.
    /// * `fallback_env` - Default enclosure id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation errors.
    pub fn eval_in_envir_or_mask(
        &mut self,
        expr: &RVal,
        envir: &RVal,
        enclos: Option<&RVal>,
        fallback_env: u32,
    ) -> FlowResult {
        match envir {
            RVal::Env(eid) => {
                if let RVal::List(lb) = expr
                    && lb.is_expr_vec
                {
                    let mut last = EvalOutput::vis(RVal::Null);
                    for sub in &lb.elems {
                        last = self.eval_expr(sub, *eid)?;
                    }
                    return Ok(last);
                }
                self.eval_expr(expr, *eid)
            }
            RVal::List(lb) => {
                let enc_id = match enclos {
                    Some(RVal::Env(eid)) => *eid,
                    _ => fallback_env,
                };
                let mask_env = self.alloc_env(Some(enc_id));
                if let Some(nms) = &lb.attrs.names {
                    for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                        if let Some(nm) = nm_opt
                            && !nm.is_empty()
                        {
                            self.set_var(mask_env, nm.clone(), val.clone());
                        }
                    }
                }
                self.eval_expr(expr, mask_env)
            }
            RVal::Null => {
                let enc_id = match enclos {
                    Some(RVal::Env(eid)) => *eid,
                    _ => Self::BASE_ENV,
                };
                self.eval_expr(expr, enc_id)
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("invalid 'envir' argument").into()),
        }
    }

    /// Expands `...` in raw unevaluated call arguments, invoking either a [`ClosureVal`] (with lazy promises!) or [`RVal::Builtin`].
    ///
    /// # Arguments
    /// * `callee` - Resolved callable (`Closure` or `Builtin`).
    /// * `raw_args` - Unevaluated `(optional_tag, arg_expr)` pairs at the call site.
    /// * `full_call` - Original call [`RVal`] for `sys.call()`.
    /// * `caller_env` - Caller lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-function, argument-matching, or body evaluation errors.
    pub fn invoke_raw_call(
        &mut self,
        callee: &RVal,
        raw_args: &[(Option<String>, RVal)],
        full_call: &RVal,
        caller_env: u32,
    ) -> FlowResult {
        // S4 generic check first!
        if let RVal::Closure(cl) = callee {
            return self.invoke_closure_raw(cl, raw_args, full_call, caller_env, None);
        }
        if let RVal::Builtin(bname) = callee {
            // Special builtins needing unevaluated or frame-sensitive handling
            if bname == "UseMethod" {
                let g_val = raw_args
                    .first()
                    .ok_or_else(|| rt_err("there must be a 'generic' argument"))?;
                let gen_s = to_chr_vec(&self.eval_expr(&g_val.1, caller_env)?.value)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                let explicit_obj = if let Some((_, o_expr)) = raw_args.get(1) {
                    Some(self.eval_expr(o_expr, caller_env)?.value)
                } else {
                    None
                };
                return self.dispatch_use_method(&gen_s, explicit_obj.as_ref(), caller_env);
            }
            if bname == "NextMethod" {
                let (gen_opt, skip) = match raw_args.first() {
                    Some((t, first_e)) if t.as_deref().is_none_or(|s| s == "generic") => {
                        let v = self.eval_expr(first_e, caller_env)?.value;
                        let g = if matches!(v, RVal::Null) {
                            None
                        } else {
                            to_chr_vec(&v)?.first().cloned().flatten()
                        };
                        (g, 1)
                    }
                    _ => (None, 0),
                };
                let mut overrides = Vec::new();
                for (t, e) in raw_args.iter().skip(skip) {
                    overrides.push((t.clone(), self.eval_expr(e, caller_env)?.value));
                }
                return self.dispatch_next_method(gen_opt, overrides, caller_env);
            }

            // Expand `...` and evaluate eager arguments for normal builtins
            let mut eval_args: Vec<(Option<String>, RVal)> = Vec::with_capacity(raw_args.len());
            for (tag, expr) in raw_args {
                if tag.is_none() && matches!(expr, RVal::Symbol(s) if s == "...") {
                    eval_args.extend(self.expand_dots_values(caller_env)?);
                } else if matches!(expr, RVal::MissingArg) {
                    eval_args.push((tag.clone(), RVal::MissingArg));
                } else {
                    eval_args.push((tag.clone(), self.eval_expr(expr, caller_env)?.value));
                }
            }
            return self.call_builtin(bname, eval_args, caller_env);
        }
        Err(rt_err("attempt to apply non-function").into())
    }

    /// Invokes an already-evaluated callable (`do.call`, `lapply`, S3/S4 methods, condition handlers).
    ///
    /// # Arguments
    /// * `callee` - `Closure` or `Builtin`.
    /// * `eval_args` - Already-evaluated `(optional_tag, RVal)` pairs.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invocation errors.
    pub fn invoke_evaluated_callable(
        &mut self,
        callee: RVal,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
    ) -> FlowResult {
        self.invoke_callable_with_s3(callee, eval_args, caller_env, None)
    }

    /// Invokes a callable with already-evaluated arguments and optional [`S3ActiveContext`].
    ///
    /// # Arguments
    /// * `callee` - `Closure` or `Builtin`.
    /// * `eval_args` - Already-evaluated `(tag, RVal)` pairs.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invocation errors.
    pub fn invoke_callable_with_s3(
        &mut self,
        callee: RVal,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        match callee {
            RVal::Builtin(bname) => self.call_builtin(&bname, eval_args, caller_env),
            RVal::Closure(cl) => {
                self.invoke_closure_pre_evaluated(&cl, eval_args, caller_env, s3_ctx)
            }
            RVal::Null
            | RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Call(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("attempt to apply non-function").into()),
        }
    }

    /// Performs R's 3-pass argument matching (exact -> partial before `...` -> positional + `...`)
    /// wrapping call-site arguments in **lazy promises** evaluated in `caller_env`!
    ///
    /// # Arguments
    /// * `cl` - Target [`ClosureVal`].
    /// * `raw_args` - Raw `(tag, expr)` call arguments.
    /// * `full_call` - Original call expression.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on unused arguments, duplicate formal matches, or body errors.
    #[allow(clippy::too_many_lines)]
    fn invoke_closure_raw(
        &mut self,
        cl: &Rc<ClosureVal>,
        raw_args: &[(Option<String>, RVal)],
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        if raw_args.len() == cl.params.len()
            && let Some(plan) = self.resolve_or_recompile_fast_plan(cl)
            && raw_args
                .iter()
                .all(|(_, e)| is_eager_safe_raw_arg(e, self, caller_env))
        {
            let eval_args: Vec<(Option<String>, RVal)> = raw_args
                .iter()
                .map(|(tag, expr)| (tag.clone(), self.eval_verified_eager_arg(expr, caller_env)))
                .collect();
            if let Some(matched) = match_strict_args(&cl.params, eval_args) {
                let fp_res = self.exec_fast_plan(cl, &plan, matched, caller_env, s3_ctx.as_ref());
                if matches!(fp_res, Err(EvalFlow::Error(_))) {
                    self.record_fast_plan_error_frame(cl, full_call, caller_env);
                }
                return fp_res;
            }
        }

        if let [(None, recv_expr)] = raw_args
            && let Some(recv) = try_eval_pure_call_arg(recv_expr, self, caller_env)
            && let Some(s3_res) = self.try_fast_s3_generic_call(cl, &recv, caller_env)
        {
            return s3_res;
        }

        // Flatten `...` at call site INTO existing promise IDs, and bind pure actuals eagerly
        // (`VarSlot::Eager`) without allocating `PromiseEntry` thunks when `cl` is `EligibleFastPlan`!
        let can_bind_eager = cl.purity_tier == ClosurePurityTier::EligibleFastPlan;
        let mut supplied: Vec<(Option<String>, SuppliedActual)> =
            Vec::with_capacity(raw_args.len());
        for (tag, expr) in raw_args {
            if tag.is_none() && matches!(expr, RVal::Symbol(s) if s == "...") {
                for (dtag, dpid) in self.find_dots(caller_env)? {
                    supplied.push((dtag, SuppliedActual::Promise(dpid)));
                }
            } else if matches!(expr, RVal::MissingArg) {
                supplied.push((tag.clone(), SuppliedActual::ExplicitMissing));
            } else if can_bind_eager
                && let Some(val) = try_eval_pure_call_arg(expr, self, caller_env)
            {
                supplied.push((tag.clone(), SuppliedActual::Eager(val)));
            } else {
                let pid = self.alloc_promise(expr.clone(), caller_env);
                supplied.push((tag.clone(), SuppliedActual::Promise(pid)));
            }
        }
        self.bind_and_exec_closure(cl, supplied, full_call, caller_env, s3_ctx)
    }

    /// Invokes a closure when arguments are already evaluated values (binding directly to
    /// [`VarSlot::Eager`] when `cl` is [`ClosurePurityTier::EligibleFastPlan`], else memoized promises).
    ///
    /// # Arguments
    /// * `cl` - Target [`ClosureVal`].
    /// * `eval_args` - Evaluated `(tag, RVal)` arguments.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 context.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates argument-matching or body errors.
    fn invoke_closure_pre_evaluated(
        &mut self,
        cl: &Rc<ClosureVal>,
        eval_args: Vec<(Option<String>, RVal)>,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        if eval_args.len() == cl.params.len()
            && !eval_args.iter().any(|(_, v)| matches!(v, RVal::MissingArg))
            && let Some(plan) = self.resolve_or_recompile_fast_plan(cl)
            && let Some(matched) = match_strict_args(&cl.params, eval_args.clone())
        {
            let fp_res = self.exec_fast_plan(cl, &plan, matched, caller_env, s3_ctx.as_ref());
            if matches!(fp_res, Err(EvalFlow::Error(_))) {
                let synth = RVal::make_call(RVal::Closure(cl.clone()), eval_args);
                self.record_fast_plan_error_frame(cl, &synth, caller_env);
            }
            return fp_res;
        }

        let synth_call = RVal::make_call(RVal::Closure(cl.clone()), eval_args.clone());
        let can_bind_eager = cl.purity_tier == ClosurePurityTier::EligibleFastPlan;
        let mut supplied = Vec::with_capacity(eval_args.len());
        for (tag, val) in eval_args {
            if matches!(val, RVal::MissingArg) {
                supplied.push((tag, SuppliedActual::ExplicitMissing));
            } else if can_bind_eager {
                supplied.push((tag, SuppliedActual::Eager(val)));
            } else {
                let expr_clone = val.clone();
                let pid = self.alloc_promise_with_state(
                    expr_clone,
                    caller_env,
                    PromiseStatus::Evaluated(val),
                );
                supplied.push((tag, SuppliedActual::Promise(pid)));
            }
        }
        self.bind_and_exec_closure(cl, supplied, &synth_call, caller_env, s3_ctx)
    }

    /// Matches `supplied` actuals against `cl.params` (3-pass R rules), pushes [`CallFrame`],
    /// executes `cl.body`, and runs `on.exit` handlers AFTER computing the return value!
    ///
    /// # Arguments
    /// * `cl` - [`ClosureVal`].
    /// * `supplied` - `(optional_tag, SuppliedActual)` pairs.
    /// * `full_call` - Call expression for `sys.call()`.
    /// * `caller_env` - Caller environment id.
    /// * `s3_ctx` - Optional S3 metadata.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates unused-argument or body/exit errors.
    #[allow(clippy::too_many_lines)]
    fn bind_and_exec_closure(
        &mut self,
        cl: &Rc<ClosureVal>,
        supplied: Vec<(Option<String>, SuppliedActual)>,
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        let mut cur_cl = cl.clone();
        let mut cur_supplied = supplied;
        let mut cur_s3_ctx = s3_ctx;
        loop {
            match self.bind_and_exec_closure_once(
                &cur_cl,
                cur_supplied,
                full_call,
                caller_env,
                cur_s3_ctx,
            ) {
                Err(EvalFlow::TailCall(ValidatedTailCall { target, args, .. })) => match target {
                    TailCallTarget::Closure(next_cl) => {
                        cur_cl = next_cl;
                        cur_supplied = args
                            .into_iter()
                            .map(|(tag, val)| (tag, SuppliedActual::Eager(val)))
                            .collect();
                        cur_s3_ctx = None;
                    }
                    TailCallTarget::Builtin(bname) => {
                        return self.call_builtin(&bname, args, caller_env);
                    }
                },
                other => return other,
            }
        }
    }

    /// Executes a single closure activation frame, running `on.exit` handlers and popping
    /// `self.call_stack` before returning (or yielding [`EvalFlow::TailCall`] for frame reuse).
    ///
    /// # Arguments
    /// * `cl` - Active [`ClosureVal`].
    /// * `supplied` - Call-site actual arguments.
    /// * `full_call` - Originating call expression (`sys.call`).
    /// * `caller_env` - Dynamic caller environment id.
    /// * `s3_ctx` - Optional S3 dispatch context.
    ///
    /// # Returns
    /// Completed [`FlowResult`] (or [`EvalFlow::TailCall`] for bounce-free continuation).
    ///
    /// # Errors
    /// Propagates argument matching, recursion depth, body, or `on.exit` errors.
    #[allow(clippy::too_many_lines)]
    fn bind_and_exec_closure_once(
        &mut self,
        cl: &Rc<ClosureVal>,
        supplied: Vec<(Option<String>, SuppliedActual)>,
        full_call: &RVal,
        caller_env: u32,
        s3_ctx: Option<S3ActiveContext>,
    ) -> FlowResult {
        if self.call_stack.len().saturating_add(self.active_fast_plans) >= self.max_recursion_depth
        {
            return Err(RookError::RecursionDepthExceeded {
                limit: u32::try_from(self.max_recursion_depth).unwrap_or(u32::MAX),
                span: None,
            }
            .into());
        }
        let dots_pos = cl.params.iter().position(|p| p.is_dots);
        let n_params = cl.params.len();
        let mut matched_param: Vec<Option<SuppliedActual>> = vec![None; n_params];
        let mut used_supplied = vec![false; supplied.len()];

        // Pass 1: Exact name match across ALL non-dots formals
        for (si, (stag, sactual)) in supplied.iter().enumerate() {
            if let Some(t) = stag
                && !t.is_empty()
                && let Some(pi) = cl.params.iter().position(|p| !p.is_dots && p.name == *t)
            {
                if matched_param.get(pi).and_then(Option::as_ref).is_some() {
                    return Err(rt_err(format!(
                        "formal argument \"{t}\" matched by multiple actual arguments"
                    ))
                    .into());
                }
                let _ = matched_param
                    .get_mut(pi)
                    .map(|slot| *slot = Some(sactual.clone()));
                let _ = used_supplied.get_mut(si).map(|u| *u = true);
            }
        }

        // Pass 2: Partial prefix match ONLY for formals BEFORE `...`!
        let partial_limit = dots_pos.unwrap_or(n_params);
        for (si, (stag, sactual)) in supplied.iter().enumerate() {
            if used_supplied.get(si).copied().unwrap_or(false) {
                continue;
            }
            if let Some(t) = stag
                && !t.is_empty()
            {
                let mut candidates = Vec::new();
                for (pi, p) in cl.params.iter().take(partial_limit).enumerate() {
                    if matched_param.get(pi).and_then(Option::as_ref).is_none()
                        && p.name.starts_with(t)
                    {
                        candidates.push(pi);
                    }
                }
                if candidates.len() > 1 {
                    return Err(rt_err(format!(
                        "actual argument \"{t}\" matches multiple formal arguments"
                    ))
                    .into());
                }
                if let [pi] = candidates.as_slice() {
                    let _ = matched_param
                        .get_mut(*pi)
                        .map(|slot| *slot = Some(sactual.clone()));
                    let _ = used_supplied.get_mut(si).map(|u| *u = true);
                }
            }
        }

        // Pass 3: Positional match for unnamed arguments to remaining formals BEFORE `...`
        let mut next_formal: usize = 0;
        let mut dots_collected: Vec<(Option<String>, u32)> = Vec::new();
        for (si, (stag, sactual)) in supplied.into_iter().enumerate() {
            if used_supplied.get(si).copied().unwrap_or(false) {
                continue;
            }
            if stag.as_ref().is_none_or(String::is_empty) {
                while next_formal < partial_limit
                    && matched_param
                        .get(next_formal)
                        .and_then(Option::as_ref)
                        .is_some()
                {
                    next_formal = next_formal.saturating_add(1);
                }
                if next_formal < partial_limit {
                    let _ = matched_param
                        .get_mut(next_formal)
                        .map(|slot| *slot = Some(sactual));
                    next_formal = next_formal.saturating_add(1);
                    continue;
                }
            }
            if dots_pos.is_some() {
                if let SuppliedActual::Promise(pid) = sactual {
                    dots_collected.push((stag, pid));
                }
            } else {
                return Err(rt_err("unused argument(s) in function call").into());
            }
        }

        let frame_env = self.alloc_env(Some(cl.env_id));
        let frame_idx = usize::try_from(frame_env).unwrap_or(usize::MAX);
        for (pi, p) in cl.params.iter().enumerate() {
            if p.is_dots {
                let _ = self.envs.get_mut(frame_idx).map(|env| {
                    env.bindings
                        .insert("...".to_owned(), VarSlot::Dots(dots_collected.clone()));
                });
                continue;
            }
            let bound = match matched_param.get_mut(pi).and_then(Option::take) {
                Some(SuppliedActual::Eager(val)) => VarSlot::Eager(val),
                Some(SuppliedActual::Promise(pid)) => VarSlot::Promise {
                    pid,
                    is_default: false,
                },
                Some(SuppliedActual::ExplicitMissing) | None => {
                    p.default_expr.as_ref().map_or(VarSlot::Missing, |def_e| {
                        let dpid = self.alloc_promise(def_e.clone(), frame_env);
                        VarSlot::Promise {
                            pid: dpid,
                            is_default: true,
                        }
                    })
                }
            };
            if is_guarded_base_primitive(&p.name) {
                self.base_guard_epoch.bump();
            }
            if is_s3_dotted_binding(&p.name) {
                self.s3_dispatch_epoch.bump();
            }
            let _ = self.envs.get_mut(frame_idx).map(|env| {
                env.bindings.insert(p.name.clone(), bound);
            });
        }

        if let Some(ref ctx) = s3_ctx {
            self.set_var(
                frame_env,
                ".Generic".to_owned(),
                RVal::scalar_str(ctx.generic.clone()),
            );
            self.set_var(
                frame_env,
                ".Method".to_owned(),
                RVal::scalar_str(ctx.method_name.clone()),
            );
            self.set_var(
                frame_env,
                ".Class".to_owned(),
                RVal::chr_vec(ctx.remaining_classes.iter().cloned().map(Some).collect()),
            );
        }

        let s4_ctx = self.pending_s4_ctx.take();
        if let Some(ref s4c) = s4_ctx {
            let pnames: Vec<Option<String>> = s4c.param_names.iter().cloned().map(Some).collect();
            let sig_names = (!pnames.is_empty()).then_some(pnames);
            let def_v = RVal::Atomic(Rc::new(crate::value::VecBox::new(
                AtomicStorage::Character(s4c.defined_sig.iter().cloned().map(Some).collect()),
                RAttrs {
                    names: sig_names.clone(),
                    ..RAttrs::default()
                },
            )));
            let tgt_v = RVal::Atomic(Rc::new(crate::value::VecBox::new(
                AtomicStorage::Character(s4c.target_sig.iter().cloned().map(Some).collect()),
                RAttrs {
                    names: sig_names,
                    ..RAttrs::default()
                },
            )));
            self.set_var(
                frame_env,
                ".Generic".to_owned(),
                RVal::scalar_str(s4c.generic.clone()),
            );
            self.set_var(frame_env, ".defined".to_owned(), def_v);
            self.set_var(frame_env, ".target".to_owned(), tgt_v);
            self.set_var(frame_env, ".Method".to_owned(), RVal::Closure(cl.clone()));
            if let Some((_, next_fn)) = s4c.remaining_chain.first() {
                self.set_var(frame_env, ".nextMethod".to_owned(), next_fn.clone());
            }
        }

        // Determine dynamic `caller_frame_num` (`0` if called from `.GlobalEnv`, else active frame number)
        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let frame_srcref = full_call
            .attrs()
            .and_then(|a| a.custom.get("srcref").cloned())
            .or_else(|| cl.attrs.custom.get("srcref").cloned());
        self.call_stack.push(CallFrame {
            env_id: frame_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: full_call.clone(),
            on_exit: Vec::new(),
            s3_ctx,
            s4_ctx,
            srcref: frame_srcref,
        });

        let entry_trace_res =
            self.on_closure_entry_debug_and_trace(cl.id, &cl.body, full_call, frame_env);
        let (active_trace, raw_body_res) = match entry_trace_res {
            Ok(tspec) => {
                let res = match self.eval_expr(&cl.body, frame_env) {
                    Ok(out) | Err(EvalFlow::Return(out)) => Ok(out),
                    Err(other) => Err(other),
                };
                (tspec, res)
            }
            Err(abort_or_err) => (None, Err(abort_or_err)),
        };

        // Run `on.exit` expressions in `frame_env` AFTER return value is computed, BEFORE popping frame!
        let exit_exprs = self
            .call_stack
            .last_mut()
            .map_or_default(|f| core::mem::take(&mut f.on_exit));
        let mut final_res = raw_body_res;
        if !self.debugger.step_probe_yielded() {
            for ex in exit_exprs {
                match self.eval_expr(&ex, frame_env) {
                    Ok(_) => {}
                    Err(EvalFlow::Return(override_out)) => final_res = Ok(override_out),
                    Err(abort_flow) => {
                        final_res = Err(abort_flow);
                        break;
                    }
                }
            }
            if let Some(ref tspec) = active_trace
                && let Err(exit_trace_err) = self.on_closure_exit_trace(tspec, full_call, frame_env)
            {
                final_res = Err(exit_trace_err);
            }
        }
        if matches!(final_res, Err(EvalFlow::Error(_)))
            && let Err(abort) = self.on_unhandled_error(frame_env)
        {
            final_res = Err(abort);
        }
        let _ = self.call_stack.pop();
        if cl.purity_tier == ClosurePurityTier::EligibleFastPlan
            && !Self::flow_may_retain_env(&final_res)
        {
            self.recycle_ephemeral_env(frame_env);
        }
        self.maybe_collect_garbage_with_flow(&final_res);
        final_res
    }

    /// Returns `true` when `res` carries a value (`Closure`, `Env`, `List`, `Call`, `S4`, or
    /// attributed `Atomic`/`CompactSeq`) or exiting condition transfer that could retain a reference
    /// to an ephemeral lexical `EnvSlot`.
    ///
    /// # Arguments
    /// * `res` - Completed closure evaluation [`FlowResult`].
    ///
    /// # Returns
    /// `true` when `frame_env` must wait for mark-sweep tracing rather than immediate recycling.
    #[must_use]
    fn flow_may_retain_env(res: &FlowResult) -> bool {
        match res {
            Ok(out) | Err(EvalFlow::Return(out)) => match &out.value {
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Builtin(_)
                | RVal::WeakRef(_) => false,
                RVal::Atomic(vb) => !vb.attrs.custom.is_empty(),
                RVal::CompactSeq(_, _, attrs) => !attrs.custom.is_empty(),
                RVal::AltRep(ab) => !ab.attrs.custom.is_empty(),
                RVal::Env(_)
                | RVal::Closure(_)
                | RVal::List(_)
                | RVal::Call(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_) => true,
            },
            Err(
                EvalFlow::TailCall(_)
                | EvalFlow::ExitingCatch { .. }
                | EvalFlow::RestartJump { .. },
            ) => true,
            Err(
                EvalFlow::Break | EvalFlow::Next | EvalFlow::AbortToTopLevel | EvalFlow::Error(_),
            ) => false,
        }
    }

    /// Appends any `RVal` references carried inside `res` into `roots`.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`].
    /// * `roots` - Destination temporary root vector.
    fn collect_flow_roots<'a>(res: &'a FlowResult, roots: &mut Vec<&'a RVal>) {
        match res {
            Ok(out) | Err(EvalFlow::Return(out)) => roots.push(&out.value),
            Err(EvalFlow::TailCall(tc)) => {
                roots.push(&tc.callee_rval);
                roots.extend(tc.args.iter().map(|(_, v)| v));
            }
            Err(EvalFlow::ExitingCatch {
                handler_fn,
                condition,
                ..
            }) => {
                roots.push(handler_fn);
                roots.push(condition);
            }
            Err(EvalFlow::RestartJump { args, .. }) => {
                roots.extend(args.iter());
            }
            Err(
                EvalFlow::Break | EvalFlow::Next | EvalFlow::AbortToTopLevel | EvalFlow::Error(_),
            ) => {}
        }
    }

    /// Returns `true` when live environments or promises have reached `self.next_gc_threshold`.
    ///
    /// # Returns
    /// `true` when automatic garbage collection should trigger.
    #[must_use]
    pub const fn should_collect_garbage(&self) -> bool {
        let live_envs = self.envs.len().saturating_sub(self.free_env_ids.len());
        let live_proms = self
            .promises
            .len()
            .saturating_sub(self.free_promise_ids.len());
        live_envs >= self.next_gc_threshold || live_proms >= self.next_gc_threshold
    }

    /// Runs [`Self::collect_garbage`] rooted with `res` whenever [`Self::should_collect_garbage`] holds.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`] returned from a popped call frame.
    pub fn maybe_collect_garbage_with_flow(&mut self, res: &FlowResult) {
        if self.should_collect_garbage() {
            let mut roots = Vec::with_capacity(2);
            Self::collect_flow_roots(res, &mut roots);
            self.collect_garbage(&roots);
            if res.is_ok() && !self.pending_finalizers.is_empty() {
                let _ = self.drain_pending_finalizers();
            }
        }
    }

    /// Runs [`Self::collect_garbage`] rooted with both `res` and `stack` whenever [`Self::should_collect_garbage`] holds.
    ///
    /// # Arguments
    /// * `res` - In-flight [`FlowResult`] returned from a dynamic call inside `exec_fast_plan`.
    /// * `stack` - Active [`FastExecStack`] whose slots and registers must remain rooted.
    pub fn maybe_collect_garbage_with_fast_stack(
        &mut self,
        res: &FlowResult,
        stack: &FastExecStack,
    ) {
        if self.should_collect_garbage() {
            let mut roots = Vec::with_capacity(
                stack
                    .local_slots
                    .len()
                    .saturating_add(stack.virt_regs.len())
                    .saturating_add(2),
            );
            Self::collect_flow_roots(res, &mut roots);
            roots.extend(stack.local_slots.iter().flatten());
            for reg in &stack.virt_regs {
                if !matches!(reg, RVal::Null) {
                    roots.push(reg);
                }
            }
            self.collect_garbage(&roots);
        }
    }

    /// Performs an iterative worklist mark-sweep garbage collection over `self.envs`, `self.promises`,
    /// `self.ffi_extptrs`, `self.weakrefs` (ephemeron propagation), and `self.finalizers` (enqueuing
    /// post-sweep finalizers without ever executing R code mid-sweep).
    ///
    /// # Arguments
    /// * `extra_roots` - Additional in-flight [`RVal`] references to treat as GC roots.
    #[allow(clippy::too_many_lines)]
    pub fn collect_garbage(&mut self, extra_roots: &[&RVal]) {
        let mut marker = GcMarker {
            marked_envs: vec![false; self.envs.len()],
            marked_proms: vec![false; self.promises.len()],
            marked_extptrs: BTreeSet::new(),
            marked_weakrefs: BTreeSet::new(),
            work: Vec::new(),
        };
        self.seed_gc_roots(&mut marker, extra_roots);
        self.trace_gc_worklists(&mut marker);

        // Ephemeron fixed-point propagation: keep `wr.value` alive iff BOTH `wr` and `wr.key` are marked.
        let mut propagated_weakrefs: BTreeSet<u32> = BTreeSet::new();
        loop {
            let mut changed = false;
            for wr in &self.weakrefs {
                if !wr.fired
                    && marker.marked_weakrefs.contains(&wr.id.raw())
                    && marker.is_weakref_key_marked(&wr.key)
                    && !matches!(wr.value, RVal::Null)
                    && propagated_weakrefs.insert(wr.id.raw())
                {
                    marker.push_val(wr.value.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
            self.trace_gc_worklists(&mut marker);
        }

        // Enqueue dying `reg.finalizer` and weak-reference finalizers into `self.pending_finalizers`
        // against the pre-rescue `marker` snapshot, then rescue queued finalizer arguments so all
        // finalizers on the same dying object fire together in a single post-sweep batch!
        let mut rescued_vals: Vec<RVal> = Vec::new();
        let mut extptrs_to_detach: BTreeSet<u32> = BTreeSet::new();
        let mut queued_calls: Vec<PendingFinalizerCall> = Vec::new();
        for idx in 0..self.finalizers.len() {
            let maybe_target = self
                .finalizers
                .get(idx)
                .filter(|f| !f.fired)
                .map(|f| (f.target, f.callback.clone(), f.saved_attrs.clone()));
            if let Some((target, callback, saved_attrs)) = maybe_target {
                match target {
                    FinalizerTarget::Env(egen) => {
                        let dead_env = self.resolve_env_gen(egen).is_some_and(|_| {
                            !marker
                                .marked_envs
                                .get(egen.index())
                                .copied()
                                .unwrap_or(false)
                        });
                        if dead_env {
                            let _ = self.finalizers.get_mut(idx).map(|f_mut| {
                                f_mut.fired = true;
                            });
                            let arg = RVal::Env(egen.slot);
                            rescued_vals.push(arg.clone());
                            queued_calls.push(PendingFinalizerCall { callback, arg });
                        }
                    }
                    FinalizerTarget::ExtPtr(ext_id) => {
                        if !marker.marked_extptrs.contains(&ext_id) {
                            let _ = self.finalizers.get_mut(idx).map(|f_mut| {
                                f_mut.fired = true;
                            });
                            let _ = extptrs_to_detach.insert(ext_id);
                            let eb = ExtPtrBox {
                                id: ext_id,
                                obj: self.ffi_extptrs.get(ext_id).cloned(),
                                attrs: saved_attrs,
                            };
                            let arg = RVal::ExternalPtr(Rc::new(eb));
                            rescued_vals.push(arg.clone());
                            queued_calls.push(PendingFinalizerCall { callback, arg });
                        }
                    }
                }
            }
        }
        for wr_idx in 0..self.weakrefs.len() {
            let dead_key = self
                .weakrefs
                .get(wr_idx)
                .is_some_and(|wr| !wr.fired && !marker.is_weakref_key_marked(&wr.key));
            if dead_key {
                let maybe_fin = self.weakrefs.get_mut(wr_idx).and_then(|wr_mut| {
                    wr_mut.fired = true;
                    let dying_key = core::mem::replace(&mut wr_mut.key, RVal::Null);
                    wr_mut.value = RVal::Null;
                    wr_mut.finalizer.take().map(|cb| (cb, dying_key))
                });
                if let Some((cb, dying_key)) = maybe_fin {
                    let final_arg =
                        if let Some(ext_id) = crate::ffi_eval::extract_extptr_id(&dying_key) {
                            let _ = extptrs_to_detach.insert(ext_id);
                            let eb = ExtPtrBox {
                                id: ext_id,
                                obj: self.ffi_extptrs.get(ext_id).cloned(),
                                attrs: dying_key.attrs().cloned().unwrap_or_default(),
                            };
                            RVal::ExternalPtr(Rc::new(eb))
                        } else {
                            dying_key
                        };
                    rescued_vals.push(final_arg.clone());
                    queued_calls.push(PendingFinalizerCall {
                        callback: cb,
                        arg: final_arg,
                    });
                }
            }
        }
        for ext_id in extptrs_to_detach {
            let _ = self.ffi_extptrs.detach_without_c_finalize(ext_id);
        }
        if !rescued_vals.is_empty() {
            for rv in rescued_vals {
                marker.push_val(rv);
            }
            self.trace_gc_worklists(&mut marker);
        }
        self.pending_finalizers.extend(queued_calls);
        self.sweep_unmarked_arenas(&marker);
    }

    /// Seeds `marker` with permanent environments, active stacks, S3/S4 registries, pinned values,
    /// `UnderEvaluation` promises, and `extra_roots`.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    /// * `extra_roots` - Caller-supplied root [`RVal`] slice.
    #[allow(clippy::too_many_lines)]
    fn seed_gc_roots(&self, marker: &mut GcMarker, extra_roots: &[&RVal]) {
        marker.mark_env(Self::EMPTY_ENV);
        marker.mark_env(Self::BASE_ENV);
        marker.mark_env(Self::GLOBAL_ENV);
        self.namespaces.mark_gc_roots(|eid| marker.mark_env(eid));

        for frame in &self.call_stack {
            marker.mark_env(frame.env_id);
            marker.work.push(GcWorkItem::Val(frame.func.clone()));
            marker.work.push(GcWorkItem::Val(frame.call_expr.clone()));
            marker
                .work
                .extend(frame.on_exit.iter().cloned().map(GcWorkItem::Val));
            if let Some(ref sr) = frame.srcref {
                marker.push_val(sr.clone());
            }
            if let Some(ref ctx) = frame.s3_ctx {
                marker.mark_env(ctx.search_env);
                marker.work.extend(
                    ctx.forwarded_args
                        .iter()
                        .map(|(_, v)| GcWorkItem::Val(v.clone())),
                );
            }
            if let Some(ref s4c) = frame.s4_ctx {
                marker.mark_env(s4c.search_env);
                marker.work.extend(
                    s4c.forwarded_args
                        .iter()
                        .map(|(_, v)| GcWorkItem::Val(v.clone())),
                );
                marker.work.extend(
                    s4c.remaining_chain
                        .iter()
                        .map(|(_, f)| GcWorkItem::Val(f.clone())),
                );
            }
        }
        for handler in &self.handler_stack {
            match handler {
                HandlerEntry::Exiting { handlers, .. } => {
                    marker
                        .work
                        .extend(handlers.values().cloned().map(GcWorkItem::Val));
                }
                HandlerEntry::Calling { handlers, env_id } => {
                    marker.mark_env(*env_id);
                    marker
                        .work
                        .extend(handlers.values().cloned().map(GcWorkItem::Val));
                }
            }
        }
        for restart in &self.restart_stack {
            let _ = restart
                .handler_fn
                .as_ref()
                .map(|h| marker.push_val(h.clone()));
        }
        marker
            .work
            .extend(self.s3_registry.values().cloned().map(GcWorkItem::Val));
        marker
            .work
            .extend(self.options.values().cloned().map(GcWorkItem::Val));
        for s4_cls in self.s4_classes.values() {
            marker
                .work
                .extend(s4_cls.prototype.values().cloned().map(GcWorkItem::Val));
            if let Some(ref vfn) = s4_cls.validity {
                marker.push_val(vfn.clone());
            }
        }
        for s4_gen in self.s4_generics.values() {
            marker.work.extend(
                s4_gen
                    .methods
                    .iter()
                    .map(|m| GcWorkItem::Val(m.method_fn.clone())),
            );
            if let Some(ref dfn) = s4_gen.default_fn {
                marker.push_val(dfn.clone());
            }
        }
        for cdef in self.s4_coercions.values() {
            marker.push_val(cdef.def_fn.clone());
            if let Some(ref rfn) = cdef.replace_fn {
                marker.push_val(rfn.clone());
            }
        }
        for rdef in self.ref_classes.values() {
            marker.mark_env(rdef.defining_env);
            for fspec in rdef.fields.values() {
                if let RefFieldSpec::ActiveAccessor(acc) = fspec {
                    marker.push_val(acc.clone());
                }
            }
            marker
                .work
                .extend(rdef.direct_methods.values().cloned().map(GcWorkItem::Val));
            marker.work.extend(
                rdef.methods
                    .values()
                    .map(|(_, f)| GcWorkItem::Val(f.clone())),
            );
        }
        marker
            .work
            .extend(self.gc_pinned_rvals.iter().cloned().map(GcWorkItem::Val));
        for fin in &self.finalizers {
            if !fin.fired {
                marker.push_val(fin.callback.clone());
            }
        }
        for wr in &self.weakrefs {
            if !wr.fired
                && let Some(ref cb) = wr.finalizer
            {
                marker.push_val(cb.clone());
            }
        }
        for pending in &self.pending_finalizers {
            marker.push_val(pending.callback.clone());
            marker.push_val(pending.arg.clone());
        }
        for (idx, prom) in self.promises.iter().enumerate() {
            if self.live_promise_bitmap.get(idx).copied().unwrap_or(false)
                && matches!(prom.state, PromiseStatus::UnderEvaluation)
            {
                marker.mark_prom(u32::try_from(idx).unwrap_or(0));
            }
        }
        for &root in extra_roots {
            marker.push_val(root.clone());
        }
    }

    /// Drains `marker.work` iteratively until transitive closure over environments, promises,
    /// and [`RVal`] graphs is reached.
    ///
    /// # Arguments
    /// * `marker` - Mutable [`GcMarker`] state.
    fn trace_gc_worklists(&self, marker: &mut GcMarker) {
        while let Some(item) = marker.work.pop() {
            match item {
                GcWorkItem::Env(idx) => {
                    let _ = self.envs.get(idx).map(|env| {
                        let _ = env.parent.map(|p| marker.mark_env(p));
                        for attr_v in env.env_attrs.custom.values() {
                            marker.push_val(attr_v.clone());
                        }
                        for vs in env.bindings.values() {
                            match vs {
                                VarSlot::Eager(v) | VarSlot::ActiveBinding { func: v, .. } => {
                                    marker.push_val(v.clone());
                                }
                                VarSlot::Promise { pid, .. } => marker.mark_prom(*pid),
                                VarSlot::Dots(list) => {
                                    for &(_, pid) in list {
                                        marker.mark_prom(pid);
                                    }
                                }
                                VarSlot::Missing => {}
                            }
                        }
                    });
                }
                GcWorkItem::Prom(idx) => {
                    let _ = self.promises.get(idx).map(|entry| {
                        marker.mark_env(entry.env_id);
                        marker.push_val(entry.expr.clone());
                        if let PromiseStatus::Evaluated(ref v) = entry.state {
                            marker.push_val(v.clone());
                        }
                    });
                }
                GcWorkItem::Val(val) => marker.push_rval_children(val),
            }
        }
    }

    /// Sweeps unmarked entries in `self.envs` (`>= 3`) and `self.promises`, updating free lists
    /// and `self.next_gc_threshold`.
    ///
    /// # Arguments
    /// * `marker` - Completed [`GcMarker`] state.
    fn sweep_unmarked_arenas(&mut self, marker: &GcMarker) {
        self.s3_cache = S3MethodCache::default();
        let mut live_envs: usize = 3;
        for idx in 3..self.envs.len() {
            if self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
                if marker.marked_envs.get(idx).copied().unwrap_or(false) {
                    live_envs = live_envs.saturating_add(1);
                } else {
                    let _ = self.envs.get_mut(idx).map(|slot| {
                        slot.parent = None;
                        slot.bindings.clear();
                        slot.is_sealed = false;
                        slot.is_locked = false;
                        slot.locked_bindings.clear();
                        slot.env_attrs = RAttrs::default();
                        slot.label = None;
                    });
                    let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = false);
                    let _ = self
                        .env_generations
                        .get_mut(idx)
                        .map(|g| *g = g.saturating_add(1));
                    self.free_env_ids.push(u32::try_from(idx).unwrap_or(0));
                }
            }
        }

        let mut live_proms: usize = 0;
        for idx in 0..self.promises.len() {
            if self.live_promise_bitmap.get(idx).copied().unwrap_or(false) {
                if marker.marked_proms.get(idx).copied().unwrap_or(false) {
                    live_proms = live_proms.saturating_add(1);
                } else {
                    let _ = self.promises.get_mut(idx).map(|slot| {
                        slot.expr = RVal::Null;
                        slot.env_id = Self::EMPTY_ENV;
                        slot.state = PromiseStatus::Evaluated(RVal::Null);
                    });
                    let _ = self
                        .live_promise_bitmap
                        .get_mut(idx)
                        .map(|live| *live = false);
                    let _ = self
                        .promise_generations
                        .get_mut(idx)
                        .map(|g| *g = g.saturating_add(1));
                    self.free_promise_ids.push(u32::try_from(idx).unwrap_or(0));
                }
            }
        }

        self.ffi_extptrs
            .sweep_unmarked(|id| marker.marked_extptrs.contains(&id));
        self.gc_collections = self.gc_collections.saturating_add(1);
        self.next_gc_threshold = live_envs
            .max(live_proms)
            .saturating_mul(2)
            .max(MIN_GC_THRESHOLD);
    }
}

/// Worklist node processed during iterative mark-sweep tracing.
enum GcWorkItem {
    /// Arena index in `Vm::envs`.
    Env(
        /// Validated `Vm::envs` slot index.
        usize,
    ),
    /// Arena index in `Vm::promises`.
    Prom(
        /// Validated `Vm::promises` slot index.
        usize,
    ),
    /// Reachable [`RVal`] value node.
    Val(
        /// Grey [`RVal`] payload.
        RVal,
    ),
}

/// Iterative mark-sweep state used by [`Vm::collect_garbage`].
struct GcMarker {
    /// Per-environment mark bit.
    marked_envs: Vec<bool>,
    /// Per-promise mark bit.
    marked_proms: Vec<bool>,
    /// Reachable 1-based `ExternalPtr` table ids.
    marked_extptrs: BTreeSet<u32>,
    /// Reachable 1-based `WeakRefId` raw handles.
    marked_weakrefs: BTreeSet<u32>,
    /// Unified grey worklist.
    work: Vec<GcWorkItem>,
}

impl GcMarker {
    /// Returns `true` when a weak-reference key (`Env` or `ExternalPtr`) is marked reachable.
    ///
    /// # Arguments
    /// * `key` - Weak-reference key [`RVal`].
    ///
    /// # Returns
    /// `true` iff `key` is currently marked.
    fn is_weakref_key_marked(&self, key: &RVal) -> bool {
        if let RVal::Env(eid) = key {
            return usize::try_from(*eid)
                .ok()
                .and_then(|i| self.marked_envs.get(i))
                .copied()
                .unwrap_or(false);
        }
        crate::ffi_eval::extract_extptr_id(key).is_some_and(|id| self.marked_extptrs.contains(&id))
    }

    /// Pushes `val` onto the grey worklist.
    ///
    /// # Arguments
    /// * `val` - Reachable [`RVal`].
    fn push_val(&mut self, val: RVal) {
        self.work.push(GcWorkItem::Val(val));
    }

    /// Marks environment `eid` and pushes its index onto `work` if not previously marked.
    ///
    /// # Arguments
    /// * `eid` - Environment id to mark.
    fn mark_env(&mut self, eid: u32) {
        let _ = usize::try_from(eid)
            .ok()
            .and_then(|i| self.marked_envs.get_mut(i).map(|bit| (i, bit)))
            .map(|(i, bit)| {
                if !*bit {
                    *bit = true;
                    self.work.push(GcWorkItem::Env(i));
                }
            });
    }

    /// Marks promise `pid` and pushes its index onto `work` if not previously marked.
    ///
    /// # Arguments
    /// * `pid` - Promise id to mark.
    fn mark_prom(&mut self, pid: u32) {
        let _ = usize::try_from(pid)
            .ok()
            .and_then(|i| self.marked_proms.get_mut(i).map(|bit| (i, bit)))
            .map(|(i, bit)| {
                if !*bit {
                    *bit = true;
                    self.work.push(GcWorkItem::Prom(i));
                }
            });
    }

    /// Expands immediate child environments and [`RVal`]s of `val` into `self.work`.
    ///
    /// # Arguments
    /// * `val` - Grey [`RVal`] popped from `work`.
    fn push_rval_children(&mut self, val: RVal) {
        match val {
            RVal::Env(eid) => self.mark_env(eid),
            RVal::Closure(cl) => {
                self.mark_env(cl.env_id);
                self.push_val(cl.body.clone());
                for p in &cl.params {
                    if let Some(ref def_e) = p.default_expr {
                        self.push_val(def_e.clone());
                    }
                }
                if let Some(ref plan) = cl.fast_plan {
                    for c in &plan.consts {
                        self.push_val(c.clone());
                    }
                }
                for c in cl.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::List(lb) => {
                for e in &lb.elems {
                    self.push_val(e.clone());
                }
                for c in lb.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::Call(lc) => {
                self.push_val(lc.head.clone());
                for (_, a) in &lc.args {
                    self.push_val(a.clone());
                }
                for c in lc.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::Atomic(vb) => {
                for c in vb.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::CompactSeq(_, _, attrs) => {
                for c in attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::AltRep(ab) => {
                for c in ab.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::S4(s4) => {
                for s in s4.slots.values() {
                    self.push_val(s.clone());
                }
            }
            RVal::ExternalPtr(ep) => {
                if self.marked_extptrs.insert(ep.id) {
                    let _ = ep.obj.as_ref().map(|obj| {
                        let st = obj.state.borrow();
                        self.push_val(st.tag.clone());
                        self.push_val(st.prot.clone());
                    });
                }
                for c in ep.attrs.custom.values() {
                    self.push_val(c.clone());
                }
            }
            RVal::WeakRef(wid) => {
                let _ = self.marked_weakrefs.insert(wid.raw());
            }
            RVal::Null | RVal::MissingArg | RVal::Symbol(_) | RVal::Builtin(_) => {}
        }
    }
}

impl Vm {
    /// Evaluates R 4.4-4.6 `declare(...)` runtime contract assertions (`type(x = double(1L))`,
    /// `no_na(x)`), validating bound variables in `env_id` and returning `invisible(NULL)`.
    ///
    /// # Arguments
    /// * `args` - Unevaluated declaration clause `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// `EvalOutput::invis(RVal::Null)` when all checked constraints hold.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) when a bound variable violates
    /// its declared type, exact scalar/vector length, or `no_na` contract.
    fn eval_declare_special(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        for (_, clause) in args {
            let RVal::Call(lc) = clause else {
                continue;
            };
            let RVal::Symbol(head) = &lc.head else {
                continue;
            };
            if head == "type" {
                self.check_declare_type_runtime(&lc.args, env_id)?;
            } else if head == "no_na" {
                self.check_declare_no_na_runtime(&lc.args, env_id)?;
            }
        }
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Validates `type(var = <ctor>(<opt_len>))` clauses against bound variables in `env_id`.
    ///
    /// # Arguments
    /// * `clause_args` - Named arguments inside `type(...)`.
    /// * `env_id` - Active environment id.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) on type or length mismatch.
    fn check_declare_type_runtime(
        &mut self,
        clause_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<()> {
        for (opt_name, spec) in clause_args {
            let Some(vname) = opt_name.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let RVal::Call(spec_call) = spec else {
                continue;
            };
            let RVal::Symbol(ctor) = &spec_call.head else {
                continue;
            };
            let expected_typeof = match ctor.as_str() {
                "double" | "numeric" => "double",
                "integer" => "integer",
                "logical" => "logical",
                "character" => "character",
                "complex" => "complex",
                "raw" => "raw",
                "list" => "list",
                _ => continue,
            };
            let Ok(bound_val) = self.lookup_var(env_id, vname, false) else {
                continue;
            };
            if bound_val.typeof_str() != expected_typeof {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.to_owned(),
                    detail: format!(
                        "expected typeof '{expected_typeof}', got '{}'",
                        bound_val.typeof_str()
                    ),
                    span: None,
                }
                .into());
            }
            if let Some((_, len_expr)) = spec_call.args.first()
                && let Ok(len_out) = self.eval_expr(len_expr, env_id)
                && let Ok(ints) = to_int_vec(&len_out.value, &mut Vec::new())
                && let [only] = ints.as_slice()
                && let Some(expected_len) = only.to_finite_i32().and_then(|v| u64::try_from(v).ok())
                && bound_val.r_len_u64() != expected_len
            {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.to_owned(),
                    detail: format!(
                        "expected length {expected_len}, got {}",
                        bound_val.r_len_u64()
                    ),
                    span: None,
                }
                .into());
            }
        }
        Ok(())
    }

    /// Validates `no_na(var, ...)` clauses against bound variables in `env_id`.
    ///
    /// # Arguments
    /// * `clause_args` - Positional symbol arguments inside `no_na(...)`.
    /// * `env_id` - Active environment id.
    ///
    /// # Errors
    /// Returns [`RookError::DeclareConstraintMismatch`] (`E1002`) if a bound variable contains `NA` or `NaN`.
    fn check_declare_no_na_runtime(
        &mut self,
        clause_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<()> {
        for (_, item) in clause_args {
            let RVal::Symbol(vname) = item else {
                continue;
            };
            let Ok(bound_val) = self.lookup_var(env_id, vname, false) else {
                continue;
            };
            if Self::rval_contains_any_na(&bound_val) {
                return Err(RookError::DeclareConstraintMismatch {
                    target: vname.clone(),
                    detail: "declared no_na() value contains NA or NaN".to_owned(),
                    span: None,
                }
                .into());
            }
        }
        Ok(())
    }

    /// Returns `true` if an atomic [`RVal`] contains any `NA` or `NaN` element.
    ///
    /// # Arguments
    /// * `val` - Value to inspect.
    ///
    /// # Returns
    /// `true` when any element is missing or `NaN`.
    #[must_use]
    fn rval_contains_any_na(val: &RVal) -> bool {
        let RVal::Atomic(vb) = val else {
            return false;
        };
        match &vb.storage {
            AtomicStorage::Logical(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Integer(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Double(v) => v.iter().any(|x| x.is_na_or_nan()),
            AtomicStorage::Complex(v) => v.iter().any(|x| x.is_na()),
            AtomicStorage::Character(v) => v.iter().any(Option::is_none),
            AtomicStorage::Raw(_) => false,
        }
    }
}
