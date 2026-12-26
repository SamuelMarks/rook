// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 connections, tabular/binary I/O, VFS/`Sys.*`/`RDS` v3, and `parallel::` cluster builtins.

/// Connection constructors, stream lifecycle operations, and `sink` / `capture.output` diversions.
///
pub mod conn_builtins;
/// Text streams, `CSV`/`TSV` tabular parsers/writers, IEEE-754 binary codecs, and `source`/`parse`.
///
pub mod io_builtins;
/// Multi-core `parallel::` worker clusters, `RDS`-isolated thread pools, and `L'Ecuyer-CMRG` streams.
///
pub mod parallel;
/// Virtual filesystem (`file.*`, `dir.*`), OS process/env (`Sys.*`, `system*`), and `RDS`/`RData` v3.
///
pub mod sys_rds_builtins;

pub use parallel::{FixedParallelHostAdapter, OsParallelHostAdapter, ParallelHostPort};

use rook_eval_core::ports::{EvalIoPort, TaggedArgs};
use rook_eval_core::value::{FlowResult, rt_err};
use rook_eval_core::vm::Vm;

/// Stateless hexagonal [`EvalIoPort`] adapter routing I/O, VFS, `RDS`, and `parallel::` builtins.
#[derive(Debug, Clone, Copy, Default)]
pub struct IoDomainAdapter;

impl EvalIoPort for IoDomainAdapter {
    /// Returns `true` when `name` is owned by `conn_builtins`, `io_builtins`, `sys_rds_builtins`, or `parallel`.
    ///
    /// # Arguments
    /// * `name` - Candidate builtin function name.
    ///
    /// # Returns
    /// `true` if `rook-eval-io` handles `name`.
    fn is_io_builtin(&self, name: &str) -> bool {
        conn_builtins::is_conn_builtin(name)
            || io_builtins::is_io_stream_builtin(name)
            || sys_rds_builtins::is_sys_or_rds_builtin(name)
            || parallel::is_parallel_builtin(name)
    }

    /// Dispatches an evaluated builtin call to the owning `rook-eval-io` subdomain.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
    /// * `env_id` - Active caller lexical environment ID.
    ///
    /// # Returns
    /// Evaluated [`FlowResult`].
    ///
    /// # Errors
    /// Propagates connection, CSV, VFS, `RDS`, or `ParallelWorkerFault` runtime errors.
    fn eval_io_builtin(
        &self,
        vm: &mut Vm,
        name: &str,
        args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        if conn_builtins::is_conn_builtin(name) {
            conn_builtins::eval_conn_builtin(vm, name, args, env_id)
        } else if io_builtins::is_io_stream_builtin(name) {
            io_builtins::eval_io_stream_builtin(vm, name, args, env_id)
        } else if sys_rds_builtins::is_sys_or_rds_builtin(name) {
            sys_rds_builtins::eval_sys_or_rds_builtin(vm, name, args, env_id)
        } else if parallel::is_parallel_builtin(name) {
            parallel::eval_parallel_builtin(vm, name, args, env_id)
        } else {
            Err(rt_err(format!("unknown rook-eval-io builtin '{name}'")).into())
        }
    }

    /// Evaluates NSE `capture.output(..., file = NULL, append = FALSE, type = "output", split = FALSE)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Captured character lines (or invisible `NULL` when `file` is non-`NULL`).
    ///
    /// # Errors
    /// Propagates sink opening or body evaluation errors after restoring sink state.
    fn eval_capture_output_special(
        &self,
        vm: &mut Vm,
        raw_args: &TaggedArgs,
        env_id: u32,
    ) -> FlowResult {
        conn_builtins::eval_capture_output_special(vm, raw_args, env_id)
    }

    /// Evaluates NSE `save(..., list = character(), file = ...)`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// Invisible `NULL` [`FlowResult`].
    ///
    /// # Errors
    /// Propagates unbound symbol, missing `'file'`, or `RData` serialization errors.
    fn eval_save_special(&self, vm: &mut Vm, raw_args: &TaggedArgs, env_id: u32) -> FlowResult {
        sys_rds_builtins::eval_save_special(vm, raw_args, env_id)
    }
}
