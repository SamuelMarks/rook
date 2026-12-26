// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! S4 MOP (`methods::`), namespaces, `.rookpkg` manifests, standard packages, `.Rd` help, and FFI.
//!
//! Implements [`rook_eval_core::ports::EvalPkgPort`] via [`PkgDomainAdapter`], providing R 4.6 S4
//! classes/generics/coercions/`ReferenceClasses`, lexical namespaces and `search()` environments,
//! `DESCRIPTION`/`NAMESPACE`/`.rookpkg` codecs, bundled standard packages, `.Rd` documentation
//! rendering, and zero-copy `.RookCall`/`.Call`/`.External`/`.C`/`.Fortran` FFI bridges.

/// Dynamic shared-library builtins (`dyn.load`, `dyn.unload`, `is.loaded`, `.C`, `.Fortran`).
///
pub mod dynlib_builtins;
/// Zero-copy `RookHandle` evaluator bridge for `.Call`, `.External`, `.RookCall`, and `ExternalPtr`.
///
pub mod ffi_eval;
/// Clean-room `.Rd` parser, terminal/HTML5 renderers, and `?` / `help()` / `example()` builtins.
///
pub mod help_rd;
/// `NamespaceArena`, dual lexical/attached `search()` graph, `library()`, and R 4.5 `use()`.
///
pub mod namespace;
/// Strongly-typed `DESCRIPTION` (DCF), `NAMESPACE`, and `ROOKPKG\x01` binary archive codecs.
///
pub mod pkg_manifest;
/// R 4.6 `methods::` S4 Meta-Object Protocol and `ReferenceClasses` (`setRefClass`) engine.
///
pub mod s4_mop;
/// Bundled clean-room R 4.6 standard packages and synthetic statistical datasets.
///
pub mod std_packages;

pub use pkg_manifest::{
    DepVersionOp, DynLibDirective, ImportDirective, ImportFromSymbol, NamespaceSpec,
    PackageDepSpec, PackageManifest, PackageVersion, ROOKPKG_MAGIC_V1, RookPkgArchive,
    S3MethodDirective, is_valid_r_package_name, os_family_for_target, parse_collate_tokens,
    parse_dcf_key_values,
};
pub use std_packages::{DatasetKind, StdPackageKind};

use rook_error::RookResult;
use rook_eval_core::ports::{EvalPkgPort, OwnedTaggedArgs, S4DirectDispatchReq, TaggedArgs};
use rook_eval_core::value::{EvalOutput, FlowResult, LangCall, RVal, rt_err};
use rook_eval_core::vm::Vm;

/// Stateless hexagonal domain adapter wiring `rook-eval-pkg` into [`rook_eval_core::vm::Vm`].
#[derive(Debug, Clone, Copy, Default)]
pub struct PkgDomainAdapter;

impl EvalPkgPort for PkgDomainAdapter {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-pkg`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `s4_mop`, `namespace`, `help_rd`, `ffi_eval`, or `dynlib_builtins`.
    fn is_pkg_builtin(&self, name: &str) -> bool {
        s4_mop::is_s4_mop_builtin_name(name)
            || namespace::is_namespace_builtin(name)
            || help_rd::is_help_rd_builtin(name)
            || ffi_eval::is_ffi_eval_builtin(name)
            || dynlib_builtins::is_dynlib_builtin(name)
    }

    /// Evaluates a `rook-eval-pkg` builtin across S4, namespace, help, FFI, and dynlib routers.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S4, namespace, FFI, dynlib, or help errors.
    fn eval_pkg_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: OwnedTaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        if s4_mop::is_s4_mop_builtin_name(name) {
            return s4_mop::eval_s4_mop_builtin(vm, name, args, env_id);
        }
        if namespace::is_namespace_builtin(name) {
            return namespace::eval_namespace_builtin(vm, name, &args, env_id);
        }
        if help_rd::is_help_rd_builtin(name) {
            return help_rd::eval_help_rd_builtin(vm, name, &args, env_id);
        }
        if ffi_eval::is_ffi_eval_builtin(name) {
            return ffi_eval::eval_ffi_eval_builtin(vm, name, args);
        }
        if dynlib_builtins::is_dynlib_builtin(name) {
            return dynlib_builtins::eval_dynlib_builtin(vm, name, &args);
        }
        Err(rt_err(format!("unknown pkg builtin '{name}'")).into())
    }

    /// Initializes `.BaseNamespaceEnv` and attaches the default R 4.6 standard search path.
    ///
    /// # Arguments
    /// * `vm` - Target [`Vm`].
    fn init_default_namespaces(&self, vm: &mut Vm) {
        namespace::init_default_namespaces(vm);
    }

    /// Hydrates lazy bindings for an attached standard package environment when first inspected.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `env_id` - Candidate environment id.
    fn ensure_attached_std_hydrated(&self, vm: &mut Vm, env_id: u32) {
        namespace::ensure_attached_std_hydrated(vm, env_id);
    }

    /// Resolves an environment, search-path position integer, or `"package:..."` name to `env_id`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `spec` - Environment or search position [`RVal`].
    ///
    /// # Returns
    /// Resolved environment arena id.
    ///
    /// # Errors
    /// Propagates invalid `pos` / `envir` argument errors.
    fn resolve_env_or_search_arg(&self, vm: &Vm, spec: &RVal) -> FlowResult<u32> {
        namespace::resolve_env_or_search_arg(vm, spec)
    }

    /// Verifies that `env_id` (and `sym_hint` within it) is not sealed or locked.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `env_id` - Target environment id.
    /// * `sym_hint` - Binding symbol being modified.
    ///
    /// # Returns
    /// `Ok(())` when mutable.
    ///
    /// # Errors
    /// Returns `E1404` sealed-namespace mutation errors.
    fn check_env_mutable(&self, vm: &Vm, env_id: u32, sym_hint: &str) -> RookResult<()> {
        namespace::check_env_mutable(vm, env_id, sym_hint)
    }

    /// Evaluates `pkg::sym` (`is_triple = false`) or `pkg:::sym` (`is_triple = true`).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `is_triple` - `true` for internal `:::`, `false` for exported `::`.
    /// * `args` - Raw `(optional_tag, RVal)` package and symbol operands.
    ///
    /// # Returns
    /// Resolved namespace binding [`FlowResult`].
    ///
    /// # Errors
    /// Propagates missing package or unexported symbol errors.
    fn eval_namespace_access(&self, vm: &mut Vm, is_triple: bool, args: &TaggedArgs) -> FlowResult {
        namespace::eval_namespace_access(vm, is_triple, args)
    }

    /// Evaluates NSE `library(...)`, `require(...)`, `use(...)`, `data(...)`, `detach(...)`, etc.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `op` - NSE package call name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Call [`FlowResult`].
    ///
    /// # Errors
    /// Propagates package load or assertion errors.
    fn eval_nse_package_call(
        &self,
        vm: &mut Vm,
        op: &str,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        namespace::eval_nse_package_call(vm, op, raw_args, env_id)
    }

    /// Resolves the target environment for `<<-` or `exists(..., inherits = TRUE)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `start_env` - Starting parent environment id.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// Owning mutable environment id (falling back to `.GlobalEnv`).
    fn find_binding_env_for_super_or_inherits(&self, vm: &Vm, start_env: u32, name: &str) -> u32 {
        namespace::find_binding_env_for_super_or_inherits(vm, start_env, name)
    }

    /// Evaluates `?topic` or `??topic` special operator forms.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `lc` - Lowered `?` or `??` [`LangCall`].
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Rendered help [`FlowResult`].
    ///
    /// # Errors
    /// Propagates help lookup errors.
    fn eval_question_help_special(&self, vm: &mut Vm, lc: &LangCall, env_id: u32) -> FlowResult {
        help_rd::eval_question_help_special(vm, lc, env_id)
    }

    /// Extracts a topic string from a symbol or string literal AST argument.
    ///
    /// # Arguments
    /// * `expr` - Optional topic expression.
    ///
    /// # Returns
    /// Extracted topic string (`""` if absent).
    fn extract_nse_topic_str(&self, expr: Option<&RVal>) -> String {
        help_rd::extract_nse_topic_str(expr)
    }

    /// Evaluates `is.na(x) <- value`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Updated object [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or subassignment errors.
    fn eval_is_na_assign(&self, vm: &mut Vm, args: OwnedTaggedArgs, env_id: u32) -> FlowResult {
        s4_mop::eval_is_na_assign(vm, args, env_id)
    }

    /// Evaluates `length(x) <- value`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Resized vector [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or negative-length errors.
    fn eval_length_assign(&self, vm: &mut Vm, args: OwnedTaggedArgs, env_id: u32) -> FlowResult {
        s4_mop::eval_length_assign(vm, args, env_id)
    }

    /// Evaluates `xtfrm` / `xtfrm.default`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Numeric rank-order proxy [`FlowResult`].
    ///
    /// # Errors
    /// Propagates S3/S4 or unorderable type errors.
    fn eval_xtfrm_default(&self, vm: &mut Vm, args: &TaggedArgs, env_id: u32) -> FlowResult {
        s4_mop::eval_xtfrm_default(vm, args, env_id)
    }

    /// Attempts S4 and S3 internal generic dispatch for primitive functions.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Primitive generic name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched to an S4/S3 method, `Ok(None)` for default execution.
    ///
    /// # Errors
    /// Propagates method execution errors.
    fn try_dispatch_internal_generic(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        s4_mop::try_dispatch_internal_generic(vm, name, args, env_id)
    }

    /// Attempts direct S4 method dispatch across evaluated receiver arguments.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `req` - [`S4DirectDispatchReq`] dispatch parameters.
    ///
    /// # Returns
    /// `Ok(Some(out))` if an S4 method matched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates S4 method execution errors.
    fn try_dispatch_s4_direct(
        &self,
        vm: &mut Vm,
        req: S4DirectDispatchReq<'_>,
    ) -> FlowResult<Option<EvalOutput>> {
        s4_mop::try_dispatch_s4_direct(vm, req)
    }

    /// Attempts S4 and S3 group generic dispatch (`Ops`, `Math`, `Summary`, `Complex`).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Specific operator or math function name.
    /// * `s3_group` - Enclosing S3 group name (`"Ops"`, `"Math"`, `"Summary"`, `"Complex"`).
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    fn try_oop_group_dispatch(
        &self,
        vm: &mut Vm,
        name: &str,
        s3_group: &'static str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        s4_mop::try_oop_group_dispatch(vm, name, s3_group, args, env_id)
    }

    /// Attempts S4 and S3 dispatch for unary `+`, `-`, or `!`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `op_s` - Unary operator spelling (`"+"`, `"-"`, `"!"`).
    /// * `arg` - Evaluated operand [`RVal`].
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    fn try_oop_unary_op(
        &self,
        vm: &mut Vm,
        op_s: &str,
        arg: &RVal,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        s4_mop::try_oop_unary_op(vm, op_s, arg, env_id)
    }

    /// Attempts S4 `cbind2`/`rbind2` and S3 `cbind.*`/`rbind.*` dispatch.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - `"cbind"` or `"rbind"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(Some(out))` if dispatched, `Ok(None)` otherwise.
    ///
    /// # Errors
    /// Propagates method execution errors.
    fn try_dispatch_cbind_rbind(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult<Option<EvalOutput>> {
        s4_mop::try_dispatch_cbind_rbind(vm, name, args, env_id)
    }

    /// Evaluates `inst$field_name` on a `ReferenceClass` S4 object.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `inst` - Receiver S4 object.
    /// * `field_name` - Field or method identifier.
    ///
    /// # Returns
    /// Field value or bound method closure [`FlowResult`].
    ///
    /// # Errors
    /// Propagates unknown field/method errors.
    fn eval_ref_class_dollar(&self, vm: &mut Vm, inst: &RVal, field_name: &str) -> FlowResult {
        s4_mop::eval_ref_class_dollar(vm, inst, field_name)
    }

    /// Evaluates `inst$field_name <- rhs_val` on a `ReferenceClass` S4 object.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `inst` - Receiver S4 object.
    /// * `field_name` - Target field name.
    /// * `rhs_val` - Replacement [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates locked-field or type-mismatch errors.
    fn assign_ref_class_field(
        &self,
        vm: &mut Vm,
        inst: &RVal,
        field_name: &str,
        rhs_val: RVal,
    ) -> FlowResult<()> {
        s4_mop::assign_ref_class_field(vm, inst, field_name, rhs_val)
    }

    /// Returns `true` if an S4 method exists for `generic_name` matching `recv`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `generic_name` - S4 generic name.
    /// * `recv` - Primary receiver [`RVal`].
    ///
    /// # Returns
    /// `true` when an applicable S4 method is registered.
    fn has_s4_method_for_receiver(&self, vm: &Vm, generic_name: &str, recv: &RVal) -> bool {
        s4_mop::has_s4_method_for_receiver(vm, generic_name, recv)
    }

    /// Instantiates a registered `ReferenceClass` (`$new(...)`).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `cname` - Registered `ReferenceClass` name.
    /// * `init_args` - Evaluated initializer arguments.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// Instantiated S4 reference object [`RVal`].
    ///
    /// # Errors
    /// Propagates unregistered class or field validation errors.
    fn instantiate_ref_class(
        &self,
        vm: &mut Vm,
        cname: &str,
        init_args: OwnedTaggedArgs,
        caller_env: u32,
    ) -> FlowResult<RVal> {
        s4_mop::instantiate_ref_class(vm, cname, init_args, caller_env)
    }

    /// Runs `validObject(obj, test = test_only, complete = complete)` against S4 validity hooks.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `obj` - Candidate S4 object.
    /// * `test_only` - Return diagnostic string instead of raising error when `true`.
    /// * `complete` - Check inherited superclasses and slots recursively when `true`.
    /// * `env_id` - Evaluation environment id.
    ///
    /// # Returns
    /// `TRUE` (or diagnostic string when `test_only`) [`RVal`].
    ///
    /// # Errors
    /// Propagates S4 validity failure errors when `!test_only`.
    fn run_valid_object(
        &self,
        vm: &mut Vm,
        obj: &RVal,
        test_only: bool,
        complete: bool,
        env_id: u32,
    ) -> FlowResult<RVal> {
        s4_mop::run_valid_object(vm, obj, test_only, complete, env_id)
    }
}
