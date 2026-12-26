// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal `EvalStatsPort`, `EvalPkgPort`, and `EvalGraphicsPort` trait definitions (`rook-eval-core::ports`).

use super::{OwnedTaggedArgs, TaggedArgs};
use crate::value::{EvalOutput, FlowResult, LangCall, RVal, S4Box, rt_err};
use crate::vm::Vm;
use rook_error::RookResult;

/// Direct S4 method dispatch request passed to [`EvalPkgPort::try_dispatch_s4_direct`].
pub struct S4DirectDispatchReq<'a> {
    /// S4 generic function name.
    pub generic_name: &'a str,
    /// Evaluated positional dispatch receiver values.
    pub dispatch_args: &'a [RVal],
    /// Complete `(optional_tag, RVal)` argument list forwarded into the selected S4 method.
    pub forwarded_args: OwnedTaggedArgs,
    /// Optional default/primitive fallback callable stored for `callNextMethod()`.
    pub fallback_fn: Option<RVal>,
    /// Caller lexical environment id.
    pub env_id: u32,
}

/// Hexagonal port implemented by `rook-eval-stats` (`stats_*` and `linalg_sparse_builtins`).
pub trait EvalStatsPort: Send + Sync {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-stats`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-stats`.
    fn is_stats_builtin(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Evaluates a `rook-eval-stats` builtin.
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
    /// Propagates domain, numerical, or singularity errors.
    fn eval_stats_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: OwnedTaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, args, env_id);
        Err(rt_err(format!("stats builtin '{name}' unavailable")).into())
    }

    /// Returns `true` if `val` has `complex` atomic storage.
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// `true` iff `val` stores complex numbers.
    fn is_complex_rval(&self, val: &RVal) -> bool {
        let _ = val;
        false
    }

    /// Evaluates complex `%*%`.
    ///
    /// # Arguments
    /// * `lhs` - Left matrix/vector operand.
    /// * `rhs` - Right matrix/vector operand.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Complex matrix product [`RVal`].
    ///
    /// # Errors
    /// Propagates non-conformable dimension errors.
    fn eval_complex_matmul_r(
        &self,
        lhs: &RVal,
        rhs: &RVal,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (lhs, rhs, warns);
        Err(rt_err("complex matmul unavailable"))
    }

    /// Evaluates complex `crossprod` / `tcrossprod`.
    ///
    /// # Arguments
    /// * `x` - Left matrix/vector operand.
    /// * `y_opt` - Optional right matrix/vector operand.
    /// * `is_tcross` - `true` for `tcrossprod`, `false` for `crossprod`.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Complex cross-product [`RVal`].
    ///
    /// # Errors
    /// Propagates non-conformable dimension errors.
    fn eval_complex_crossprod_r(
        &self,
        x: &RVal,
        y_opt: Option<&RVal>,
        is_tcross: bool,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (x, y_opt, is_tcross, warns);
        Err(rt_err("complex crossprod unavailable"))
    }

    /// Evaluates complex `solve(a, b)`.
    ///
    /// # Arguments
    /// * `a` - Square coefficient matrix.
    /// * `b_opt` - Optional RHS vector/matrix (`None` computes matrix inverse).
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Complex solution [`RVal`].
    ///
    /// # Errors
    /// Propagates singular-matrix or dimension errors.
    fn eval_complex_solve_r(
        &self,
        a: &RVal,
        b_opt: Option<&RVal>,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (a, b_opt, warns);
        Err(rt_err("complex solve unavailable"))
    }

    /// Evaluates complex `det(x)`.
    ///
    /// # Arguments
    /// * `x` - Square complex matrix.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Complex determinant [`RVal`].
    ///
    /// # Errors
    /// Propagates non-square matrix errors.
    fn eval_complex_det_r(&self, x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<RVal> {
        let _ = (x, warns);
        Err(rt_err("complex det unavailable"))
    }

    /// Evaluates sparse `%*%`.
    ///
    /// # Arguments
    /// * `lhs` - Left sparse or dense matrix/vector.
    /// * `rhs` - Right sparse or dense matrix/vector.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Sparse or dense product [`RVal`].
    ///
    /// # Errors
    /// Propagates non-conformable dimension errors.
    fn eval_sparse_matmul_r(
        &self,
        lhs: &RVal,
        rhs: &RVal,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (lhs, rhs, warns);
        Err(rt_err("sparse matmul unavailable"))
    }

    /// Evaluates sparse `crossprod` / `tcrossprod`.
    ///
    /// # Arguments
    /// * `x` - Left sparse or dense matrix.
    /// * `y_opt` - Optional right sparse or dense matrix.
    /// * `is_tcross` - `true` for `tcrossprod`, `false` for `crossprod`.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Sparse or dense cross-product [`RVal`].
    ///
    /// # Errors
    /// Propagates non-conformable dimension errors.
    fn eval_sparse_crossprod_r(
        &self,
        x: &RVal,
        y_opt: Option<&RVal>,
        is_tcross: bool,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (x, y_opt, is_tcross, warns);
        Err(rt_err("sparse crossprod unavailable"))
    }

    /// Evaluates sparse `solve(a, b)`.
    ///
    /// # Arguments
    /// * `a` - Sparse square coefficient matrix.
    /// * `b_opt` - Optional RHS vector/matrix (`None` computes inverse).
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Solution [`RVal`].
    ///
    /// # Errors
    /// Propagates singular-matrix or dimension errors.
    fn eval_sparse_solve_r(
        &self,
        a: &RVal,
        b_opt: Option<&RVal>,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (a, b_opt, warns);
        Err(rt_err("sparse solve unavailable"))
    }

    /// Evaluates `t(x)` on a sparse S4 matrix.
    ///
    /// # Arguments
    /// * `val` - Sparse S4 [`RVal`].
    ///
    /// # Returns
    /// Transposed sparse S4 [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid CSC slot errors.
    fn sparse_transpose(&self, val: &RVal) -> RookResult<RVal> {
        let _ = val;
        Err(rt_err("sparse transpose unavailable"))
    }

    /// Evaluates `diag(x)` on a sparse S4 matrix.
    ///
    /// # Arguments
    /// * `val` - Sparse S4 [`RVal`].
    ///
    /// # Returns
    /// Extracted diagonal vector [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid CSC slot errors.
    fn sparse_diag_extract(&self, val: &RVal) -> RookResult<RVal> {
        let _ = val;
        Err(rt_err("sparse diag unavailable"))
    }

    /// Evaluates `rowSums`/`colSums`/`rowMeans`/`colMeans` on a sparse S4 matrix.
    ///
    /// # Arguments
    /// * `val` - Sparse S4 [`RVal`].
    /// * `by_row` - `true` for row reduction, `false` for column reduction.
    /// * `is_mean` - `true` for mean, `false` for sum.
    /// * `na_rm` - Whether `NA` entries are omitted.
    ///
    /// # Returns
    /// Reduction vector [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid CSC slot errors.
    fn sparse_row_col_stat(
        &self,
        val: &RVal,
        by_row: bool,
        is_mean: bool,
        na_rm: bool,
    ) -> RookResult<RVal> {
        let _ = (val, by_row, is_mean, na_rm);
        Err(rt_err("sparse row/col stat unavailable"))
    }

    /// Converts a sparse S4 matrix into a dense 2-D matrix (`as.matrix(x)`).
    ///
    /// # Arguments
    /// * `val` - Sparse S4 [`RVal`].
    ///
    /// # Returns
    /// Dense matrix [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid CSC slot errors.
    fn sparse_as_matrix(&self, val: &RVal) -> RookResult<RVal> {
        let _ = val;
        Err(rt_err("sparse as.matrix unavailable"))
    }

    /// Formats a sparse S4 matrix for `print()` / `show()`.
    ///
    /// # Arguments
    /// * `s4` - Sparse matrix [`S4Box`].
    ///
    /// # Returns
    /// Formatted display string.
    fn format_sparse_s4(&self, s4: &S4Box) -> String {
        format!("<S4 object of class \"{}\">", s4.class_name)
    }

    /// Evaluates `[` subsetting on a sparse S4 matrix.
    ///
    /// # Arguments
    /// * `base` - Sparse S4 [`RVal`].
    /// * `subscripts` - Evaluated subscript slice.
    /// * `drop` - Whether length-1 dimensions collapse to a vector.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Sliced sparse matrix or vector [`RVal`].
    ///
    /// # Errors
    /// Propagates out-of-bounds subscript errors.
    fn eval_sparse_subset(
        &self,
        base: &RVal,
        subscripts: &[RVal],
        drop: bool,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<RVal> {
        let _ = (base, subscripts, drop, warns);
        Err(rt_err("sparse subset unavailable"))
    }

    /// Evaluates `[<-` subassignment on a sparse S4 matrix.
    ///
    /// # Arguments
    /// * `target` - Mutable sparse S4 [`RVal`].
    /// * `subscripts` - Evaluated subscript slice.
    /// * `rhs` - Replacement values.
    /// * `cow_copies` - Session COW copy counter.
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates out-of-bounds subscript or replacement errors.
    fn apply_sparse_subassign(
        &self,
        target: &mut RVal,
        subscripts: &[RVal],
        rhs: &RVal,
        cow_copies: &mut u64,
        warns: &mut Vec<&'static str>,
    ) -> RookResult<()> {
        let _ = (target, subscripts, rhs, cow_copies, warns);
        Err(rt_err("sparse subassign unavailable"))
    }
}

/// Hexagonal port implemented by `rook-eval-pkg` (`s4_mop`, `namespace`, `ffi_eval`, `dynlib`, `help_rd`).
pub trait EvalPkgPort: Send + Sync {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-pkg`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-pkg`.
    fn is_pkg_builtin(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Evaluates a `rook-eval-pkg` builtin.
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
        let _ = (vm, args, env_id);
        Err(rt_err(format!("pkg builtin '{name}' unavailable")).into())
    }

    /// Initializes `.BaseNamespaceEnv` and attaches the default R 4.6 standard search path.
    ///
    /// # Arguments
    /// * `vm` - Target [`Vm`].
    fn init_default_namespaces(&self, vm: &mut Vm) {
        let _ = vm;
    }

    /// Hydrates lazy bindings for an attached standard package environment when first inspected.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `env_id` - Candidate environment id.
    fn ensure_attached_std_hydrated(&self, vm: &mut Vm, env_id: u32) {
        let _ = (vm, env_id);
    }

    /// Resolves an environment, search-path position integer, or `"package:..."` name to an `env_id`.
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
        let _ = (vm, spec);
        Ok(Vm::GLOBAL_ENV)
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
    /// Returns `E1404` or locked-environment/binding errors.
    fn check_env_mutable(&self, vm: &Vm, env_id: u32, sym_hint: &str) -> RookResult<()> {
        let _ = (vm, env_id, sym_hint);
        Ok(())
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
        let _ = (vm, is_triple, args);
        Err(rt_err("namespace access unavailable").into())
    }

    /// Evaluates NSE `library(...)`, `require(...)`, `use(...)`, `data(...)`, `detach(...)`, or `stopifnot(...)`.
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
        let _ = (vm, raw_args, env_id);
        Err(rt_err(format!("package NSE '{op}' unavailable")).into())
    }

    /// Resolves the target environment for `<<-` or `exists(..., inherits = TRUE)` respecting `search()`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `start_env` - Starting parent environment id.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// Owning mutable environment id (falling back to `.GlobalEnv`).
    fn find_binding_env_for_super_or_inherits(&self, vm: &Vm, start_env: u32, name: &str) -> u32 {
        let _ = (vm, name);
        start_env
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
        let _ = (vm, lc, env_id);
        Err(rt_err("help unavailable").into())
    }

    /// Extracts a topic string from a symbol or string literal AST argument.
    ///
    /// # Arguments
    /// * `expr` - Optional topic expression.
    ///
    /// # Returns
    /// Extracted topic string (`""` if absent).
    fn extract_nse_topic_str(&self, expr: Option<&RVal>) -> String {
        let _ = expr;
        String::new()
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
        let _ = (vm, args, env_id);
        Err(rt_err("is.na<- unavailable").into())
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
        let _ = (vm, args, env_id);
        Err(rt_err("length<- unavailable").into())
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
        let _ = (vm, args, env_id);
        Err(rt_err("xtfrm unavailable").into())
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
    /// `Ok(Some(out))` if dispatched to an S4/S3 method, `Ok(None)` for default primitive execution.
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
        let _ = (vm, name, args, env_id);
        Ok(None)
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
        let _ = (vm, req);
        Ok(None)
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
        let _ = (vm, name, s3_group, args, env_id);
        Ok(None)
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
        let _ = (vm, op_s, arg, env_id);
        Ok(None)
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
        let _ = (vm, name, args, env_id);
        Ok(None)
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
        let _ = (vm, inst, field_name);
        Err(rt_err("ReferenceClass '$' unavailable").into())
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
        let _ = (vm, inst, field_name, rhs_val);
        Err(rt_err("ReferenceClass '$<-' unavailable").into())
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
        let _ = (vm, generic_name, recv);
        false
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
        let _ = (vm, cname, init_args, caller_env);
        Err(rt_err("ReferenceClass '$new' unavailable").into())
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
        let _ = (vm, obj, test_only, complete, env_id);
        Ok(RVal::scalar_bool(true))
    }
}

/// Hexagonal port implemented by `rook-eval-graphics` (`grDevices::`, `graphics::`, `grid::`).
pub trait EvalGraphicsPort: Send + Sync {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-graphics`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-graphics`.
    fn is_graphics_builtin(&self, name: &str) -> bool {
        let _ = name;
        false
    }

    /// Evaluates a `rook-eval-graphics` builtin.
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
    /// Propagates device, parameter, or layout errors.
    fn eval_graphics_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, args, env_id);
        Err(rt_err(format!("graphics builtin '{name}' unavailable")).into())
    }

    /// Evaluates NSE `curve(expr, from, to, ...)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// Invisible `list(x, y)` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates expression evaluation or plotting errors.
    fn eval_curve_nse_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        let _ = (vm, raw_args, env_id);
        Err(rt_err("curve unavailable").into())
    }

    /// Drains the latest binary `RKCV\x01` `Canvas2D` stream produced by `wasmCanvasDevice()`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    ///
    /// # Returns
    /// Encoded `RKCV\x01` binary scene bytes.
    fn take_wasm_canvas_stream(&self, vm: &mut Vm) -> Vec<u8> {
        let _ = vm;
        Vec::new()
    }
}
