// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Filesystem (`file.*`, `dir.*`), OS environment/process (`Sys.*`, `system*`), and `RDS`/`RData` v3 builtins.
//!
//! Bridges `VfsPort`, `EnvVarPort`, `IoClockPort`, `ProcessSpawnPort`, and `rook_rt_io::rds` into
//! R 4.6 session builtins with virtualized deterministic testing and WebAssembly sandbox safety.

/// Cyclic `Vm` -> `RdsDocument` graph serializer (`RdsExportCtx`, `export_rval_to_rds_doc`).
///
pub mod rds_export;
/// Cyclic `RdsDocument` -> `Vm` graph importer and `saveRDS`/`readRDS`/`serialize`/`save`/`load`.
///
pub mod rds_import_io;
/// OS environment, process metadata, permissions, and subprocess execution (`Sys.*`, `system*`).
///
pub mod sys_process;
/// Virtual filesystem queries, mutations, globs, tempfiles, `octmode`, and command `history`.
///
pub mod vfs_files;

pub use rds_export::{RdsExportCtx, export_rval_to_rds_doc};
pub use rds_import_io::{
    RdsImportCtx, eval_load_builtin, eval_read_rds_builtin, eval_save_evaluated,
    eval_save_rds_builtin, eval_save_special, eval_serialize_builtin, eval_unserialize_builtin,
    import_rds_doc_to_rval,
};
pub use sys_process::{
    eval_basename_or_dirname, eval_getwd, eval_path_expand, eval_setwd, eval_sys_chmod,
    eval_sys_getenv, eval_sys_getpid, eval_sys_info, eval_sys_setenv, eval_sys_sleep,
    eval_sys_umask, eval_sys_unsetenv, eval_sys_which, eval_system_builtin, eval_system2_builtin,
};
pub use vfs_files::{
    eval_dir_create, eval_dir_exists, eval_file_access, eval_file_append, eval_file_copy,
    eval_file_create, eval_file_exists, eval_file_info, eval_file_mode, eval_file_mtime,
    eval_file_path_builtin, eval_file_remove, eval_file_rename, eval_file_size, eval_list_dirs,
    eval_list_files, eval_normalize_path, eval_sys_glob, eval_unlink_builtin,
};

use rook_core::{RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{opt_bool_arg, opt_str_arg};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_io::{VfsPort, normalize_lexical_path};
use rook_rt_text::{CompiledPattern, RegexEngineMode, RegexMatchFlags};
use std::rc::Rc;

/// Returns `true` when `name` is handled by [`eval_sys_or_rds_builtin`].
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` if `name` is a filesystem/OS or `RDS`/`RData` serialization builtin.
#[must_use]
pub fn is_sys_or_rds_builtin(name: &str) -> bool {
    vfs_files::is_vfs_file_name(name)
        || sys_process::is_sys_process_name(name)
        || rds_import_io::is_rds_io_name(name)
        || matches!(
            name,
            "as.character.octmode"
                | "format.octmode"
                | "print.octmode"
                | "history"
                | "savehistory"
                | "loadhistory"
                | "timestamp"
                | "tempdir"
                | "tempfile"
        )
}

/// Dispatches filesystem (`file.*`, `dir.*`), OS (`Sys.*`, `system*`), and `RDS`/`RData` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` pairs.
/// * `env_id` - Caller lexical environment ID.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates filesystem, process, `E0908` `WASM`, or `E1304`/`E1305` `RDS` errors.
pub fn eval_sys_or_rds_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "as.character.octmode" | "format.octmode" => eval_format_octmode(args),
        "print.octmode" => eval_print_octmode(vm, args),
        "history" => eval_history_builtin(vm, args),
        "savehistory" => eval_savehistory_builtin(vm, args),
        "loadhistory" => eval_loadhistory_builtin(vm, args),
        "timestamp" => eval_timestamp_builtin(vm, args),
        "tempdir" => eval_tempdir(vm, args),
        "tempfile" => eval_tempfile_builtin(vm, args),
        _ if vfs_files::is_vfs_file_name(name) => {
            vfs_files::eval_vfs_file_builtin(vm, name, args, env_id)
        }
        _ if sys_process::is_sys_process_name(name) => {
            sys_process::eval_sys_process_builtin(vm, name, args, env_id)
        }
        _ => rds_import_io::eval_rds_io_builtin(vm, name, args, env_id),
    }
}

/// Formats an `"octmode"` integer vector as 3-digit octal strings (`format.octmode` / `as.character.octmode`).
///
/// # Arguments
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `character` vector [`FlowResult`].
///
/// # Errors
/// Propagates integer coercion errors.
pub fn eval_format_octmode(args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let mut warns = Vec::new();
    let strs = to_int_vec(x, &mut warns)?
        .into_iter()
        .map(|i| {
            i.to_finite_i32()
                .and_then(|v| u32::try_from(v).ok())
                .map(|u| format!("{u:03o}"))
        })
        .collect();
    Ok(EvalOutput::vis(RVal::chr_vec(strs)))
}

/// Evaluates `print.octmode(x, ...)` printing formatted 3-digit octal permissions.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Invisible `x`.
///
/// # Errors
/// Propagates formatting or coercion errors.
pub fn eval_print_octmode(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let rendered = format_rval_for_print(&eval_format_octmode(args)?.value);
    vm.emit_stdout_str(&format!("{rendered}\n"));
    Ok(EvalOutput::invis(x))
}

/// Evaluates `utils::history(max.show = 25, reverse = FALSE, pattern = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
///
/// # Returns
/// Invisible `NULL` after emitting matched history lines to session stdout.
///
/// # Errors
/// Propagates invalid argument coercion or malformed regex `pattern` errors.
pub fn eval_history_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let limit = vm.command_history.len();
    let max_show = Vm::arg_by_tag_or_pos(args, "max.show", 0)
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
                let capped = d
                    .min(f64::from(u32::try_from(limit).unwrap_or(u32::MAX)))
                    .floor();
                Ok((0_usize..=limit)
                    .rfind(|&k| f64::from(u32::try_from(k).unwrap_or(0)) <= capped)
                    .unwrap_or(limit))
            }
        })?;
    let reverse = opt_bool_arg(vm, args, "reverse", 1, false)?;
    let pattern = opt_str_arg(args, "pattern", 2, "")?;
    let mut matched: Vec<&str> = if pattern.is_empty() {
        vm.command_history.iter().map(String::as_str).collect()
    } else {
        let flags = RegexMatchFlags::new(false, false, false);
        let compiled =
            vm.regex_cache
                .get_or_compile(&pattern, RegexEngineMode::PosixExtended, flags)?;
        vm.command_history
            .iter()
            .filter(|entry| compiled.is_match(entry))
            .map(String::as_str)
            .collect()
    };
    let mut tail: Vec<&str> = matched
        .drain(matched.len().saturating_sub(max_show)..)
        .collect();
    if reverse {
        tail.reverse();
    }
    let mut rendered = String::new();
    for line in tail {
        rendered.push_str(line);
        rendered.push('\n');
    }
    vm.emit_stdout_str(&rendered);
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `utils::savehistory(file = ".rook_history")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
///
/// # Returns
/// Invisible `NULL` after persisting `vm.command_history` to `VfsPort`.
///
/// # Errors
/// Propagates empty path or `VfsPort` write errors.
pub fn eval_savehistory_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let path = opt_str_arg(args, "file", 0, ".rook_history")?;
    if path.is_empty() {
        return Err(rt_err("'file' must be a non-empty string in savehistory()").into());
    }
    let mut body = vm.command_history.join("\n");
    if !body.is_empty() {
        body.push('\n');
    }
    vm.io_host.vfs.write_file(&path, body.as_bytes(), false)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `utils::loadhistory(file = ".rook_history")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
///
/// # Returns
/// Invisible `NULL` after loading non-empty lines into `vm.command_history`.
///
/// # Errors
/// Propagates empty path or `VfsPort` read errors.
pub fn eval_loadhistory_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let path = opt_str_arg(args, "file", 0, ".rook_history")?;
    if path.is_empty() {
        return Err(rt_err("'file' must be a non-empty string in loadhistory()").into());
    }
    let raw = vm.io_host.vfs.read_file(&path)?;
    vm.command_history = String::from_utf8_lossy(&raw)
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
///
/// # Returns
/// Invisible formatted timestamp `character(1)`.
///
/// # Errors
/// Propagates string or boolean coercion errors.
pub fn eval_timestamp_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let default_stamp = format!("epoch:{:.0}", vm.io_host.clock.wall_epoch_secs());
    let stamp = opt_str_arg(args, "stamp", 0, &default_stamp)?;
    let prefix = opt_str_arg(args, "prefix", 1, "##------ ")?;
    let suffix = opt_str_arg(args, "suffix", 2, " ------##")?;
    let quiet = opt_bool_arg(vm, args, "quiet", 3, false)?;
    let line = format!("{prefix}{stamp}{suffix}");
    vm.command_history.push(line.clone());
    if !quiet {
        vm.emit_stdout_str(&format!("{line}\n"));
    }
    Ok(EvalOutput::invis(RVal::scalar_str(line)))
}

/// Wraps an integer vector in S3 `class = "octmode"`.
///
/// # Arguments
/// * `ints` - Raw mode integers.
///
/// # Returns
/// `"octmode"` [`RVal`].
pub(super) fn make_octmode_rval(ints: Vec<RInteger>) -> RVal {
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(ints),
        RAttrs {
            class: Some(vec!["octmode".to_owned()]),
            ..RAttrs::default()
        },
    )))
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
/// Returns runtime error on malformed octal text or negative integer mode.
pub(super) fn parse_single_octal_mode(arg: Option<&RVal>, default_oct: u32) -> FlowResult<u32> {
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
    Ok(u32::try_from(iv).map_err(|_| rt_err("negative octal mode"))? & 0o777)
}

/// Expands a leading `~`, `~/...`, or `~\...` using `home` without resolving relative paths.
///
/// # Arguments
/// * `raw` - Raw user path string.
/// * `home` - Session home directory.
///
/// # Returns
/// Expanded path string.
pub(super) fn expand_tilde_only(raw: &str, home: &str) -> String {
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
pub(super) fn split_dir_and_base(raw: &str) -> (String, String) {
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
pub(super) fn flatten_variadic_paths(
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
        if !matches!(val, RVal::MissingArg) {
            out.extend(to_chr_vec(val)?);
        }
    }
    Ok(out)
}

/// File and directory copy policy flags passed to [`copy_entry_vfs`].
#[derive(Debug, Clone, Copy)]
pub(super) struct CopyTreePolicy {
    /// Overwrite existing target files when `true`.
    pub(super) overwrite: bool,
    /// Recursively copy directory trees when `true`.
    pub(super) recursive: bool,
    /// Append `basename(src)` onto `dst` when `dst` is an existing target container directory.
    pub(super) into_dest_dir: bool,
}

/// Copies a single file or directory tree from `src` to `dst` in `vfs`.
///
/// # Arguments
/// * `vfs` - Mutable [`VfsPort`].
/// * `src` - Source path.
/// * `dst` - Destination file or directory path.
/// * `policy` - [`CopyTreePolicy`] disposition.
///
/// # Returns
/// `true` on success.
pub(super) fn copy_entry_vfs(
    vfs: &mut dyn VfsPort,
    src: &str,
    dst: &str,
    policy: CopyTreePolicy,
) -> bool {
    let Some(meta) = vfs.metadata(src) else {
        return false;
    };
    let effective_dst = if policy.into_dest_dir {
        let (_, base) = split_dir_and_base(src);
        if base.is_empty() {
            return false;
        }
        join_display_path(dst, &base, true)
    } else {
        dst.to_owned()
    };
    if !meta.is_dir {
        return vfs.copy_file(src, &effective_dst, policy.overwrite);
    }
    if !policy.recursive {
        return false;
    }
    if vfs.metadata(&effective_dst).is_none()
        && !vfs.create_dir(&effective_dst, true, meta.mode_octal)
    {
        return false;
    }
    let child_policy = CopyTreePolicy {
        overwrite: policy.overwrite,
        recursive: true,
        into_dest_dir: false,
    };
    let mut all_ok = true;
    for (child_name, _) in vfs.list_dir(src) {
        let child_src = join_display_path(src, &child_name, true);
        let child_dst = join_display_path(&effective_dst, &child_name, true);
        if !copy_entry_vfs(vfs, &child_src, &child_dst, child_policy) {
            all_ok = false;
        }
    }
    all_ok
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
pub(super) fn join_display_path(root: &str, rel: &str, full_names: bool) -> String {
    if !full_names {
        rel.to_owned()
    } else if root == "/" {
        format!("/{rel}")
    } else {
        format!("{}/{rel}", root.trim_end_matches('/'))
    }
}

/// Subdirectory recursion policy for `list.files`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DirWalkDepth {
    /// Inspect immediate directory entries only (`recursive = FALSE`).
    Shallow,
    /// Descend recursively, emitting regular files only (`recursive = TRUE, include.dirs = FALSE`).
    RecursiveFilesOnly,
    /// Descend recursively, emitting both subdirectories and files (`recursive = TRUE, include.dirs = TRUE`).
    RecursiveWithDirs,
}

/// Traversal configuration for [`collect_files_under`].
#[derive(Debug, Clone, Copy)]
pub(super) struct WalkFilesOpts {
    /// Include hidden dotfiles (`all.files`).
    pub(super) all_files: bool,
    /// Directory recursion and directory-inclusion policy.
    pub(super) recursion: DirWalkDepth,
    /// Prepend root directory (`full.names`).
    pub(super) full_names: bool,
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
pub(super) fn collect_files_under(
    vfs: &dyn VfsPort,
    root: &str,
    rel_prefix: &str,
    opts: WalkFilesOpts,
    pattern: Option<&CompiledPattern>,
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
            if matches!(
                opts.recursion,
                DirWalkDepth::Shallow | DirWalkDepth::RecursiveWithDirs
            ) && matches_pat
            {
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
pub(super) fn collect_dirs_under(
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
pub(super) fn has_glob_meta(s: &str) -> bool {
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
pub(super) fn expand_glob_pattern(vfs: &dyn VfsPort, pattern: &str, dirmark: bool) -> Vec<String> {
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
        frontier = step_glob_frontier(vfs, &frontier, seg);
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

/// Advances the glob expansion `frontier` by matching a single path segment `seg`.
///
/// # Arguments
/// * `vfs` - Active [`VfsPort`].
/// * `frontier` - Candidate parent directories.
/// * `seg` - Current literal or wildcard path segment.
///
/// # Returns
/// Next matched path frontier.
fn step_glob_frontier(vfs: &dyn VfsPort, frontier: &[String], seg: &str) -> Vec<String> {
    let join_base = |base: &str, name: &str| -> String {
        if base.is_empty() {
            name.to_owned()
        } else if base == "/" {
            format!("/{name}")
        } else {
            format!("{base}/{name}")
        }
    };
    let mut next_frontier = Vec::new();
    if has_glob_meta(seg) {
        let p_chars: Vec<char> = seg.chars().collect();
        for base in frontier {
            let scan_dir = if base.is_empty() { "." } else { base.as_str() };
            for (entry_name, _) in vfs.list_dir(scan_dir) {
                if entry_name.starts_with('.') && !seg.starts_with('.') {
                    continue;
                }
                let t_chars: Vec<char> = entry_name.chars().collect();
                if glob_match_slice(&p_chars, &t_chars) {
                    next_frontier.push(join_base(base, &entry_name));
                }
            }
        }
    } else {
        for base in frontier {
            let joined = join_base(base, seg);
            if vfs.metadata(&joined).is_some() {
                next_frontier.push(joined);
            }
        }
    }
    next_frontier
}

/// Recursive slice matcher for POSIX wildcard segments (`*`, `?`, `[abc]`, `[!a-z]`).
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
        '*' => (0..=txt.len()).any(|skip| glob_match_slice(p_rest, txt.get(skip..).unwrap_or(&[]))),
        '?' => txt
            .split_first()
            .is_some_and(|(_, t_rest)| glob_match_slice(p_rest, t_rest)),
        '[' => match_glob_bracket_class(p_rest, txt),
        lit => txt
            .split_first()
            .is_some_and(|(&tc, t_rest)| tc == lit && glob_match_slice(p_rest, t_rest)),
    }
}

/// Evaluates a `[...]` POSIX glob bracket expression at the head of `p_rest` against `txt`.
///
/// # Arguments
/// * `p_rest` - Pattern slice immediately following `'['`.
/// * `txt` - Candidate text slice.
///
/// # Returns
/// `true` if the bracket class and remaining pattern match `txt`.
fn match_glob_bracket_class(p_rest: &[char], txt: &[char]) -> bool {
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
            hit |= tc >= c_lo && tc <= c_hi;
            idx = idx.saturating_add(3);
        } else {
            hit |= tc == c_lo;
            idx = idx.saturating_add(1);
        }
    }
    (if negated { !hit } else { hit }) && glob_match_slice(after_bracket, t_rest)
}

/// Evaluates `tempdir(check = FALSE)` against `vm.io_host.vfs`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Scalar `character` temporary directory path [`FlowResult`].
///
/// # Errors
/// Propagates boolean `check` flag evaluation errors.
pub fn eval_tempdir(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let check = opt_bool_arg(vm, args, "check", 0, false)?;
    let td = vm.io_host.vfs.temp_dir(check);
    Ok(EvalOutput::vis(RVal::scalar_str(td)))
}

/// Evaluates `tempfile(pattern = "file", tmpdir = tempdir(), fileext = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `character` vector of unique candidate temporary file paths.
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_tempfile_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let def_pat = RVal::scalar_str("file");
    let pat_v = to_chr_vec(Vm::arg_by_tag_or_pos(args, "pattern", 0).unwrap_or(&def_pat))?;
    let td_str = vm.io_host.vfs.temp_dir(false);
    let def_td = RVal::scalar_str(td_str);
    let td_v = to_chr_vec(Vm::arg_by_tag_or_pos(args, "tmpdir", 1).unwrap_or(&def_td))?;
    let def_ext = RVal::scalar_str("");
    let ext_v = to_chr_vec(Vm::arg_by_tag_or_pos(args, "fileext", 2).unwrap_or(&def_ext))?;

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
        out.push(Some(vm.io_host.vfs.next_temp_path(p, td, ext)));
    }
    Ok(EvalOutput::vis(RVal::chr_vec(out)))
}
