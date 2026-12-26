// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tabular `data.frame`, relational, temporal, string, and regular-expression domain builtins (`rook-eval-data`).
//!
//! Implements [`DataDomainAdapter`] fulfilling [`rook_eval_core::ports::EvalDataPort`] across
//! `dataframe`, `relational`, `temporal`, `string_builtins`, and `regex_builtins`.

/// Strongly-typed Copy-On-Modify (`COW`) `data.frame` engine and compact `RowNamesStorage`.
///
pub mod dataframe;
/// Multi-engine R 4.6 regular-expression builtins (`grep*`, `*sub`, `*regexpr`, `*regexec`, `regmatches`, `strsplit`).
///
pub mod regex_builtins;
/// Relational joins (`merge`), factors, grouping, contingency tables, and `cut` / `findInterval`.
///
pub mod relational;
/// String manipulation, character encoding, `iconv`, locale, and `sprintf` builtins.
///
pub mod string_builtins;
/// Clean-room R 4.6 temporal types (`Date`, `POSIXct`, `POSIXlt`, `difftime`) and `ClockPort`.
///
pub mod temporal;

use rook_error::RookResult;
use rook_eval_core::ports::{EvalDataPort, OwnedTaggedArgs, TaggedArgs};
use rook_eval_core::value::{FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;

/// Stateless hexagonal adapter wiring `rook-eval-data` into [`EvalDataPort`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataDomainAdapter;

/// Static zero-allocation [`DataDomainAdapter`] singleton for [`rook_eval_core::ports::VmDomainPorts`].
pub static DATA_DOMAIN_ADAPTER: DataDomainAdapter = DataDomainAdapter;

impl EvalDataPort for DataDomainAdapter {
    /// Returns `true` if `name` is a builtin owned by `rook-eval-data`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin or S3 method name.
    ///
    /// # Returns
    /// `true` when handled by `dataframe`, `relational`, `temporal`, `string_builtins`, or `regex_builtins`.
    fn is_data_builtin(&self, name: &str) -> bool {
        dataframe::is_dataframe_builtin(name)
            || relational::is_relational_builtin(name)
            || temporal::is_temporal_builtin(name)
            || string_builtins::is_phase4_string_builtin(name)
            || regex_builtins::is_regex_builtin(name)
            || matches!(name, "with" | "within" | "subset" | "transform")
    }

    /// Evaluates a `rook-eval-data` builtin across all five data submodules.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - Builtin function or S3 method name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Builtin [`FlowResult`].
    ///
    /// # Errors
    /// Propagates domain evaluation errors or returns a runtime error if `name` is unknown.
    fn eval_data_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: OwnedTaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        if dataframe::is_dataframe_builtin(name) {
            return dataframe::eval_dataframe_builtin(vm, name, args, env_id);
        }
        if matches!(name, "with" | "within" | "subset" | "transform") {
            return dataframe::eval_dataframe_nse_special(vm, name, &args, env_id);
        }
        if relational::is_relational_builtin(name) {
            return relational::eval_relational_builtin(vm, name, args, env_id);
        }
        if temporal::is_temporal_builtin(name) {
            return temporal::eval_temporal_builtin(vm, name, &args, env_id);
        }
        if string_builtins::is_phase4_string_builtin(name) {
            return string_builtins::eval_phase4_string_builtin(vm, name, &args, env_id);
        }
        if regex_builtins::is_regex_builtin(name) {
            return regex_builtins::eval_regex_builtin(vm, name, args, env_id);
        }
        Err(rt_err(format!("could not find data builtin '{name}'")).into())
    }

    /// Evaluates NSE `with`, `within`, `subset`, or `transform`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `name` - NSE helper name.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// NSE evaluation [`FlowResult`].
    ///
    /// # Errors
    /// Propagates expression or subset evaluation errors.
    fn eval_dataframe_nse_special(
        &self,
        vm: &mut Vm,
        name: &str,
        raw_args: &TaggedArgs,
        caller_env: u32,
    ) -> FlowResult {
        dataframe::eval_dataframe_nse_special(vm, name, raw_args, caller_env)
    }

    /// Evaluates NSE `system.time(expr, gcFirst = TRUE)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// `"proc_time"` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates `gcFirst` or `expr` evaluation errors.
    fn eval_system_time_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        temporal::eval_system_time_special(vm, raw_args, env_id)
    }

    /// Populates a transient child environment masking `data_val` columns or list bindings.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `data_val` - `data.frame`, `list`, or environment mask source.
    /// * `parent_env` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Newly allocated child environment id (or `eid` if `data_val` is already an environment).
    fn populate_data_mask_env(&self, vm: &mut Vm, data_val: &RVal, parent_env: u32) -> u32 {
        dataframe::populate_data_mask_env(vm, data_val, parent_env)
    }

    /// Evaluates `cbind.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Column-bound `data.frame` [`RVal`].
    ///
    /// # Errors
    /// Propagates row-length recycling mismatch errors.
    fn cbind_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        dataframe::cbind_data_frame(vm, args)
    }

    /// Evaluates `rbind.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Row-bound `data.frame` [`RVal`].
    ///
    /// # Errors
    /// Propagates column name or coercion mismatch errors.
    fn rbind_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        dataframe::rbind_data_frame(vm, args)
    }

    /// Computes row-wise duplicate flags across a `data.frame`.
    ///
    /// # Arguments
    /// * `df` - Target `data.frame` [`RVal`].
    /// * `from_last` - Scan from last row to first when `true`.
    ///
    /// # Returns
    /// Per-row duplicate indicator booleans.
    fn duplicated_data_frame_flags(&self, df: &RVal, from_last: bool) -> Vec<bool> {
        dataframe::duplicated_data_frame_flags(df, from_last)
    }

    /// Evaluates `[.data.frame`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Sliced `data.frame` or extracted column [`RVal`].
    ///
    /// # Errors
    /// Propagates subscript bounds or unknown column errors.
    fn subset_single_data_frame(&self, vm: &Vm, args: &TaggedArgs) -> FlowResult<RVal> {
        dataframe::subset_single_data_frame(vm, args)
    }

    /// Performs zero-copy single-owner COW `$<-.data.frame` / `[[<-.data.frame` column replacement.
    ///
    /// # Arguments
    /// * `df` - Mutable `data.frame` [`RVal`].
    /// * `col_selector` - Column name or index [`RVal`].
    /// * `rhs` - Replacement column [`RVal`] (`NULL` deletes the column).
    /// * `cow_copies` - Session COW copy counter.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates row-length mismatch or invalid column index errors.
    fn assign_column_in_place(
        &self,
        df: &mut RVal,
        col_selector: &RVal,
        rhs: &RVal,
        cow_copies: &mut u64,
    ) -> RookResult<()> {
        dataframe::assign_column_in_place(df, col_selector, rhs, cow_copies)
    }

    /// Performs zero-copy single-owner COW `[<-.data.frame` subassignment in place.
    ///
    /// # Arguments
    /// * `df` - Mutable `data.frame` [`RVal`].
    /// * `subs` - Evaluated subscript slice.
    /// * `rhs` - Replacement [`RVal`].
    /// * `cow_copies` - Session COW copy counter.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates subscript bounds or replacement length mismatch errors.
    fn subassign_single_data_frame_in_place(
        &self,
        df: &mut RVal,
        subs: &[RVal],
        rhs: &RVal,
        cow_copies: &mut u64,
    ) -> RookResult<()> {
        dataframe::subassign_single_data_frame_in_place(df, subs, rhs, cow_copies)
    }

    /// Evaluates `as.POSIXct` (`want_lt = false`) or `as.POSIXlt` (`want_lt = true`).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `want_lt` - `true` for `POSIXlt`, `false` for `POSIXct`.
    ///
    /// # Returns
    /// Converted `POSIXct` or `POSIXlt` [`RVal`].
    ///
    /// # Errors
    /// Propagates date/time parsing or timezone errors.
    fn eval_as_posix(&self, vm: &Vm, args: &TaggedArgs, want_lt: bool) -> FlowResult<RVal> {
        temporal::eval_as_posix(vm, args, want_lt)
    }

    /// Formats a `"Date"` vector using ISO-8601 `%Y-%m-%d` for `as.character()`.
    ///
    /// # Arguments
    /// * `val` - Candidate `"Date"` [`RVal`].
    ///
    /// # Returns
    /// `Some(formatted_strings)` when `val` inherits `"Date"`, else `None`.
    fn format_date_vec_default(&self, val: &RVal) -> Option<Vec<Option<String>>> {
        temporal::format_date_vec_default(val)
    }

    /// Formats a `"POSIXct"` / `"POSIXlt"` vector using ISO-8601 for `as.character()`.
    ///
    /// # Arguments
    /// * `val` - Candidate `"POSIXt"` [`RVal`].
    ///
    /// # Returns
    /// `Some(formatted_strings)` when `val` inherits `"POSIXct"` or `"POSIXlt"`, else `None`.
    fn format_posixt_vec_default(&self, val: &RVal) -> Option<Vec<Option<String>>> {
        temporal::format_posixt_vec_default(val)
    }
}
