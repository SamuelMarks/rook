// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x virtual machine, lexical environments, lazy promises, conditions, and special forms.
//!
//! Coordinates homoiconic evaluation, 3-pass R argument matching, lazy promise memoization,
//! zero-copy single-owner subassignment, `on.exit` queues, conditions/restarts, and hexagonal
//! [`crate::ports::VmDomainPorts`] dispatch.

/// Generational environment & promise arenas, lexical lookup, and super-assignment (`<<-`).
///
pub mod arenas;
/// Member/slot extraction (`$`, `@`) and zero-copy single-owner COW assignment (`<-`, `<<-`).
///
pub mod assign_ops;
/// R 3-pass formal argument matching, frame binding population, and native `@rook_fn_*` kernels.
///
pub mod call_matching;
/// Raw/evaluated call invocation, fast-plan entry vs lazy promises, and NSE builtin routing.
///
pub mod calls;
/// `HandlerEntry`, `RestartEntry`, `tryCatch`, `withCallingHandlers`, `withRestarts`, and signaling.
///
pub mod conditions;
/// Core expression evaluator, promise forcing, `if`/`{`/`function`, and `declare()` assertions.
///
pub mod eval_expr;
/// Iterative mark-and-sweep collector with ephemeron weak-reference and finalizer queues.
///
pub mod gc;
/// `for`/`while`/`repeat`/`switch`/`on.exit` loops and scoped/quasiquoted NSE special forms.
///
pub mod loops_control;
/// Thin hexagonal [`crate::ports::VmDomainPorts`] delegator methods on [`Vm`].
///
pub mod port_delegators;

pub use arenas::{EnvGenId, EnvSlot, PromiseEntry, PromiseGenId, PromiseStatus, VarSlot};
pub use conditions::{HandlerEntry, RestartEntry};

use crate::base_utils::default_session_options;
use crate::core_types::{
    ClockPort, ClockSnapshot, FfiExtPtrTable, FixedClockAdapter, FixedParallelHostAdapter,
    NamespaceArena, OsParallelHostAdapter, OutputSinkEntry, ParallelClusterArena, ParallelHostPort,
    RefClassDef, S4ActiveContext, S4CoerceDef, SystemClockAdapter,
    register_builtin_sparse_s4_classes,
};
use crate::debugger::DebuggerState;
use crate::fast_ir::{BaseGuardEpoch, FastExecStack};
use crate::hooks_srcref::{PendingFinalizerCall, RegisteredFinalizer, WeakRefSlot};
use crate::oop::{S3DispatchEpoch, S3MethodCache, S4ClassDef, S4DispatchEpoch, S4GenericDef};
use crate::ports::{VmDomainPorts, default_domain_ports};
use crate::profiler::ProfilerState;
use crate::value::{AtomicStorage, RAttrs, RVal, rt_err};
use rook_core::{ConnectionId, PointerWidth, RInteger, RLanguageVersion};
use rook_error::RookResult;
use rook_rt_core::{KernelId, NativeKernelEntry};
use rook_rt_ffi::{
    AltRepRegistry, DynLibPort, ForeignCallable, InMemoryDynLibAdapter, LoadedDllRecord,
    default_host_dynlib_port,
};
use rook_rt_graphics::{GraphicsDeviceManager, RecordedPlot};
use rook_rt_io::{ConnectionTable, HostIoBundle};
use rook_rt_stats::{ApproxInterpolant, CubicSplineModel, SessionRng};
use rook_rt_text::{RegexCache, SessionLocaleState};
use std::collections::{BTreeMap, BTreeSet};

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

/// Runtime tracking record for a registered AOT [`NativeKernelEntry`].
#[derive(Debug, Clone)]
pub struct RegisteredNativeKernel {
    /// Immutable C-ABI kernel descriptor metadata.
    pub entry: NativeKernelEntry,
    /// `ClosureVal::id` bound on initial `.GlobalEnv` definition (`None` before definition).
    pub bound_closure_id: Option<u32>,
    /// `true` once the `.GlobalEnv` binding has been overwritten or removed.
    pub shadowed: bool,
}

/// Default maximum closure recursion ceiling on 64-bit native targets (`5000`).
pub const DEFAULT_MAX_RECURSION_DEPTH: usize = 5000;

/// Safe host-frame recursion ceiling on WebAssembly targets (`1024`).
pub const WASM_MAX_HOST_RECURSION_DEPTH: usize = 1024;

/// Selects the default host-frame recursion limit for `arch` (`std::env::consts::ARCH`).
///
/// # Arguments
/// * `arch` - Architecture identifier (`"wasm32"`, `"wasm64"`, `"aarch64"`, `"x86_64"`).
///
/// # Returns
/// [`WASM_MAX_HOST_RECURSION_DEPTH`] on WebAssembly targets, [`DEFAULT_MAX_RECURSION_DEPTH`] otherwise.
#[must_use]
pub const fn default_max_recursion_depth_for_arch(arch: &str) -> usize {
    if arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64") {
        WASM_MAX_HOST_RECURSION_DEPTH
    } else {
        DEFAULT_MAX_RECURSION_DEPTH
    }
}

/// Selects the default [`ClockPort`] for `(arch, os)` (`std::env::consts::{ARCH, OS}`).
///
/// # Arguments
/// * `arch` - Target CPU architecture identifier.
/// * `os` - Target operating system identifier.
///
/// # Returns
/// Boxed [`ClockPort`].
#[must_use]
pub fn default_clock_for_target(arch: &str, os: &str) -> Box<dyn ClockPort> {
    if (arch.eq_ignore_ascii_case("wasm32") || arch.eq_ignore_ascii_case("wasm64"))
        && !os.eq_ignore_ascii_case("wasi")
    {
        Box::new(FixedClockAdapter::new(
            ClockSnapshot {
                wall_epoch_seconds: 1_700_000_000.0,
                user_cpu_secs: 0.0,
                sys_cpu_secs: 0.0,
                elapsed_secs: 0.0,
            },
            0.001,
        ))
    } else {
        Box::new(SystemClockAdapter::new())
    }
}

/// Minimum live environment/promise threshold before automatic mark-sweep collection runs.
pub const MIN_GC_THRESHOLD: usize = 4096;

/// Maximum number of reusable [`FastExecStack`] slabs retained in [`Vm::fast_stack_pool`].
const MAX_POOLED_FAST_STACKS: usize = 8;

/// Complete R 4.x execution state for scripts and REPL sessions.
pub struct Vm {
    /// Hexagonal domain adapter bundle decoupling `rook-eval-core` from the 6 domain subcrates.
    pub domain_ports: &'static VmDomainPorts,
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
    /// Stack of active `.Generic` names for native `RVal::Builtin` S3 group methods.
    pub builtin_s3_generic_stack: Vec<String>,
    /// Epoch-guarded inline S3 `UseMethod` and `Ops`/`Math`/`Summary` dispatch cache.
    pub s3_cache: S3MethodCache,
    /// Registered compiled `@rook_fn_*` native machine-code kernels indexed by [`KernelId`].
    pub native_kernels: Vec<RegisteredNativeKernel>,
    /// Lookup map from R `.GlobalEnv` function name to `(KernelId, arity)`.
    pub native_kernel_by_name: BTreeMap<String, (KernelId, u16)>,
    /// Registered clean-room `.RookCall` foreign C-ABI callables keyed by symbol name.
    pub foreign_callables: BTreeMap<String, ForeignCallable>,
    /// Trailing CLI arguments returned by `commandArgs(trailingOnly = TRUE)`.
    pub trailing_args: Vec<String>,
    /// Hexagonal wall-clock and process CPU/elapsed timer port (`Sys.Date`, `Sys.time`, `proc.time`).
    pub clock: Box<dyn ClockPort>,
    /// Per-session R 4.6 runtime options table (`options()`, `getOption()`).
    pub options: BTreeMap<String, RVal>,
    /// Per-session LRU compiled regular-expression pattern cache.
    pub regex_cache: RegexCache,
    /// Per-session virtualized locale and `UCA` collation state.
    pub locale: SessionLocaleState,
    /// Per-session deterministic `PRNG` engine synchronized with `.GlobalEnv$.Random.seed`.
    pub rng: SessionRng,
    /// Fitted piecewise-linear/constant interpolants created by `approxfun()`.
    pub approxfun_models: Vec<ApproxInterpolant>,
    /// Fitted cubic spline interpolants created by `splinefun()`.
    pub splinefun_models: Vec<CubicSplineModel>,
    /// Hexagonal host I/O ports (`VfsPort`, `EnvVarPort`, `IoClockPort`, `SocketPort`, `ProcessSpawnPort`).
    pub io_host: HostIoBundle,
    /// Generational R connection table (`stdin`, `stdout`, `stderr`, files, memory, archives, sockets).
    pub connections: ConnectionTable,
    /// Stack of active `sink(..., type = "output")` and `capture.output` diversions.
    pub output_sinks: Vec<OutputSinkEntry>,
    /// Optional active `sink(..., type = "message")` connection handle.
    pub message_sink: Option<ConnectionId>,
    /// Loaded R 4.6 namespaces, manifests, export tables, `.libPaths()`, and dynamic `search()` graph.
    pub namespaces: NamespaceArena,
    /// Hexagonal dynamic shared-library loader (`dyn.load`, `dyn.unload`, `dlsym`).
    pub dynlib_port: Box<dyn DynLibPort>,
    /// Ordered list of active dynamic libraries loaded via `dyn.load()`.
    pub loaded_dlls: Vec<LoadedDllRecord>,
    /// Session `ExternalPtr` table running deterministic C finalizers on drop or clear.
    pub ffi_extptrs: FfiExtPtrTable,
    /// Target pointer width (`Bits64` on native 64-bit hosts, `Bits32` on `wasm32`) enforcing `E0906`.
    pub pointer_width: PointerWidth,
    /// Active R 4.0–4.6 language standard governing runtime syntax, builtins, and `R.version` metadata.
    pub lang_version: RLanguageVersion,
    /// Extensible `AltRep` virtual vector class registry.
    pub altrep_registry: AltRepRegistry,
    /// Next 1-based raw `ActiveBindingId` counter.
    pub next_active_binding_raw: u32,
    /// Ephemeron weak-reference table traced during mark-sweep garbage collection.
    pub weakrefs: Vec<WeakRefSlot>,
    /// Registered R `reg.finalizer` entries monitored during mark-sweep garbage collection.
    pub finalizers: Vec<RegisteredFinalizer>,
    /// Post-sweep R finalizer execution queue (drained strictly after arena sweeping completes).
    pub pending_finalizers: Vec<PendingFinalizerCall>,
    /// Hexagonal CPU core discovery port (`parallel::detectCores`).
    pub parallel_host: Box<dyn ParallelHostPort>,
    /// Active `parallel::` worker cluster handles (`PSOCK` / `FORK`) and default cluster.
    pub parallel_clusters: ParallelClusterArena,
    /// Master `L'Ecuyer-CMRG` parallel stream seed advanced by `mclapply` / `mcmapply` / `mc.reset.stream`.
    pub mc_stream_seed: Option<Vec<RInteger>>,
    /// Session graphics device manager (`svg`, `pdf`, `png`, `wasmCanvasDevice`, `palette`, `dev.*`).
    pub graphics_mgr: GraphicsDeviceManager,
    /// Display-list snapshots captured via `recordPlot()` for `replayPlot()`.
    pub recorded_plots: Vec<RecordedPlot>,
    /// Interactive session command history (`history()`, `savehistory()`, `loadhistory()`).
    pub command_history: Vec<String>,
    /// Interactive step debugger, function tracer, and unhandled-error `traceback` state.
    pub debugger: DebuggerState,
    /// Sampling/deterministic CPU (`Rprof`), memory (`Rprofmem`), and `tracemem` profiler state.
    pub profiler: ProfilerState,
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
            HostIoBundle::for_target(std::env::consts::ARCH, std::env::consts::OS),
        )
    }

    /// Constructs a deterministic [`Vm`] backed by [`HostIoBundle::in_memory`] and [`default_domain_ports`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized virtualized [`Vm`].
    #[must_use]
    pub fn with_in_memory_io(trailing_args: Vec<String>) -> Self {
        Self::with_in_memory_io_and_ports(trailing_args, default_domain_ports())
    }

    /// Constructs a deterministic in-memory [`Vm`] bound to an explicit [`VmDomainPorts`] bundle.
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    /// * `domain_ports` - Hexagonal domain port bundle.
    ///
    /// # Returns
    /// Initialized virtualized [`Vm`].
    #[must_use]
    pub fn with_in_memory_io_and_ports(
        trailing_args: Vec<String>,
        domain_ports: &'static VmDomainPorts,
    ) -> Self {
        let mut vm =
            Self::with_host_io_and_ports(trailing_args, HostIoBundle::in_memory(), domain_ports);
        vm.dynlib_port = Box::new(InMemoryDynLibAdapter::new());
        vm.parallel_host = Box::new(FixedParallelHostAdapter::single_core());
        vm
    }

    /// Constructs a [`Vm`] injected with an explicit [`HostIoBundle`] and [`default_domain_ports`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    /// * `io_host` - Hexagonal I/O port bundle.
    ///
    /// # Returns
    /// Initialized [`Vm`].
    #[must_use]
    pub fn with_host_io(trailing_args: Vec<String>, io_host: HostIoBundle) -> Self {
        Self::with_host_io_and_ports(trailing_args, io_host, default_domain_ports())
    }

    /// Constructs a [`Vm`] injected with explicit [`HostIoBundle`] and [`VmDomainPorts`] bundles.
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    /// * `io_host` - Hexagonal I/O port bundle.
    /// * `domain_ports` - Hexagonal domain adapter bundle.
    ///
    /// # Returns
    /// Initialized [`Vm`].
    #[must_use]
    pub fn with_host_io_and_ports(
        trailing_args: Vec<String>,
        io_host: HostIoBundle,
        domain_ports: &'static VmDomainPorts,
    ) -> Self {
        let mut vm = Self {
            domain_ports,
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
            options: default_session_options(),
            regex_cache: RegexCache::default(),
            locale: SessionLocaleState::default(),
            rng: SessionRng::default(),
            approxfun_models: Vec::new(),
            splinefun_models: Vec::new(),
            io_host,
            connections: ConnectionTable::new(),
            output_sinks: Vec::new(),
            message_sink: None,
            namespaces: NamespaceArena::default(),
            dynlib_port: default_host_dynlib_port(),
            loaded_dlls: Vec::new(),
            ffi_extptrs: FfiExtPtrTable::new(),
            pointer_width: PointerWidth::host(),
            lang_version: RLanguageVersion::R4_6,
            altrep_registry: AltRepRegistry::new(),
            next_active_binding_raw: 1,
            weakrefs: Vec::new(),
            finalizers: Vec::new(),
            pending_finalizers: Vec::new(),
            parallel_host: Box::new(OsParallelHostAdapter),
            parallel_clusters: ParallelClusterArena::default(),
            mc_stream_seed: None,
            graphics_mgr: GraphicsDeviceManager::new(),
            recorded_plots: Vec::new(),
            command_history: Vec::new(),
            debugger: DebuggerState::default(),
            profiler: ProfilerState::default(),
            stdout: String::new(),
        };
        vm.populate_base_env();
        register_builtin_sparse_s4_classes(&mut vm);
        vm.init_default_namespaces();
        vm
    }

    /// Replaces the session's active [`ClockPort`].
    ///
    /// # Arguments
    /// * `clock` - Boxed [`ClockPort`] implementation.
    pub fn set_clock(&mut self, clock: Box<dyn ClockPort>) {
        self.clock = clock;
    }

    /// Replaces the session's active [`ParallelHostPort`].
    ///
    /// # Arguments
    /// * `port` - Boxed [`ParallelHostPort`] implementation.
    pub fn set_parallel_host(&mut self, port: Box<dyn ParallelHostPort>) {
        self.parallel_host = port;
    }

    /// Injects a custom hexagonal [`DynLibPort`] (such as [`InMemoryDynLibAdapter`]).
    ///
    /// # Arguments
    /// * `port` - Boxed [`DynLibPort`] implementation.
    pub fn set_dynlib_port(&mut self, port: Box<dyn DynLibPort>) {
        self.dynlib_port = port;
    }

    /// Registers a clean-room [`ForeignCallable`] entrypoint invokable via `.RookCall` or `.Call`.
    ///
    /// # Arguments
    /// * `callable` - Foreign C-ABI callable descriptor.
    pub fn register_foreign_callable(&mut self, callable: ForeignCallable) {
        self.foreign_callables
            .insert(callable.name.clone(), callable);
    }

    /// Synchronizes `self.rng` from `.GlobalEnv$.Random.seed` when an explicit binding exists.
    ///
    /// # Returns
    /// `Ok(())` when `.Random.seed` is absent or valid.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError`] if `.Random.seed` is not an `integer` vector or is corrupt.
    pub fn sync_rng_from_global_seed(&mut self) -> RookResult<()> {
        let slot_opt = usize::try_from(Self::GLOBAL_ENV)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.bindings.get(".Random.seed").cloned());
        let Some(slot) = slot_opt else {
            return Ok(());
        };
        let VarSlot::Eager(RVal::Atomic(vb)) = slot else {
            return Err(rt_err(".Random.seed is not an integer vector"));
        };
        let AtomicStorage::Integer(ints) = &vb.storage else {
            return Err(rt_err(".Random.seed is not an integer vector"));
        };
        self.rng = SessionRng::from_random_seed_ints(ints)?;
        Ok(())
    }

    /// Publishes `self.rng.to_random_seed_ints()` into `.GlobalEnv$.Random.seed`.
    pub fn publish_rng_to_global_seed(&mut self) {
        let seed_ints = self.rng.to_random_seed_ints();
        self.set_var(
            Self::GLOBAL_ENV,
            ".Random.seed".to_owned(),
            RVal::int_vec(seed_ints),
        );
    }

    /// Returns `true` if `name` is bound eagerly along `start_env`'s lexical chain.
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// `true` when `name` resolves to [`VarSlot::Eager`].
    #[must_use]
    pub fn has_eager_var(&self, start_env: u32, name: &str) -> bool {
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                return false;
            };
            if let Some(slot) = env.bindings.get(name) {
                return matches!(slot, VarSlot::Eager(_));
            }
            cur = env.parent;
        }
        false
    }

    /// Reads an eager lexical variable along `start_env` (returning `RVal::Null` if absent).
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// Cloned [`RVal`].
    #[must_use]
    pub fn read_eager_var(&self, start_env: u32, name: &str) -> RVal {
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if let Some(VarSlot::Eager(v)) = env.bindings.get(name) {
                return v.clone();
            }
            cur = env.parent;
        }
        RVal::Null
    }

    /// Returns `true` when closures must execute through full [`CallFrame`] frames rather than `FastPlan`.
    ///
    /// # Returns
    /// `true` when debugging, tracing, `Rprof` CPU profiling, or `options(error = ...)` is active.
    #[must_use]
    pub fn requires_slow_closure_frames(&self) -> bool {
        self.debugger.requires_frame_hooks()
            || self.profiler.is_cpu_active()
            || self.options.contains_key("error")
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
    /// * `limit` - Maximum active frame depth before `RecursionDepthExceeded` triggers.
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
}
