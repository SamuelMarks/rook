// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 `PRNG`/distributions, numerics/optim, `lm`/`glm`, `htest`/`kmeans`, and linear algebra builtins.

/// Complex/pivoted `LAPACK` and sparse `dgCMatrix` / `lgCMatrix` builtins.
///
pub mod linalg_sparse_builtins;
/// Deterministic `PRNG`, special math, and `d/p/q/r` probability distribution builtins.
///
pub mod stats_builtins;
/// Classical `"htest"` hypothesis test suite and `kmeans` clustering builtins.
///
pub mod stats_htest;
/// Wilkinson-Rogers formula engine, `model.matrix` contrasts, `lm`, `IRLS` `glm`, and diagnostics.
///
pub mod stats_models;
/// Descriptive statistics, `fft`, quadrature, root-finding, splines, and `optim` builtins.
///
pub mod stats_numerics;

use rook_error::RookResult;
use rook_eval_core::ports::{EvalStatsPort, OwnedTaggedArgs};
use rook_eval_core::value::{FlowResult, RVal, S4Box, rt_err};
use rook_eval_core::vm::Vm;

/// Hexagonal [`EvalStatsPort`] adapter wiring `rook-eval-stats` into [`Vm`].
#[derive(Debug, Clone, Copy, Default)]
pub struct StatsDomainAdapter;

/// Static singleton [`StatsDomainAdapter`] instance for [`rook_eval_core::ports::VmDomainPorts`].
pub static STATS_DOMAIN_ADAPTER: StatsDomainAdapter = StatsDomainAdapter;

impl EvalStatsPort for StatsDomainAdapter {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-stats`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin name.
    ///
    /// # Returns
    /// `true` when handled by `rook-eval-stats`.
    fn is_stats_builtin(&self, name: &str) -> bool {
        stats_builtins::is_stats_prob_builtin(name)
            || stats_numerics::is_stats_numeric_builtin(name)
            || stats_models::is_stats_model_builtin(name)
            || stats_htest::is_stats_htest_builtin(name)
            || linalg_sparse_builtins::is_linalg_sparse_builtin(name)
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
        if stats_builtins::is_stats_prob_builtin(name) {
            stats_builtins::eval_stats_prob_builtin(vm, name, &args, env_id)
        } else if stats_numerics::is_stats_numeric_builtin(name) {
            stats_numerics::eval_stats_numeric_builtin(vm, name, args, env_id)
        } else if stats_models::is_stats_model_builtin(name) {
            stats_models::eval_stats_model_builtin(vm, name, args, env_id)
        } else if stats_htest::is_stats_htest_builtin(name) {
            stats_htest::eval_stats_htest_builtin(vm, name, args, env_id)
        } else if linalg_sparse_builtins::is_linalg_sparse_builtin(name) {
            linalg_sparse_builtins::eval_linalg_sparse_builtin(vm, name, &args, env_id)
        } else {
            Err(rt_err(format!("stats builtin '{name}' unavailable")).into())
        }
    }

    /// Returns `true` if `val` has `complex` atomic storage.
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// `true` iff `val` stores complex numbers.
    fn is_complex_rval(&self, val: &RVal) -> bool {
        linalg_sparse_builtins::is_complex_rval(val)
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
        linalg_sparse_builtins::eval_complex_matmul_r(lhs, rhs, warns)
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
        linalg_sparse_builtins::eval_complex_crossprod_r(x, y_opt, is_tcross, warns)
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
        linalg_sparse_builtins::eval_complex_solve_r(a, b_opt, warns)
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
        linalg_sparse_builtins::eval_complex_det_r(x, warns)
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
        linalg_sparse_builtins::eval_sparse_matmul_r(lhs, rhs, warns)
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
        linalg_sparse_builtins::eval_sparse_crossprod_r(x, y_opt, is_tcross, warns)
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
        linalg_sparse_builtins::eval_sparse_solve_r(a, b_opt, warns)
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
        linalg_sparse_builtins::sparse_transpose(val)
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
        linalg_sparse_builtins::sparse_diag_extract(val)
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
        linalg_sparse_builtins::sparse_row_col_stat(val, by_row, is_mean, na_rm)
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
        linalg_sparse_builtins::sparse_as_matrix(val)
    }

    /// Formats a sparse S4 matrix for `print()` / `show()`.
    ///
    /// # Arguments
    /// * `s4` - Sparse matrix [`S4Box`].
    ///
    /// # Returns
    /// Formatted display string.
    fn format_sparse_s4(&self, s4: &S4Box) -> String {
        linalg_sparse_builtins::format_sparse_s4(s4)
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
        linalg_sparse_builtins::eval_sparse_subset(base, subscripts, drop, warns)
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
        linalg_sparse_builtins::apply_sparse_subassign(target, subscripts, rhs, cow_copies, warns)
    }
}
