// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! OS environment variables, working directory, path components, permissions, and subprocess builtins.

use super::{expand_tilde_only, make_octmode_rval, parse_single_octal_mode, split_dir_and_base};
use rook_core::{RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_lgl_vec};
use rook_eval_core::core_types::{opt_bool_arg, opt_str_arg};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_io::{ProcessSpawnRequest, build_shell_command_request};
use std::rc::Rc;

/// Returns `true` when `name` is a working-directory, path-component, `Sys.*`, or subprocess builtin.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` when `name` is handled by [`eval_sys_process_builtin`].
#[must_use]
pub(super) fn is_sys_process_name(name: &str) -> bool {
    matches!(
        name,
        "getwd"
            | "setwd"
            | "path.expand"
            | "basename"
            | "dirname"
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
    )
}

/// Dispatches `getwd`/`setwd`, `basename`/`dirname`, `Sys.*`, and `system`/`system2` builtins.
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
/// Propagates VFS, environment, clock, or `E0908` subprocess errors.
pub(super) fn eval_sys_process_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "getwd" => eval_getwd(vm),
        "setwd" => eval_setwd(vm, args),
        "path.expand" => eval_path_expand(vm, args),
        "basename" => eval_basename_or_dirname(vm, args, true),
        "dirname" => eval_basename_or_dirname(vm, args, false),
        "Sys.getenv" => eval_sys_getenv(vm, args),
        "Sys.setenv" => eval_sys_setenv(vm, args),
        "Sys.unsetenv" => eval_sys_unsetenv(vm, args),
        "Sys.getpid" => eval_sys_getpid(vm),
        "Sys.info" => eval_sys_info(vm),
        "Sys.which" => eval_sys_which(vm, args),
        "Sys.sleep" => eval_sys_sleep(vm, args),
        "Sys.chmod" => eval_sys_chmod(vm, args),
        "Sys.umask" => eval_sys_umask(vm, args),
        "system2" => eval_system2_builtin(vm, args, env_id),
        _ => eval_system_builtin(vm, args, env_id),
    }
}

/// Evaluates `getwd()` returning the current session working directory.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// Current working directory `character(1)`.
///
/// # Errors
/// Infallible on active `VfsPort` sessions.
pub fn eval_getwd(vm: &Vm) -> FlowResult {
    Ok(EvalOutput::vis(RVal::scalar_str(vm.io_host.vfs.getcwd())))
}

/// Evaluates `setwd(dir)` updating the session working directory and returning the previous path.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Invisible previous working directory `character(1)`.
///
/// # Errors
/// Propagates missing `dir`, non-character coercion, or missing directory errors.
pub fn eval_setwd(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let dir_val = Vm::arg_by_tag_or_pos(args, "dir", 0)
        .ok_or_else(|| rt_err("argument \"dir\" is missing, with no default"))?;
    let dir = to_chr_vec(dir_val)?
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err("character argument expected in setwd"))?;
    let prev = vm.io_host.vfs.setwd(&dir)?;
    Ok(EvalOutput::invis(RVal::scalar_str(prev)))
}

/// Evaluates `path.expand(path)` replacing a leading `~` with `VfsPort::home_dir()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Expanded `character` vector [`FlowResult`].
///
/// # Errors
/// Propagates non-character argument errors.
pub fn eval_path_expand(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "path", 0)
        .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
    if p_val.typeof_str() != "character" {
        return Err(rt_err("invalid 'path' argument").into());
    }
    let home = vm.io_host.vfs.home_dir();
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `want_base` - `true` for `basename`, `false` for `dirname`.
///
/// # Returns
/// `character` vector [`FlowResult`].
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_basename_or_dirname(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    want_base: bool,
) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "path", 0)
        .ok_or_else(|| rt_err("argument \"path\" is missing, with no default"))?;
    let home = vm.io_host.vfs.home_dir();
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

/// Evaluates `Sys.getenv(x = NULL, unset = "", names = NA)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Named (or unnamed) `character` vector (`class = "Dlist"` when `x = NULL` and named).
///
/// # Errors
/// Propagates character/logical coercion errors.
pub fn eval_sys_getenv(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x_opt =
        Vm::arg_by_tag_or_pos(args, "x", 0).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let names_flag = match Vm::arg_by_tag_or_pos(args, "names", 2) {
        None | Some(RVal::MissingArg) => RLogical::Na,
        Some(v) => to_lgl_vec(v)?.first().copied().unwrap_or(RLogical::Na),
    };

    let Some(xv) = x_opt else {
        let all = vm.io_host.env.all_env();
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
    let unset_vec = to_chr_vec(Vm::arg_by_tag_or_pos(args, "unset", 1).unwrap_or(&def_unset))?;
    let unset_val = unset_vec.first().cloned().unwrap_or(Some(String::new()));
    let req_keys = to_chr_vec(xv)?;
    let mut out_vals = Vec::with_capacity(req_keys.len());
    for k_opt in &req_keys {
        match k_opt {
            None => out_vals.push(None),
            Some(k) => out_vals.push(
                vm.io_host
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
/// * `vm` - Active [`Vm`] session.
/// * `args` - Named `KEY = VALUE` arguments.
///
/// # Returns
/// `invisible(logical(n))`.
///
/// # Errors
/// Returns runtime error if any argument is unnamed.
pub fn eval_sys_setenv(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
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
        vm.io_host.env.set_env(key, &v_str);
        res.push(RLogical::True);
    }
    Ok(EvalOutput::invis(RVal::lgl_vec(res)))
}

/// Evaluates `Sys.unsetenv(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(logical(n))`.
///
/// # Errors
/// Propagates character coercion errors.
pub fn eval_sys_unsetenv(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x_val = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let mut out = Vec::new();
    for opt in to_chr_vec(x_val)? {
        let ok = opt.is_some_and(|k| vm.io_host.env.unset_env(&k));
        out.push(RLogical::from_bool(ok));
    }
    Ok(EvalOutput::invis(RVal::lgl_vec(out)))
}

/// Evaluates `Sys.getpid()` returning the session process identifier.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// Scalar integer PID [`FlowResult`].
///
/// # Errors
/// Infallible on active `EnvVarPort` sessions.
pub fn eval_sys_getpid(vm: &Vm) -> FlowResult {
    let pid = vm.io_host.env.get_pid();
    Ok(EvalOutput::vis(RVal::scalar_int(
        RInteger::from_finite_i32(pid).unwrap_or(RInteger::ONE),
    )))
}

/// Evaluates `Sys.info()` returning the 8-element named platform metadata vector.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
///
/// # Returns
/// Named `character(8)` [`FlowResult`].
///
/// # Errors
/// Infallible on active `EnvVarPort` sessions.
pub fn eval_sys_info(vm: &Vm) -> FlowResult {
    let info = vm.io_host.env.sys_info();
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
    Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    )))))
}

/// Evaluates `Sys.which(names)` searching `PATH` via `VfsPort`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// Named `character` vector (`""` when executable is not found).
///
/// # Errors
/// Propagates non-character error.
pub fn eval_sys_which(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let n_val = Vm::arg_by_tag_or_pos(args, "names", 0)
        .ok_or_else(|| rt_err("argument \"names\" is missing, with no default"))?;
    if n_val.typeof_str() != "character" {
        return Err(rt_err("'names' is not a character vector").into());
    }
    let names = to_chr_vec(n_val).unwrap_or_default();
    let resolved: Vec<Option<String>> = names
        .iter()
        .map(|opt| {
            opt.as_ref().map(|nm| {
                vm.io_host
                    .env
                    .which(nm, vm.io_host.vfs.as_ref())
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

/// Evaluates `Sys.sleep(time)` sleeping via `IoClockPort::sleep_secs`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(NULL)`.
///
/// # Errors
/// Propagates negative, `NA`, or non-numeric `time` errors.
pub fn eval_sys_sleep(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let t_val = Vm::arg_by_tag_or_pos(args, "time", 0)
        .ok_or_else(|| rt_err("argument \"time\" is missing, with no default"))?;
    let mut warns = Vec::new();
    let secs = to_dbl_vec(t_val, &mut warns)?
        .first()
        .copied()
        .filter(|d| !d.is_na_or_nan())
        .map(RDouble::to_f64)
        .ok_or_else(|| rt_err("invalid 'time' value in Sys.sleep"))?;
    vm.io_host.clock.sleep_secs(secs)?;
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `Sys.chmod(paths, mode = "0777", use_umask = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `invisible(logical(n))`.
///
/// # Errors
/// Propagates invalid octal mode or coercion errors.
pub fn eval_sys_chmod(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let p_val = Vm::arg_by_tag_or_pos(args, "paths", 0)
        .ok_or_else(|| rt_err("argument \"paths\" is missing, with no default"))?;
    let paths = to_chr_vec(p_val)?;
    let mode_oct = parse_single_octal_mode(Vm::arg_by_tag_or_pos(args, "mode", 1), 0o777)?;
    let use_umask = opt_bool_arg(vm, args, "use_umask", 2, true)?;
    let mut out = Vec::with_capacity(paths.len());
    for opt in paths {
        let ok = opt
            .filter(|s| !s.is_empty())
            .is_some_and(|p| vm.io_host.vfs.chmod(&p, mode_oct, use_umask));
        out.push(RLogical::from_bool(ok));
    }
    Ok(EvalOutput::invis(RVal::lgl_vec(out)))
}

/// Evaluates `Sys.umask(mode = NA)` querying or updating the session octal file-creation mask.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
///
/// # Returns
/// `"octmode"` scalar [`FlowResult`] (visible on `NA` query, invisible on update).
///
/// # Errors
/// Propagates invalid octal mode errors.
pub fn eval_sys_umask(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let mode_arg = Vm::arg_by_tag_or_pos(args, "mode", 0);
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
        let cur = i32::try_from(vm.io_host.vfs.umask(None)).unwrap_or(0);
        let r_int = RInteger::from_finite_i32(cur).unwrap_or(RInteger::ZERO);
        Ok(EvalOutput::vis(make_octmode_rval(vec![r_int])))
    } else {
        let next = parse_single_octal_mode(mode_arg, 0o022)?;
        let prev = i32::try_from(vm.io_host.vfs.umask(Some(next))).unwrap_or(0);
        let r_int = RInteger::from_finite_i32(prev).unwrap_or(RInteger::ZERO);
        Ok(EvalOutput::invis(make_octmode_rval(vec![r_int])))
    }
}

/// Evaluates `system2(command, args = character(), stdout = "", stderr = "", stdin = "", input = NULL, env = character(), ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID for warnings.
///
/// # Returns
/// Captured `character` vector when `stdout = TRUE` or `stderr = TRUE`, else `integer(1)` exit code.
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or process spawn / I/O errors.
pub fn eval_system2_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let command = opt_str_arg(args, "command", 0, "")?;
    if command.is_empty() {
        return Err(rt_err("non-empty 'command' required in system2").into());
    }
    let cmd_args: Vec<String> = Vm::arg_by_tag_or_pos(args, "args", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();

    let stdout_disp = StreamDisposition::parse(vm, Vm::arg_by_tag_or_pos(args, "stdout", 2))?;
    let stderr_disp = StreamDisposition::parse(vm, Vm::arg_by_tag_or_pos(args, "stderr", 3))?;
    let stdin_bytes = resolve_system2_stdin(vm, args)?;
    let env_pairs = parse_system2_env_pairs(args)?;

    let req = ProcessSpawnRequest {
        command,
        args: cmd_args,
        stdin_bytes,
        env_pairs,
        cwd: vm.io_host.vfs.getcwd(),
    };
    let res = vm.io_host.process.spawn_process(&req)?;
    finish_process_output(
        vm,
        &ProcessCompletion {
            exit_code: res.exit_code,
            out_bytes: &res.stdout,
            err_bytes: &res.stderr,
            out_disp: &stdout_disp,
            err_disp: &stderr_disp,
            env_id,
        },
    )
}

/// Resolves child `stdin` bytes from either `input = character()` or `stdin = "path"` in `system2`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated `system2` call arguments.
///
/// # Returns
/// Optional child stdin byte vector.
///
/// # Errors
/// Propagates character coercion or VFS file read errors.
fn resolve_system2_stdin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<Option<Vec<u8>>> {
    let stdin_path = opt_str_arg(args, "stdin", 4, "")?;
    if let Some(in_val) = Vm::arg_by_tag_or_pos(args, "input", 5)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let mut joined = to_chr_vec(in_val)?
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
            .join("\n");
        joined.push('\n');
        Ok(Some(joined.into_bytes()))
    } else if !stdin_path.is_empty() {
        Ok(Some(vm.io_host.vfs.read_file(&stdin_path)?))
    } else {
        Ok(None)
    }
}

/// Parses `KEY=VALUE` strings from `env = character()` in `system2`.
///
/// # Arguments
/// * `args` - Evaluated `system2` call arguments.
///
/// # Returns
/// `(key, value)` environment override pairs.
///
/// # Errors
/// Propagates character coercion errors.
fn parse_system2_env_pairs(args: &[(Option<String>, RVal)]) -> FlowResult<Vec<(String, String)>> {
    let mut env_pairs = Vec::new();
    if let Some(ev) = Vm::arg_by_tag_or_pos(args, "env", 6)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        for entry in to_chr_vec(ev)?.into_iter().flatten() {
            if let Some((k, v)) = entry.split_once('=') {
                env_pairs.push((k.to_owned(), v.to_owned()));
            }
        }
    }
    Ok(env_pairs)
}

/// Evaluates `system(command, intern = FALSE, ignore.stdout = FALSE, ignore.stderr = FALSE, wait = TRUE, input = NULL, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `args` - Evaluated call arguments.
/// * `env_id` - Caller environment ID for warnings.
///
/// # Returns
/// Captured `character` lines when `intern = TRUE`, else `integer(1)` exit status.
///
/// # Errors
/// Propagates `E0908` on freestanding `WASM` or process errors.
pub fn eval_system_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let command = opt_str_arg(args, "command", 0, "")?;
    let intern = opt_bool_arg(vm, args, "intern", 1, false)?;
    let ignore_out = opt_bool_arg(vm, args, "ignore.stdout", 2, false)?;
    let ignore_err = opt_bool_arg(vm, args, "ignore.stderr", 3, false)?;
    let stdin_bytes = if let Some(in_val) = Vm::arg_by_tag_or_pos(args, "input", 5)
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
    let cwd = vm.io_host.vfs.getcwd();
    let req = build_shell_command_request(&command, &cwd, stdin_bytes);
    let res = vm.io_host.process.spawn_process(&req)?;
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
    finish_process_output(
        vm,
        &ProcessCompletion {
            exit_code: res.exit_code,
            out_bytes: &res.stdout,
            err_bytes: &res.stderr,
            out_disp: &out_disp,
            err_disp: &err_disp,
            env_id,
        },
    )
}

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
        /// Destination VFS file path.
        String,
    ),
}

impl StreamDisposition {
    /// Parses a `stdout` or `stderr` argument (`""`, `TRUE`, `FALSE`, `NULL`, or filename).
    ///
    /// # Arguments
    /// * `vm` - Active [`Vm`] session.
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

/// Completed subprocess payload and stream routing parameters for [`finish_process_output`].
struct ProcessCompletion<'a> {
    /// Child process exit status code.
    exit_code: i32,
    /// Child process standard output bytes.
    out_bytes: &'a [u8],
    /// Child process standard error bytes.
    err_bytes: &'a [u8],
    /// Standard output routing policy.
    out_disp: &'a StreamDisposition,
    /// Standard error routing policy.
    err_disp: &'a StreamDisposition,
    /// Caller environment ID for non-zero status warnings.
    env_id: u32,
}

/// Routes child process `stdout`/`stderr` bytes according to `done` and builds the R return value.
///
/// # Arguments
/// * `vm` - Active [`Vm`] session.
/// * `done` - [`ProcessCompletion`] output and disposition bundle.
///
/// # Returns
/// Captured `character` vector or `integer(1)` exit status.
///
/// # Errors
/// Propagates file write or warning handler errors.
fn finish_process_output(vm: &mut Vm, done: &ProcessCompletion<'_>) -> FlowResult {
    let mut captured: Vec<Option<String>> = Vec::new();
    let mut returning_capture = false;

    match done.out_disp {
        StreamDisposition::Capture => {
            returning_capture = true;
            captured.extend(split_output_lines(done.out_bytes).into_iter().map(Some));
        }
        StreamDisposition::Console => {
            if !done.out_bytes.is_empty() {
                vm.emit_stdout_str(&String::from_utf8_lossy(done.out_bytes));
            }
        }
        StreamDisposition::File(p) => {
            vm.io_host.vfs.write_file(p, done.out_bytes, false)?;
        }
        StreamDisposition::Discard => {}
    }

    match done.err_disp {
        StreamDisposition::Capture => {
            returning_capture = true;
            captured.extend(split_output_lines(done.err_bytes).into_iter().map(Some));
        }
        StreamDisposition::Console => {
            if !done.err_bytes.is_empty() {
                let txt = String::from_utf8_lossy(done.err_bytes);
                if !vm.emit_message_str(&txt) {
                    vm.emit_stdout_str(&txt);
                }
            }
        }
        StreamDisposition::File(p) => {
            vm.io_host.vfs.write_file(p, done.err_bytes, false)?;
        }
        StreamDisposition::Discard => {}
    }

    if returning_capture {
        let mut val = RVal::chr_vec(captured);
        if done.exit_code != 0 {
            let _ = val.attrs_mut(&mut vm.cow_copies).map(|at| {
                at.custom.insert(
                    "status".to_owned(),
                    RVal::scalar_int(
                        RInteger::from_finite_i32(done.exit_code).unwrap_or(RInteger::ONE),
                    ),
                )
            });
            let msg = format!("running command had status {}", done.exit_code);
            vm.signal_warning(&msg, done.env_id)?;
        }
        Ok(EvalOutput::vis(val))
    } else {
        Ok(EvalOutput::vis(RVal::scalar_int(
            RInteger::from_finite_i32(done.exit_code).unwrap_or(RInteger::ONE),
        )))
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
