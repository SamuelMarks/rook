// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Filesystem, OS `Sys.*`/`file.*`, and `RDS` v3 / `RData` builtins.
//!
//! Bridges `VfsPort`, `EnvVarPort`, `IoClockPort`, `ProcessSpawnPort`, and `rook_rt::rds` into R 4.6
//! session builtins with deterministic virtualized testing and freestanding WebAssembly safety.

use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_raw_vec};
use crate::conn_builtins::{opt_bool_arg, opt_str_arg};
use crate::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use crate::string_builtins::{
    HIDDEN_ENC_ATTR_KEY, build_encoded_chr_rval, extract_encoded_chr_vec,
};
use crate::temporal::build_posixct_rval;
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, FormalSpec,
    LangCall, ListBox, RAttrs, RVal, S4Box, VecBox, rt_err,
};
use crate::vm::{EnvGenId, VarSlot, Vm};
use rook_core::{EncodingTag, EpochSeconds, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::{
    CompressionKind, EncodedStringElem, ProcessSpawnRequest, RdsAttrs, RdsDocument, RdsEnvDef,
    RdsEnvRef, RdsFormal, RdsFormatVersion, RdsValue, RdsWireFormat, RegexEngineMode,
    RegexMatchFlags, VfsEntryMeta, VfsPort, build_shell_command_request, decode_rdata, decode_rds,
    encode_rdata, encode_rds, normalize_lexical_path,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Exports an [`RVal`] (including lexical environments, closures, S3/S4 objects, and `AltRep`)
/// into a thread-safe [`RdsDocument`] snapshot (`Send + Sync + Clone`).
///
/// # Arguments
/// * `vm` - Source [`Vm`].
/// * `obj` - Value to snapshot.
/// * `env_id` - Active lexical environment ID.
///
/// # Returns
/// Thread-safe [`RdsDocument`].
///
/// # Errors
/// Propagates `RDS` export errors.
pub(crate) fn export_rval_to_rds_doc(
    vm: &mut Vm,
    obj: &RVal,
    env_id: u32,
) -> FlowResult<RdsDocument> {
    let mut exporter = RdsExportCtx::new(None, env_id);
    let res = exporter.export_val(vm, obj);
    let envs = exporter.envs;
    res.map(|root| RdsDocument { root, envs })
}

/// Reconstructs an [`RVal`] inside `vm` from an [`RdsDocument`] snapshot.
///
/// # Arguments
/// * `vm` - Target [`Vm`].
/// * `doc` - Thread-safe [`RdsDocument`] snapshot.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Hydrated [`RVal`].
///
/// # Errors
/// Propagates `RDS` hydration errors.
pub(crate) fn import_rds_doc_to_rval(
    vm: &mut Vm,
    doc: &RdsDocument,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut importer = RdsImportCtx::new(None, env_id);
    importer
        .hydrate_env_arena(vm, &doc.envs)
        .and_then(|()| importer.import_val(vm, &doc.root))
}

/// Returns `true` when `name` is handled by [`Vm::eval_sys_or_rds_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a Phase 6.3 filesystem/OS or Phase 6.4 `RDS`/`RData` builtin.
#[must_use]
pub fn is_sys_or_rds_builtin(name: &str) -> bool {
    matches!(
        name,
        "getwd"
            | "setwd"
            | "file.path"
            | "path.expand"
            | "basename"
            | "dirname"
            | "normalizePath"
            | "file.exists"
            | "dir.exists"
            | "file.create"
            | "file.remove"
            | "unlink"
            | "file.rename"
            | "file.copy"
            | "file.append"
            | "file.info"
            | "file.size"
            | "file.mtime"
            | "file.mode"
            | "file.access"
            | "as.character.octmode"
            | "format.octmode"
            | "print.octmode"
            | "dir.create"
            | "list.files"
            | "dir"
            | "list.dirs"
            | "tempdir"
            | "tempfile"
            | "Sys.glob"
            | "Sys.getenv"
            | "Sys.setenv"
            | "Sys.unsetenv"
            | "Sys.getpid"
            | "Sys.info"
            | "Sys.which"
            | "Sys.sleep"
            | "Sys.chmod"
            | "Sys.umask"
            | "system2"
            | "system"
            | "serialize"
            | "unserialize"
            | "saveRDS"
            | "readRDS"
            | "save"
            | "load"
            | "history"
            | "savehistory"
            | "loadhistory"
            | "timestamp"
    )
}

impl Vm {
    /// Dispatches Phase 6.3 (`file.*`, `dir.*`, `Sys.*`, `system*`) and Phase 6.4 (`RDS` / `RData`) builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin function name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates filesystem, process, `E0908` `WASM`, or `E1304`/`E1305` `RDS` errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_sys_or_rds_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        match name {
            "getwd" => Ok(EvalOutput::vis(RVal::scalar_str(self.io_host.vfs.getcwd()))),
            "setwd" => {
                let dir_val = Self::arg_by_tag_or_pos(args, "dir", 0)
                    .ok_or_else(|| rt_err("argument \"dir\" is missing, with no default"))?;
                let dir = to_chr_vec(dir_val)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("character argument expected in setwd"))?;
                let prev = self.io_host.vfs.setwd(&dir)?;
                Ok(EvalOutput::invis(RVal::scalar_str(prev)))
            }
            "file.path" => eval_file_path_builtin(args),
            "path.expand" => self.eval_path_expand(args),
            "basename" => self.eval_basename_or_dirname(args, true),
            "dirname" => self.eval_basename_or_dirname(args, false),
            "normalizePath" => self.eval_normalize_path(args, env_id),
            "file.exists" => self.eval_file_exists(args),
            "dir.exists" => self.eval_dir_exists(args),
            "file.create" => self.eval_file_create(args, env_id),
            "file.remove" => self.eval_file_remove(args),
            "unlink" => self.eval_unlink_builtin(args),
            "file.rename" => self.eval_file_rename(args),
            "file.copy" => self.eval_file_copy(args),
            "file.append" => self.eval_file_append(args),
            "file.info" => self.eval_file_info(args),
            "file.size" => self.eval_file_size(args),
            "file.mtime" => self.eval_file_mtime(args),
            "file.mode" => self.eval_file_mode(args),
            "file.access" => self.eval_file_access(args),
            "as.character.octmode" | "format.octmode" => eval_format_octmode(args),
            "print.octmode" => self.eval_print_octmode(args, env_id),
            "dir.create" => self.eval_dir_create(args, env_id),
            "list.files" | "dir" => self.eval_list_files(args),
            "list.dirs" => self.eval_list_dirs(args),
            "tempdir" => {
                let check = opt_bool_arg(self, args, "check", 0, false)?;
                let td = self.io_host.vfs.temp_dir(check);
                Ok(EvalOutput::vis(RVal::scalar_str(td)))
            }
            "tempfile" => self.eval_tempfile_builtin(args),
            "Sys.glob" => self.eval_sys_glob(args),
            "Sys.getenv" => self.eval_sys_getenv(args),
            "Sys.setenv" => self.eval_sys_setenv(args),
            "Sys.unsetenv" => self.eval_sys_unsetenv(args),
            "Sys.getpid" => {
                let pid = self.io_host.env.get_pid();
                Ok(EvalOutput::vis(RVal::scalar_int(
                    RInteger::from_finite_i32(pid).unwrap_or(RInteger::ONE),
                )))
            }
            "Sys.info" => Ok(EvalOutput::vis(self.build_sys_info_rval())),
            "Sys.which" => self.eval_sys_which(args),
            "Sys.sleep" => {
                let t_val = Self::arg_by_tag_or_pos(args, "time", 0)
                    .ok_or_else(|| rt_err("argument \"time\" is missing, with no default"))?;
                let mut warns = Vec::new();
                let secs = to_dbl_vec(t_val, &mut warns)?
                    .first()
                    .copied()
                    .filter(|d| !d.is_na_or_nan())
                    .map(RDouble::to_f64)
                    .ok_or_else(|| rt_err("invalid 'time' value in Sys.sleep"))?;
                self.io_host.clock.sleep_secs(secs)?;
                Ok(EvalOutput::invis(RVal::Null))
            }
            "Sys.chmod" => self.eval_sys_chmod(args),
            "Sys.umask" => self.eval_sys_umask(args),
            "system2" => self.eval_system2_builtin(args, env_id),
            "system" => self.eval_system_builtin(args, env_id),
            "serialize" => self.eval_serialize_builtin(args, env_id),
            "unserialize" => self.eval_unserialize_builtin(args, env_id),
            "saveRDS" => self.eval_save_rds_builtin(args, env_id),
            "readRDS" => self.eval_read_rds_builtin(args, env_id),
            "save" => self.eval_save_evaluated(args, &[], env_id),
            "history" => self.eval_history_builtin(args),
            "savehistory" => self.eval_savehistory_builtin(args),
            "loadhistory" => self.eval_loadhistory_builtin(args),
            "timestamp" => self.eval_timestamp_builtin(args),
            _ => self.eval_load_builtin(args, env_id),
        }
    }

    // ========================================================================
    // Section 1: Path & Filesystem Primitives (`file.*`, `dir.*`, `Sys.glob`)
    // ========================================================================

    /// Evaluates `path.expand(path)` replacing a leading `~` with `VfsPort::home_dir()`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Expanded `character` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_path_expand(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "path", 0)
            .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
        if p_val.typeof_str() != "character" {
            return Err(rt_err("invalid 'path' argument").into());
        }
        let home = self.io_host.vfs.home_dir();
        let out: Vec<Option<String>> = to_chr_vec(p_val)
            .unwrap_or_default()
            .into_iter()
            .map(|opt| opt.map(|s| expand_tilde_only(&s, &home)))
            .collect();
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `basename(path)` (`want_base == true`) or `dirname(path)` (`want_base == false`).
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `want_base` - `true` for `basename`, `false` for `dirname`.
    ///
    /// # Returns
    /// `character` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_basename_or_dirname(
        &self,
        args: &[(Option<String>, RVal)],
        want_base: bool,
    ) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "path", 0)
            .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
        let home = self.io_host.vfs.home_dir();
        let out: Vec<Option<String>> = to_chr_vec(p_val)?
            .into_iter()
            .map(|opt| {
                opt.map(|raw| {
                    let expanded = expand_tilde_only(&raw, &home);
                    let (dir, base) = split_dir_and_base(&expanded);
                    if want_base { base } else { dir }
                })
            })
            .collect();
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `normalizePath(path, winslash = "\\", mustWork = NA)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID for warnings.
    ///
    /// # Returns
    /// Normalized `character` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `mustWork = TRUE` missing-path errors or coercion failures.
    fn eval_normalize_path(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "path", 0)
            .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
        let _ = opt_str_arg(args, "winslash", 1, "\\")?;
        let must_work = match Self::arg_by_tag_or_pos(args, "mustWork", 2) {
            None | Some(RVal::MissingArg) => RLogical::Na,
            Some(v) => to_lgl_vec(v)?.first().copied().unwrap_or(RLogical::Na),
        };
        let paths = to_chr_vec(p_val)?;
        let mut out = Vec::with_capacity(paths.len());
        let mut missing_warn = false;
        for opt in paths {
            let Some(p) = opt else {
                out.push(None);
                continue;
            };
            let resolved = self.io_host.vfs.resolve_path(&p);
            if self.io_host.vfs.metadata(&resolved).is_none() {
                match must_work {
                    RLogical::True => {
                        return Err(
                            rt_err(format!("path[1]=\"{p}\": No such file or directory")).into(),
                        );
                    }
                    RLogical::Na => missing_warn = true,
                    RLogical::False => {}
                }
            }
            out.push(Some(resolved));
        }
        if missing_warn {
            self.signal_warning("normalizePath: one or more paths do not exist", env_id)?;
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `file.exists(...)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_exists(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let paths = flatten_variadic_paths(args, &[])?;
        let out = paths
            .into_iter()
            .map(|opt| {
                let exists = opt
                    .filter(|s| !s.is_empty())
                    .is_some_and(|s| self.io_host.vfs.metadata(&s).is_some());
                RLogical::from_bool(exists)
            })
            .collect();
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `dir.exists(paths)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_dir_exists(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "paths", 0)
            .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
        let out = to_chr_vec(p_val)?
            .into_iter()
            .map(|opt| {
                let is_d = opt
                    .filter(|s| !s.is_empty())
                    .and_then(|s| self.io_host.vfs.metadata(&s))
                    .is_some_and(|m| m.is_dir);
                RLogical::from_bool(is_d)
            })
            .collect();
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `file.create(..., showWarnings = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments and optional `showWarnings`.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates coercion or warning handler errors.
    fn eval_file_create(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let show_warn = match Self::arg_by_tag_or_pos(args, "showWarnings", usize::MAX) {
            Some(v) => self.eval_scalar_cond(v)?,
            None => true,
        };
        let paths = flatten_variadic_paths(args, &["showWarnings"])?;
        let mut out = Vec::with_capacity(paths.len());
        let mut failed = false;
        for opt in paths {
            let ok = match opt {
                Some(p) if !p.is_empty() => self.io_host.vfs.write_file(&p, &[], false).is_ok(),
                _ => false,
            };
            if !ok {
                failed = true;
            }
            out.push(RLogical::from_bool(ok));
        }
        if failed && show_warn {
            self.signal_warning("cannot create file in file.create", env_id)?;
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `file.remove(...)`.
    ///
    /// # Arguments
    /// * `args` - Variadic file path arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_remove(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let paths = flatten_variadic_paths(args, &[])?;
        let out = paths
            .into_iter()
            .map(|opt| {
                let ok = opt
                    .filter(|s| !s.is_empty())
                    .is_some_and(|p| self.io_host.vfs.remove_path(&p, false));
                RLogical::from_bool(ok)
            })
            .collect();
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `unlink(x, recursive = FALSE, force = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(0L)` on success or `invisible(1L)` if any existing target could not be removed.
    ///
    /// # Errors
    /// Propagates argument coercion errors.
    fn eval_unlink_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some(x_val) = Self::arg_by_tag_or_pos(args, "x", 0)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        else {
            return Ok(EvalOutput::invis(RVal::scalar_int(RInteger::ZERO)));
        };
        let recursive = opt_bool_arg(self, args, "recursive", 1, false)?;
        let force = opt_bool_arg(self, args, "force", 2, false)?;
        let patterns = to_chr_vec(x_val)?;
        let mut status: i32 = 0;
        for opt in patterns {
            let Some(pat) = opt.filter(|s| !s.is_empty()) else {
                continue;
            };
            let targets = if has_glob_meta(&pat) {
                expand_glob_pattern(self.io_host.vfs.as_ref(), &pat, false)
            } else {
                vec![pat]
            };
            for t in targets {
                if self.io_host.vfs.metadata(&t).is_none() {
                    continue;
                }
                if force {
                    let _ = self.io_host.vfs.chmod(&t, 0o777, false);
                }
                if !self.io_host.vfs.remove_path(&t, recursive) {
                    status = 1;
                }
            }
        }
        Ok(EvalOutput::invis(RVal::scalar_int(
            RInteger::from_finite_i32(status).unwrap_or(RInteger::ONE),
        )))
    }

    /// Evaluates `file.rename(from, to)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns runtime error if `from` and `to` have mismatched lengths.
    fn eval_file_rename(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let from_v = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "from", 0)
                .ok_or_else(|| rt_err("argument \"from\" is missing"))?,
        )?;
        let to_v = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "to", 1)
                .ok_or_else(|| rt_err("argument \"to\" is missing"))?,
        )?;
        if from_v.len() != to_v.len() {
            return Err(rt_err("'from' and 'to' are of different lengths").into());
        }
        let mut out = Vec::with_capacity(from_v.len());
        for (f_opt, t_opt) in from_v.into_iter().zip(to_v) {
            let ok = match (f_opt, t_opt) {
                (Some(f), Some(t)) if !f.is_empty() && !t.is_empty() => {
                    self.io_host.vfs.rename_path(&f, &t)
                }
                _ => false,
            };
            out.push(RLogical::from_bool(ok));
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `file.copy(from, to, overwrite = recursive, recursive = FALSE, copy.mode = TRUE, copy.date = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates length mismatch or coercion errors.
    fn eval_file_copy(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let from_v = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "from", 0)
                .ok_or_else(|| rt_err("argument \"from\" is missing"))?,
        )?;
        let to_v = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "to", 1)
                .ok_or_else(|| rt_err("argument \"to\" is missing"))?,
        )?;
        let recursive = opt_bool_arg(self, args, "recursive", 3, false)?;
        let overwrite = opt_bool_arg(self, args, "overwrite", 2, recursive)?;
        if from_v.is_empty() || to_v.is_empty() {
            return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
        }
        let single_dir_dest = to_v.len() == 1
            && to_v
                .first()
                .and_then(Option::as_deref)
                .and_then(|d| self.io_host.vfs.metadata(d))
                .is_some_and(|m| m.is_dir);
        if !single_dir_dest && from_v.len() != to_v.len() {
            return Err(rt_err("more 'from' files than 'to' files in file.copy").into());
        }
        let mut out = Vec::with_capacity(from_v.len());
        for (idx, f_opt) in from_v.into_iter().enumerate() {
            let t_opt = if single_dir_dest {
                to_v.first().cloned().flatten()
            } else {
                to_v.get(idx).cloned().flatten()
            };
            let ok = match (f_opt, t_opt) {
                (Some(f), Some(t)) if !f.is_empty() && !t.is_empty() => copy_entry_vfs(
                    self.io_host.vfs.as_mut(),
                    &f,
                    &t,
                    overwrite,
                    recursive,
                    single_dir_dest,
                ),
                _ => false,
            };
            out.push(RLogical::from_bool(ok));
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `file.append(file1, file2)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Logical vector [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_append(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let f1 = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "file1", 0)
                .ok_or_else(|| rt_err("argument \"file1\" is missing"))?,
        )?;
        let f2 = to_chr_vec(
            Self::arg_by_tag_or_pos(args, "file2", 1)
                .ok_or_else(|| rt_err("argument \"file2\" is missing"))?,
        )?;
        if f1.is_empty() || f2.is_empty() {
            return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
        }
        let n = f1.len().max(f2.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let p1 = f1
                .get(i.checked_rem(f1.len()).unwrap_or(0))
                .and_then(Option::as_deref);
            let p2 = f2
                .get(i.checked_rem(f2.len()).unwrap_or(0))
                .and_then(Option::as_deref);
            let ok = match (p1, p2) {
                (Some(dst), Some(src)) => self
                    .io_host
                    .vfs
                    .read_file(src)
                    .and_then(|bytes| self.io_host.vfs.write_file(dst, &bytes, true))
                    .is_ok(),
                _ => false,
            };
            out.push(RLogical::from_bool(ok));
        }
        Ok(EvalOutput::vis(RVal::lgl_vec(out)))
    }

    /// Evaluates `file.info(..., extra_cols = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments and optional `extra_cols`.
    ///
    /// # Returns
    /// `data.frame` with `size`, `isdir`, `mode`, `mtime`, `ctime`, `atime`, and optional `exe`.
    ///
    /// # Errors
    /// Propagates coercion errors.
    fn eval_file_info(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let extra_cols = match Self::arg_by_tag_or_pos(args, "extra_cols", usize::MAX) {
            Some(v) => self.eval_scalar_cond(v)?,
            None => true,
        };
        let paths = flatten_variadic_paths(args, &["extra_cols"])?;
        let n = paths.len();
        let mut sizes = Vec::with_capacity(n);
        let mut isdirs = Vec::with_capacity(n);
        let mut modes = Vec::with_capacity(n);
        let mut mtimes = Vec::with_capacity(n);
        let mut exes = Vec::with_capacity(n);
        let mut row_labels = Vec::with_capacity(n);

        for (idx, opt) in paths.into_iter().enumerate() {
            let label = opt.clone().unwrap_or_else(|| format!("NA.{idx}"));
            row_labels.push(label);
            let meta_opt: Option<VfsEntryMeta> = opt
                .filter(|s| !s.is_empty())
                .and_then(|p| self.io_host.vfs.metadata(&p));
            if let Some(m) = meta_opt {
                #[allow(clippy::as_conversions, clippy::cast_precision_loss)]
                let sz_f64 = m.size as f64;
                sizes.push(RDouble::from_f64(sz_f64));
                isdirs.push(RLogical::from_bool(m.is_dir));
                let mode_i32 = i32::try_from(m.mode_octal).unwrap_or(0);
                modes.push(RInteger::from_finite_i32(mode_i32).unwrap_or(RInteger::NA));
                mtimes.push(EpochSeconds::new(RDouble::from_f64(m.mtime_epoch_secs)));
                let has_exec = !m.is_dir && (m.mode_octal & 0o111) != 0;
                exes.push(Some(if has_exec { "yes" } else { "no" }.to_owned()));
            } else {
                sizes.push(RDouble::NA);
                isdirs.push(RLogical::Na);
                modes.push(RInteger::NA);
                mtimes.push(EpochSeconds::NA);
                exes.push(None);
            }
        }

        let mtime_col = build_posixct_rval(&mtimes, "", None);
        let mode_col = make_octmode_rval(modes);
        let mut cols = vec![
            RVal::dbl_vec(sizes),
            RVal::lgl_vec(isdirs),
            mode_col,
            mtime_col.clone(),
            mtime_col.clone(),
            mtime_col,
        ];
        let mut col_names = vec![
            "size".to_owned(),
            "isdir".to_owned(),
            "mode".to_owned(),
            "mtime".to_owned(),
            "ctime".to_owned(),
            "atime".to_owned(),
        ];
        if extra_cols {
            cols.push(RVal::chr_vec(exes));
            col_names.push("exe".to_owned());
        }
        let unique_rn = crate::dataframe::make_unique_vec(row_labels, ".");
        let rn = RowNamesStorage::ExplicitChr(unique_rn);
        let _ = RowCount::new(n);
        Ok(EvalOutput::vis(build_data_frame_rval(
            cols, col_names, &rn, None,
        )))
    }

    /// Evaluates `file.size(...)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments.
    ///
    /// # Returns
    /// `double` vector of byte sizes (`NA_real_` if missing).
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_size(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let paths = flatten_variadic_paths(args, &[])?;
        let out = paths
            .into_iter()
            .map(|opt| {
                opt.filter(|s| !s.is_empty())
                    .and_then(|p| self.io_host.vfs.metadata(&p))
                    .map_or(RDouble::NA, |m| {
                        #[allow(clippy::as_conversions, clippy::cast_precision_loss)]
                        let sz = m.size as f64;
                        RDouble::from_f64(sz)
                    })
            })
            .collect();
        Ok(EvalOutput::vis(RVal::dbl_vec(out)))
    }

    /// Evaluates `file.mtime(...)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments.
    ///
    /// # Returns
    /// `POSIXct` modification time vector.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_mtime(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let paths = flatten_variadic_paths(args, &[])?;
        let secs: Vec<EpochSeconds> = paths
            .into_iter()
            .map(|opt| {
                opt.filter(|s| !s.is_empty())
                    .and_then(|p| self.io_host.vfs.metadata(&p))
                    .map_or(EpochSeconds::NA, |m| {
                        EpochSeconds::new(RDouble::from_f64(m.mtime_epoch_secs))
                    })
            })
            .collect();
        Ok(EvalOutput::vis(build_posixct_rval(&secs, "", None)))
    }

    /// Evaluates `file.mode(...)`.
    ///
    /// # Arguments
    /// * `args` - Variadic path arguments.
    ///
    /// # Returns
    /// `"octmode"` integer vector.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_file_mode(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let paths = flatten_variadic_paths(args, &[])?;
        let modes = paths
            .into_iter()
            .map(|opt| {
                opt.filter(|s| !s.is_empty())
                    .and_then(|p| self.io_host.vfs.metadata(&p))
                    .and_then(|m| i32::try_from(m.mode_octal).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        Ok(EvalOutput::vis(make_octmode_rval(modes)))
    }

    /// Evaluates `file.access(names, mode = 0L)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments (`mode` bitmask `0, 1, 2, 4`).
    ///
    /// # Returns
    /// Named integer vector (`0L` = accessible, `-1L` = inaccessible).
    ///
    /// # Errors
    /// Returns runtime error if `mode` is outside `0..=7`.
    fn eval_file_access(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let n_val = Self::arg_by_tag_or_pos(args, "names", 0)
            .ok_or_else(|| rt_err("argument \"names\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let mode = Self::arg_by_tag_or_pos(args, "mode", 1)
            .and_then(|v| to_int_vec(v, &mut warns).ok())
            .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(0);
        if !(0..=7).contains(&mode) {
            return Err(rt_err("invalid 'mode' value in file.access").into());
        }
        let names_vec = to_chr_vec(n_val)?;
        let mut codes = Vec::with_capacity(names_vec.len());
        let ok_code = RInteger::ZERO;
        let fail_code = RInteger::from_finite_i32(-1).unwrap_or(RInteger::ZERO);
        for opt in &names_vec {
            let Some(m) = opt
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|p| self.io_host.vfs.metadata(p))
            else {
                codes.push(fail_code);
                continue;
            };
            let r_ok = (mode & 4) == 0 || (m.mode_octal & 0o444) != 0;
            let w_ok = (mode & 2) == 0 || (!m.readonly && (m.mode_octal & 0o222) != 0);
            let x_ok = (mode & 1) == 0 || m.is_dir || (m.mode_octal & 0o111) != 0;
            codes.push(if r_ok && w_ok && x_ok {
                ok_code
            } else {
                fail_code
            });
        }
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(codes),
            RAttrs {
                names: Some(names_vec),
                ..RAttrs::default()
            },
        )))))
    }

    /// Evaluates `print.octmode(x, ...)` printing formatted 3-digit octal permissions.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Invisible `x`.
    ///
    /// # Errors
    /// Propagates formatting or print errors.
    fn eval_print_octmode(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let _ = env_id;
        let x = Self::arg_by_tag_or_pos(args, "x", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let formatted = eval_format_octmode(args)?.value;
        let rendered = crate::format::format_rval_for_print(&formatted);
        self.emit_stdout_str(&format!("{rendered}\n"));
        Ok(EvalOutput::invis(x))
    }

    /// Evaluates `dir.create(path, showWarnings = TRUE, recursive = FALSE, mode = "0777")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// `invisible(logical(1))`.
    ///
    /// # Errors
    /// Propagates invalid `path` or `mode` errors.
    fn eval_dir_create(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "path", 0)
            .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
        let path = to_chr_vec(p_val)?
            .first()
            .cloned()
            .flatten()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("invalid 'path' argument in dir.create"))?;
        let show_warn = opt_bool_arg(self, args, "showWarnings", 1, true)?;
        let recursive = opt_bool_arg(self, args, "recursive", 2, false)?;
        let mode_oct = parse_single_octal_mode(Self::arg_by_tag_or_pos(args, "mode", 3), 0o777)?;
        let created = self.io_host.vfs.create_dir(&path, recursive, mode_oct);
        if !created && show_warn {
            let msg = format!("cannot create dir '{path}', already exists or parent missing");
            self.signal_warning(&msg, env_id)?;
        }
        Ok(EvalOutput::invis(RVal::scalar_bool(created)))
    }

    /// Evaluates `list.files` / `dir` (`path = "."`, `pattern = NULL`, `all.files = FALSE`, `full.names = FALSE`, `recursive = FALSE`, `ignore.case = FALSE`, `include.dirs = FALSE`, `no.. = FALSE`).
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Sorted `character` vector of matching filenames.
    ///
    /// # Errors
    /// Propagates regex syntax or argument coercion errors.
    fn eval_list_files(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let default_dot = RVal::scalar_str(".");
        let path_val = Self::arg_by_tag_or_pos(args, "path", 0).unwrap_or(&default_dot);
        let roots: Vec<String> = to_chr_vec(path_val)?.into_iter().flatten().collect();
        let pat_opt = Self::arg_by_tag_or_pos(args, "pattern", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let all_files = opt_bool_arg(self, args, "all.files", 2, false)?;
        let full_names = opt_bool_arg(self, args, "full.names", 3, false)?;
        let recursive = opt_bool_arg(self, args, "recursive", 4, false)?;
        let ignore_case = opt_bool_arg(self, args, "ignore.case", 5, false)?;
        let include_dirs = opt_bool_arg(self, args, "include.dirs", 6, false)?;
        let no_dotdot = opt_bool_arg(self, args, "no..", 7, false)?;

        let compiled_pat = if let Some(ref p) = pat_opt {
            let (mode, _) = RegexEngineMode::from_r_flags(false, false);
            let flags = RegexMatchFlags::new(ignore_case, false, false);
            Some(self.regex_cache.get_or_compile(p, mode, flags)?)
        } else {
            None
        };

        let mut results: Vec<String> = Vec::new();
        for root in roots {
            if self.io_host.vfs.metadata(&root).is_none_or(|m| !m.is_dir) {
                continue;
            }
            if all_files && !recursive && !no_dotdot {
                for special in [".", ".."] {
                    if compiled_pat.as_ref().is_none_or(|rx| rx.is_match(special)) {
                        results.push(join_display_path(&root, special, full_names));
                    }
                }
            }
            let recursion = if !recursive {
                DirWalkDepth::Shallow
            } else if include_dirs {
                DirWalkDepth::RecursiveWithDirs
            } else {
                DirWalkDepth::RecursiveFilesOnly
            };
            let opts = WalkFilesOpts {
                all_files,
                recursion,
                full_names,
            };
            collect_files_under(
                self.io_host.vfs.as_ref(),
                &root,
                "",
                opts,
                compiled_pat.as_deref(),
                &mut results,
            );
        }
        results.sort();
        Ok(EvalOutput::vis(RVal::chr_vec(
            results.into_iter().map(Some).collect(),
        )))
    }

    /// Evaluates `list.dirs(path = ".", full.names = TRUE, recursive = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Sorted `character` vector of directory paths.
    ///
    /// # Errors
    /// Propagates argument coercion errors.
    fn eval_list_dirs(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let default_dot = RVal::scalar_str(".");
        let path_val = Self::arg_by_tag_or_pos(args, "path", 0).unwrap_or(&default_dot);
        let roots: Vec<String> = to_chr_vec(path_val)?.into_iter().flatten().collect();
        let full_names = opt_bool_arg(self, args, "full.names", 1, true)?;
        let recursive = opt_bool_arg(self, args, "recursive", 2, true)?;

        let mut out: Vec<String> = Vec::new();
        for root in roots {
            if self.io_host.vfs.metadata(&root).is_none_or(|m| !m.is_dir) {
                continue;
            }
            if recursive {
                out.push(if full_names {
                    root.clone()
                } else {
                    String::new()
                });
            }
            collect_dirs_under(
                self.io_host.vfs.as_ref(),
                &root,
                "",
                full_names,
                recursive,
                &mut out,
            );
        }
        Ok(EvalOutput::vis(RVal::chr_vec(
            out.into_iter().map(Some).collect(),
        )))
    }

    /// Evaluates `tempfile(pattern = "file", tmpdir = tempdir(), fileext = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `character` vector of unique candidate temporary file paths.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_tempfile_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let def_pat = RVal::scalar_str("file");
        let pat_v = to_chr_vec(Self::arg_by_tag_or_pos(args, "pattern", 0).unwrap_or(&def_pat))?;
        let td_str = self.io_host.vfs.temp_dir(false);
        let def_td = RVal::scalar_str(td_str);
        let td_v = to_chr_vec(Self::arg_by_tag_or_pos(args, "tmpdir", 1).unwrap_or(&def_td))?;
        let def_ext = RVal::scalar_str("");
        let ext_v = to_chr_vec(Self::arg_by_tag_or_pos(args, "fileext", 2).unwrap_or(&def_ext))?;

        if pat_v.is_empty() || td_v.is_empty() || ext_v.is_empty() {
            return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
        }
        let n = pat_v.len().max(td_v.len()).max(ext_v.len());
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let p = pat_v
                .get(i.checked_rem(pat_v.len()).unwrap_or(0))
                .and_then(Option::as_deref)
                .unwrap_or("file");
            let td = td_v
                .get(i.checked_rem(td_v.len()).unwrap_or(0))
                .and_then(Option::as_deref)
                .unwrap_or("/tmp");
            let ext = ext_v
                .get(i.checked_rem(ext_v.len()).unwrap_or(0))
                .and_then(Option::as_deref)
                .unwrap_or("");
            out.push(Some(self.io_host.vfs.next_temp_path(p, td, ext)));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(out)))
    }

    /// Evaluates `Sys.glob(paths, dirmark = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Expanded `character` vector of matching filesystem paths.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_sys_glob(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "paths", 0)
            .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
        let dirmark = opt_bool_arg(self, args, "dirmark", 1, false)?;
        let home = self.io_host.vfs.home_dir();
        let mut matches = Vec::new();
        for opt in to_chr_vec(p_val)? {
            let Some(raw) = opt.filter(|s| !s.is_empty()) else {
                continue;
            };
            let expanded = expand_tilde_only(&raw, &home);
            let mut found = expand_glob_pattern(self.io_host.vfs.as_ref(), &expanded, dirmark);
            found.sort();
            matches.extend(found.into_iter().map(Some));
        }
        Ok(EvalOutput::vis(RVal::chr_vec(matches)))
    }

    // ========================================================================
    // Section 2: OS Environment, Metadata, Permissions, & Subprocesses (`Sys.*`)
    // ========================================================================

    /// Evaluates `Sys.getenv(x = NULL, unset = "", names = NA)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Named (or unnamed) `character` vector (`class = "Dlist"` when `x = NULL` and named).
    ///
    /// # Errors
    /// Propagates character/logical coercion errors.
    fn eval_sys_getenv(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x_opt = Self::arg_by_tag_or_pos(args, "x", 0)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
        let names_flag = match Self::arg_by_tag_or_pos(args, "names", 2) {
            None | Some(RVal::MissingArg) => RLogical::Na,
            Some(v) => to_lgl_vec(v)?.first().copied().unwrap_or(RLogical::Na),
        };

        let Some(xv) = x_opt else {
            let all = self.io_host.env.all_env();
            let mut keys = Vec::with_capacity(all.len());
            let mut vals = Vec::with_capacity(all.len());
            for (k, v) in all {
                keys.push(Some(k));
                vals.push(Some(v));
            }
            let attach_names = names_flag != RLogical::False;
            let attrs = RAttrs {
                names: attach_names.then_some(keys),
                class: attach_names.then(|| vec!["Dlist".to_owned()]),
                ..RAttrs::default()
            };
            return Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(vals),
                attrs,
            )))));
        };

        let def_unset = RVal::scalar_str("");
        let unset_vec =
            to_chr_vec(Self::arg_by_tag_or_pos(args, "unset", 1).unwrap_or(&def_unset))?;
        let unset_val = unset_vec.first().cloned().unwrap_or(Some(String::new()));
        let req_keys = to_chr_vec(xv)?;
        let mut out_vals = Vec::with_capacity(req_keys.len());
        for k_opt in &req_keys {
            match k_opt {
                None => out_vals.push(None),
                Some(k) => out_vals.push(
                    self.io_host
                        .env
                        .get_env(k)
                        .map_or_else(|| unset_val.clone(), Some),
                ),
            }
        }
        let want_names = match names_flag {
            RLogical::True => true,
            RLogical::False => false,
            RLogical::Na => req_keys.len() > 1,
        };
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(out_vals),
            RAttrs {
                names: want_names.then_some(req_keys),
                ..RAttrs::default()
            },
        )))))
    }

    /// Evaluates `Sys.setenv(...)` setting session-scoped `KEY = VALUE` pairs.
    ///
    /// # Arguments
    /// * `args` - Named `KEY = VALUE` arguments.
    ///
    /// # Returns
    /// `invisible(logical(n))`.
    ///
    /// # Errors
    /// Returns runtime error if any argument is unnamed.
    fn eval_sys_setenv(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut res = Vec::with_capacity(args.len());
        for (tag_opt, val) in args {
            let Some(key) = tag_opt.as_deref().filter(|s| !s.is_empty()) else {
                return Err(rt_err("all arguments must be named in Sys.setenv").into());
            };
            let v_str = to_chr_vec(val)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_else(|| "NA".to_owned());
            self.io_host.env.set_env(key, &v_str);
            res.push(RLogical::True);
        }
        Ok(EvalOutput::invis(RVal::lgl_vec(res)))
    }

    /// Evaluates `Sys.unsetenv(x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(logical(n))`.
    ///
    /// # Errors
    /// Propagates character coercion errors.
    fn eval_sys_unsetenv(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x_val = Self::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let mut out = Vec::new();
        for opt in to_chr_vec(x_val)? {
            let ok = opt.is_some_and(|k| self.io_host.env.unset_env(&k));
            out.push(RLogical::from_bool(ok));
        }
        Ok(EvalOutput::invis(RVal::lgl_vec(out)))
    }

    /// Builds the 8-element named `character` vector returned by `Sys.info()`.
    ///
    /// # Returns
    /// Named `character(8)` [`RVal`].
    fn build_sys_info_rval(&self) -> RVal {
        let info = self.io_host.env.sys_info();
        let vals = vec![
            Some(info.sysname),
            Some(info.release),
            Some(info.version),
            Some(info.nodename),
            Some(info.machine),
            Some(info.login),
            Some(info.user),
            Some(info.effective_user),
        ];
        let names = vec![
            Some("sysname".to_owned()),
            Some("release".to_owned()),
            Some("version".to_owned()),
            Some("nodename".to_owned()),
            Some("machine".to_owned()),
            Some("login".to_owned()),
            Some("user".to_owned()),
            Some("effective_user".to_owned()),
        ];
        RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(vals),
            RAttrs {
                names: Some(names),
                ..RAttrs::default()
            },
        )))
    }

    /// Evaluates `Sys.which(names)` searching `PATH` via `VfsPort`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// Named `character` vector (`""` when executable is not found).
    ///
    /// # Errors
    /// Propagates non-character error.
    fn eval_sys_which(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let n_val = Self::arg_by_tag_or_pos(args, "names", 0)
            .ok_or_else(|| rt_err("argument \"names\" is missing, with no default"))?;
        if n_val.typeof_str() != "character" {
            return Err(rt_err("'names' is not a character vector").into());
        }
        let names = to_chr_vec(n_val).unwrap_or_default();
        let resolved: Vec<Option<String>> = names
            .iter()
            .map(|opt| {
                opt.as_ref().map(|nm| {
                    self.io_host
                        .env
                        .which(nm, self.io_host.vfs.as_ref())
                        .unwrap_or_default()
                })
            })
            .collect();
        Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(resolved),
            RAttrs {
                names: Some(names),
                ..RAttrs::default()
            },
        )))))
    }

    /// Evaluates `Sys.chmod(paths, mode = "0777", use_umask = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `invisible(logical(n))`.
    ///
    /// # Errors
    /// Propagates invalid octal mode or coercion errors.
    fn eval_sys_chmod(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let p_val = Self::arg_by_tag_or_pos(args, "paths", 0)
            .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
        let paths = to_chr_vec(p_val)?;
        let mode_oct = parse_single_octal_mode(Self::arg_by_tag_or_pos(args, "mode", 1), 0o777)?;
        let use_umask = opt_bool_arg(self, args, "use_umask", 2, true)?;
        let mut out = Vec::with_capacity(paths.len());
        for opt in paths {
            let ok = opt
                .filter(|s| !s.is_empty())
                .is_some_and(|p| self.io_host.vfs.chmod(&p, mode_oct, use_umask));
            out.push(RLogical::from_bool(ok));
        }
        Ok(EvalOutput::invis(RVal::lgl_vec(out)))
    }

    /// Evaluates `Sys.umask(mode = NA)` returning visible `"octmode"` on query (`NA`) and invisible previous `"octmode"` on update.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    ///
    /// # Returns
    /// `"octmode"` scalar [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid octal mode errors.
    fn eval_sys_umask(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mode_arg = Self::arg_by_tag_or_pos(args, "mode", 0);
        let is_query = match mode_arg {
            None | Some(RVal::MissingArg) => true,
            Some(v) if v.typeof_str() == "logical" => {
                to_lgl_vec(v)
                    .unwrap_or_default()
                    .first()
                    .copied()
                    .unwrap_or(RLogical::Na)
                    == RLogical::Na
            }
            Some(_) => false,
        };
        if is_query {
            let cur = i32::try_from(self.io_host.vfs.umask(None)).unwrap_or(0);
            let r_int = RInteger::from_finite_i32(cur).unwrap_or(RInteger::ZERO);
            Ok(EvalOutput::vis(make_octmode_rval(vec![r_int])))
        } else {
            let next = parse_single_octal_mode(mode_arg, 0o022)?;
            let prev = i32::try_from(self.io_host.vfs.umask(Some(next))).unwrap_or(0);
            let r_int = RInteger::from_finite_i32(prev).unwrap_or(RInteger::ZERO);
            Ok(EvalOutput::invis(make_octmode_rval(vec![r_int])))
        }
    }

    /// Evaluates `system2(command, args = character(), stdout = "", stderr = "", stdin = "", input = NULL, env = character(), wait = TRUE, timeout = 0)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID for warnings.
    ///
    /// # Returns
    /// Captured `character` vector when `stdout = TRUE` or `stderr = TRUE`, else `integer(1)` exit code.
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or process spawn / I/O errors.
    #[allow(clippy::too_many_lines)]
    fn eval_system2_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let command = opt_str_arg(args, "command", 0, "")?;
        if command.is_empty() {
            return Err(rt_err("non-empty 'command' required in system2").into());
        }
        let cmd_args: Vec<String> = Self::arg_by_tag_or_pos(args, "args", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .collect();

        let stdout_disp =
            StreamDisposition::parse(self, Self::arg_by_tag_or_pos(args, "stdout", 2))?;
        let stderr_disp =
            StreamDisposition::parse(self, Self::arg_by_tag_or_pos(args, "stderr", 3))?;
        let stdin_path = opt_str_arg(args, "stdin", 4, "")?;

        let stdin_bytes: Option<Vec<u8>> = if let Some(in_val) =
            Self::arg_by_tag_or_pos(args, "input", 5)
                .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            let mut joined = to_chr_vec(in_val)?
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect::<Vec<_>>()
                .join("\n");
            joined.push('\n');
            Some(joined.into_bytes())
        } else if !stdin_path.is_empty() {
            Some(self.io_host.vfs.read_file(&stdin_path)?)
        } else {
            None
        };

        let mut env_pairs = Vec::new();
        if let Some(ev) = Self::arg_by_tag_or_pos(args, "env", 6)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            for entry in to_chr_vec(ev)?.into_iter().flatten() {
                if let Some((k, v)) = entry.split_once('=') {
                    env_pairs.push((k.to_owned(), v.to_owned()));
                }
            }
        }

        let req = ProcessSpawnRequest {
            command,
            args: cmd_args,
            stdin_bytes,
            env_pairs,
            cwd: self.io_host.vfs.getcwd(),
        };
        let res = self.io_host.process.spawn_process(&req)?;
        self.finish_process_output(
            res.exit_code,
            &res.stdout,
            &res.stderr,
            &stdout_disp,
            &stderr_disp,
            env_id,
        )
    }

    /// Evaluates `system(command, intern = FALSE, ignore.stdout = FALSE, ignore.stderr = FALSE, wait = TRUE, input = NULL, timeout = 0)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID for warnings.
    ///
    /// # Returns
    /// Captured `character` lines when `intern = TRUE`, else `integer(1)` exit status.
    ///
    /// # Errors
    /// Propagates `E0908` on freestanding `WASM` or process errors.
    fn eval_system_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let command = opt_str_arg(args, "command", 0, "")?;
        let intern = opt_bool_arg(self, args, "intern", 1, false)?;
        let ignore_out = opt_bool_arg(self, args, "ignore.stdout", 2, false)?;
        let ignore_err = opt_bool_arg(self, args, "ignore.stderr", 3, false)?;
        let stdin_bytes = if let Some(in_val) = Self::arg_by_tag_or_pos(args, "input", 5)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            let mut s = to_chr_vec(in_val)?
                .into_iter()
                .map(Option::unwrap_or_default)
                .collect::<Vec<_>>()
                .join("\n");
            s.push('\n');
            Some(s.into_bytes())
        } else {
            None
        };
        let cwd = self.io_host.vfs.getcwd();
        let req = build_shell_command_request(&command, &cwd, stdin_bytes);
        let res = self.io_host.process.spawn_process(&req)?;
        let out_disp = if intern {
            StreamDisposition::Capture
        } else if ignore_out {
            StreamDisposition::Discard
        } else {
            StreamDisposition::Console
        };
        let err_disp = if ignore_err {
            StreamDisposition::Discard
        } else {
            StreamDisposition::Console
        };
        self.finish_process_output(
            res.exit_code,
            &res.stdout,
            &res.stderr,
            &out_disp,
            &err_disp,
            env_id,
        )
    }

    /// Routes child process `stdout`/`stderr` bytes according to `out_disp`/`err_disp` and builds the R return value.
    ///
    /// # Arguments
    /// * `exit_code` - Child exit code.
    /// * `out_bytes` - Child stdout payload.
    /// * `err_bytes` - Child stderr payload.
    /// * `out_disp` - Stdout routing policy.
    /// * `err_disp` - Stderr routing policy.
    /// * `env_id` - Caller environment ID for non-zero exit warnings.
    ///
    /// # Returns
    /// Captured `character` vector or `integer(1)` exit status.
    ///
    /// # Errors
    /// Propagates file write or warning handler errors.
    fn finish_process_output(
        &mut self,
        exit_code: i32,
        out_bytes: &[u8],
        err_bytes: &[u8],
        out_disp: &StreamDisposition,
        err_disp: &StreamDisposition,
        env_id: u32,
    ) -> FlowResult {
        let mut captured: Vec<Option<String>> = Vec::new();
        let mut returning_capture = false;

        match out_disp {
            StreamDisposition::Capture => {
                returning_capture = true;
                captured.extend(split_output_lines(out_bytes).into_iter().map(Some));
            }
            StreamDisposition::Console => {
                if !out_bytes.is_empty() {
                    self.emit_stdout_str(&String::from_utf8_lossy(out_bytes));
                }
            }
            StreamDisposition::File(p) => {
                self.io_host.vfs.write_file(p, out_bytes, false)?;
            }
            StreamDisposition::Discard => {}
        }

        match err_disp {
            StreamDisposition::Capture => {
                returning_capture = true;
                captured.extend(split_output_lines(err_bytes).into_iter().map(Some));
            }
            StreamDisposition::Console => {
                if !err_bytes.is_empty() {
                    let txt = String::from_utf8_lossy(err_bytes);
                    if !self.emit_message_str(&txt) {
                        self.emit_stdout_str(&txt);
                    }
                }
            }
            StreamDisposition::File(p) => {
                self.io_host.vfs.write_file(p, err_bytes, false)?;
            }
            StreamDisposition::Discard => {}
        }

        if returning_capture {
            let mut val = RVal::chr_vec(captured);
            if exit_code != 0 {
                let _ = val.attrs_mut(&mut self.cow_copies).map(|at| {
                    at.custom.insert(
                        "status".to_owned(),
                        RVal::scalar_int(
                            RInteger::from_finite_i32(exit_code).unwrap_or(RInteger::ONE),
                        ),
                    )
                });
                let msg = format!("running command had status {exit_code}");
                self.signal_warning(&msg, env_id)?;
            }
            Ok(EvalOutput::vis(val))
        } else {
            Ok(EvalOutput::vis(RVal::scalar_int(
                RInteger::from_finite_i32(exit_code).unwrap_or(RInteger::ONE),
            )))
        }
    }

    // ========================================================================
    // Section 3: Phase 6.4 Clean-Room `RDS` v3 & `RData` Builtins
    // ========================================================================

    /// Evaluates `serialize(object, connection, ascii = FALSE, xdr = TRUE, version = 3L, refhook = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID for `refhook` invocation.
    ///
    /// # Returns
    /// `raw` vector when `connection = NULL`, else `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates `E1305` unsupported version, `refhook`, or connection write errors.
    fn eval_serialize_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let con_opt = Self::arg_by_tag_or_pos(args, "connection", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();
        let ascii = parse_ascii_flag(self, Self::arg_by_tag_or_pos(args, "ascii", 2))?;
        let xdr = opt_bool_arg(self, args, "xdr", 3, true)?;
        let version = parse_rds_version_arg(Self::arg_by_tag_or_pos(args, "version", 4))?;
        let refhook = Self::arg_by_tag_or_pos(args, "refhook", 5)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();

        let format = if ascii {
            RdsWireFormat::Ascii
        } else if xdr {
            RdsWireFormat::Xdr
        } else {
            RdsWireFormat::NativeBinary
        };
        let mut exporter = RdsExportCtx::new(refhook, env_id);
        let root = exporter.export_val(self, &obj)?;
        let doc = RdsDocument {
            root,
            envs: exporter.envs,
        };
        let bytes = encode_rds(&doc, format, version, CompressionKind::None);

        let Some(con_val) = con_opt else {
            return Ok(EvalOutput::vis(RVal::raw_vec(bytes)));
        };
        let scoped = self.acquire_scoped_conn(&con_val, "wb")?;
        let res = self
            .connections
            .require_writable(scoped.id)
            .and_then(|wc| self.connections.write_bytes(wc, &bytes, &mut self.io_host));
        self.release_scoped_conn(scoped);
        res?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `unserialize(connection, refhook = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID for `refhook` invocation.
    ///
    /// # Returns
    /// Reconstructed [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `E1304` corrupt stream, `E1305` unsupported version, or connection errors.
    fn eval_unserialize_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let con_val = Self::arg_by_tag_or_pos(args, "connection", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"connection\" is missing, with no default"))?;
        let refhook = Self::arg_by_tag_or_pos(args, "refhook", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();
        let mut warns = Vec::new();
        let bytes = if con_val.typeof_str() == "raw" {
            to_raw_vec(&con_val, &mut warns).unwrap_or_default()
        } else {
            self.read_all_binary_from_conn_arg(&con_val)?
        };
        let doc = decode_rds(&bytes)?;
        let mut importer = RdsImportCtx::new(refhook, env_id);
        importer.hydrate_env_arena(self, &doc.envs)?;
        let val = importer.import_val(self, &doc.root)?;
        Ok(EvalOutput::vis(val))
    }

    /// Evaluates `saveRDS(object, file = "", ascii = FALSE, version = 3L, compress = TRUE, refhook = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates empty `'file'`, `E1305`, or write errors.
    fn eval_save_rds_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let obj = Self::arg_by_tag_or_pos(args, "object", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let file_val = Self::arg_by_tag_or_pos(args, "file", 1)
            .cloned()
            .ok_or_else(|| rt_err("'file' must be specified in saveRDS"))?;
        reject_empty_file_path(&file_val, "saveRDS")?;
        let ascii = parse_ascii_flag(self, Self::arg_by_tag_or_pos(args, "ascii", 2))?;
        let version = parse_rds_version_arg(Self::arg_by_tag_or_pos(args, "version", 3))?;
        let comp =
            parse_rds_compression_arg(self, Self::arg_by_tag_or_pos(args, "compress", 4), true)?;
        let refhook = Self::arg_by_tag_or_pos(args, "refhook", 5)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();

        let format = if ascii {
            RdsWireFormat::Ascii
        } else {
            RdsWireFormat::Xdr
        };
        let mut exporter = RdsExportCtx::new(refhook, env_id);
        let root = exporter.export_val(self, &obj)?;
        let doc = RdsDocument {
            root,
            envs: exporter.envs,
        };
        let bytes = encode_rds(&doc, format, version, comp);
        self.write_raw_rds_to_target(&file_val, &bytes)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `readRDS(file, refhook = NULL)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller environment ID.
    ///
    /// # Returns
    /// Reconstructed [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates file read, `E1304` corrupt stream, or `E1305` unsupported version errors.
    fn eval_read_rds_builtin(
        &mut self,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let file_val = Self::arg_by_tag_or_pos(args, "file", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
        reject_empty_file_path(&file_val, "readRDS")?;
        let refhook = Self::arg_by_tag_or_pos(args, "refhook", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .cloned();
        let bytes = self.read_all_binary_from_conn_arg(&file_val)?;
        let doc = decode_rds(&bytes)?;
        let mut importer = RdsImportCtx::new(refhook, env_id);
        importer.hydrate_env_arena(self, &doc.envs)?;
        let val = importer.import_val(self, &doc.root)?;
        Ok(EvalOutput::vis(val))
    }

    /// NSE special-form entrypoint for `save(..., list = character(), file, ascii = FALSE, version = 3L, envir = parent.frame(), compress = !ascii)`.
    ///
    /// Captures unquoted symbol/string names passed in `...` while evaluating named option arguments normally.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, RVal)` call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates missing binding, missing `file`, or `RDS` encoding errors.
    pub fn eval_save_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let reserved = [
            "list",
            "file",
            "ascii",
            "version",
            "envir",
            "compress",
            "compression_level",
            "eval.promises",
            "precheck",
        ];
        let mut nse_names: Vec<String> = Vec::new();
        let mut eval_opts: Vec<(Option<String>, RVal)> = Vec::new();
        for (tag, expr) in raw_args {
            if let Some(t) = tag.as_deref()
                && reserved.contains(&t)
            {
                let v = self.eval_expr(expr, env_id)?.value;
                eval_opts.push((Some(t.to_owned()), v));
            } else if let RVal::Symbol(sym) = expr {
                nse_names.push(sym.clone());
            } else {
                let v = self.eval_expr(expr, env_id)?.value;
                for s in to_chr_vec(&v)?.into_iter().flatten() {
                    nse_names.push(s);
                }
            }
        }
        self.eval_save_evaluated(&eval_opts, &nse_names, env_id)
    }

    /// Evaluates `save(...)` once unquoted `...` symbol names and option arguments have been separated.
    ///
    /// # Arguments
    /// * `opt_args` - Evaluated option arguments (`list`, `file`, `ascii`, `version`, `envir`, `compress`).
    /// * `nse_names` - Unquoted binding names captured from `...`.
    /// * `env_id` - Default `parent.frame()` environment ID.
    ///
    /// # Returns
    /// `invisible(NULL)`.
    ///
    /// # Errors
    /// Propagates missing `'file'`, unbound object names, or I/O errors.
    fn eval_save_evaluated(
        &mut self,
        opt_args: &[(Option<String>, RVal)],
        nse_names: &[String],
        env_id: u32,
    ) -> FlowResult {
        let mut all_names: Vec<String> = nse_names.to_vec();
        if let Some(lv) = Self::arg_by_tag_or_pos(opt_args, "list", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            for s in to_chr_vec(lv)?.into_iter().flatten() {
                all_names.push(s);
            }
        }
        let file_val = Self::arg_by_tag_or_pos(opt_args, "file", usize::MAX)
            .or_else(|| {
                if nse_names.is_empty() {
                    Self::arg_by_tag_or_pos(opt_args, "file", 1)
                } else {
                    None
                }
            })
            .cloned()
            .ok_or_else(|| rt_err("'file' must be specified in save()"))?;
        reject_empty_file_path(&file_val, "save")?;

        let ascii = parse_ascii_flag(self, Self::arg_by_tag_or_pos(opt_args, "ascii", usize::MAX))?;
        let version =
            parse_rds_version_arg(Self::arg_by_tag_or_pos(opt_args, "version", usize::MAX))?;
        let src_env = match Self::arg_by_tag_or_pos(opt_args, "envir", usize::MAX) {
            Some(RVal::Env(eid)) => *eid,
            None | Some(RVal::MissingArg) => env_id,
            Some(_) => return Err(rt_err("invalid 'envir' argument in save()").into()),
        };
        let comp = parse_rds_compression_arg(
            self,
            Self::arg_by_tag_or_pos(opt_args, "compress", usize::MAX),
            !ascii,
        )?;
        let format = if ascii {
            RdsWireFormat::Ascii
        } else {
            RdsWireFormat::Xdr
        };

        let mut exporter = RdsExportCtx::new(None, env_id);
        let mut named_objects: Vec<(String, RdsValue)> = Vec::with_capacity(all_names.len());
        for nm in &all_names {
            let Ok(val) = self.lookup_var(src_env, nm, false) else {
                return Err(rt_err(format!("object '{nm}' not found")).into());
            };
            let rds_node = exporter.export_val(self, &val)?;
            named_objects.push((nm.clone(), rds_node));
        }

        let bytes = encode_rdata(&named_objects, exporter.envs, format, version, comp);
        self.write_raw_rds_to_target(&file_val, &bytes)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `load(file, envir = parent.frame(), verbose = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated call arguments.
    /// * `env_id` - Caller lexical environment ID.
    ///
    /// # Returns
    /// `invisible(character)` vector of restored object names.
    ///
    /// # Errors
    /// Propagates file read, `E1304` corrupt `RData`, or `E1305` unsupported version errors.
    fn eval_load_builtin(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let file_val = Self::arg_by_tag_or_pos(args, "file", 0)
            .cloned()
            .ok_or_else(|| rt_err("argument \"file\" is missing, with no default"))?;
        reject_empty_file_path(&file_val, "load")?;
        let target_env = match Self::arg_by_tag_or_pos(args, "envir", 1) {
            None | Some(RVal::MissingArg) => env_id,
            Some(RVal::Env(eid)) => *eid,
            Some(_) => return Err(rt_err("invalid 'envir' argument in load()").into()),
        };
        let verbose = opt_bool_arg(self, args, "verbose", 2, false)?;

        let bytes = self.read_all_binary_from_conn_arg(&file_val)?;
        let (pairs, envs) = decode_rdata(&bytes)?;
        let mut importer = RdsImportCtx::new(None, env_id);
        importer.hydrate_env_arena(self, &envs)?;

        if verbose {
            self.emit_stdout_str("Loading objects:\n");
        }
        let mut loaded_names = Vec::with_capacity(pairs.len());
        for (nm, rds_val) in &pairs {
            let val = importer.import_val(self, rds_val)?;
            if verbose {
                self.emit_stdout_str(&format!("  {nm}\n"));
            }
            self.set_var(target_env, nm.clone(), val);
            loaded_names.push(Some(nm.clone()));
        }
        Ok(EvalOutput::invis(RVal::chr_vec(loaded_names)))
    }

    /// Reads all raw bytes from a filename string (without premature gzip stripping if connection, or direct `VfsPort::read_file`) or open binary connection.
    ///
    /// # Arguments
    /// * `target` - File path `character(1)` or `"connection"` [`RVal`].
    ///
    /// # Returns
    /// Raw byte vector.
    ///
    /// # Errors
    /// Propagates `VfsPort` or connection read errors.
    fn read_all_binary_from_conn_arg(&mut self, target: &RVal) -> RookResult<Vec<u8>> {
        if target.typeof_str() == "character" {
            let path = to_chr_vec(target)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .ok_or_else(|| rt_err("invalid 'file' argument"))?;
            return self.io_host.vfs.read_file(&path);
        }
        let scoped = self.acquire_scoped_conn(target, "rb")?;
        let res = self
            .connections
            .require_readable(scoped.id)
            .and_then(|rc| self.connections.read_bytes(rc, None, &mut self.io_host));
        self.release_scoped_conn(scoped);
        res
    }

    /// Writes already-framed `RDS` / `RData` `bytes` to a file path (directly via `VfsPort::write_file` to avoid double-gzipping `.rds.gz`) or writable connection.
    ///
    /// # Arguments
    /// * `target` - Destination path `character(1)` or `"connection"` [`RVal`].
    /// * `bytes` - Encoded `RDS` or `RData` payload.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates `VfsPort` or connection write errors.
    fn write_raw_rds_to_target(&mut self, target: &RVal, bytes: &[u8]) -> RookResult<()> {
        if target.typeof_str() == "character" {
            let path = to_chr_vec(target)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            return self.io_host.vfs.write_file(&path, bytes, false);
        }
        let scoped = self.acquire_scoped_conn(target, "wb")?;
        let res = self
            .connections
            .require_writable(scoped.id)
            .and_then(|wc| self.connections.write_bytes(wc, bytes, &mut self.io_host));
        self.release_scoped_conn(scoped);
        res
    }
}

// ============================================================================
// Section 4: Cyclic `Vm` <-> `RdsDocument` Graph Export & Import Engines
// ============================================================================

/// Stateful graph exporter translating `Vm` [`RVal`]s and cyclic lexical environments into [`RdsDocument`].
struct RdsExportCtx {
    /// Mapping from `Vm::envs` slot ID (`>= 3`) to `RdsDocument::envs` index.
    env_map: BTreeMap<u32, u32>,
    /// Exported user environments in discovery order.
    envs: Vec<RdsEnvDef>,
    /// Memoized `refhook` externalizations keyed by `Vm::envs` slot ID -> `(hook_id, key)`.
    hook_map: BTreeMap<u32, (u32, String)>,
    /// Next unique `PERSISTSXP` hook slot counter.
    next_hook_id: u32,
    /// Optional R `refhook` callable (`function(e) -> character(1) | NULL`).
    refhook: Option<RVal>,
    /// Caller environment ID used when invoking `refhook`.
    caller_env: u32,
}

impl RdsExportCtx {
    /// Creates an empty [`RdsExportCtx`].
    ///
    /// # Arguments
    /// * `refhook` - Optional `refhook` R callable.
    /// * `caller_env` - Caller environment ID.
    ///
    /// # Returns
    /// Initialized [`RdsExportCtx`].
    const fn new(refhook: Option<RVal>, caller_env: u32) -> Self {
        Self {
            env_map: BTreeMap::new(),
            envs: Vec::new(),
            hook_map: BTreeMap::new(),
            next_hook_id: 0,
            refhook,
            caller_env,
        }
    }

    /// Exports an [`RVal`] node into an [`RdsValue`], recording shared/cyclic environments in `self.envs`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `val` - Runtime value to serialize.
    ///
    /// # Returns
    /// Serialized [`RdsValue`].
    ///
    /// # Errors
    /// Propagates `refhook` callback or promise forcing errors.
    #[allow(clippy::too_many_lines)]
    fn export_val(&mut self, vm: &mut Vm, val: &RVal) -> FlowResult<RdsValue> {
        let is_chr = matches!(
            val,
            RVal::Atomic(vb) if matches!(vb.storage, AtomicStorage::Character(_))
        );
        let exported_attrs = match val.attrs() {
            Some(at) => self.export_attrs(vm, at, is_chr)?,
            None => RdsAttrs::default(),
        };
        match val {
            RVal::Null | RVal::ExternalPtr(_) | RVal::WeakRef(_) => Ok(RdsValue::Null),
            RVal::MissingArg => Ok(RdsValue::MissingArg),
            RVal::Symbol(s) => Ok(RdsValue::Symbol(s.clone())),
            RVal::Builtin(b) => Ok(RdsValue::Builtin(b.clone())),
            RVal::Env(eid) => Ok(RdsValue::Env(self.export_env_ref(vm, *eid)?)),
            RVal::CompactSeq(desc, mode, _) => Ok(RdsValue::CompactSeq {
                desc: *desc,
                is_double: *mode == CompactSeqMode::Double,
                attrs: exported_attrs,
            }),
            RVal::Atomic(vb) => match &vb.storage {
                AtomicStorage::Raw(v) => Ok(RdsValue::Raw(v.clone(), exported_attrs)),
                AtomicStorage::Logical(v) => Ok(RdsValue::Logical(v.clone(), exported_attrs)),
                AtomicStorage::Integer(v) => Ok(RdsValue::Integer(v.clone(), exported_attrs)),
                AtomicStorage::Double(v) => Ok(RdsValue::Double(v.clone(), exported_attrs)),
                AtomicStorage::Complex(v) => Ok(RdsValue::Complex(v.clone(), exported_attrs)),
                AtomicStorage::Character(_) => {
                    let enc_elems = extract_encoded_chr_vec(val).unwrap_or_default();
                    let pairs = enc_elems
                        .into_iter()
                        .map(|opt| opt.map(|el| (el.display_utf8(), el.effective_tag())))
                        .collect();
                    Ok(RdsValue::Character(pairs, exported_attrs))
                }
            },
            RVal::List(lb) => {
                let mut elems = Vec::with_capacity(lb.elems.len());
                for el in &lb.elems {
                    elems.push(self.export_val(vm, el)?);
                }
                Ok(RdsValue::List {
                    elems,
                    is_pairlist: lb.is_pairlist,
                    is_expr_vec: lb.is_expr_vec,
                    attrs: exported_attrs,
                })
            }
            RVal::Call(lc) => {
                let head = Box::new(self.export_val(vm, &lc.head)?);
                let mut args = Vec::with_capacity(lc.args.len());
                for (tag, a) in &lc.args {
                    args.push((tag.clone(), self.export_val(vm, a)?));
                }
                Ok(RdsValue::Call {
                    head,
                    args,
                    attrs: exported_attrs,
                })
            }
            RVal::Closure(cl) => {
                let mut formals = Vec::with_capacity(cl.params.len());
                for p in &cl.params {
                    let def = match &p.default_expr {
                        Some(e) => Some(self.export_val(vm, e)?),
                        None => None,
                    };
                    formals.push(RdsFormal {
                        name: p.name.clone(),
                        default_expr: def,
                        is_dots: p.is_dots,
                    });
                }
                let body = Box::new(self.export_val(vm, &cl.body)?);
                let env = self.export_env_ref(vm, cl.env_id)?;
                Ok(RdsValue::Closure {
                    formals,
                    body,
                    env,
                    attrs: exported_attrs,
                })
            }
            RVal::AltRep(ab) => {
                if let Some(state) = ab.vec.backing.serialize_state()? {
                    return Ok(RdsValue::AltRepState {
                        package_name: ab.vec.package_name.clone(),
                        class_name: ab.vec.class_name.clone(),
                        state,
                        attrs: exported_attrs,
                    });
                }
                let mat = crate::coerce::materialize_altrep_to_atomic(ab)?;
                self.export_val(vm, &mat)
            }
            RVal::S4(sb) => {
                let mut slots = Vec::with_capacity(sb.slots.len());
                for (k, v) in &sb.slots {
                    slots.push((k.clone(), self.export_val(vm, v)?));
                }
                Ok(RdsValue::S4 {
                    class_name: sb.class_name.clone(),
                    package_name: None,
                    slots,
                })
            }
        }
    }

    /// Exports an [`RAttrs`] bundle into [`RdsAttrs`], optionally stripping [`HIDDEN_ENC_ATTR_KEY`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `attrs` - Source [`RAttrs`].
    /// * `strip_hidden_enc` - `true` on `Character` vectors whose encoding is carried natively in `CHARSXP`.
    ///
    /// # Returns
    /// Converted [`RdsAttrs`].
    ///
    /// # Errors
    /// Propagates custom attribute value export errors.
    fn export_attrs(
        &mut self,
        vm: &mut Vm,
        attrs: &RAttrs,
        strip_hidden_enc: bool,
    ) -> FlowResult<RdsAttrs> {
        let mut custom = Vec::new();
        for (k, v) in &attrs.custom {
            if strip_hidden_enc && k == HIDDEN_ENC_ATTR_KEY {
                continue;
            }
            custom.push((k.clone(), self.export_val(vm, v)?));
        }
        Ok(RdsAttrs {
            names: attrs.names.clone(),
            dim: attrs.dim.clone(),
            dimnames: attrs.dimnames.clone(),
            class: attrs.class.clone(),
            custom,
        })
    }

    /// Exports a lexical environment `eid` into an [`RdsEnvRef`], breaking cycles via pre-body slot reservation.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `eid` - Environment ID in `Vm::envs`.
    ///
    /// # Returns
    /// [`RdsEnvRef`].
    ///
    /// # Errors
    /// Propagates `refhook` errors.
    #[allow(clippy::too_many_lines)]
    fn export_env_ref(&mut self, vm: &mut Vm, eid: u32) -> FlowResult<RdsEnvRef> {
        match eid {
            Vm::EMPTY_ENV => return Ok(RdsEnvRef::EmptyEnv),
            Vm::BASE_ENV => return Ok(RdsEnvRef::BaseEnv),
            Vm::GLOBAL_ENV => return Ok(RdsEnvRef::GlobalEnv),
            _ if Some(eid) == vm.namespaces.base_ns_env_id => return Ok(RdsEnvRef::BaseEnv),
            _ => {}
        }
        if let Some((hid, key)) = self.hook_map.get(&eid) {
            return Ok(RdsEnvRef::PersistentHook {
                hook_id: *hid,
                key: key.clone(),
            });
        }
        if let Some(hook_fn) = self.refhook.clone() {
            let hook_out = vm
                .invoke_evaluated_callable(hook_fn, vec![(None, RVal::Env(eid))], self.caller_env)?
                .value;
            if !matches!(hook_out, RVal::Null) {
                if hook_out.typeof_str() != "character" || hook_out.r_len_u64() != 1 {
                    return Err(rt_err(
                        "refhook function must return NULL or a character(1) string",
                    )
                    .into());
                }
                let key = to_chr_vec(&hook_out)
                    .unwrap_or_default()
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("refhook returned NA_character_"))?;
                let hid = self.next_hook_id;
                self.next_hook_id = self.next_hook_id.saturating_add(1);
                self.hook_map.insert(eid, (hid, key.clone()));
                return Ok(RdsEnvRef::PersistentHook { hook_id: hid, key });
            }
        }
        if let Some(&existing_idx) = self.env_map.get(&eid) {
            return Ok(RdsEnvRef::UserEnv(existing_idx));
        }

        let new_idx = u32::try_from(self.envs.len()).unwrap_or(0);
        self.env_map.insert(eid, new_idx);
        self.envs.push(RdsEnvDef {
            locked: false,
            parent: RdsEnvRef::GlobalEnv,
            bindings: Vec::new(),
            attrs: RdsAttrs::default(),
        });

        let (is_locked, env_attrs_clone, parent_opt, raw_slots): (
            bool,
            RAttrs,
            Option<u32>,
            Vec<(String, VarSlot)>,
        ) = vm
            .envs
            .get(usize::try_from(eid).unwrap_or(usize::MAX))
            .map_or_else(
                || (false, RAttrs::default(), Some(Vm::GLOBAL_ENV), Vec::new()),
                |slot| {
                    (
                        slot.is_locked,
                        slot.env_attrs.clone(),
                        slot.parent,
                        slot.bindings
                            .iter()
                            .map(|(k, v)| (k.clone(), v.clone()))
                            .collect(),
                    )
                },
            );

        let exported_env_attrs = self.export_attrs(vm, &env_attrs_clone, false)?;
        let parent_ref = self.export_env_ref(vm, parent_opt.unwrap_or(Vm::EMPTY_ENV))?;
        let mut exported_bindings = Vec::with_capacity(raw_slots.len());
        for (sym, vslot) in raw_slots {
            match vslot {
                VarSlot::Eager(v) => {
                    exported_bindings.push((sym, self.export_val(vm, &v)?));
                }
                VarSlot::Promise { pid, .. } => {
                    let forced = vm.force_promise(pid)?;
                    exported_bindings.push((sym, self.export_val(vm, &forced)?));
                }
                VarSlot::ActiveBinding { func, .. } => {
                    let computed = vm.invoke_evaluated_callable(func, Vec::new(), eid)?.value;
                    exported_bindings.push((sym, self.export_val(vm, &computed)?));
                }
                VarSlot::Missing => {
                    exported_bindings.push((sym, RdsValue::MissingArg));
                }
                VarSlot::Dots(_) => {}
            }
        }
        let _ = self
            .envs
            .get_mut(usize::try_from(new_idx).unwrap_or(usize::MAX))
            .map(|target_def| {
                target_def.locked = is_locked;
                target_def.parent = parent_ref;
                target_def.bindings = exported_bindings;
                target_def.attrs = exported_env_attrs;
            });
        Ok(RdsEnvRef::UserEnv(new_idx))
    }
}

/// Extracts a shared reference to the [`RdsAttrs`] of `rv` when present.
///
/// # Arguments
/// * `rv` - Decoded [`RdsValue`].
///
/// # Returns
/// `Some(&RdsAttrs)` for value variants carrying attributes, else `None`.
const fn rds_val_attrs(rv: &RdsValue) -> Option<&RdsAttrs> {
    match rv {
        RdsValue::Raw(_, a)
        | RdsValue::Logical(_, a)
        | RdsValue::Integer(_, a)
        | RdsValue::Double(_, a)
        | RdsValue::Complex(_, a)
        | RdsValue::Character(_, a) => Some(a),
        RdsValue::List { attrs, .. }
        | RdsValue::Call { attrs, .. }
        | RdsValue::CompactSeq { attrs, .. }
        | RdsValue::Closure { attrs, .. }
        | RdsValue::AltRepState { attrs, .. } => Some(attrs),
        RdsValue::Null
        | RdsValue::MissingArg
        | RdsValue::Symbol(_)
        | RdsValue::Builtin(_)
        | RdsValue::Env(_)
        | RdsValue::S4 { .. } => None,
    }
}

/// Stateful graph importer reconstructing [`RVal`]s and cyclic [`Vm::envs`] frames from [`RdsDocument`].
struct RdsImportCtx {
    /// Pre-allocated `Vm::envs` IDs corresponding `1:1` with `RdsDocument::envs`.
    allocated_envs: Vec<u32>,
    /// Memoized values returned by `refhook(key)` keyed by `hook_id`.
    restored_hooks: BTreeMap<u32, RVal>,
    /// Optional R `refhook` restoration callable (`function(key) -> env`).
    refhook: Option<RVal>,
    /// Caller environment ID used when invoking `refhook`.
    caller_env: u32,
}

impl RdsImportCtx {
    /// Creates an [`RdsImportCtx`].
    ///
    /// # Arguments
    /// * `refhook` - Optional `refhook` callable.
    /// * `caller_env` - Caller environment ID.
    ///
    /// # Returns
    /// Initialized [`RdsImportCtx`].
    const fn new(refhook: Option<RVal>, caller_env: u32) -> Self {
        Self {
            allocated_envs: Vec::new(),
            restored_hooks: BTreeMap::new(),
            refhook,
            caller_env,
        }
    }

    /// Pre-allocates and populates all user environments in `defs` so cyclic references resolve cleanly.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `defs` - Decoded [`RdsEnvDef`] slice.
    ///
    /// # Errors
    /// Propagates `refhook` errors.
    fn hydrate_env_arena(&mut self, vm: &mut Vm, defs: &[RdsEnvDef]) -> FlowResult<()> {
        self.allocated_envs.clear();
        for _ in defs {
            self.allocated_envs.push(vm.alloc_env(Some(Vm::GLOBAL_ENV)));
        }
        let ids = self.allocated_envs.clone();
        for (vm_eid, def) in ids.into_iter().zip(defs) {
            let parent_eid = self.resolve_env_id(vm, &def.parent)?;
            let restored_attrs = self.import_attrs(vm, &def.attrs)?;
            for (sym, rval_def) in &def.bindings {
                let imported = self.import_val(vm, rval_def)?;
                vm.set_var(vm_eid, sym.clone(), imported);
            }
            let _ = vm
                .envs
                .get_mut(usize::try_from(vm_eid).unwrap_or(usize::MAX))
                .map(|slot| {
                    slot.parent = Some(parent_eid);
                    slot.is_locked = def.locked;
                    slot.env_attrs = restored_attrs;
                });
        }
        Ok(())
    }

    /// Resolves an [`RdsEnvRef`] into a `Vm::envs` slot ID.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `eref` - Serialized environment reference.
    ///
    /// # Returns
    /// Environment ID in `Vm::envs`.
    ///
    /// # Errors
    /// Returns error if a `PersistentHook` is encountered without a `refhook` or `refhook` does not return an environment.
    fn resolve_env_id(&mut self, vm: &mut Vm, eref: &RdsEnvRef) -> FlowResult<u32> {
        match eref {
            RdsEnvRef::EmptyEnv => Ok(Vm::EMPTY_ENV),
            RdsEnvRef::BaseEnv => Ok(Vm::BASE_ENV),
            RdsEnvRef::GlobalEnv => Ok(Vm::GLOBAL_ENV),
            RdsEnvRef::UserEnv(idx) => Ok(self
                .allocated_envs
                .get(usize::try_from(*idx).unwrap_or(usize::MAX))
                .copied()
                .unwrap_or(Vm::EMPTY_ENV)),
            RdsEnvRef::PersistentHook { hook_id, key } => {
                let restored = self.resolve_hook_val(vm, *hook_id, key)?;
                match restored {
                    RVal::Env(eid) => Ok(eid),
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
                    | RVal::S4(_)
                    | RVal::ExternalPtr(_)
                    | RVal::WeakRef(_) => Err(rt_err(
                        "refhook did not return an environment during unserialize",
                    )
                    .into()),
                }
            }
        }
    }

    /// Invokes (and memoizes by `hook_id`) `self.refhook` on `key`.
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `hook_id` - Deduplication slot ID.
    /// * `key` - External reference string.
    ///
    /// # Returns
    /// Restored [`RVal`].
    ///
    /// # Errors
    /// Returns error if `self.refhook` is `None` or invocation fails.
    fn resolve_hook_val(&mut self, vm: &mut Vm, hook_id: u32, key: &str) -> FlowResult<RVal> {
        if let Some(existing) = self.restored_hooks.get(&hook_id) {
            return Ok(existing.clone());
        }
        let Some(hook_fn) = self.refhook.clone() else {
            return Err(
                rt_err("cannot restore persistent reference without 'refhook' function").into(),
            );
        };
        let val = vm
            .invoke_evaluated_callable(
                hook_fn,
                vec![(None, RVal::scalar_str(key))],
                self.caller_env,
            )?
            .value;
        self.restored_hooks.insert(hook_id, val.clone());
        Ok(val)
    }

    /// Reconstructs an [`RVal`] from a decoded [`RdsValue`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `rv` - Decoded [`RdsValue`].
    ///
    /// # Returns
    /// Runtime [`RVal`].
    ///
    /// # Errors
    /// Propagates `refhook` or nested conversion errors.
    #[allow(clippy::too_many_lines)]
    fn import_val(&mut self, vm: &mut Vm, rv: &RdsValue) -> FlowResult<RVal> {
        let imported_attrs = match rds_val_attrs(rv) {
            Some(a) => self.import_attrs(vm, a)?,
            None => RAttrs::default(),
        };
        match rv {
            RdsValue::Null => Ok(RVal::Null),
            RdsValue::MissingArg => Ok(RVal::MissingArg),
            RdsValue::Symbol(s) => Ok(RVal::Symbol(s.clone())),
            RdsValue::Builtin(b) => Ok(RVal::Builtin(b.clone())),
            RdsValue::Env(RdsEnvRef::PersistentHook { hook_id, key }) => {
                self.resolve_hook_val(vm, *hook_id, key)
            }
            RdsValue::Env(RdsEnvRef::EmptyEnv) => Ok(RVal::Env(Vm::EMPTY_ENV)),
            RdsValue::Env(RdsEnvRef::BaseEnv) => Ok(RVal::Env(Vm::BASE_ENV)),
            RdsValue::Env(RdsEnvRef::GlobalEnv) => Ok(RVal::Env(Vm::GLOBAL_ENV)),
            RdsValue::Env(RdsEnvRef::UserEnv(idx)) => Ok(RVal::Env(
                self.allocated_envs
                    .get(usize::try_from(*idx).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(Vm::EMPTY_ENV),
            )),
            RdsValue::Raw(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Raw(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Logical(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Logical(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Integer(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Double(v, _) => {
                let no_na = v.iter().all(|d| !d.is_na_real());
                Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(v.clone()),
                    imported_attrs,
                    no_na,
                ))))
            }
            RdsValue::Complex(v, _) => Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(v.clone()),
                imported_attrs,
            )))),
            RdsValue::Character(items, _) => {
                let enc_elems: Vec<Option<EncodedStringElem>> = items
                    .iter()
                    .map(|opt| {
                        opt.as_ref().map(|(txt, tag)| {
                            if *tag == EncodingTag::NativeUtf8 || *tag == EncodingTag::Utf8 {
                                EncodedStringElem::from_utf8_str(txt)
                            } else {
                                EncodedStringElem::from_bytes_and_tag(txt.as_bytes().to_vec(), *tag)
                            }
                        })
                    })
                    .collect();
                Ok(build_encoded_chr_rval(enc_elems, imported_attrs))
            }
            RdsValue::List {
                elems,
                is_pairlist,
                is_expr_vec,
                ..
            } => {
                let mut out_elems = Vec::with_capacity(elems.len());
                for el in elems {
                    out_elems.push(self.import_val(vm, el)?);
                }
                Ok(RVal::List(Rc::new(ListBox {
                    elems: out_elems,
                    is_pairlist: *is_pairlist,
                    is_expr_vec: *is_expr_vec,
                    attrs: imported_attrs,
                })))
            }
            RdsValue::Call { head, args, .. } => {
                let h = self.import_val(vm, head)?;
                let mut out_args = Vec::with_capacity(args.len());
                for (tag, expr) in args {
                    out_args.push((tag.clone(), self.import_val(vm, expr)?));
                }
                Ok(RVal::Call(Rc::new(LangCall {
                    head: h,
                    args: out_args,
                    attrs: imported_attrs,
                })))
            }
            RdsValue::Closure {
                formals,
                body,
                env,
                attrs: _,
            } => {
                let mut params = Vec::with_capacity(formals.len());
                for f in formals {
                    let def_expr = match &f.default_expr {
                        Some(e) => Some(self.import_val(vm, e)?),
                        None => None,
                    };
                    params.push(FormalSpec {
                        name: f.name.clone(),
                        default_expr: def_expr,
                        is_dots: f.is_dots,
                    });
                }
                let body_val = self.import_val(vm, body)?;
                let env_id = self.resolve_env_id(vm, env)?;
                let cid = vm.next_id;
                vm.next_id = vm.next_id.saturating_add(1);
                let env_gen = vm
                    .env_generations
                    .get(usize::try_from(env_id).unwrap_or(usize::MAX))
                    .copied()
                    .unwrap_or(0);
                let mut cl = ClosureVal::new_with_upvalues(
                    cid,
                    params,
                    body_val,
                    EnvGenId::new(env_id, env_gen),
                    vm.base_guard_epoch,
                    &[],
                );
                if vm.base_guard_epoch != crate::fast_plan::BaseGuardEpoch::INITIAL {
                    cl.fast_plan = None;
                }
                cl.attrs = imported_attrs;
                Ok(RVal::Closure(Rc::new(cl)))
            }
            RdsValue::S4 {
                class_name, slots, ..
            } => {
                let mut map = BTreeMap::new();
                for (k, v) in slots {
                    map.insert(k.clone(), self.import_val(vm, v)?);
                }
                Ok(RVal::S4(Rc::new(S4Box {
                    class_name: class_name.clone(),
                    slots: map,
                })))
            }
            RdsValue::CompactSeq {
                desc, is_double, ..
            } => {
                let mode = if *is_double {
                    CompactSeqMode::Double
                } else {
                    CompactSeqMode::Integer
                };
                Ok(RVal::CompactSeq(*desc, mode, Rc::new(imported_attrs)))
            }
            RdsValue::AltRepState {
                package_name,
                class_name,
                state,
                ..
            } => {
                let vec = vm
                    .altrep_registry
                    .try_deserialize(package_name, class_name, state)?
                    .ok_or_else(|| {
                        rt_err(format!(
                            "unregistered AltRep class '{package_name}::{class_name}' during RDS unserialize"
                        ))
                    })?;
                Ok(RVal::AltRep(Rc::new(crate::value::AltRepBox {
                    vec,
                    attrs: imported_attrs,
                })))
            }
        }
    }

    /// Reconstructs [`RAttrs`] from [`RdsAttrs`].
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `a` - Serialized [`RdsAttrs`].
    ///
    /// # Returns
    /// Runtime [`RAttrs`].
    ///
    /// # Errors
    /// Propagates custom attribute value import errors.
    fn import_attrs(&mut self, vm: &mut Vm, a: &RdsAttrs) -> FlowResult<RAttrs> {
        let mut custom = BTreeMap::new();
        for (k, v) in &a.custom {
            custom.insert(k.clone(), self.import_val(vm, v)?);
        }
        Ok(RAttrs {
            names: a.names.clone(),
            dim: a.dim.clone(),
            dimnames: a.dimnames.clone(),
            class: a.class.clone(),
            custom,
        })
    }
}

// ============================================================================
// Section 5: Pure Path, Glob, Octmode, Subprocess, & Option Parsing Helpers
// ============================================================================

/// Child stream routing policy for `system2` and `system`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamDisposition {
    /// Emit child output to session stdout / message sink (`""`).
    Console,
    /// Capture child output lines into the returned R `character` vector (`TRUE`).
    Capture,
    /// Discard child output (`FALSE` or `NULL`).
    Discard,
    /// Redirect child output into a VFS file path (`"out.txt"`).
    File(
        /// Destination file path.
        String,
    ),
}

impl StreamDisposition {
    /// Parses a `stdout` or `stderr` argument (`""`, `TRUE`, `FALSE`, `NULL`, or filename).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`].
    /// * `arg` - Optional argument [`RVal`].
    ///
    /// # Returns
    /// Parsed [`StreamDisposition`].
    ///
    /// # Errors
    /// Propagates coercion errors.
    fn parse(vm: &Vm, arg: Option<&RVal>) -> FlowResult<Self> {
        match arg {
            None | Some(RVal::MissingArg) => Ok(Self::Console),
            Some(RVal::Null) => Ok(Self::Discard),
            Some(v) if v.typeof_str() == "logical" => {
                if vm.eval_scalar_cond(v)? {
                    Ok(Self::Capture)
                } else {
                    Ok(Self::Discard)
                }
            }
            Some(v) => {
                let s = to_chr_vec(v)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                if s.is_empty() {
                    Ok(Self::Console)
                } else {
                    Ok(Self::File(s))
                }
            }
        }
    }
}

/// Evaluates `file.path(..., fsep = .Platform$file.sep)` with standard R vector recycling.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
///
/// # Returns
/// Joined `character` vector [`EvalOutput`].
///
/// # Errors
/// Propagates character coercion errors.
fn eval_file_path_builtin(args: &[(Option<String>, RVal)]) -> FlowResult {
    let mut fsep = "/".to_owned();
    let mut parts: Vec<Vec<Option<String>>> = Vec::new();
    for (tag, val) in args {
        if tag.as_deref() == Some("fsep") {
            fsep = to_chr_vec(val)?
                .first()
                .cloned()
                .flatten()
                .unwrap_or_else(|| "/".to_owned());
        } else if !matches!(val, RVal::MissingArg) {
            parts.push(to_chr_vec(val)?);
        }
    }
    if parts.is_empty() || parts.iter().any(Vec::is_empty) {
        return Ok(EvalOutput::vis(RVal::chr_vec(Vec::new())));
    }
    let max_len = parts.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::with_capacity(max_len);
    for idx in 0..max_len {
        let mut segs = Vec::with_capacity(parts.len());
        for col in &parts {
            let elem = col
                .get(idx.checked_rem(col.len()).unwrap_or(0))
                .and_then(Option::as_deref)
                .unwrap_or("NA");
            segs.push(elem);
        }
        out.push(Some(segs.join(&fsep)));
    }
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}

/// Expands a leading `~`, `~/...`, or `~\...` using `home` without resolving relative paths.
///
/// # Arguments
/// * `raw` - Raw user path string.
/// * `home` - Session home directory.
///
/// # Returns
/// Expanded path string.
fn expand_tilde_only(raw: &str, home: &str) -> String {
    if raw == "~" {
        home.to_owned()
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        format!("{home}/{rest}")
    } else {
        raw.to_owned()
    }
}

/// Splits a path into `(dirname, basename)` following R's trailing-slash and root conventions.
///
/// # Arguments
/// * `raw` - Input path string.
///
/// # Returns
/// Pair `(dirname_str, basename_str)`.
fn split_dir_and_base(raw: &str) -> (String, String) {
    if raw.is_empty() {
        return (String::new(), String::new());
    }
    let unified = raw.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if trimmed.is_empty() {
        return ("/".to_owned(), String::new());
    }
    if trimmed.len() == 2 && trimmed.as_bytes().get(1) == Some(&b':') {
        return (format!("{trimmed}/"), String::new());
    }
    match trimmed.rfind('/') {
        None => (".".to_owned(), trimmed.to_owned()),
        Some(0) => ("/".to_owned(), trimmed.get(1..).unwrap_or("").to_owned()),
        Some(pos) => {
            let dir_part = trimmed.get(..pos).unwrap_or(".");
            let base_part = trimmed.get(pos.saturating_add(1)..).unwrap_or("");
            let dir_norm = if dir_part.len() == 2 && dir_part.as_bytes().get(1) == Some(&b':') {
                format!("{dir_part}/")
            } else {
                normalize_lexical_path(dir_part)
            };
            (dir_norm, base_part.to_owned())
        }
    }
}

/// Flattens variadic character arguments from `args`, skipping named options listed in `skip_tags`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `skip_tags` - Option parameter names to exclude from `...`.
///
/// # Returns
/// Flattened `Vec<Option<String>>`.
///
/// # Errors
/// Propagates character coercion errors.
fn flatten_variadic_paths(
    args: &[(Option<String>, RVal)],
    skip_tags: &[&str],
) -> RookResult<Vec<Option<String>>> {
    let mut out = Vec::new();
    for (tag, val) in args {
        if let Some(t) = tag.as_deref()
            && skip_tags.contains(&t)
        {
            continue;
        }
        if matches!(val, RVal::MissingArg) {
            continue;
        }
        out.extend(to_chr_vec(val)?);
    }
    Ok(out)
}

/// Copies a single file or directory tree from `src` to `dst` in `vfs`.
///
/// # Arguments
/// * `vfs` - Mutable [`VfsPort`].
/// * `src` - Source path.
/// * `dst` - Destination file or directory path.
/// * `overwrite` - Overwrite existing files flag.
/// * `recursive` - Copy directories recursively flag.
/// * `into_dest_dir` - `true` when `dst` is an existing target container directory.
///
/// # Returns
/// `true` on success.
fn copy_entry_vfs(
    vfs: &mut dyn VfsPort,
    src: &str,
    dst: &str,
    overwrite: bool,
    recursive: bool,
    into_dest_dir: bool,
) -> bool {
    let Some(meta) = vfs.metadata(src) else {
        return false;
    };
    let effective_dst = if into_dest_dir {
        let (_, base) = split_dir_and_base(src);
        if base.is_empty() {
            return false;
        }
        join_display_path(dst, &base, true)
    } else {
        dst.to_owned()
    };
    if !meta.is_dir {
        return vfs.copy_file(src, &effective_dst, overwrite);
    }
    if !recursive {
        return false;
    }
    if vfs.metadata(&effective_dst).is_none()
        && !vfs.create_dir(&effective_dst, true, meta.mode_octal)
    {
        return false;
    }
    let mut all_ok = true;
    for (child_name, _) in vfs.list_dir(src) {
        let child_src = join_display_path(src, &child_name, true);
        let child_dst = join_display_path(&effective_dst, &child_name, true);
        if !copy_entry_vfs(vfs, &child_src, &child_dst, overwrite, true, false) {
            all_ok = false;
        }
    }
    all_ok
}

/// Wraps an integer vector in S3 `class = "octmode"`.
///
/// # Arguments
/// * `ints` - Raw mode integers.
///
/// # Returns
/// `"octmode"` [`RVal`].
fn make_octmode_rval(ints: Vec<RInteger>) -> RVal {
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(ints),
        RAttrs {
            class: Some(vec!["octmode".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Formats an `"octmode"` integer vector as 3-digit octal strings (`format.octmode` / `as.character.octmode`).
///
/// # Arguments
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `character` vector [`EvalOutput`].
///
/// # Errors
/// Propagates integer coercion errors.
fn eval_format_octmode(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut warns = Vec::new();
    let ints = to_int_vec(x, &mut warns)?;
    let strs = ints
        .into_iter()
        .map(|i| {
            i.to_finite_i32()
                .and_then(|v| u32::try_from(v).ok())
                .map(|u| format!("{u:03o}"))
        })
        .collect();
    Ok(EvalOutput::vis(RVal::chr_vec(strs)))
}

/// Parses an octal mode argument (`"0755"` character or `"octmode"`/integer scalar) into a 9-bit `u32`.
///
/// # Arguments
/// * `arg` - Optional mode [`RVal`].
/// * `default_oct` - Fallback octal mask (`0o777`).
///
/// # Returns
/// Parsed `u32` octal mask.
///
/// # Errors
/// Returns runtime error on malformed octal text.
fn parse_single_octal_mode(arg: Option<&RVal>, default_oct: u32) -> FlowResult<u32> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(default_oct);
    };
    if v.typeof_str() == "character" {
        let s = to_chr_vec(v)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("invalid octal mode string"))?;
        return u32::from_str_radix(s.trim(), 8)
            .map(|m| m & 0o777)
            .map_err(|_| rt_err(format!("invalid octal mode '{s}'")).into());
    }
    let mut warns = Vec::new();
    let iv = to_int_vec(v, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| rt_err("invalid integer octal mode"))?;
    let u = u32::try_from(iv).map_err(|_| rt_err("negative octal mode"))?;
    Ok(u & 0o777)
}

/// Joins `root` and `rel` for `list.files` / `list.dirs` display when `full_names == true`.
///
/// # Arguments
/// * `root` - Root directory string.
/// * `rel` - Relative child path.
/// * `full_names` - Whether to prepend `root`.
///
/// # Returns
/// Display path string.
fn join_display_path(root: &str, rel: &str, full_names: bool) -> String {
    if !full_names {
        return rel.to_owned();
    }
    if root == "/" {
        format!("/{rel}")
    } else {
        format!("{}/{rel}", root.trim_end_matches('/'))
    }
}

/// Subdirectory recursion policy for `list.files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DirWalkDepth {
    /// Inspect immediate directory entries only (`recursive = FALSE`).
    Shallow,
    /// Descend recursively, emitting regular files only (`recursive = TRUE, include.dirs = FALSE`).
    RecursiveFilesOnly,
    /// Descend recursively, emitting both subdirectories and files (`recursive = TRUE, include.dirs = TRUE`).
    RecursiveWithDirs,
}

/// Traversal configuration for [`collect_files_under`].
#[derive(Debug, Clone, Copy)]
struct WalkFilesOpts {
    /// Include hidden dotfiles (`all.files`).
    all_files: bool,
    /// Directory recursion and directory-inclusion policy.
    recursion: DirWalkDepth,
    /// Prepend root directory (`full.names`).
    full_names: bool,
}

/// Recursively enumerates matching files under `root/rel_prefix` for `list.files`.
///
/// # Arguments
/// * `vfs` - Active [`VfsPort`].
/// * `root` - Base search directory.
/// * `rel_prefix` - Current relative subdirectory prefix.
/// * `opts` - [`WalkFilesOpts`].
/// * `pattern` - Optional compiled regex filter on entry basenames.
/// * `out` - Destination path accumulator.
fn collect_files_under(
    vfs: &dyn VfsPort,
    root: &str,
    rel_prefix: &str,
    opts: WalkFilesOpts,
    pattern: Option<&rook_rt::CompiledPattern>,
    out: &mut Vec<String>,
) {
    let dir_to_scan = if rel_prefix.is_empty() {
        root.to_owned()
    } else {
        join_display_path(root, rel_prefix, true)
    };
    for (name, is_dir) in vfs.list_dir(&dir_to_scan) {
        if !opts.all_files && name.starts_with('.') {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name.clone()
        } else {
            format!("{rel_prefix}/{name}")
        };
        let matches_pat = pattern.is_none_or(|rx| rx.is_match(&name));
        if is_dir {
            let emit_dir = matches!(
                opts.recursion,
                DirWalkDepth::Shallow | DirWalkDepth::RecursiveWithDirs
            );
            if emit_dir && matches_pat {
                out.push(join_display_path(root, &rel, opts.full_names));
            }
            if opts.recursion != DirWalkDepth::Shallow {
                collect_files_under(vfs, root, &rel, opts, pattern, out);
            }
        } else if matches_pat {
            out.push(join_display_path(root, &rel, opts.full_names));
        }
    }
}

/// Recursively enumerates subdirectories under `root/rel_prefix` for `list.dirs`.
///
/// # Arguments
/// * `vfs` - Active [`VfsPort`].
/// * `root` - Base search directory.
/// * `rel_prefix` - Current relative subdirectory prefix.
/// * `full_names` - Whether to prepend `root`.
/// * `recursive` - Whether to descend beyond immediate children.
/// * `out` - Destination directory accumulator.
fn collect_dirs_under(
    vfs: &dyn VfsPort,
    root: &str,
    rel_prefix: &str,
    full_names: bool,
    recursive: bool,
    out: &mut Vec<String>,
) {
    let dir_to_scan = if rel_prefix.is_empty() {
        root.to_owned()
    } else {
        join_display_path(root, rel_prefix, true)
    };
    for (name, is_dir) in vfs.list_dir(&dir_to_scan) {
        if !is_dir {
            continue;
        }
        let rel = if rel_prefix.is_empty() {
            name
        } else {
            format!("{rel_prefix}/{name}")
        };
        out.push(join_display_path(root, &rel, full_names));
        if recursive {
            collect_dirs_under(vfs, root, &rel, full_names, true, out);
        }
    }
}

/// Returns `true` when `s` contains POSIX glob metacharacters (`*`, `?`, `[`).
///
/// # Arguments
/// * `s` - Candidate path pattern.
///
/// # Returns
/// `true` if glob expansion is required.
fn has_glob_meta(s: &str) -> bool {
    s.chars().any(|c| matches!(c, '*' | '?' | '['))
}

/// Expands a POSIX wildcard path `pattern` segment-by-segment against `vfs` (`Sys.glob`, `unlink`).
///
/// # Arguments
/// * `vfs` - Active [`VfsPort`].
/// * `pattern` - Wildcard path pattern.
/// * `dirmark` - Append `'/'` to matched directories when `true`.
///
/// # Returns
/// Vector of existing matched paths.
fn expand_glob_pattern(vfs: &dyn VfsPort, pattern: &str, dirmark: bool) -> Vec<String> {
    let unified = pattern.replace('\\', "/");
    let is_abs = unified.starts_with('/');
    let segments: Vec<&str> = unified.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return vec!["/".to_owned()];
    }

    let mut frontier: Vec<String> = vec![if is_abs {
        "/".to_owned()
    } else {
        String::new()
    }];

    for seg in segments {
        let mut next_frontier = Vec::new();
        if has_glob_meta(seg) {
            for base in &frontier {
                let scan_dir = if base.is_empty() { "." } else { base.as_str() };
                for (entry_name, _) in vfs.list_dir(scan_dir) {
                    if entry_name.starts_with('.') && !seg.starts_with('.') {
                        continue;
                    }
                    if glob_segment_matches(seg, &entry_name) {
                        let joined = if base.is_empty() {
                            entry_name
                        } else if base == "/" {
                            format!("/{entry_name}")
                        } else {
                            format!("{base}/{entry_name}")
                        };
                        next_frontier.push(joined);
                    }
                }
            }
        } else {
            for base in &frontier {
                let joined = if base.is_empty() {
                    seg.to_owned()
                } else if base == "/" {
                    format!("/{seg}")
                } else {
                    format!("{base}/{seg}")
                };
                if vfs.metadata(&joined).is_some() {
                    next_frontier.push(joined);
                }
            }
        }
        frontier = next_frontier;
        if frontier.is_empty() {
            break;
        }
    }

    if dirmark {
        for item in &mut frontier {
            if vfs.metadata(item).is_some_and(|m| m.is_dir) {
                item.push('/');
            }
        }
    }
    frontier
}

/// Matches a single path segment `text` against a POSIX glob pattern `pat` (`*`, `?`, `[abc]`, `[!a-z]`).
///
/// # Arguments
/// * `pat` - Glob pattern segment.
/// * `text` - Candidate filename segment.
///
/// # Returns
/// `true` if `pat` matches `text`.
fn glob_segment_matches(pat: &str, text: &str) -> bool {
    let p_chars: Vec<char> = pat.chars().collect();
    let t_chars: Vec<char> = text.chars().collect();
    glob_match_slice(&p_chars, &t_chars)
}

/// Recursive slice matcher backing [`glob_segment_matches`].
///
/// # Arguments
/// * `pat` - Remaining pattern characters.
/// * `txt` - Remaining text characters.
///
/// # Returns
/// `true` on match.
fn glob_match_slice(pat: &[char], txt: &[char]) -> bool {
    let Some((&pc, p_rest)) = pat.split_first() else {
        return txt.is_empty();
    };
    match pc {
        '*' => {
            for skip in 0..=txt.len() {
                if glob_match_slice(p_rest, txt.get(skip..).unwrap_or(&[])) {
                    return true;
                }
            }
            false
        }
        '?' => txt
            .split_first()
            .is_some_and(|(_, t_rest)| glob_match_slice(p_rest, t_rest)),
        '[' => {
            let Some((&tc, t_rest)) = txt.split_first() else {
                return false;
            };
            let Some(close_pos) = p_rest.iter().position(|&c| c == ']') else {
                return tc == '[' && glob_match_slice(p_rest, t_rest);
            };
            let class_body = p_rest.get(..close_pos).unwrap_or(&[]);
            let after_bracket = p_rest.get(close_pos.saturating_add(1)..).unwrap_or(&[]);
            let (negated, items) = match class_body.split_first() {
                Some((&'!' | &'^', rest)) => (true, rest),
                _ => (false, class_body),
            };
            let mut hit = false;
            let mut idx: usize = 0;
            while let Some(&c_lo) = items.get(idx) {
                if items.get(idx.saturating_add(1)) == Some(&'-')
                    && let Some(&c_hi) = items.get(idx.saturating_add(2))
                {
                    if tc >= c_lo && tc <= c_hi {
                        hit = true;
                    }
                    idx = idx.saturating_add(3);
                } else {
                    if tc == c_lo {
                        hit = true;
                    }
                    idx = idx.saturating_add(1);
                }
            }
            let ok = if negated { !hit } else { hit };
            ok && glob_match_slice(after_bracket, t_rest)
        }
        lit => txt
            .split_first()
            .is_some_and(|(&tc, t_rest)| tc == lit && glob_match_slice(p_rest, t_rest)),
    }
}

/// Splits raw child process output bytes into UTF-8 lines stripping trailing `\r?\n`.
///
/// # Arguments
/// * `bytes` - Captured child output bytes.
///
/// # Returns
/// Vector of output lines.
fn split_output_lines(bytes: &[u8]) -> Vec<String> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.strip_suffix('\n').unwrap_or(&text);
    trimmed
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
        .collect()
}

/// Parses an R `ascii = FALSE / TRUE / NA` flag (`NA` selects ASCII format in `serialize`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `arg` - Optional `ascii` argument.
///
/// # Returns
/// `true` for ASCII wire format, `false` for binary/XDR.
///
/// # Errors
/// Propagates non-logical coercion errors.
fn parse_ascii_flag(vm: &Vm, arg: Option<&RVal>) -> FlowResult<bool> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(false);
    };
    let lv = to_lgl_vec(v)?.first().copied().unwrap_or(RLogical::False);
    match lv {
        RLogical::True | RLogical::Na => Ok(true),
        RLogical::False => {
            let _ = vm;
            Ok(false)
        }
    }
}

/// Parses and validates an `RDS` `version` argument (`NULL` -> `V3`, `2` -> `V2`, `3` -> `V3`, else `E1305`).
///
/// # Arguments
/// * `arg` - Optional `version` [`RVal`].
///
/// # Returns
/// Validated [`RdsFormatVersion`].
///
/// # Errors
/// Returns [`rook_error::RookError::RdsUnsupportedVersion`] (`E1305`) if version is not `2` or `3`.
fn parse_rds_version_arg(arg: Option<&RVal>) -> FlowResult<RdsFormatVersion> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(RdsFormatVersion::V3);
    };
    let mut warns = Vec::new();
    let iv = to_int_vec(v, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| EvalFlow::from(rt_err("invalid 'version' in serialize/saveRDS")))?;
    let raw_u32 = u32::try_from(iv).unwrap_or(u32::MAX);
    Ok(RdsFormatVersion::try_from_u32(raw_u32)?)
}

/// Parses `compress = TRUE | FALSE | "gzip" | "bzip2" | "xz"` for `saveRDS` and `save`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `arg` - Optional `compress` [`RVal`].
/// * `default_gzip` - Whether omitted `compress` defaults to `Gzip`.
///
/// # Returns
/// Validated [`CompressionKind`].
///
/// # Errors
/// Propagates unknown compression algorithm errors.
fn parse_rds_compression_arg(
    vm: &Vm,
    arg: Option<&RVal>,
    default_gzip: bool,
) -> FlowResult<CompressionKind> {
    let Some(v) = arg.filter(|val| !matches!(val, RVal::Null | RVal::MissingArg)) else {
        return Ok(if default_gzip {
            CompressionKind::Gzip
        } else {
            CompressionKind::None
        });
    };
    if v.typeof_str() == "character" {
        let label = to_chr_vec(v)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        return Ok(CompressionKind::from_r_type(&label, true)?);
    }
    if vm.eval_scalar_cond(v)? {
        Ok(CompressionKind::Gzip)
    } else {
        Ok(CompressionKind::None)
    }
}

/// Rejects empty `""` file path strings in `saveRDS`, `readRDS`, `save`, and `load`.
///
/// # Arguments
/// * `file_val` - File path or connection [`RVal`].
/// * `caller` - Builtin name for error diagnostics.
///
/// # Errors
/// Returns runtime error if `file_val` is `""` or empty character vector.
fn reject_empty_file_path(file_val: &RVal, caller: &str) -> FlowResult<()> {
    if file_val.typeof_str() == "character" {
        let chrs = to_chr_vec(file_val).unwrap_or_default();
        let ok = chrs
            .first()
            .and_then(Option::as_deref)
            .is_some_and(|s| !s.is_empty());
        if !ok {
            return Err(rt_err(format!("'file' must be non-empty in {caller}")).into());
        }
    }
    Ok(())
}

impl Vm {
    /// Evaluates `utils::history(max.show = 25, reverse = FALSE, pattern = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Invisible `NULL` after emitting matched history lines to session stdout.
    ///
    /// # Errors
    /// Propagates invalid argument coercion or malformed regex `pattern` errors.
    fn eval_history_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let limit = self.command_history.len();
        let max_show = Self::arg_by_tag_or_pos(args, "max.show", 0)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map_or(Ok::<usize, EvalFlow>(25_usize), |v| {
                let mut warns = Vec::new();
                let d = to_dbl_vec(v, &mut warns)?
                    .first()
                    .copied()
                    .map_or(25.0, RDouble::to_f64);
                if d.is_infinite() && d.is_sign_positive() {
                    Ok(usize::MAX)
                } else if !d.is_finite() || d <= 0.0 {
                    Ok(0_usize)
                } else {
                    let max_f = f64::from(u32::try_from(limit).unwrap_or(u32::MAX));
                    let capped = d.min(max_f).floor();
                    Ok((0_usize..=limit)
                        .rfind(|&k| f64::from(u32::try_from(k).unwrap_or(0)) <= capped)
                        .unwrap_or(limit))
                }
            })?;
        let reverse = opt_bool_arg(self, args, "reverse", 1, false)?;
        let pattern = opt_str_arg(args, "pattern", 2, "")?;
        let mut matched: Vec<&str> = if pattern.is_empty() {
            self.command_history.iter().map(String::as_str).collect()
        } else {
            let compiled = self.regex_cache.get_or_compile(
                &pattern,
                RegexEngineMode::PosixExtended,
                RegexMatchFlags {
                    ignore_case: false,
                    use_bytes: false,
                    invert: false,
                },
            )?;
            let mut filtered = Vec::new();
            for entry in &self.command_history {
                if compiled.is_match(entry) {
                    filtered.push(entry.as_str());
                }
            }
            filtered
        };
        let start = matched.len().saturating_sub(max_show);
        let mut tail: Vec<&str> = matched.drain(start..).collect();
        if reverse {
            tail.reverse();
        }
        let mut rendered = String::new();
        for line in tail {
            rendered.push_str(line);
            rendered.push('\n');
        }
        self.emit_stdout_str(&rendered);
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `utils::savehistory(file = ".rook_history")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Invisible `NULL` after persisting `self.command_history` to `VfsPort`.
    ///
    /// # Errors
    /// Propagates empty path or `VfsPort` write errors.
    fn eval_savehistory_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let path = opt_str_arg(args, "file", 0, ".rook_history")?;
        if path.is_empty() {
            return Err(rt_err("'file' must be a non-empty string in savehistory()").into());
        }
        let mut body = self.command_history.join("\n");
        if !body.is_empty() {
            body.push('\n');
        }
        self.io_host.vfs.write_file(&path, body.as_bytes(), false)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `utils::loadhistory(file = ".rook_history")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Invisible `NULL` after loading non-empty lines into `self.command_history`.
    ///
    /// # Errors
    /// Propagates empty path or `VfsPort` read errors.
    fn eval_loadhistory_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let path = opt_str_arg(args, "file", 0, ".rook_history")?;
        if path.is_empty() {
            return Err(rt_err("'file' must be a non-empty string in loadhistory()").into());
        }
        let raw = self.io_host.vfs.read_file(&path)?;
        let text = String::from_utf8_lossy(&raw);
        self.command_history = text
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.trim().is_empty())
            .map(str::to_owned)
            .collect();
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `utils::timestamp(stamp = ..., prefix = "##------ ", suffix = " ------##", quiet = FALSE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Invisible formatted timestamp `character(1)`.
    ///
    /// # Errors
    /// Propagates string or boolean coercion errors.
    fn eval_timestamp_builtin(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let secs = self.io_host.clock.wall_epoch_secs();
        let default_stamp = format!("epoch:{secs:.0}");
        let stamp = opt_str_arg(args, "stamp", 0, &default_stamp)?;
        let prefix = opt_str_arg(args, "prefix", 1, "##------ ")?;
        let suffix = opt_str_arg(args, "suffix", 2, " ------##")?;
        let quiet = opt_bool_arg(self, args, "quiet", 3, false)?;
        let line = format!("{prefix}{stamp}{suffix}");
        self.command_history.push(line.clone());
        if !quiet {
            self.emit_stdout_str(&format!("{line}\n"));
        }
        Ok(EvalOutput::invis(RVal::scalar_str(line)))
    }
}
