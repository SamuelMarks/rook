// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `package_version`, `packageDescription`, `system.file`, `stopifnot`, and environment helpers.

use super::loader::{
    ensure_attached_std_hydrated, load_namespace_by_name, locate_package_dir,
    read_package_manifest_only,
};
use super::search_exports::current_search_names;
use super::{
    check_env_mutable, environment_display_name, extract_sym_or_str_arg,
    find_binding_env_for_super_or_inherits, lookup_var_direct_in_env, opt_bool_val,
    parse_optional_str_vec, req_arg, resolve_env_or_search_arg, search_pos_to_env_id,
    update_env_slot,
};
use crate::pkg_manifest::PackageVersion;
use crate::std_packages::{DatasetKind, StdPackageKind};
use rook_core::{RInteger, RLogical};
use rook_error::RookError;
use rook_eval_core::coerce::{to_chr_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::VIRTUAL_SYSTEM_LIB;
use rook_eval_core::value::{EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use std::rc::Rc;

/// Constructs an R `"package_version"` / `"numeric_version"` classed list of integer vectors.
///
/// # Arguments
/// * `versions` - Parsed [`PackageVersion`] values.
/// * `is_pkg_ver` - Attaches `c("package_version", "numeric_version")` when `true`.
///
/// # Returns
/// Classed `RVal::List`.
#[must_use]
pub fn build_numeric_version_rval(versions: &[PackageVersion], is_pkg_ver: bool) -> RVal {
    let elems: Vec<RVal> = versions
        .iter()
        .map(|pv| {
            let ints: Vec<RInteger> = pv
                .components
                .iter()
                .map(|&c| {
                    let i = i32::try_from(c).unwrap_or(i32::MAX);
                    RInteger::from_finite_i32(i).unwrap_or(RInteger::ZERO)
                })
                .collect();
            RVal::int_vec(ints)
        })
        .collect();
    let cls = if is_pkg_ver {
        vec!["package_version".to_owned(), "numeric_version".to_owned()]
    } else {
        vec!["numeric_version".to_owned()]
    };
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            class: Some(cls),
            ..RAttrs::default()
        },
    }))
}

/// Coerces an [`RVal`] (`"numeric_version"` list or character vector) into [`PackageVersion`]s.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Vector of `Option<PackageVersion>` (`None` for `NA`).
///
/// # Errors
/// Propagates version parse errors on non-`NA` malformed strings.
fn coerce_to_package_versions(val: &RVal) -> FlowResult<Vec<Option<PackageVersion>>> {
    if let RVal::List(lb) = val
        && lb
            .attrs
            .class
            .as_ref()
            .is_some_and(|c| c.iter().any(|s| s == "numeric_version"))
    {
        let mut out = Vec::with_capacity(lb.elems.len());
        for el in &lb.elems {
            let mut warns = Vec::new();
            let ints = to_int_vec(el, &mut warns)?;
            if ints.is_empty() || ints.iter().any(|i| i.is_na()) {
                out.push(None);
            } else {
                let comps: Vec<u32> = ints
                    .iter()
                    .map(|i| u32::try_from(i.to_finite_i32().unwrap_or(0)).unwrap_or(0))
                    .collect();
                let raw = comps
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(".");
                out.push(Some(PackageVersion {
                    components: comps,
                    raw,
                }));
            }
        }
        return Ok(out);
    }
    let chrs = to_chr_vec(val)?;
    let mut out = Vec::with_capacity(chrs.len());
    for opt_s in chrs {
        match opt_s {
            Some(s) => out.push(Some(PackageVersion::parse(&s)?)),
            None => out.push(None),
        }
    }
    Ok(out)
}

/// Dispatches package version, metadata, `system.file`, `data`, `stopifnot`, and env builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1401`, `E1404`, version parsing, or assertion errors.
pub(super) fn eval_ns_pkg_or_env_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "find.package" | "path.package" => {
            eval_find_or_path_package(vm, name == "path.package", args)
        }
        "system.file" => eval_system_file_builtin(vm, args),
        "packageVersion"
        | "package_version"
        | "numeric_version"
        | "as.character.numeric_version"
        | "print.numeric_version"
        | "[[.numeric_version"
        | "Ops.numeric_version" => eval_numeric_version_family(vm, name, args, env_id),
        "packageDescription" => eval_package_description_builtin(vm, args, env_id),
        "print.packageDescription" => Ok(eval_print_package_description(vm, args)),
        "data" => eval_data_builtin(vm, args, env_id),
        "stopifnot" => eval_stopifnot_builtin(args),
        ".rook_load_dataset" => {
            let ds_name = extract_sym_or_str_arg(args.first().map(|(_, v)| v))?;
            let Some(kind) = DatasetKind::from_name(&ds_name) else {
                return Err(rt_err(format!("unknown clean-room dataset '{ds_name}'")).into());
            };
            Ok(EvalOutput::vis(kind.materialize()))
        }
        ".rook_cmrg_step" => eval_cmrg_step_builtin(vm, args, env_id),
        _ => eval_env_helper_builtin(vm, name, args, env_id),
    }
}

/// Evaluates `packageVersion`, `package_version`, `numeric_version`, and S3 methods on them.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Version object, formatted string, or logical comparison [`FlowResult`].
///
/// # Errors
/// Propagates version parse or missing package errors.
fn eval_numeric_version_family(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "packageVersion" => {
            let pkg = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "pkg", 0))?;
            let lib_loc = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "lib.loc", 1))?;
            let manifest = read_package_manifest_only(vm, &pkg, lib_loc.as_deref())?;
            Ok(EvalOutput::vis(build_numeric_version_rval(
                &[manifest.version],
                true,
            )))
        }
        "package_version" | "numeric_version" => {
            let x = req_arg(args, "x", 0, "argument \"x\" is missing")?;
            let strict = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "strict", 1), true)?;
            let chrs = to_chr_vec(x)?;
            let mut parsed = Vec::with_capacity(chrs.len());
            for opt_s in chrs {
                if let Some(s) = opt_s {
                    match PackageVersion::parse(&s) {
                        Ok(pv) => parsed.push(pv),
                        Err(e) if strict => return Err(e.into()),
                        Err(_) => parsed.push(PackageVersion {
                            components: Vec::new(),
                            raw: String::new(),
                        }),
                    }
                } else if strict {
                    return Err(rt_err("invalid version specification 'NA'").into());
                } else {
                    parsed.push(PackageVersion {
                        components: Vec::new(),
                        raw: String::new(),
                    });
                }
            }
            Ok(EvalOutput::vis(build_numeric_version_rval(
                &parsed,
                name == "package_version",
            )))
        }
        "as.character.numeric_version" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            let vers = coerce_to_package_versions(x)?;
            let out: Vec<Option<String>> = vers
                .into_iter()
                .map(|opt| {
                    opt.filter(|p| !p.components.is_empty())
                        .map(|p| p.canonical_dot_str())
                })
                .collect();
            Ok(EvalOutput::vis(RVal::chr_vec(out)))
        }
        "print.numeric_version" => {
            let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let vers = coerce_to_package_versions(&x)?;
            let strs: Vec<String> = vers
                .into_iter()
                .map(|opt| {
                    opt.filter(|p| !p.components.is_empty()).map_or_else(
                        || "<NA>".to_owned(),
                        |p| format!("'{}'", p.canonical_dot_str()),
                    )
                })
                .collect();
            if !strs.is_empty() {
                vm.emit_stdout_str(&format!("[1] {}\n", strs.join(" ")));
            }
            Ok(EvalOutput::invis(x))
        }
        "[[.numeric_version" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            let idx = vm
                .opt_usize_arg(args.get(1).map(|(_, v)| v), env_id)?
                .unwrap_or(1);
            let RVal::List(lb) = x else {
                return Err(rt_err("invalid numeric_version object").into());
            };
            let Some(elem) = lb.elems.get(idx.saturating_sub(1)).cloned() else {
                return Err(rt_err("subscript out of bounds").into());
            };
            Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                elems: vec![elem],
                is_pairlist: false,
                is_expr_vec: false,
                attrs: RAttrs {
                    class: lb.attrs.class.clone(),
                    ..RAttrs::default()
                },
            }))))
        }
        _ => eval_ops_numeric_version(vm, args),
    }
}

/// Evaluates `print.packageDescription(x, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x]`.
///
/// # Returns
/// Invisible `x`.
fn eval_print_package_description(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    if let RVal::List(lb) = &x
        && let Some(ref nms) = lb.attrs.names
    {
        for (i, el) in lb.elems.iter().enumerate() {
            let k = nms.get(i).and_then(Option::as_deref).unwrap_or("");
            let v = to_chr_vec(el)
                .ok()
                .and_then(|c| c.first().cloned().flatten())
                .unwrap_or_else(|| "NA".to_owned());
            vm.emit_stdout_str(&format!("{k}: {v}\n"));
        }
    }
    EvalOutput::invis(x)
}

/// Evaluates `stopifnot(...)` checking that every non-`local` assertion expression is all `TRUE`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` assertions.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when any assertion is empty, `FALSE`, or `NA`.
fn eval_stopifnot_builtin(args: &[(Option<String>, RVal)]) -> FlowResult {
    for (tag, val) in args {
        if tag.as_deref() == Some("local") {
            continue;
        }
        let lgls = to_lgl_vec(val)?;
        if lgls.is_empty() || lgls.iter().any(|l| *l != RLogical::True) {
            return Err(rt_err("stopifnot() assertion is not all TRUE").into());
        }
    }
    Ok(EvalOutput::invis(RVal::Null))
}

/// Evaluates `.rook_cmrg_step(seed, is_substream)` via `rook-eval-io`'s `nextRNGStream` builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[seed_int_vec, is_substream_bool]`.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Stepped `.Random.seed` integer vector [`EvalOutput`].
///
/// # Errors
/// Propagates `E1201` if `seed` is not a valid `"L'Ecuyer-CMRG"` seed vector.
fn eval_cmrg_step_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let seed_val = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let is_sub = opt_bool_val(vm, args.get(1).map(|(_, v)| v), false)?;
    let target_op = if is_sub {
        "nextRNGSubStream"
    } else {
        "nextRNGStream"
    };
    vm.domain_ports
        .io
        .eval_io_builtin(vm, target_op, &[(None, seed_val)], env_id)
}

/// Evaluates `assign`, `environmentName`, `parent.env`, `parent.env<-`, `list2env`, and
/// `as.list.environment`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Environment helper builtin name.
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates `E1404` sealed mutation, parent cycle, or invalid environment errors.
fn eval_env_helper_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "assign" => eval_assign_builtin(vm, args, env_id),
        "environmentName" => {
            let target = args.first().map_or(&RVal::Null, |(_, v)| v);
            let RVal::Env(eid) = target else {
                return Ok(EvalOutput::vis(RVal::scalar_str("")));
            };
            Ok(EvalOutput::vis(RVal::scalar_str(environment_display_name(
                vm, *eid,
            ))))
        }
        "parent.env" => {
            let target = args.first().map_or(&RVal::Null, |(_, v)| v);
            let RVal::Env(eid) = target else {
                return Err(rt_err("argument is not an environment").into());
            };
            if *eid == Vm::EMPTY_ENV {
                return Err(rt_err("the empty environment has no parent").into());
            }
            let parent_id = usize::try_from(*eid)
                .ok()
                .and_then(|i| vm.envs.get(i))
                .and_then(|e| e.parent)
                .unwrap_or(Vm::EMPTY_ENV);
            Ok(EvalOutput::vis(RVal::Env(parent_id)))
        }
        "parent.env<-" => eval_parent_env_assign(vm, args),
        "list2env" => eval_list2env_builtin(vm, args, env_id),
        _ => eval_as_list_environment(vm, args),
    }
}

/// Evaluates `parent.env(env) <- value` enforcing cycle detection and sealed environment guards.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[env, value]`.
///
/// # Returns
/// Updated `RVal::Env`.
///
/// # Errors
/// Rejects non-environments, `emptyenv`/`baseenv`, sealed targets, or parent cycles.
fn eval_parent_env_assign(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let target = Vm::arg_by_tag_or_pos(args, "env", 0).unwrap_or(&RVal::Null);
    let val = Vm::arg_by_tag_or_pos(args, "value", 1).unwrap_or(&RVal::Null);
    let RVal::Env(eid) = target else {
        return Err(rt_err("argument is not an environment").into());
    };
    let RVal::Env(new_parent) = val else {
        return Err(rt_err("parent must be an environment").into());
    };
    if *eid == Vm::EMPTY_ENV || *eid == Vm::BASE_ENV {
        return Err(rt_err("cannot set parent of empty or base environment").into());
    }
    check_env_mutable(vm, *eid, "<parent.env>")?;
    let mut check = Some(*new_parent);
    while let Some(cur) = check {
        if cur == *eid {
            return Err(rt_err("cycles in parent.env chain are not allowed").into());
        }
        check = usize::try_from(cur)
            .ok()
            .and_then(|i| vm.envs.get(i))
            .and_then(|e| e.parent);
    }
    update_env_slot(vm, *eid, |slot| slot.parent = Some(*new_parent));
    Ok(EvalOutput::vis(RVal::Env(*eid)))
}

/// Evaluates `list2env(x, envir = NULL, parent = parent.frame())`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Populated `RVal::Env`.
///
/// # Errors
/// Rejects non-lists or sealed target environments (`E1404`).
fn eval_list2env_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let RVal::List(lb) = x else {
        return Err(rt_err("first argument must be a named list").into());
    };
    let target_eid = match Vm::arg_by_tag_or_pos(args, "envir", 1) {
        None | Some(RVal::Null | RVal::MissingArg) => {
            let p_eid = match Vm::arg_by_tag_or_pos(args, "parent", 2) {
                None | Some(RVal::Null | RVal::MissingArg) => env_id,
                Some(pv) => resolve_env_or_search_arg(vm, pv)?,
            };
            vm.alloc_env(Some(p_eid))
        }
        Some(ev) => resolve_env_or_search_arg(vm, ev)?,
    };
    check_env_mutable(vm, target_eid, "<list2env>")?;
    if let Some(ref nms) = lb.attrs.names {
        for (i, elem) in lb.elems.iter().enumerate() {
            if let Some(Some(k)) = nms.get(i)
                && !k.is_empty()
            {
                vm.set_var(target_eid, k.clone(), elem.clone());
            }
        }
    }
    Ok(EvalOutput::vis(RVal::Env(target_eid)))
}

/// Evaluates `as.list.environment(x, all.names = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x, all.names]`.
///
/// # Returns
/// Named list of resolved bindings.
///
/// # Errors
/// Rejects non-environment arguments or propagates promise forcing errors.
fn eval_as_list_environment(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let RVal::Env(eid) = x else {
        return Err(rt_err("argument is not an environment").into());
    };
    let all_names = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "all.names", 1), false)?;
    ensure_attached_std_hydrated(vm, *eid);
    let keys: Vec<String> = usize::try_from(*eid)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .map_or_default(|e| {
            e.bindings
                .keys()
                .filter(|k| all_names || !k.starts_with('.'))
                .cloned()
                .collect()
        });
    let mut elems = Vec::with_capacity(keys.len());
    let mut names = Vec::with_capacity(keys.len());
    for k in keys {
        elems.push(lookup_var_direct_in_env(vm, *eid, &k)?);
        names.push(Some(k));
    }
    Ok(EvalOutput::vis(RVal::list_with_names(
        elems,
        (!names.is_empty()).then_some(names),
    )))
}

/// Evaluates `find.package(package, lib.loc = NULL, quiet = FALSE)` and `path.package(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `loaded_only` - `true` for `path.package`, `false` for `find.package`.
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Character vector of resolved package directory paths.
///
/// # Errors
/// Returns [`RookError::PackageNotFound`] (`E1401`) when `!quiet` and a package is missing.
fn eval_find_or_path_package(
    vm: &Vm,
    loaded_only: bool,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let quiet = opt_bool_val(
        vm,
        Vm::arg_by_tag_or_pos(args, "quiet", if loaded_only { 1 } else { 2 }),
        false,
    )?;
    let pkgs: Vec<String> = match Vm::arg_by_tag_or_pos(args, "package", 0) {
        None | Some(RVal::Null | RVal::MissingArg) => current_search_names(vm)
            .into_iter()
            .filter_map(|s| s.strip_prefix("package:").map(str::to_owned))
            .collect(),
        Some(v) => to_chr_vec(v)?.into_iter().flatten().collect(),
    };
    let lib_loc = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "lib.loc", 1))?;
    let search_libs = lib_loc.unwrap_or_else(|| vm.namespaces.lib_paths.clone());

    let mut found = Vec::new();
    for pkg in pkgs {
        if loaded_only {
            if let Some(ns) = vm.namespaces.get_by_name(&pkg) {
                found.push(Some(ns.pkg_dir.clone()));
            } else if let Some(std_k) = StdPackageKind::from_name(&pkg)
                && vm
                    .namespaces
                    .search_entries
                    .iter()
                    .any(|e| e.package_name.as_deref() == Some(pkg.as_str()))
            {
                found.push(Some(std_k.virtual_lib_dir()));
            } else if pkg == "base" {
                found.push(Some(StdPackageKind::Base.virtual_lib_dir()));
            } else if !quiet {
                return Err(rt_err(format!("none of the packages ('{pkg}') are loaded")).into());
            }
        } else if let Some(dir) = locate_package_dir(vm, &pkg, &search_libs) {
            found.push(Some(dir));
        } else if !quiet {
            return Err(RookError::PackageNotFound { package: pkg }.into());
        }
    }
    Ok(EvalOutput::vis(RVal::chr_vec(found)))
}

/// Evaluates `system.file(..., package = "base", lib.loc = NULL, mustWork = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Variadic path components plus `package`, `lib.loc`, `mustWork`.
///
/// # Returns
/// Resolved path string [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `mustWork = TRUE` and missing.
fn eval_system_file_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let mut pkg = "base".to_owned();
    let mut lib_loc: Option<Vec<String>> = None;
    let mut must_work = false;
    let mut segments: Vec<String> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("package") => pkg = extract_sym_or_str_arg(Some(val))?,
            Some("lib.loc") => lib_loc = parse_optional_str_vec(Some(val))?,
            Some("mustWork") => must_work = vm.eval_scalar_cond(val)?,
            _ => {
                for s in to_chr_vec(val)?.into_iter().flatten() {
                    if !s.is_empty() {
                        segments.push(s);
                    }
                }
            }
        }
    }

    let search_libs = lib_loc.unwrap_or_else(|| vm.namespaces.lib_paths.clone());
    let Some(pkg_dir) = locate_package_dir(vm, &pkg, &search_libs) else {
        if must_work {
            return Err(rt_err(format!("no file found in package '{pkg}'")).into());
        }
        return Ok(EvalOutput::vis(RVal::scalar_str("")));
    };
    if segments.is_empty() {
        return Ok(EvalOutput::vis(RVal::scalar_str(pkg_dir)));
    }

    let rel = segments.join("/");
    let direct = format!("{pkg_dir}/{rel}");
    if vm.io_host.vfs.metadata(&direct).is_some() {
        return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
    }
    let inst_candidate = format!("{pkg_dir}/inst/{rel}");
    if vm.io_host.vfs.metadata(&inst_candidate).is_some() {
        return Ok(EvalOutput::vis(RVal::scalar_str(inst_candidate)));
    }
    if pkg_dir.starts_with(VIRTUAL_SYSTEM_LIB) && rel == "DESCRIPTION" {
        return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
    }
    let _ = load_namespace_by_name(vm, &pkg, Some(&search_libs));
    if let Some(ns) = vm.namespaces.get_by_name(&pkg)
        && (ns.embedded_files.contains_key(&rel)
            || ns.embedded_files.contains_key(&format!("inst/{rel}")))
    {
        return Ok(EvalOutput::vis(RVal::scalar_str(direct)));
    }

    if must_work {
        Err(rt_err(format!("no file '{rel}' found in package '{pkg}'")).into())
    } else {
        Ok(EvalOutput::vis(RVal::scalar_str("")))
    }
}

/// Evaluates `Ops.numeric_version` (`==`, `!=`, `<`, `<=`, `>`, `>=`) on `"numeric_version"`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[lhs, rhs]`.
///
/// # Returns
/// Logical vector [`EvalOutput`].
///
/// # Errors
/// Propagates version parse errors on malformed RHS strings.
fn eval_ops_numeric_version(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let op = vm
        .builtin_s3_generic_stack
        .last()
        .map_or("==", String::as_str);
    let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
    let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let (lv, rv) = coerce_to_package_versions(lhs)
        .and_then(|l| coerce_to_package_versions(rhs).map(|r| (l, r)))?;
    if lv.is_empty() || rv.is_empty() {
        return Ok(EvalOutput::vis(RVal::lgl_vec(Vec::new())));
    }
    let n = lv.len().max(rv.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let l_opt = lv
            .get(i.checked_rem(lv.len()).unwrap_or(0))
            .and_then(Option::as_ref);
        let r_opt = rv
            .get(i.checked_rem(rv.len()).unwrap_or(0))
            .and_then(Option::as_ref);
        let (Some(a), Some(b)) = (l_opt, r_opt) else {
            out.push(RLogical::Na);
            continue;
        };
        let res = match op {
            "==" => a == b,
            "!=" => a != b,
            "<" => a < b,
            "<=" => a <= b,
            ">" => a > b,
            ">=" => a >= b,
            _ => {
                return Err(rt_err(format!(
                    "operator '{op}' not meaningful for package_version"
                ))
                .into());
            }
        };
        out.push(RLogical::from_bool(res));
    }
    Ok(EvalOutput::vis(RVal::lgl_vec(out)))
}

/// Evaluates `packageDescription(pkg, lib.loc = NULL, fields = NULL, drop = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[pkg, lib.loc, fields, drop]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `"packageDescription"` named list (or scalar string / `NA` when missing).
///
/// # Errors
/// Propagates argument coercion errors.
fn eval_package_description_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let pkg = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "pkg", 0))?;
    let lib_loc = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "lib.loc", 1))?;
    let fields = parse_optional_str_vec(Vm::arg_by_tag_or_pos(args, "fields", 2))?;
    let drop = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "drop", 3), true)?;

    let Ok(manifest) = read_package_manifest_only(vm, &pkg, lib_loc.as_deref()) else {
        vm.signal_warning(&format!("no package '{pkg}' was found"), env_id)?;
        return Ok(EvalOutput::vis(RVal::scalar_lgl(RLogical::Na)));
    };

    if let Some(req_fields) = fields {
        if req_fields.len() == 1 && drop {
            let f0 = req_fields.first().map_or("", String::as_str);
            let val = manifest.raw_fields.get(f0).cloned();
            return Ok(EvalOutput::vis(RVal::chr_vec(vec![val])));
        }
        let mut elems = Vec::with_capacity(req_fields.len());
        let mut names = Vec::with_capacity(req_fields.len());
        for f in req_fields {
            let val = manifest.raw_fields.get(&f).cloned();
            elems.push(RVal::chr_vec(vec![val]));
            names.push(Some(f));
        }
        return Ok(EvalOutput::vis(make_pkg_desc_list(elems, names)));
    }

    let mut elems = Vec::with_capacity(manifest.raw_fields.len());
    let mut names = Vec::with_capacity(manifest.raw_fields.len());
    for (k, v) in &manifest.raw_fields {
        elems.push(RVal::scalar_str(v.clone()));
        names.push(Some(k.clone()));
    }
    Ok(EvalOutput::vis(make_pkg_desc_list(elems, names)))
}

/// Evaluates `utils::data(..., list = character(), package = NULL, envir = .GlobalEnv)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Dataset names plus optional `list`, `package`, and `envir`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Character vector of loaded dataset names (invisible).
///
/// # Errors
/// Propagates sealed-environment or missing dataset errors.
fn eval_data_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let mut ds_names: Vec<String> = Vec::new();
    let mut pkg_opt: Option<String> = None;
    let mut target_env = Vm::GLOBAL_ENV;

    for (tag, val) in args {
        match tag.as_deref() {
            Some("package") => {
                if !matches!(val, RVal::Null | RVal::MissingArg) {
                    pkg_opt = Some(extract_sym_or_str_arg(Some(val))?);
                }
            }
            Some("envir") => target_env = resolve_env_or_search_arg(vm, val)?,
            Some("lib.loc" | "verbose" | "overwrite") => {}
            _ => ds_names.extend(to_chr_vec(val)?.into_iter().flatten()),
        }
    }
    check_env_mutable(vm, target_env, "<data>")?;

    let mut loaded_names = Vec::new();
    for ds in ds_names {
        if let Some(ref p) = pkg_opt {
            let ns_id = load_namespace_by_name(vm, p, None)?;
            let ns_env = vm
                .namespaces
                .get(ns_id)
                .map_or(Vm::BASE_ENV, |n| n.ns_env_id);
            let val = lookup_var_direct_in_env(vm, ns_env, &ds)?;
            vm.set_var(target_env, ds.clone(), val);
            loaded_names.push(Some(ds));
        } else if let Some(kind) = DatasetKind::from_name(&ds) {
            vm.set_var(target_env, ds.clone(), kind.materialize());
            loaded_names.push(Some(ds));
        } else {
            vm.signal_warning(&format!("data set '{ds}' not found"), env_id)?;
        }
    }
    Ok(EvalOutput::invis(RVal::chr_vec(loaded_names)))
}

/// Evaluates `assign(x, value, pos = -1, envir = as.environment(pos), inherits = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x, value, pos, envir, inherits]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Assigned `value` (invisible).
///
/// # Errors
/// Returns [`RookError::NamespaceSealedMutation`] (`E1404`) if the target environment is sealed.
fn eval_assign_builtin(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let sym = extract_sym_or_str_arg(Vm::arg_by_tag_or_pos(args, "x", 0))?;
    let val = req_arg(
        args,
        "value",
        1,
        "argument \"value\" is missing, with no default",
    )?
    .clone();
    let target_eid = if let Some(ev) =
        Vm::arg_by_tag_or_pos(args, "envir", 3).filter(|v| !matches!(v, RVal::MissingArg))
    {
        resolve_env_or_search_arg(vm, ev)?
    } else if let Some(pv) =
        Vm::arg_by_tag_or_pos(args, "pos", 2).filter(|v| !matches!(v, RVal::MissingArg))
    {
        if matches!(pv.typeof_str(), "integer" | "double") {
            let mut warns = Vec::new();
            let pos = to_int_vec(pv, &mut warns)
                .unwrap_or_default()
                .first()
                .and_then(|i| i.to_finite_i32())
                .unwrap_or(-1);
            if pos < 0 {
                env_id
            } else {
                search_pos_to_env_id(vm, pos)?
            }
        } else {
            resolve_env_or_search_arg(vm, pv)?
        }
    } else {
        env_id
    };
    let inherits = opt_bool_val(vm, Vm::arg_by_tag_or_pos(args, "inherits", 4), false)?;

    let dest_eid = if inherits {
        find_binding_env_for_super_or_inherits(vm, target_eid, &sym)
    } else {
        target_eid
    };
    vm.write_var_checked(dest_eid, sym, val.clone())?;
    Ok(EvalOutput::invis(val))
}

/// Wraps `(elems, names)` into an S3 `"packageDescription"` classed [`RVal::List`].
///
/// # Arguments
/// * `elems` - Field value [`RVal`]s.
/// * `names` - Field name labels.
///
/// # Returns
/// `"packageDescription"` list [`RVal`].
fn make_pkg_desc_list(elems: Vec<RVal>, names: Vec<Option<String>>) -> RVal {
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["packageDescription".to_owned()]),
            ..RAttrs::default()
        },
    }))
}
