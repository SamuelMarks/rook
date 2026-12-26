// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extended R 4.x builtins and hexagonal domain router (`rook-eval-core::builtins_ext`).
//!
//! Dispatches sequence, sort/match, NSE metaprogramming, environment/display, and dense 2-D/N-D
//! array builtins in `rook-eval-core` while delegating domain builtins through [`crate::ports::VmDomainPorts`].

/// Environment, higher-order (`Map`/`Reduce`/`Filter`), display (`print`/`cat`/`dput`), and core string builtins.
///
pub mod env_introspect;
/// `Recall`, `Tailcall`, `call`/`eval`/`do.call`/`match.call`/`sys.*`, `...*`, and condition/restart builtins.
///
pub mod nse_metaprog;
/// Multi-key `OrderColumn` comparator, radix/UCA single-key ordering, and `identical`/`all.equal`.
///
pub mod order_multi;
/// `seq*`, `rep*`, `rev`, `head`, `tail`, `unlist`, `unique`, `duplicated`, and `anyDuplicated` builtins.
///
pub mod sequences_dup;
/// `sort*`, `order`, `match`, `%in%`, `tabulate`, `which*`, and `ifelse` builtins.
///
pub mod sort_match;

pub use order_multi::OrderColumn;

use crate::arrays::{
    eval_aperm, eval_array, eval_cbind_rbind, eval_crossprod_r, eval_det_r, eval_diag, eval_drop,
    eval_matrix_owned, eval_row_col_stat, eval_solve_r, eval_transpose, eval_tri_mask,
};
use crate::coerce::{combine_c, to_int_vec, to_list_elems};
use crate::core_types::is_data_frame;
use crate::subset::{apply_subassign_single, eval_subset_single};
use crate::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use crate::vm::Vm;
use rook_core::{BytePos, FileId, RInteger, RLanguageVersion, RLogical, Span};
use rook_error::{RookError, RookResult};

/// Extracts a required argument by tag or 0-based unnamed position.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` slice.
/// * `tag` - Formal parameter name.
/// * `pos` - 0-based positional index among unnamed arguments.
///
/// # Returns
/// Reference to the matched [`RVal`].
///
/// # Errors
/// Returns [`RookError::Runtime`] when missing.
fn req_arg<'a>(args: &'a [(Option<String>, RVal)], tag: &str, pos: usize) -> RookResult<&'a RVal> {
    Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .ok_or_else(|| rt_err(format!("argument \"{tag}\" is missing, with no default")))
}

/// Returns `true` when `name` is an extended complex/pivoted `LAPACK` or sparse `Matrix` builtin
/// delegated to [`crate::ports::EvalStatsPort::eval_stats_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` belongs to `linalg_sparse_builtins`.
#[must_use]
fn is_stats_linalg_sparse_builtin(name: &str) -> bool {
    matches!(
        name,
        "backsolve"
            | "forwardsolve"
            | "chol"
            | "chol2inv"
            | "qr"
            | "is.qr"
            | "qr.Q"
            | "qr.R"
            | "qr.X"
            | "qr.qy"
            | "qr.qty"
            | "qr.coef"
            | "qr.fitted"
            | "qr.resid"
            | "qr.solve"
            | "eigen"
            | "svd"
            | "norm"
            | "rcond"
            | "kappa"
            | "kappa.default"
            | "expm"
            | "Schur"
            | "determinant"
            | "sparseMatrix"
            | "Matrix"
            | "Diagonal"
            | "nnzero"
            | ".rook_validate_sparse_csc"
    )
}

impl Vm {
    /// Checks that `self.lang_version` is at least R 4.4 for `feature`.
    ///
    /// # Arguments
    /// * `feature` - Human-readable feature label for `FeatureRequiresNewerRVersion`.
    ///
    /// # Returns
    /// `Ok(())` when `self.lang_version >= R 4.4`.
    ///
    /// # Errors
    /// Returns [`RookError::FeatureRequiresNewerRVersion`] when `self.lang_version < R 4.4`.
    fn require_r44_feature(&self, feature: &'static str) -> FlowResult<()> {
        if self.lang_version.supports(RLanguageVersion::R4_4) {
            return Ok(());
        }
        Err(EvalFlow::Error(RookError::FeatureRequiresNewerRVersion {
            feature,
            required: RLanguageVersion::R4_4,
            selected: self.lang_version,
            span: Span::point(FileId::MIN, BytePos::ZERO),
        }))
    }

    /// Dispatches extended base builtins not handled directly in [`crate::builtins`].
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime or control-flow errors.
    pub fn call_builtin_ext(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "seq" | "seq.int" | "seq_len" | "seq_along" | "rep" | "rep.int" | "rep_len" | "rev"
            | "head" | "tail" | "unlist" => self.eval_seq_rep_builtin(name, &args, env_id),
            "sort" | "sort.default" | "sort.int" | "order" | "unique" | "duplicated"
            | "anyDuplicated" | "match" | "%in%" | "tabulate" | "which" | "which.min"
            | "which.max" | "ifelse" => self.eval_sort_match_builtin(name, &args, env_id),
            "sort_by" => {
                self.require_r44_feature("base 'sort_by()'")?;
                self.eval_sort_by_builtin(args, env_id)
            }
            "matrix" | "array" | "cbind" | "rbind" | "t" | "aperm" | "drop" | "crossprod"
            | "tcrossprod" | "outer" | "%o%" | "rowSums" | "colSums" | "rowMeans" | "colMeans"
            | "diag" | "diag<-" | "upper.tri" | "lower.tri" | "sweep" | "apply" | "lapply"
            | "sapply" | "vapply" | "solve" | "det" => {
                self.eval_array_linalg_builtin(name, args, env_id)
            }
            "Map" | "Reduce" | "Filter" => self.eval_higher_order_builtin(name, args, env_id),
            "paste" | "paste0" | "substr" | "substring" | "toupper" | "tolower" | "trimws" => {
                self.eval_string_builtin(name, &args, env_id)
            }
            "print" | "print.default" | "show" | "cat" | "format" | "deparse" | "dput" | "str" => {
                self.eval_display_builtin(name, args, env_id)
            }
            "Recall" => self.eval_recall_builtin(args, env_id),
            "Tailcall" => {
                self.require_r44_feature("base 'Tailcall()'")?;
                self.eval_tailcall_builtin(args, env_id)
            }
            "call" | "eval" | "do.call" | "match.call" | "sys.nframe" | "sys.parent"
            | "sys.function" | "sys.call" | "sys.frame" | "parent.frame" | "...length"
            | "...elt" | "...names" => self.eval_nse_stack_builtin(name, args, env_id),
            "new.env" | "emptyenv" | "baseenv" | "globalenv" | "environment" | "ls" | "get"
            | "exists" | "rm" | "formals" | "body" => self.eval_env_builtin(name, &args, env_id),
            "stop"
            | "warning"
            | "message"
            | "simpleError"
            | "simpleWarning"
            | "simpleMessage"
            | "conditionMessage"
            | "invokeRestart"
            | "globalCallingHandlers" => self.eval_condition_builtin(name, args, env_id),
            "invisible"
            | "identity"
            | "identical"
            | "all.equal"
            | "commandArgs"
            | ".rook_cow_copies"
            | ".rook_is_compact_seq"
            | "%|%"
            | "%||%"
            | "declare" => self.eval_misc_core_ext_builtin(name, &args),
            "with" | "within" | "subset" | "transform" => {
                let data = self.domain_ports.data;
                data.eval_dataframe_nse_special(self, name, &args, env_id)
            }
            "capture.output" => {
                let io = self.domain_ports.io;
                io.eval_io_builtin(self, name, &args, env_id)
            }
            _ if is_stats_linalg_sparse_builtin(name) => {
                let stats = self.domain_ports.stats;
                stats.eval_stats_builtin(self, name, args, env_id)
            }
            _ if crate::base_utils::is_phase34_builtin(name) => {
                self.eval_phase34_builtin(name, args, env_id)
            }
            _ => self.eval_core_or_domain_port_builtin(name, args, env_id),
        }
    }

    /// Evaluates miscellaneous core builtins (`invisible`, `identity`, `identical`, `all.equal`, `%||%`, `commandArgs`, `.rook_*`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing `x` in `identity` or R 4.4 version errors for `%||%`.
    fn eval_misc_core_ext_builtin(
        &self,
        name: &str,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        match name {
            "invisible" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                Ok(EvalOutput::invis(x))
            }
            "identity" => {
                let x = req_arg(args, "x", 0)?.clone();
                Ok(EvalOutput::vis(x))
            }
            "identical" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let y = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(self.r_identical(x, y))))
            }
            "all.equal" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let y = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(self.r_all_equal(x, y)))
            }
            "commandArgs" => Ok(EvalOutput::vis(RVal::chr_vec(
                self.trailing_args.iter().cloned().map(Some).collect(),
            ))),
            ".rook_cow_copies" => {
                let c = i32::try_from(self.cow_copies).unwrap_or(i32::MAX);
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(c).unwrap_or(RInteger::ZERO),
                )))
            }
            ".rook_is_compact_seq" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                    x,
                    RVal::CompactSeq(..)
                ))))
            }
            "%|%" | "%||%" => {
                self.require_r44_feature("null-coalescing operator '%||%'")?;
                let lhs = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.get(1).map_or(RVal::Null, |(_, v)| v.clone());
                Ok(EvalOutput::vis(if matches!(lhs, RVal::Null) {
                    rhs
                } else {
                    lhs
                }))
            }
            _ => Ok(EvalOutput::invis(RVal::Null)),
        }
    }

    /// Dispatches `hooks_srcref`, `debugger`, `profiler`, and hexagonal domain port builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates domain port errors or returns `could not find builtin` when unrecognized.
    fn eval_core_or_domain_port_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        if crate::hooks_srcref::is_hooks_or_srcref_builtin(name) {
            return self.eval_hooks_or_srcref_builtin(name, &args, env_id);
        }
        if crate::debugger::is_debugger_builtin(name) {
            return self.eval_debugger_builtin(name, &args, env_id);
        }
        if crate::profiler::is_profiler_builtin(name) {
            return self.eval_profiler_builtin(name, &args);
        }
        let ports = self.domain_ports;
        if ports.data.is_data_builtin(name) {
            return ports.data.eval_data_builtin(self, name, args, env_id);
        }
        if ports.stats.is_stats_builtin(name) {
            return ports.stats.eval_stats_builtin(self, name, args, env_id);
        }
        if ports.io.is_io_builtin(name) {
            return ports.io.eval_io_builtin(self, name, &args, env_id);
        }
        if ports.pkg.is_pkg_builtin(name) {
            return ports.pkg.eval_pkg_builtin(self, name, args, env_id);
        }
        if ports.graphics.is_graphics_builtin(name) {
            return ports
                .graphics
                .eval_graphics_builtin(self, name, &args, env_id);
        }
        Err(rt_err(format!("could not find builtin '{name}'")).into())
    }

    /// Evaluates core array/matrix, margin, higher-order (`apply`/`lapply`/`outer`/`sweep`), and dense `solve`/`det` builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates missing-argument, dimension, or singularity errors.
    fn eval_array_linalg_builtin(
        &mut self,
        name: &str,
        mut args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        if name == "matrix" {
            let nr = self.opt_usize_arg(Self::arg_by_tag_or_pos(&args, "nrow", 1), env_id)?;
            let nc = self.opt_usize_arg(Self::arg_by_tag_or_pos(&args, "ncol", 2), env_id)?;
            let byrow = Self::arg_by_tag_or_pos(&args, "byrow", 3)
                .map(|v| self.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(false);
            let dn = Self::arg_by_tag_or_pos(&args, "dimnames", 4)
                .cloned()
                .unwrap_or(RVal::Null);
            let data = if let Some((_, slot)) =
                args.iter_mut().find(|(t, _)| t.as_deref() == Some("data"))
            {
                core::mem::replace(slot, RVal::Null)
            } else if let Some((_, slot)) = args
                .iter_mut()
                .find(|(t, _)| t.as_deref().is_none_or(str::is_empty))
            {
                core::mem::replace(slot, RVal::Null)
            } else {
                RVal::scalar_lgl(RLogical::Na)
            };
            let mat = eval_matrix_owned(data, nr, nc, byrow, &dn, &mut warns)?;
            self.flush_warnings(warns, env_id)?;
            return Ok(EvalOutput::vis(mat));
        }
        let slice = args.as_slice();
        if name == "cbind" || name == "rbind" {
            let ports = self.domain_ports;
            if let Some(out) = ports
                .pkg
                .try_dispatch_cbind_rbind(self, name, slice, env_id)?
            {
                return Ok(out);
            }
            if slice
                .iter()
                .any(|(t, v)| t.as_deref() != Some("deparse.level") && is_data_frame(v))
            {
                let df = if name == "cbind" {
                    ports.data.cbind_data_frame(self, slice)?
                } else {
                    ports.data.rbind_data_frame(self, slice)?
                };
                return Ok(EvalOutput::vis(df));
            }
        }
        if name == "diag<-" {
            return self.eval_diag_assign_builtin(slice, env_id);
        }
        let res = match name {
            "array" | "cbind" | "rbind" | "t" | "aperm" | "drop" | "crossprod" | "tcrossprod" => {
                Self::eval_structural_array_op(name, slice, &mut warns)?
            }
            "outer" | "%o%" => self.eval_outer_builtin(slice, env_id)?,
            "rowSums" | "colSums" | "rowMeans" | "colMeans" | "diag" | "upper.tri"
            | "lower.tri" | "solve" | "det" => {
                self.eval_dense_matrix_stat_or_solve(name, slice, env_id, &mut warns)?
            }
            _ => self.eval_sweep_apply_lapply_builtin(name, slice, env_id, &mut warns)?,
        };
        self.flush_warnings(warns, env_id)
            .map(|()| EvalOutput::vis(res))
    }

    /// Evaluates `array`, `cbind`/`rbind`, `t`, `aperm`, `drop`, `crossprod`, and `tcrossprod`.
    ///
    /// # Arguments
    /// * `name` - Structural array operation name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Resulting array/matrix [`RVal`].
    ///
    /// # Errors
    /// Propagates invalid dimension or permutation errors.
    fn eval_structural_array_op(
        name: &str,
        args: &[(Option<String>, RVal)],
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        Ok(match name {
            "array" => {
                let data = Self::arg_by_tag_or_pos(args, "data", 0)
                    .cloned()
                    .unwrap_or_else(|| RVal::scalar_lgl(RLogical::Na));
                let dims: Vec<usize> = if let Some(dv) = Self::arg_by_tag_or_pos(args, "dim", 1) {
                    to_int_vec(dv, warns)?
                        .into_iter()
                        .map(|i| {
                            i.to_finite_i32()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(|| rt_err("invalid 'dim' argument"))
                        })
                        .collect::<Result<_, _>>()?
                } else {
                    vec![usize::try_from(data.r_len_u64()).unwrap_or(1).max(1)]
                };
                let dn = Self::arg_by_tag_or_pos(args, "dimnames", 2).unwrap_or(&RVal::Null);
                eval_array(&data, dims, dn, warns)?
            }
            "cbind" | "rbind" => eval_cbind_rbind(args, name == "cbind", warns)?,
            "t" => eval_transpose(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?,
            "aperm" => {
                let a = Self::arg_by_tag_or_pos(args, "a", 0).unwrap_or(&RVal::Null);
                let perm = if let Some(pv) = Self::arg_by_tag_or_pos(args, "perm", 1)
                    && !matches!(pv, RVal::Null)
                {
                    to_int_vec(pv, warns)?
                        .into_iter()
                        .map(|i| {
                            i.to_finite_i32()
                                .and_then(|n| usize::try_from(n).ok())
                                .ok_or_else(|| rt_err("invalid 'perm' argument"))
                        })
                        .collect::<Result<_, _>>()?
                } else {
                    Vec::new()
                };
                eval_aperm(a, &perm, warns)?
            }
            "drop" => eval_drop(args.first().map_or(&RVal::Null, |(_, v)| v)),
            _ => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let y = Self::arg_by_tag_or_pos(args, "y", 1).filter(|v| !matches!(v, RVal::Null));
                eval_crossprod_r(x, y, name == "tcrossprod", warns)?
            }
        })
    }

    /// Evaluates `outer(X, Y, FUN = "*")` and `X %o% Y`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Outer product array [`RVal`].
    ///
    /// # Errors
    /// Propagates missing `X`/`Y` or callback evaluation errors.
    fn eval_outer_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult<RVal> {
        let Some(x) = Self::arg_by_tag_or_pos(args, "X", 0) else {
            return Err(rt_err("argument \"X\" is missing, with no default").into());
        };
        let Some(y) = Self::arg_by_tag_or_pos(args, "Y", 1) else {
            return Err(rt_err("argument \"Y\" is missing, with no default").into());
        };
        let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 2)
            .cloned()
            .unwrap_or_else(|| RVal::scalar_str("*"));
        let fun = self.resolve_fun_arg(fun_arg, env_id)?;
        let nx = usize::try_from(x.r_len_u64()).unwrap_or(0);
        let ny = usize::try_from(y.r_len_u64()).unwrap_or(0);
        let y_len_int =
            RInteger::from_finite_i32(i32::try_from(ny).unwrap_or(0)).unwrap_or(RInteger::ZERO);
        let x_len_int =
            RInteger::from_finite_i32(i32::try_from(nx).unwrap_or(0)).unwrap_or(RInteger::ZERO);
        let x_rep = self
            .eval_seq_rep_builtin(
                "rep",
                &[
                    (Some("x".to_owned()), x.clone()),
                    (Some("times".to_owned()), RVal::scalar_int(y_len_int)),
                ],
                env_id,
            )?
            .value;
        let y_rep = self
            .eval_seq_rep_builtin(
                "rep",
                &[
                    (Some("x".to_owned()), y.clone()),
                    (Some("each".to_owned()), RVal::scalar_int(x_len_int)),
                ],
                env_id,
            )?
            .value;
        let mut prod = self
            .invoke_evaluated_callable(fun, vec![(None, x_rep), (None, y_rep)], env_id)?
            .value;
        let mut out_dims = x
            .attrs()
            .and_then(|a| a.dim.clone())
            .unwrap_or_else(|| vec![nx]);
        out_dims.extend(
            y.attrs()
                .and_then(|a| a.dim.clone())
                .unwrap_or_else(|| vec![ny]),
        );
        let mut out_dn: Vec<Option<Vec<Option<String>>>> = Vec::new();
        if let Some(xdn) = x.attrs().and_then(|a| a.dimnames.clone()) {
            out_dn.extend(xdn);
        } else {
            out_dn.push(x.attrs().and_then(|a| a.names.clone()));
        }
        if let Some(ydn) = y.attrs().and_then(|a| a.dimnames.clone()) {
            out_dn.extend(ydn);
        } else {
            out_dn.push(y.attrs().and_then(|a| a.names.clone()));
        }
        let at = prod.attrs_mut(&mut self.cow_copies)?;
        at.names = None;
        at.dim = Some(out_dims);
        at.dimnames = out_dn.iter().any(Option::is_some).then_some(out_dn);
        Ok(prod)
    }

    /// Evaluates `rowSums`/`colSums`/`rowMeans`/`colMeans`, `diag`, `upper.tri`/`lower.tri`, `solve`, and `det`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Computed matrix/vector [`RVal`].
    ///
    /// # Errors
    /// Propagates non-matrix or singular system errors.
    fn eval_dense_matrix_stat_or_solve(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        Ok(match name {
            "rowSums" | "colSums" | "rowMeans" | "colMeans" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let na_rm = Self::arg_by_tag_or_pos(args, "na.rm", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                eval_row_col_stat(
                    x,
                    name.starts_with("row"),
                    name.ends_with("Means"),
                    na_rm,
                    warns,
                )?
            }
            "diag" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0)
                    .cloned()
                    .unwrap_or_else(|| RVal::scalar_int(RInteger::ONE));
                let nr = self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "nrow", 1), env_id)?;
                let nc = self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "ncol", 2), env_id)?;
                eval_diag(&x, nr, nc, warns)?
            }
            "upper.tri" | "lower.tri" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let diag = Self::arg_by_tag_or_pos(args, "diag", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);
                eval_tri_mask(x, name == "upper.tri", diag)?
            }
            "solve" => {
                let a = Self::arg_by_tag_or_pos(args, "a", 0).unwrap_or(&RVal::Null);
                let b = Self::arg_by_tag_or_pos(args, "b", 1);
                eval_solve_r(a, b, warns)?
            }
            _ => eval_det_r(args.first().map_or(&RVal::Null, |(_, v)| v), warns)?,
        })
    }

    /// Evaluates `diag<-(x, value)` in place on 2-D matrices.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Updated matrix [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates non-matrix target or subassignment errors.
    fn eval_diag_assign_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
        let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
            return Err(rt_err("only matrix diagonals can be replaced").into());
        };
        if dims.len() != 2 {
            return Err(rt_err("only matrix diagonals can be replaced").into());
        }
        let nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        let k = nr.min(nc);
        let diag_idx: Vec<RInteger> = (0..k)
            .map(|i| {
                let p1 = i.saturating_mul(nr).saturating_add(i).saturating_add(1);
                RInteger::from_finite_i32(i32::try_from(p1).unwrap_or(1)).unwrap_or(RInteger::NA)
            })
            .collect();
        let mut warns = Vec::new();
        apply_subassign_single(
            &mut x,
            &[RVal::int_vec(diag_idx)],
            rhs,
            &mut self.cow_copies,
            &mut warns,
        )?;
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `sweep`, `apply`, `lapply`, `sapply`, and `vapply`.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// Resulting array, vector, or list [`RVal`].
    ///
    /// # Errors
    /// Propagates missing `FUN`, missing dimensions, or callback evaluation errors.
    fn eval_sweep_apply_lapply_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        match name {
            "sweep" => {
                let x = Self::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
                let margin = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "MARGIN", 1), env_id)?
                    .unwrap_or(1);
                let stats = Self::arg_by_tag_or_pos(args, "STATS", 2).unwrap_or(&RVal::Null);
                let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 3)
                    .cloned()
                    .unwrap_or_else(|| RVal::scalar_str("-"));
                let fun = self.resolve_fun_arg(fun_arg, env_id)?;
                let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) else {
                    return Err(rt_err("'x' must be an array").into());
                };
                let nr = dims.first().copied().unwrap_or(0);
                let nc = dims.get(1).copied().unwrap_or(0);
                let (rep_key, rep_count) = if margin == 1 {
                    ("times", nc)
                } else {
                    ("each", nr)
                };
                let cnt_ri = RInteger::from_finite_i32(i32::try_from(rep_count).unwrap_or(0))
                    .unwrap_or(RInteger::ZERO);
                let expanded_stats = self
                    .eval_seq_rep_builtin(
                        "rep",
                        &[
                            (Some("x".to_owned()), stats.clone()),
                            (Some(rep_key.to_owned()), RVal::scalar_int(cnt_ri)),
                        ],
                        env_id,
                    )?
                    .value;
                Ok(self
                    .invoke_evaluated_callable(
                        fun,
                        vec![(None, x.clone()), (None, expanded_stats)],
                        env_id,
                    )?
                    .value)
            }
            "apply" => {
                let x = Self::arg_by_tag_or_pos(args, "X", 0).unwrap_or(&RVal::Null);
                let margin = self
                    .opt_usize_arg(Self::arg_by_tag_or_pos(args, "MARGIN", 1), env_id)?
                    .unwrap_or(1);
                let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 2)
                    .cloned()
                    .ok_or_else(|| rt_err("argument \"FUN\" is missing"))?;
                let fun = self.resolve_and_prepare_higher_order_fun(fun_arg, env_id)?;
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err("dim(X) must have a positive length").into());
                };
                let nr = dims.first().copied().unwrap_or(0);
                let nc = dims.get(1).copied().unwrap_or(0);
                let count = if margin == 1 { nr } else { nc };
                let mut results: Vec<(Option<String>, RVal)> = Vec::with_capacity(count);
                for k in 1..=count {
                    let k_ri = RVal::scalar_int(
                        RInteger::from_finite_i32(i32::try_from(k).unwrap_or(1))
                            .unwrap_or(RInteger::ONE),
                    );
                    let subs = if margin == 1 {
                        vec![k_ri, RVal::MissingArg]
                    } else {
                        vec![RVal::MissingArg, k_ri]
                    };
                    let slice = eval_subset_single(x, &subs, true, warns)?;
                    let r = self.invoke_higher_order_positional(&fun, vec![slice], env_id)?;
                    results.push((None, r));
                }
                Ok(combine_c(&results, warns)?)
            }
            _ => self.eval_lapply_family_builtin(name, args, env_id, warns),
        }
    }

    /// Evaluates `lapply(X, FUN)` and simplified `sapply` / `vapply`.
    ///
    /// # Arguments
    /// * `name` - `"lapply"`, `"sapply"`, or `"vapply"`.
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `env_id` - Active environment id.
    /// * `warns` - Mutable coercion warning accumulator.
    ///
    /// # Returns
    /// List (`lapply`) or combined vector (`sapply` / `vapply`) [`RVal`].
    ///
    /// # Errors
    /// Propagates missing `FUN` or callback evaluation errors.
    fn eval_lapply_family_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
        warns: &mut Vec<&'static str>,
    ) -> FlowResult<RVal> {
        let x = Self::arg_by_tag_or_pos(args, "X", 0).unwrap_or(&RVal::Null);
        let fun_arg = Self::arg_by_tag_or_pos(args, "FUN", 1)
            .cloned()
            .ok_or_else(|| rt_err("argument \"FUN\" is missing"))?;
        let fun = self.resolve_and_prepare_higher_order_fun(fun_arg, env_id)?;
        let elems = to_list_elems(x)?;
        let nms = x.attrs().and_then(|a| a.names.clone());
        let mut out_elems = Vec::with_capacity(elems.len());
        for el in elems {
            out_elems.push(self.invoke_higher_order_positional(&fun, vec![el], env_id)?);
        }
        if name == "lapply" {
            Ok(RVal::list_with_names(out_elems, nms))
        } else {
            let pairs: Vec<(Option<String>, RVal)> = out_elems
                .into_iter()
                .enumerate()
                .map(|(i, v)| {
                    let tag = nms.as_ref().and_then(|n| n.get(i)).cloned().flatten();
                    (tag, v)
                })
                .collect();
            Ok(combine_c(&pairs, warns)?)
        }
    }
}
