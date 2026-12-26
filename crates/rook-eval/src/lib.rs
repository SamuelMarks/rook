// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.x runtime evaluator facade (`rook-eval`).
//!
//! Assembles the 7 hexagonal domain evaluator subcrates (`rook-eval-core`, `rook-eval-fast`,
//! `rook-eval-data`, `rook-eval-stats`, `rook-eval-io`, `rook-eval-pkg`, and `rook-eval-graphics`)
//! into [`FULL_DOMAIN_PORTS`] and [`RSession`], re-exporting all 45 domain modules seamlessly.

pub use rook_eval_core::{
    arith, arrays, base_utils, builtins, builtins_ext, coerce, core_types, debugger, fast_ir,
    format, hooks_srcref, lower_ast, oop, ports, profiler, step_checkpoint, subset, value, vm,
};
pub use rook_eval_data::{dataframe, regex_builtins, relational, string_builtins, temporal};
pub use rook_eval_fast::{bundle, bundle_plan, fast_plan, fast_scalar};
pub use rook_eval_graphics::graphics_builtins;
pub use rook_eval_io::{conn_builtins, io_builtins, parallel, sys_rds_builtins};
pub use rook_eval_pkg::{
    dynlib_builtins, ffi_eval, help_rd, namespace, pkg_manifest, s4_mop, std_packages,
};
pub use rook_eval_stats::{
    linalg_sparse_builtins, stats_builtins, stats_htest, stats_models, stats_numerics,
};

use bundle::AotBundle;
use lower_ast::parse_and_lower_r_for_version;
use rook_core::{FileId, RLanguageVersion};
use rook_error::RookResult;
use value::{EvalFlow, EvalOutput, RVal, rt_err};
use vm::Vm;

pub use bundle::{
    AotBundle as PreloweredBundle, BUNDLE_MAGIC, BUNDLE_MAGIC_V1, BUNDLE_MAGIC_V2, OptLevelTag,
    precompile_bundle_closures,
};
pub use parallel::{FixedParallelHostAdapter, OsParallelHostAdapter, ParallelHostPort};
pub use pkg_manifest::{
    DepVersionOp, DynLibDirective, ImportDirective, ImportFromSymbol, NamespaceSpec,
    PackageDepSpec, PackageManifest, PackageVersion, ROOKPKG_MAGIC_V1, RookPkgArchive,
    S3MethodDirective, is_valid_r_package_name, parse_collate_tokens, parse_dcf_key_values,
};
pub use std_packages::{DatasetKind, StdPackageKind};
pub use step_checkpoint::{
    DebugBindingSummary, NonBlockingStepProbe, PausedVmCapture, StepYieldReason, StepYieldRule,
    VmPeriodicCheckpoint,
};

/// Static [`ports::VmDomainPorts`] table wiring all 6 domain subcrate adapters into [`Vm`].
pub static FULL_DOMAIN_PORTS: ports::VmDomainPorts = ports::VmDomainPorts {
    fast: &rook_eval_fast::FastDomainAdapter,
    data: &rook_eval_data::DATA_DOMAIN_ADAPTER,
    stats: &rook_eval_stats::STATS_DOMAIN_ADAPTER,
    io: &rook_eval_io::IoDomainAdapter,
    pkg: &rook_eval_pkg::PkgDomainAdapter,
    graphics: &rook_eval_graphics::GraphicsDomainAdapter,
};

/// Installs [`FULL_DOMAIN_PORTS`] as the process-wide default [`ports::VmDomainPorts`].
pub fn ensure_eval_ports_installed() {
    ports::install_default_domain_ports(&FULL_DOMAIN_PORTS);
}

/// Persistent R 4.x evaluation session maintaining `.GlobalEnv`, S3/S4 tables, and captured stdout.
pub struct RSession {
    /// Underlying [`Vm`] state.
    pub vm: Vm,
}

impl Default for RSession {
    /// Constructs a default [`RSession`] with no trailing CLI arguments.
    ///
    /// # Returns
    /// Initialized [`RSession`].
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl RSession {
    /// Constructs a new [`RSession`] configured with `trailing_args` for `commandArgs()`.
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized [`RSession`].
    #[must_use]
    pub fn new(trailing_args: Vec<String>) -> Self {
        ensure_eval_ports_installed();
        Self {
            vm: Vm::new(trailing_args),
        }
    }

    /// Constructs a deterministic in-memory [`RSession`] backed by [`rook_rt::HostIoBundle::in_memory`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    ///
    /// # Returns
    /// Initialized virtualized [`RSession`].
    #[must_use]
    pub fn with_in_memory_io(trailing_args: Vec<String>) -> Self {
        ensure_eval_ports_installed();
        Self {
            vm: Vm::with_in_memory_io(trailing_args),
        }
    }

    /// Constructs an [`RSession`] injected with a custom hexagonal [`rook_rt::HostIoBundle`].
    ///
    /// # Arguments
    /// * `trailing_args` - Command-line arguments following `--`.
    /// * `io_host` - Custom [`rook_rt::HostIoBundle`] ports.
    ///
    /// # Returns
    /// Initialized [`RSession`].
    #[must_use]
    pub fn with_host_io(trailing_args: Vec<String>, io_host: rook_rt::HostIoBundle) -> Self {
        ensure_eval_ports_installed();
        Self {
            vm: Vm::with_host_io(trailing_args, io_host),
        }
    }

    /// Evaluates an R script or REPL snippet in `.GlobalEnv`, auto-`print()`ing visible top-level results.
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`].
    /// * `source` - UTF-8 R source text.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`] (`EvalOutput::invis(RVal::Null)` on empty script).
    ///
    /// # Errors
    /// Propagates lexical, syntax, or uncaught runtime [`rook_error::RookError`]s.
    pub fn eval_source(&mut self, file: FileId, source: &str) -> RookResult<EvalOutput> {
        let stmts = if self.vm.keep_source_enabled() {
            let (annotated, _, _) =
                hooks_srcref::parse_and_lower_r_with_srcref(&mut self.vm, file, "<text>", source)?;
            annotated
        } else {
            parse_and_lower_r_for_version(file, source, self.vm.lang_version)?
        };
        let out = self.eval_statements(&stmts)?;
        Self::unwrap_top_flow(
            self.vm
                .drain_pending_finalizers()
                .map(|()| EvalOutput::invis(RVal::Null)),
        )?;
        Ok(out)
    }

    /// Overrides the target [`rook_core::PointerWidth`] enforced on 64-bit vs 32-bit `wasm32` allocations.
    ///
    /// # Arguments
    /// * `width` - Target [`rook_core::PointerWidth`].
    pub const fn set_pointer_width(&mut self, width: rook_core::PointerWidth) {
        self.vm.set_pointer_width(width);
    }

    /// Returns the active [`RLanguageVersion`] configured on this session (defaults to [`RLanguageVersion::R4_6`]).
    ///
    /// # Returns
    /// Active [`RLanguageVersion`].
    #[must_use]
    pub const fn language_version(&self) -> RLanguageVersion {
        self.vm.lang_version
    }

    /// Configures the active [`RLanguageVersion`] (`R 4.0`..`R 4.6`) and refreshes `R.version` metadata in `baseenv()`.
    ///
    /// # Arguments
    /// * `version` - Target [`RLanguageVersion`].
    pub fn set_language_version(&mut self, version: RLanguageVersion) {
        self.vm.lang_version = version;
        self.vm.populate_phase34_base_metadata();
    }

    /// Registers a custom Rust [`rook_rt::AltRepBacking`] class on this session's `AltRepRegistry`.
    ///
    /// # Arguments
    /// * `class_name` - Non-empty class identifier.
    /// * `package_name` - Owning package or embedder name.
    /// * `deserializer` - Optional `RDS` state byte decoder.
    ///
    /// # Returns
    /// Assigned [`rook_core::AltRepClassId`].
    ///
    /// # Errors
    /// Propagates empty-name validation errors.
    pub fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        deserializer: Option<rook_rt::AltRepStateDeserializer>,
    ) -> RookResult<rook_core::AltRepClassId> {
        self.vm
            .register_altrep_class(class_name, package_name, deserializer)
    }

    /// Instantiates a registered Rust [`rook_rt::AltRepBacking`] as an [`RVal::AltRep`].
    ///
    /// # Arguments
    /// * `class_id` - Registered [`rook_core::AltRepClassId`].
    /// * `backing` - Shared [`rook_rt::AltRepBacking`] implementation.
    ///
    /// # Returns
    /// Virtual [`RVal::AltRep`].
    ///
    /// # Errors
    /// Propagates unknown `class_id` or 32-bit `E0906` bounds errors.
    pub fn make_altrep_rval(
        &mut self,
        class_id: rook_core::AltRepClassId,
        backing: std::rc::Rc<dyn rook_rt::AltRepBacking>,
    ) -> RookResult<RVal> {
        self.vm.make_altrep_rval(class_id, backing)
    }

    /// Injects a scripted sequence of `Browse[depth]> ` / `recover()` commands via [`debugger::ScriptedDebugPort`].
    ///
    /// # Arguments
    /// * `commands` - Ordered interactive debugger command lines.
    pub fn set_debug_commands(&mut self, commands: Vec<String>) {
        self.vm
            .set_debug_port(Box::new(debugger::ScriptedDebugPort::new(commands)));
    }

    /// Binds `.Last.value` in `.GlobalEnv` after a top-level REPL expression completes.
    ///
    /// # Arguments
    /// * `val` - Evaluated top-level [`RVal`].
    pub fn set_last_value(&mut self, val: RVal) {
        self.vm
            .set_var(Vm::GLOBAL_ENV, ".Last.value".to_owned(), val);
    }

    /// Deterministic session shutdown hook executing all unfired `onexit = TRUE` `reg.finalizer`
    /// and weak-reference callbacks plus remaining `ExternalPtr` C finalizers.
    pub fn shutdown(&mut self) {
        self.vm.run_onexit_finalizers();
    }

    /// Registers a slice of validated AOT [`rook_rt::NativeKernelEntry`] descriptors before
    /// executing a pre-lowered bundle.
    ///
    /// # Arguments
    /// * `entries` - Validated native kernel descriptors.
    pub fn register_native_kernels(&mut self, entries: &[rook_rt::NativeKernelEntry]) {
        for entry in entries {
            let _ = self.vm.register_native_kernel(entry.clone());
        }
    }

    /// Registers a clean-room [`rook_rt::ForeignCallable`] entrypoint invokable via `.RookCall` or `.Call`.
    ///
    /// # Arguments
    /// * `callable` - Foreign C-ABI callable descriptor.
    pub fn register_foreign_callable(&mut self, callable: rook_rt::ForeignCallable) {
        self.vm.register_foreign_callable(callable);
    }

    /// Injects a custom hexagonal [`rook_rt::DynLibPort`] (e.g., [`rook_rt::InMemoryDynLibAdapter`]).
    ///
    /// # Arguments
    /// * `port` - Boxed [`rook_rt::DynLibPort`] implementation.
    pub fn set_dynlib_port(&mut self, port: Box<dyn rook_rt::DynLibPort>) {
        self.vm.set_dynlib_port(port);
    }

    /// Deserializes a pre-lowered `ROOKAOT\x01` / `ROOKAOT\x02` binary bundle and executes its
    /// statements in `.GlobalEnv` with zero runtime lexing, parsing, or IR re-lowering.
    ///
    /// # Arguments
    /// * `bundle_bytes` - Serialized [`AotBundle`] payload.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::AotBundleCorrupt`] or uncaught runtime [`rook_error::RookError`]s.
    pub fn eval_prelowered_bundle(&mut self, bundle_bytes: &[u8]) -> RookResult<EvalOutput> {
        ensure_eval_ports_installed();
        let bundle = AotBundle::decode(bundle_bytes)?;
        self.eval_statements(&bundle.statements)
    }

    /// Evaluates a slice of pre-lowered homoiconic [`RVal`] statements in `.GlobalEnv`.
    ///
    /// # Arguments
    /// * `stmts` - Ordered top-level [`RVal`] expressions.
    ///
    /// # Returns
    /// Final top-level [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates uncaught runtime [`rook_error::RookError`]s.
    fn eval_statements(&mut self, stmts: &[RVal]) -> RookResult<EvalOutput> {
        let mut last = EvalOutput::invis(RVal::Null);
        for stmt in stmts {
            self.vm.debugger.error_snapshot_captured = false;
            let _ = core::mem::replace(&mut last.value, RVal::Null);
            match self.vm.eval_expr(stmt, Vm::GLOBAL_ENV) {
                Ok(out) => {
                    if out.visible {
                        let _ = Self::unwrap_top_flow(
                            self.vm.eval_print(out.value.clone(), Vm::GLOBAL_ENV),
                        )?;
                    }
                    last = out;
                }
                Err(EvalFlow::AbortToTopLevel) => {
                    return Ok(EvalOutput::invis(RVal::Null));
                }
                Err(other) => {
                    let _ = Self::unwrap_top_flow(Err(other))?;
                }
            }
        }
        Ok(last)
    }

    /// Evaluates a single top-level lowered statement in `.GlobalEnv`, checking any installed
    /// [`step_checkpoint::NonBlockingStepProbe`] prior to evaluation and auto-`print()`ing visible results.
    ///
    /// # Arguments
    /// * `stmt` - Lowered top-level [`RVal`] statement.
    /// * `top_srcref` - Optional `"srcref"` attached to `stmt`.
    ///
    /// # Returns
    /// `Ok(Some(out))` when `stmt` finished executing, or `Ok(None)` when an active
    /// [`step_checkpoint::NonBlockingStepProbe`] yielded via [`EvalFlow::AbortToTopLevel`].
    ///
    /// # Errors
    /// Propagates uncaught runtime [`rook_error::RookError`]s.
    pub fn eval_single_top_statement(
        &mut self,
        stmt: &RVal,
        top_srcref: Option<&RVal>,
    ) -> RookResult<Option<EvalOutput>> {
        self.vm.debugger.error_snapshot_captured = false;
        if !step_checkpoint::is_nonempty_brace_block(stmt)
            && self
                .vm
                .on_step_probe_boundary(top_srcref, Vm::GLOBAL_ENV)
                .is_err()
        {
            return Ok(None);
        }
        match self.vm.eval_expr(stmt, Vm::GLOBAL_ENV) {
            Ok(out) => {
                if out.visible {
                    let _ = Self::unwrap_top_flow(
                        self.vm.eval_print(out.value.clone(), Vm::GLOBAL_ENV),
                    )?;
                }
                Ok(Some(out))
            }
            Err(EvalFlow::AbortToTopLevel) if self.vm.debugger.step_probe_yielded() => Ok(None),
            Err(other) => Self::unwrap_top_flow(Err(other)).map(Some),
        }
    }

    /// Drains and returns all standard output accumulated since the previous call.
    ///
    /// # Returns
    /// Captured UTF-8 stdout string.
    pub fn take_stdout(&mut self) -> String {
        core::mem::take(&mut self.vm.stdout)
    }

    /// Releases reusable VM scratch stacks, free-lists, and excess `stdout` buffer capacity.
    pub fn trim_scratch_pools(&mut self) {
        self.vm.fast_stack_pool.clear();
        self.vm.fast_stack_pool.shrink_to_fit();
        self.vm.free_env_ids.shrink_to_fit();
        self.vm.free_promise_ids.shrink_to_fit();
        self.vm.gc_pinned_rvals.shrink_to_fit();
        self.vm.stdout.shrink_to_fit();
    }

    /// Estimates the live heap byte footprint of environments, promises, fast stacks, and `stdout`.
    ///
    /// # Returns
    /// Approximate live byte count (`>= 1`).
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> u64 {
        let env_bytes = self
            .vm
            .envs
            .iter()
            .map(|e| e.bindings.len().saturating_mul(64).saturating_add(48))
            .fold(0_usize, usize::saturating_add);
        let prom_bytes = self.vm.promises.capacity().saturating_mul(64);
        let stack_bytes = self.vm.fast_stack_pool.capacity().saturating_mul(256);
        let out_bytes = self.vm.stdout.capacity();
        let total = env_bytes
            .saturating_add(prom_bytes)
            .saturating_add(stack_bytes)
            .saturating_add(out_bytes);
        u64::try_from(total).unwrap_or(u64::MAX)
    }

    /// Drains the latest binary `RKCV\x01` `Canvas2D` scene command stream produced by `wasmCanvasDevice()`.
    ///
    /// # Returns
    /// Raw `RKCV\x01` frame bytes (`empty` when no canvas device frames are pending).
    pub fn take_wasm_canvas_stream(&mut self) -> Vec<u8> {
        self.vm.take_wasm_canvas_stream()
    }

    /// Converts a top-level [`EvalFlow`] into a [`rook_error::RookError`].
    ///
    /// # Arguments
    /// * `res` - Top-level evaluation flow result.
    ///
    /// # Returns
    /// [`EvalOutput`] on normal completion.
    ///
    /// # Errors
    /// Converts top-level `break`/`next`/`return`/uncaught condition into [`rook_error::RookError`].
    fn unwrap_top_flow(res: Result<EvalOutput, EvalFlow>) -> RookResult<EvalOutput> {
        match res {
            Ok(out) => Ok(out),
            Err(EvalFlow::AbortToTopLevel) => Ok(EvalOutput::invis(RVal::Null)),
            Err(EvalFlow::Error(err)) => Err(err),
            Err(EvalFlow::Break | EvalFlow::Next) => {
                Err(rt_err("no loop for break/next, jumping to top level"))
            }
            Err(
                EvalFlow::Return(_)
                | EvalFlow::TailCall(_)
                | EvalFlow::ExitingCatch { .. }
                | EvalFlow::RestartJump { .. },
            ) => Err(rt_err("no function to return from, jumping to top level")),
        }
    }
}

impl Drop for RSession {
    /// Runs any remaining `onexit = TRUE` R finalizers and `ExternalPtr` C finalizers deterministically.
    fn drop(&mut self) {
        self.vm.run_onexit_finalizers();
    }
}
