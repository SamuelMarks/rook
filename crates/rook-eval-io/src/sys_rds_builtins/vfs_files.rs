// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Virtual filesystem (`file.*`, `dir.*`, `normalizePath`, `Sys.glob`) builtins.

use super::{
    CopyTreePolicy, DirWalkDepth, WalkFilesOpts, collect_dirs_under, collect_files_under,
    copy_entry_vfs, expand_glob_pattern, expand_tilde_only, flatten_variadic_paths, has_glob_meta,
    join_display_path, make_octmode_rval, parse_single_octal_mode,
};
use crate::conn_builtins::stream_ops::u64_to_f64_lossy;
use rook_core::{EpochSeconds, RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, build_data_frame_rval, build_posixct_rval, make_unique_vec,
    opt_bool_arg, opt_str_arg,
};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::VfsEntryMeta;
use rook_rt_text::{RegexEngineMode, RegexMatchFlags};
use std::rc::Rc;

/// Returns `true` when `name` is a virtual filesystem, glob, or tempfile builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when `name` is handled by [`eval_vfs_file_builtin`].
#[must_use]
pub(super) fn is_vfs_file_name(name: &str) -> bool {
    matches!(
        name,
        "file.path"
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
            | "dir.create"
            | "list.files"
            | "dir"
            | "list.dirs"
            | "Sys.glob"
    )
}

/// Dispatches VFS file/directory, glob, and tempfile builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates VFS, regex, or coercion errors.
pub(super) fn eval_vfs_file_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "file.path" => eval_file_path_builtin(args),
        "normalizePath" => eval_normalize_path(vm, args, env_id),
        "file.exists" => eval_file_exists(vm, args),
        "dir.exists" => eval_dir_exists(vm, args),
        "file.create" => eval_file_create(vm, args, env_id),
        "file.remove" => eval_file_remove(vm, args),
        "unlink" => eval_unlink_builtin(vm, args),
        "file.rename" => eval_file_rename(vm, args),
        "file.copy" => eval_file_copy(vm, args),
        "file.append" => eval_file_append(vm, args),
        "file.info" => eval_file_info(vm, args),
        "file.size" => eval_file_size(vm, args),
        "file.mtime" => eval_file_mtime(vm, args),
        "file.mode" => eval_file_mode(vm, args),
        "file.access" => eval_file_access(vm, args),
        "dir.create" => eval_dir_create(vm, args, env_id),
        "list.files" | "dir" => eval_list_files(vm, args),
        "list.dirs" => eval_list_dirs(vm, args),
        _ => eval_sys_glob(vm, args),
    }
}

/// Evaluates `file.path(..., fsep = .Platform$file.sep)` with standard R vector recycling.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
///
/// # Returns
/// Joined `character` vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_path_builtin(args: &[(Option<String>, RVal)]) -> FlowResult {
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
    let out = (0..max_len)
        .map(|idx| {
            let segs: Vec<&str> = parts
                .iter()
                .map(|col| {
                    col.get(idx.checked_rem(col.len()).unwrap_or(0))
                        .and_then(Option::as_deref)
                        .unwrap_or("NA")
                })
                .collect();
            Some(segs.join(&fsep))
        })
        .collect();
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}

/// Evaluates `normalizePath(path, winslash = "\\", mustWork = NA)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID for warnings.
///
/// # Returns
/// Normalized `character` vector [`FlowResult`].
///
/// # Errors
/// Propagates `mustWork = TRUE` missing-path errors or coercion failures.
pub fn eval_normalize_path(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "path", 0)
        .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
    let _ = opt_str_arg(args, "winslash", 1, "\\")?;
    let must_work = match Vm::arg_by_tag_or_pos(args, "mustWork", 2) {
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
        let resolved = vm.io_host.vfs.resolve_path(&p);
        if vm.io_host.vfs.metadata(&resolved).is_none() {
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
        vm.signal_warning("normalizePath: one or more paths do not exist", env_id)?;
    }
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}

/// Evaluates `file.exists(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_exists(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let out = flatten_variadic_paths(args, &[])?
        .into_iter()
        .map(|opt| {
            let exists = opt
                .filter(|s| !s.is_empty())
                .is_some_and(|s| vm.io_host.vfs.metadata(&s).is_some());
            RLogical::from_bool(exists)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `dir.exists(paths)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_dir_exists(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "paths", 0)
        .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
    let out = to_chr_vec(p_val)?
        .into_iter()
        .map(|opt| {
            let is_d = opt
                .filter(|s| !s.is_empty())
                .and_then(|s| vm.io_host.vfs.metadata(&s))
                .is_some_and(|m| m.is_dir);
            RLogical::from_bool(is_d)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `file.create(..., showWarnings = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments and optional `showWarnings`.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates coercion or warning handler errors.
pub fn eval_file_create(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let show_warn = match Vm::arg_by_tag_or_pos(args, "showWarnings", usize::MAX) {
        Some(v) => vm.eval_scalar_cond(v)?,
        None => true,
    };
    let paths = flatten_variadic_paths(args, &["showWarnings"])?;
    let mut out = Vec::with_capacity(paths.len());
    let mut failed = false;
    for opt in paths {
        let ok = opt
            .filter(|p| !p.is_empty())
            .is_some_and(|p| vm.io_host.vfs.write_file(&p, &[], false).is_ok());
        failed |= !ok;
        out.push(RLogical::from_bool(ok));
    }
    if failed && show_warn {
        vm.signal_warning("cannot create file in file.create", env_id)?;
    }
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `file.remove(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic file path arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_remove(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let out = flatten_variadic_paths(args, &[])?
        .into_iter()
        .map(|opt| {
            let ok = opt
                .filter(|s| !s.is_empty())
                .is_some_and(|p| vm.io_host.vfs.remove_path(&p, false));
            RLogical::from_bool(ok)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `unlink(x, recursive = FALSE, force = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(0L)` on success or `invisible(1L)` if any existing target could not be removed.
///
/// # Errors
/// Propagates argument coercion errors.
pub fn eval_unlink_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some(x_val) =
        Vm::arg_by_tag_or_pos(args, "x", 0).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    else {
        return Ok(EvalOutput::invis(RVal::scalar_int(RInteger::ZERO)));
    };
    let recursive = opt_bool_arg(vm, args, "recursive", 1, false)?;
    let force = opt_bool_arg(vm, args, "force", 2, false)?;
    let mut status: i32 = 0;
    for opt in to_chr_vec(x_val)? {
        let Some(pat) = opt.filter(|s| !s.is_empty()) else {
            continue;
        };
        let targets = if has_glob_meta(&pat) {
            expand_glob_pattern(vm.io_host.vfs.as_ref(), &pat, false)
        } else {
            vec![pat]
        };
        for t in targets {
            if vm.io_host.vfs.metadata(&t).is_none() {
                continue;
            }
            if force {
                let _ = vm.io_host.vfs.chmod(&t, 0o777, false);
            }
            if !vm.io_host.vfs.remove_path(&t, recursive) {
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Returns runtime error if `from` and `to` have mismatched lengths.
pub fn eval_file_rename(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let from_v = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "from", 0)
            .ok_or_else(|| rt_err("argument \"from\" is missing"))?,
    )?;
    let to_v = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "to", 1).ok_or_else(|| rt_err("argument \"to\" is missing"))?,
    )?;
    if from_v.len() != to_v.len() {
        return Err(rt_err("'from' and 'to' are of different lengths").into());
    }
    let out = from_v
        .into_iter()
        .zip(to_v)
        .map(|(f_opt, t_opt)| {
            let ok = match (f_opt, t_opt) {
                (Some(f), Some(t)) if !f.is_empty() && !t.is_empty() => {
                    vm.io_host.vfs.rename_path(&f, &t)
                }
                _ => false,
            };
            RLogical::from_bool(ok)
        })
        .collect();
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `file.copy(from, to, overwrite = recursive, recursive = FALSE, copy.mode = TRUE, copy.date = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates length mismatch or coercion errors.
pub fn eval_file_copy(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let from_v = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "from", 0)
            .ok_or_else(|| rt_err("argument \"from\" is missing"))?,
    )?;
    let to_v = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "to", 1).ok_or_else(|| rt_err("argument \"to\" is missing"))?,
    )?;
    let recursive = opt_bool_arg(vm, args, "recursive", 3, false)?;
    let overwrite = opt_bool_arg(vm, args, "overwrite", 2, recursive)?;
    if from_v.is_empty() || to_v.is_empty() {
        return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
    }
    let single_dir_dest = to_v.len() == 1
        && to_v
            .first()
            .and_then(Option::as_deref)
            .and_then(|d| vm.io_host.vfs.metadata(d))
            .is_some_and(|m| m.is_dir);
    if !single_dir_dest && from_v.len() != to_v.len() {
        return Err(rt_err("more 'from' files than 'to' files in file.copy").into());
    }
    let policy = CopyTreePolicy {
        overwrite,
        recursive,
        into_dest_dir: single_dir_dest,
    };
    let mut out = Vec::with_capacity(from_v.len());
    for (idx, f_opt) in from_v.into_iter().enumerate() {
        let t_opt = if single_dir_dest {
            to_v.first().cloned().flatten()
        } else {
            to_v.get(idx).cloned().flatten()
        };
        let ok = match (f_opt, t_opt) {
            (Some(f), Some(t)) if !f.is_empty() && !t.is_empty() => {
                copy_entry_vfs(vm.io_host.vfs.as_mut(), &f, &t, policy)
            }
            _ => false,
        };
        out.push(RLogical::from_bool(ok));
    }
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `file.append(file1, file2)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Logical vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_append(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let f1 = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "file1", 0)
            .ok_or_else(|| rt_err("argument \"file1\" is missing"))?,
    )?;
    let f2 = to_chr_vec(
        Vm::arg_by_tag_or_pos(args, "file2", 1)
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
            (Some(dst), Some(src)) => vm
                .io_host
                .vfs
                .read_file(src)
                .and_then(|bytes| vm.io_host.vfs.write_file(dst, &bytes, true))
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments and optional `extra_cols`.
///
/// # Returns
/// `data.frame` with `size`, `isdir`, `mode`, `mtime`, `ctime`, `atime`, and optional `exe`.
///
/// # Errors
/// Propagates coercion errors.
pub fn eval_file_info(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let extra_cols = match Vm::arg_by_tag_or_pos(args, "extra_cols", usize::MAX) {
        Some(v) => vm.eval_scalar_cond(v)?,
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
        row_labels.push(opt.clone().unwrap_or_else(|| format!("NA.{idx}")));
        let meta_opt: Option<VfsEntryMeta> = opt
            .filter(|s| !s.is_empty())
            .and_then(|p| vm.io_host.vfs.metadata(&p));
        if let Some(m) = meta_opt {
            sizes.push(RDouble::from_f64(u64_to_f64_lossy(m.size)));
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
    let mut cols = vec![
        RVal::dbl_vec(sizes),
        RVal::lgl_vec(isdirs),
        make_octmode_rval(modes),
        mtime_col.clone(),
        mtime_col.clone(),
        mtime_col,
    ];
    let mut col_names: Vec<String> = ["size", "isdir", "mode", "mtime", "ctime", "atime"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    if extra_cols {
        cols.push(RVal::chr_vec(exes));
        col_names.push("exe".to_owned());
    }
    let rn = RowNamesStorage::ExplicitChr(make_unique_vec(row_labels, "."));
    let _ = RowCount::new(n);
    Ok(EvalOutput::vis(build_data_frame_rval(
        cols, col_names, &rn, None,
    )))
}

/// Evaluates `file.size(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments.
///
/// # Returns
/// `double` vector of byte sizes (`NA_real_` if missing).
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_size(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let out = flatten_variadic_paths(args, &[])?
        .into_iter()
        .map(|opt| {
            opt.filter(|s| !s.is_empty())
                .and_then(|p| vm.io_host.vfs.metadata(&p))
                .map_or(RDouble::NA, |m| RDouble::from_f64(u64_to_f64_lossy(m.size)))
        })
        .collect();
    Ok(EvalOutput::vis(RVal::dbl_vec(out)))
}

/// Evaluates `file.mtime(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments.
///
/// # Returns
/// `POSIXct` modification time vector.
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_mtime(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let secs: Vec<EpochSeconds> = flatten_variadic_paths(args, &[])?
        .into_iter()
        .map(|opt| {
            opt.filter(|s| !s.is_empty())
                .and_then(|p| vm.io_host.vfs.metadata(&p))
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Variadic path arguments.
///
/// # Returns
/// `"octmode"` integer vector.
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_file_mode(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let modes = flatten_variadic_paths(args, &[])?
        .into_iter()
        .map(|opt| {
            opt.filter(|s| !s.is_empty())
                .and_then(|p| vm.io_host.vfs.metadata(&p))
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments (`mode` bitmask `0, 1, 2, 4`).
///
/// # Returns
/// Named integer vector (`0L` = accessible, `-1L` = inaccessible).
///
/// # Errors
/// Returns runtime error if `mode` is outside `0..=7`.
pub fn eval_file_access(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let n_val = Vm::arg_by_tag_or_pos(args, "names", 0)
        .ok_or_else(|| rt_err("argument \"names\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let mode = Vm::arg_by_tag_or_pos(args, "mode", 1)
        .and_then(|v| to_int_vec(v, &mut warns).ok())
        .and_then(|v| v.first().and_then(|i| i.to_finite_i32()))
        .unwrap_or(0);
    if !(0..=7).contains(&mode) {
        return Err(rt_err("invalid 'mode' value in file.access").into());
    }
    let names_vec = to_chr_vec(n_val)?;
    let fail_code = RInteger::from_finite_i32(-1).unwrap_or(RInteger::ZERO);
    let codes = names_vec
        .iter()
        .map(|opt| {
            let Some(m) = opt
                .as_deref()
                .filter(|s| !s.is_empty())
                .and_then(|p| vm.io_host.vfs.metadata(p))
            else {
                return fail_code;
            };
            let r_ok = (mode & 4) == 0 || (m.mode_octal & 0o444) != 0;
            let w_ok = (mode & 2) == 0 || (!m.readonly && (m.mode_octal & 0o222) != 0);
            let x_ok = (mode & 1) == 0 || m.is_dir || (m.mode_octal & 0o111) != 0;
            if r_ok && w_ok && x_ok {
                RInteger::ZERO
            } else {
                fail_code
            }
        })
        .collect();
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(codes),
        RAttrs {
            names: Some(names_vec),
            ..RAttrs::default()
        },
    )))))
}

/// Evaluates `dir.create(path, showWarnings = TRUE, recursive = FALSE, mode = "0777")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID.
///
/// # Returns
/// `invisible(logical(1))`.
///
/// # Errors
/// Propagates invalid `path` or `mode` errors.
pub fn eval_dir_create(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "path", 0)
        .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
    let path = to_chr_vec(p_val)?
        .first()
        .cloned()
        .flatten()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| rt_err("invalid 'path' argument in dir.create"))?;
    let show_warn = opt_bool_arg(vm, args, "showWarnings", 1, true)?;
    let recursive = opt_bool_arg(vm, args, "recursive", 2, false)?;
    let mode_oct = parse_single_octal_mode(Vm::arg_by_tag_or_pos(args, "mode", 3), 0o777)?;
    let created = vm.io_host.vfs.create_dir(&path, recursive, mode_oct);
    if !created && show_warn {
        let msg = format!("cannot create dir '{path}', already exists or parent missing");
        vm.signal_warning(&msg, env_id)?;
    }
    Ok(EvalOutput::invis(RVal::scalar_bool(created)))
}

/// Evaluates `list.files` / `dir` (`path = "."`, `pattern = NULL`, `all.files = FALSE`, ...).
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Sorted `character` vector of matching filenames.
///
/// # Errors
/// Propagates regex syntax or argument coercion errors.
pub fn eval_list_files(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let default_dot = RVal::scalar_str(".");
    let roots: Vec<String> =
        to_chr_vec(Vm::arg_by_tag_or_pos(args, "path", 0).unwrap_or(&default_dot))?
            .into_iter()
            .flatten()
            .collect();
    let pat_opt = Vm::arg_by_tag_or_pos(args, "pattern", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let all_files = opt_bool_arg(vm, args, "all.files", 2, false)?;
    let full_names = opt_bool_arg(vm, args, "full.names", 3, false)?;
    let recursive = opt_bool_arg(vm, args, "recursive", 4, false)?;
    let ignore_case = opt_bool_arg(vm, args, "ignore.case", 5, false)?;
    let include_dirs = opt_bool_arg(vm, args, "include.dirs", 6, false)?;
    let no_dotdot = opt_bool_arg(vm, args, "no..", 7, false)?;

    let compiled_pat = match pat_opt {
        Some(ref p) => {
            let (mode, _) = RegexEngineMode::from_r_flags(false, false);
            let flags = RegexMatchFlags::new(ignore_case, false, false);
            Some(vm.regex_cache.get_or_compile(p, mode, flags)?)
        }
        None => None,
    };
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

    let mut results: Vec<String> = Vec::new();
    for root in roots {
        if vm.io_host.vfs.metadata(&root).is_none_or(|m| !m.is_dir) {
            continue;
        }
        if all_files && !recursive && !no_dotdot {
            for special in [".", ".."] {
                if compiled_pat.as_ref().is_none_or(|rx| rx.is_match(special)) {
                    results.push(join_display_path(&root, special, full_names));
                }
            }
        }
        collect_files_under(
            vm.io_host.vfs.as_ref(),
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `character` vector of directory paths.
///
/// # Errors
/// Propagates argument coercion errors.
pub fn eval_list_dirs(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let default_dot = RVal::scalar_str(".");
    let roots: Vec<String> =
        to_chr_vec(Vm::arg_by_tag_or_pos(args, "path", 0).unwrap_or(&default_dot))?
            .into_iter()
            .flatten()
            .collect();
    let full_names = opt_bool_arg(vm, args, "full.names", 1, true)?;
    let recursive = opt_bool_arg(vm, args, "recursive", 2, true)?;

    let mut out: Vec<String> = Vec::new();
    for root in roots {
        if vm.io_host.vfs.metadata(&root).is_none_or(|m| !m.is_dir) {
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
            vm.io_host.vfs.as_ref(),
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

/// Evaluates `Sys.glob(paths, dirmark = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Expanded `character` vector of matching filesystem paths.
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_sys_glob(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "paths", 0)
        .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
    let dirmark = opt_bool_arg(vm, args, "dirmark", 1, false)?;
    let home = vm.io_host.vfs.home_dir();
    let mut matches = Vec::new();
    for opt in to_chr_vec(p_val)? {
        let Some(raw) = opt.filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut found = expand_glob_pattern(
            vm.io_host.vfs.as_ref(),
            &expand_tilde_only(&raw, &home),
            dirmark,
        );
        found.sort();
        matches.extend(found.into_iter().map(Some));
    }
    Ok(EvalOutput::vis(RVal::chr_vec(matches)))
}
