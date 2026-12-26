// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `?`, `??`, `help()`, `help.search()`, `apropos()`, `find()`, `example()`, `args()`, `Rd2txt`.

pub use super::corpus::{BundledRdEntry, collect_all_rd_documents, resolve_rd_topic};

use super::corpus::eval_args_fn;
use super::{extract_rd_examples_r, parse_rd_document, render_rd_to_html, render_rd_to_txt};
use crate::std_packages::StdPackageKind;
use rook_core::{FileId, RInteger, RLogical};
use rook_eval_core::coerce::{to_chr_vec, to_lgl_vec};
use rook_eval_core::core_types::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_eval_core::format::deparse_val;
use rook_eval_core::lower_ast::parse_and_lower_r;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, LangCall, RVal, rt_err};
use rook_eval_core::vm::{VarSlot, Vm};
use rook_rt_text::{RegexEngineMode, RegexMatchFlags};
use std::collections::{BTreeMap, BTreeSet};

/// Returns `true` when `name` is dispatched by [`eval_help_rd_builtin`].
///
/// # Arguments
/// * `name` - Builtin function identifier.
///
/// # Returns
/// `true` for help, introspection, and `.Rd` rendering builtins.
#[must_use]
pub fn is_help_rd_builtin(name: &str) -> bool {
    matches!(
        name,
        "help" | "help.search" | "apropos" | "find" | "args" | "example" | "Rd2txt" | "Rd2HTML"
    )
}

/// Evaluates unary `?topic`, `?pkg::topic`, `??pattern`, and binary `type?topic` special forms.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `lc` - Lowered [`LangCall`] with head `"?"`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Invisible `"help_files_with_topic"` or `"hsearch"` [`EvalOutput`].
///
/// # Errors
/// Propagates evaluation or regex search errors.
pub fn eval_question_help_special(vm: &mut Vm, lc: &LangCall, env_id: u32) -> FlowResult {
    if lc.args.len() == 2 {
        let lhs_topic = extract_nse_topic_str(lc.args.first().map(|(_, v)| v));
        let rhs_topic = extract_nse_topic_str(lc.args.get(1).map(|(_, v)| v));
        let combined = if lhs_topic == "package" {
            rhs_topic
        } else {
            format!("{rhs_topic}-{lhs_topic}")
        };
        let fallback_topic = extract_nse_topic_str(lc.args.get(1).map(|(_, v)| v));
        if resolve_rd_topic(vm, &combined, None).is_some() {
            return present_help_topic(vm, &combined, None, "text");
        }
        let pkg_hint = (lhs_topic == "package").then_some(fallback_topic.as_str());
        return present_help_topic(vm, &fallback_topic, pkg_hint, "text");
    }

    let Some((_, arg0)) = lc.args.first() else {
        return Err(rt_err("missing topic in '?' help operator").into());
    };

    if let RVal::Call(inner_lc) = arg0
        && inner_lc.head == RVal::Symbol("?".to_owned())
    {
        let pat = extract_nse_topic_str(inner_lc.args.first().map(|(_, v)| v));
        return run_help_search(vm, &pat, None);
    }

    if let RVal::Call(ns_lc) = arg0
        && let RVal::Symbol(ref op) = ns_lc.head
        && matches!(op.as_str(), "::" | ":::")
    {
        let pkg = extract_nse_topic_str(ns_lc.args.first().map(|(_, v)| v));
        let topic = extract_nse_topic_str(ns_lc.args.get(1).map(|(_, v)| v));
        return present_help_topic(vm, &topic, Some(&pkg), "text");
    }

    let topic = if let RVal::Symbol(s) = arg0 {
        s.clone()
    } else {
        let evaluated = vm.eval_expr(arg0, env_id)?.value;
        to_chr_vec(&evaluated)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default()
    };
    present_help_topic(vm, &topic, None, "text")
}

/// Extracts a bare topic string from an unevaluated `Symbol`, character scalar, or call head.
///
/// # Arguments
/// * `expr` - Optional unevaluated [`RVal`].
///
/// # Returns
/// Extracted topic name string.
#[must_use]
pub fn extract_nse_topic_str(expr: Option<&RVal>) -> String {
    let Some(val) = expr else {
        return String::new();
    };
    if let RVal::Symbol(s) = val {
        s.clone()
    } else if let RVal::Atomic(vb) = val {
        if let AtomicStorage::Character(v) = &vb.storage {
            v.first().cloned().flatten().unwrap_or_default()
        } else {
            deparse_val(val)
        }
    } else if let RVal::Call(lc) = val {
        extract_nse_topic_str(Some(&lc.head))
    } else {
        deparse_val(val)
    }
}

/// Renders `topic` (`"text"` or `"html"`) to stdout and returns `"help_files_with_topic"`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `topic` - Topic or alias string.
/// * `pkg_filter` - Optional package name filter.
/// * `help_type` - `"text"` or `"html"`.
///
/// # Returns
/// Invisible `"help_files_with_topic"` [`EvalOutput`].
///
/// # Errors
/// Returns runtime error if `help_type` is unsupported.
pub fn present_help_topic(
    vm: &mut Vm,
    topic: &str,
    pkg_filter: Option<&str>,
    help_type: &str,
) -> FlowResult {
    if !matches!(help_type, "text" | "html") {
        return Err(rt_err(format!(
            "unsupported help_type '{help_type}' (expected 'text' or 'html')"
        ))
        .into());
    }
    let mut res_vec = if let Some((pkg, doc)) = resolve_rd_topic(vm, topic, pkg_filter) {
        let rendered = if help_type == "html" {
            render_rd_to_html(&doc, Some(&pkg))
        } else {
            render_rd_to_txt(&doc, Some(&pkg), false)
        };
        vm.emit_stdout_str(&rendered);
        RVal::chr_vec(vec![Some(format!("{pkg}::{}", doc.name))])
    } else {
        vm.emit_stdout_str(&format!(
            "No documentation for '{topic}' in specified packages and libraries.\n"
        ));
        RVal::chr_vec(Vec::new())
    };
    let mut dummy_cow = 0_u64;
    let _ = res_vec.attrs_mut(&mut dummy_cow).map(|at| {
        at.class = Some(vec!["help_files_with_topic".to_owned()]);
        at.custom
            .insert("topic".to_owned(), RVal::scalar_str(topic));
    });
    Ok(EvalOutput::invis(res_vec))
}

/// Executes `help.search(pattern, package)` / `??pattern` across all `.Rd` documents.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `pattern` - Case-insensitive regex or substring query.
/// * `pkg_filter` - Optional package restriction.
///
/// # Returns
/// Invisible S3 `"hsearch"` list containing `pattern` and `matches` `data.frame`.
///
/// # Errors
/// Returns [`rook_error::RookError::RegexPatternInvalid`] if `pattern` is invalid.
pub fn run_help_search(vm: &mut Vm, pattern: &str, pkg_filter: Option<&str>) -> FlowResult {
    let rx = vm.regex_cache.get_or_compile(
        pattern,
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::new(true, false, false),
    )?;

    let mut pkgs = Vec::new();
    let mut topics = Vec::new();
    let mut titles = Vec::new();

    for (pkg, doc) in collect_all_rd_documents(vm) {
        if pkg_filter.is_some_and(|want| want != pkg) {
            continue;
        }
        let hit = rx.is_match(&doc.name)
            || rx.is_match(&doc.title)
            || doc.aliases.iter().any(|a| rx.is_match(a));
        if hit {
            vm.emit_stdout_str(&format!("{}::{:<16} {}\n", pkg, doc.name, doc.title));
            pkgs.push(Some(pkg));
            topics.push(Some(doc.name));
            titles.push(Some(doc.title));
        }
    }
    let nrows = pkgs.len();
    let matches_df = build_data_frame_rval(
        vec![
            RVal::chr_vec(pkgs),
            RVal::chr_vec(topics),
            RVal::chr_vec(titles),
        ],
        vec!["Package".to_owned(), "Topic".to_owned(), "Title".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(nrows)),
        None,
    );
    let mut hsearch = RVal::list_with_names(
        vec![RVal::scalar_str(pattern), matches_df],
        Some(vec![Some("pattern".to_owned()), Some("matches".to_owned())]),
    );
    let mut dummy_cow = 0_u64;
    let _ = hsearch.attrs_mut(&mut dummy_cow).map(|at| {
        at.class = Some(vec!["hsearch".to_owned()]);
    });
    Ok(EvalOutput::invis(hsearch))
}

/// Dispatches help, search, introspection, example-runner, and `.Rd` converter builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` argument list.
/// * `env_id` - Caller lexical environment id.
///
/// # Returns
/// [`EvalOutput`] produced by the builtin.
///
/// # Errors
/// Propagates `.Rd` syntax (`E1603`), regex, argument coercion, I/O, or example evaluation errors.
pub fn eval_help_rd_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "help" => eval_help_fn(vm, args),
        "help.search" => eval_help_search_fn(vm, args),
        "apropos" => eval_apropos_fn(vm, args),
        "find" => eval_find_fn(vm, args),
        "args" => eval_args_fn(vm, args, env_id),
        "example" => eval_example_fn(vm, args, env_id),
        "Rd2txt" => eval_rd_convert_fn(vm, args, false),
        _ => eval_rd_convert_fn(vm, args, true),
    }
}

/// Evaluates `help(topic, package = NULL, help_type = "text")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Invisible `"help_files_with_topic"` [`EvalOutput`].
///
/// # Errors
/// Propagates invalid argument coercion or unsupported `help_type` errors.
fn eval_help_fn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some(topic_val) =
        Vm::arg_by_tag_or_pos(args, "topic", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'topic' is missing in help()").into());
    };
    let topic = to_chr_vec(topic_val)?
        .first()
        .cloned()
        .flatten()
        .unwrap_or_default();
    let pkg = Vm::arg_by_tag_or_pos(args, "package", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let help_type = Vm::arg_by_tag_or_pos(args, "help_type", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "text".to_owned());
    present_help_topic(vm, &topic, pkg.as_deref(), &help_type)
}

/// Evaluates `help.search(pattern, package = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Invisible `"hsearch"` [`EvalOutput`].
///
/// # Errors
/// Propagates missing/non-character `pattern` or invalid regex errors.
fn eval_help_search_fn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some(pat_val) =
        Vm::arg_by_tag_or_pos(args, "pattern", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'pattern' is missing in help.search()").into());
    };
    let pattern = to_chr_vec(pat_val)?
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err("'pattern' in help.search() must be a non-NA string"))?;
    let pkg = Vm::arg_by_tag_or_pos(args, "package", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    run_help_search(vm, &pattern, pkg.as_deref())
}

/// Collects ordered `(search_entry_name, sorted_bindings_with_is_callable)` across `search()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Vector of `(search_label, Vec<(symbol_name, is_callable)>)` along the active search path.
#[must_use]
fn collect_search_path_bindings(vm: &Vm) -> Vec<(String, Vec<(String, bool)>)> {
    let mut chain = Vec::new();
    let mut cur = Some(Vm::GLOBAL_ENV);
    let mut pos_idx = 0_usize;

    while let Some((eid, slot)) = cur.and_then(|eid| {
        usize::try_from(eid)
            .ok()
            .and_then(|i| vm.envs.get(i))
            .map(|s| (eid, s))
    }) {
        let label = if eid == Vm::GLOBAL_ENV {
            ".GlobalEnv".to_owned()
        } else if eid == Vm::BASE_ENV {
            "package:base".to_owned()
        } else {
            slot.label
                .clone()
                .unwrap_or_else(|| format!("env:{pos_idx}"))
        };
        let mut entries_map: BTreeMap<String, bool> = slot
            .bindings
            .iter()
            .map(|(sym, vslot)| {
                (
                    sym.clone(),
                    matches!(vslot, VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_))),
                )
            })
            .collect();
        if eid != Vm::BASE_ENV
            && let Some(std_pkg) = label
                .strip_prefix("package:")
                .and_then(StdPackageKind::from_name)
        {
            for &s in std_pkg.intrinsic_exports() {
                let _ = entries_map.entry(s.to_owned()).or_insert(true);
            }
            let extra_is_fn = std_pkg != StdPackageKind::Datasets;
            for &s in std_pkg.bundled_extra_exports() {
                let _ = entries_map.entry(s.to_owned()).or_insert(extra_is_fn);
            }
        }
        let entries: Vec<(String, bool)> = entries_map.into_iter().collect();
        chain.push((label, entries));
        cur = slot.parent;
        pos_idx = pos_idx.saturating_add(1);
    }
    chain
}

/// Evaluates `apropos(what, where = FALSE, ignore.case = TRUE, mode = "any")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// Matching object names (or named integer vector of `search()` indices when `where = TRUE`).
///
/// # Errors
/// Propagates invalid regex or coercion errors.
fn eval_apropos_fn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some(what_val) =
        Vm::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'what' is missing in apropos()").into());
    };
    let what = to_chr_vec(what_val)?
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err("'what' in apropos() must be a character string"))?;
    let where_flag = parse_opt_lgl_flag(args, "where", 1, false)?;
    let ignore_case = parse_opt_lgl_flag(args, "ignore.case", 2, true)?;
    let mode = Vm::arg_by_tag_or_pos(args, "mode", 3)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "any".to_owned());

    let rx = vm.regex_cache.get_or_compile(
        &what,
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::new(ignore_case, false, false),
    )?;

    let chain = collect_search_path_bindings(vm);
    if where_flag {
        let mut positions = Vec::new();
        let mut names = Vec::new();
        for (idx, (_, syms)) in chain.iter().enumerate() {
            let pos_1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
            for (sym, is_fn) in syms {
                if (mode != "function" || *is_fn) && rx.is_match(sym) {
                    positions.push(RInteger::from_finite_i32(pos_1).unwrap_or(RInteger::ZERO));
                    names.push(Some(sym.clone()));
                }
            }
        }
        let mut out = RVal::int_vec(positions);
        let mut dummy_cow = 0_u64;
        let _ = out.attrs_mut(&mut dummy_cow).map(|at| {
            at.names = Some(names);
        });
        Ok(EvalOutput::vis(out))
    } else {
        let mut unique_syms = BTreeSet::new();
        for (_, syms) in &chain {
            for (sym, is_fn) in syms {
                if (mode != "function" || *is_fn) && rx.is_match(sym) {
                    unique_syms.insert(sym.clone());
                }
            }
        }
        Ok(EvalOutput::vis(RVal::chr_vec(
            unique_syms.into_iter().map(Some).collect(),
        )))
    }
}

/// Evaluates `find(what, mode = "any", numeric. = FALSE, simple.words = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
///
/// # Returns
/// `search()` environment names (or named integer positions when `numeric. = TRUE`).
///
/// # Errors
/// Propagates invalid regex or coercion errors.
fn eval_find_fn(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some(what_val) =
        Vm::arg_by_tag_or_pos(args, "what", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'what' is missing in find()").into());
    };
    let what = to_chr_vec(what_val)?
        .first()
        .cloned()
        .flatten()
        .ok_or_else(|| rt_err("'what' in find() must be a character string"))?;
    let mode = Vm::arg_by_tag_or_pos(args, "mode", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_else(|| "any".to_owned());
    let numeric = parse_opt_lgl_flag(args, "numeric.", 2, false)?;
    let simple_words = parse_opt_lgl_flag(args, "simple.words", 3, true)?;

    let rx_opt = if simple_words {
        None
    } else {
        Some(vm.regex_cache.get_or_compile(
            &what,
            RegexEngineMode::PosixExtended,
            RegexMatchFlags::new(false, false, false),
        )?)
    };

    let chain = collect_search_path_bindings(vm);
    let mut env_labels = Vec::new();
    let mut positions = Vec::new();
    for (idx, (env_name, syms)) in chain.iter().enumerate() {
        let hit = syms.iter().any(|(sym, is_fn)| {
            let name_matches = rx_opt
                .as_ref()
                .map_or_else(|| sym == &what, |rx| rx.is_match(sym));
            (mode != "function" || *is_fn) && name_matches
        });
        if hit {
            env_labels.push(Some(env_name.clone()));
            let pos_1 = i32::try_from(idx.saturating_add(1)).unwrap_or(i32::MAX);
            positions.push(RInteger::from_finite_i32(pos_1).unwrap_or(RInteger::ZERO));
        }
    }

    if numeric {
        let mut out = RVal::int_vec(positions);
        let mut dummy_cow = 0_u64;
        let _ = out.attrs_mut(&mut dummy_cow).map(|at| {
            at.names = Some(env_labels);
        });
        Ok(EvalOutput::vis(out))
    } else {
        Ok(EvalOutput::vis(RVal::chr_vec(env_labels)))
    }
}

/// Evaluates `example(topic, package = NULL, ..., give.lines, local, echo, run.dontrun)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Character lines when `give.lines = TRUE`, or invisible result of evaluating `\examples{}`.
///
/// # Errors
/// Propagates parse/eval errors thrown by the documented `\examples{}` code.
fn eval_example_fn(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let Some(topic_val) =
        Vm::arg_by_tag_or_pos(args, "topic", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'topic' is missing in example()").into());
    };
    let topic = to_chr_vec(topic_val)?
        .first()
        .cloned()
        .flatten()
        .unwrap_or_default();
    let pkg = Vm::arg_by_tag_or_pos(args, "package", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let give_lines = parse_opt_lgl_flag(args, "give.lines", 4, false)?;
    let local_flag = parse_opt_lgl_flag(args, "local", 5, false)?;
    let echo_flag = parse_opt_lgl_flag(args, "echo", 6, true)?;
    let run_dontrun = parse_opt_lgl_flag(args, "run.dontrun", 7, false)?;

    let Some((_, doc)) = resolve_rd_topic(vm, &topic, pkg.as_deref()) else {
        vm.signal_warning(&format!("no help found for '{topic}'"), env_id)?;
        return Ok(EvalOutput::invis(RVal::Null));
    };
    let code = extract_rd_examples_r(&doc, run_dontrun);
    if give_lines {
        let lines: Vec<Option<String>> = code.lines().map(|l| Some(l.to_owned())).collect();
        return Ok(EvalOutput::vis(RVal::chr_vec(lines)));
    }
    if code.is_empty() {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    if echo_flag {
        for line in code.lines() {
            vm.emit_stdout_str(&format!("{topic}> {line}\n"));
        }
    }
    let exec_env = if local_flag {
        vm.alloc_env(Some(env_id))
    } else {
        Vm::GLOBAL_ENV
    };
    let stmts = parse_and_lower_r(FileId::MIN, &code)?;
    let mut last = RVal::Null;
    for stmt in &stmts {
        last = vm.eval_expr(stmt, exec_env)?.value;
    }
    Ok(EvalOutput::invis(last))
}

/// Extracts a boolean logical flag from `(tag, pos)`, returning `default_val` when absent.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tag` - Named parameter tag.
/// * `pos` - 0-based positional fallback index.
/// * `default_val` - Default boolean value.
///
/// # Returns
/// Coerced boolean flag.
///
/// # Errors
/// Propagates logical coercion errors.
fn parse_opt_lgl_flag(
    args: &[(Option<String>, RVal)],
    tag: &str,
    pos: usize,
    default_val: bool,
) -> FlowResult<bool> {
    let opt = Vm::arg_by_tag_or_pos(args, tag, pos)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(to_lgl_vec)
        .transpose()?
        .and_then(|v| v.first().copied());
    Ok(if default_val {
        opt != Some(RLogical::False)
    } else {
        opt == Some(RLogical::True)
    })
}

/// Evaluates `tools::Rd2txt` (`to_html == false`) or `tools::Rd2HTML` (`to_html == true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated arguments.
/// * `to_html` - `true` for `Rd2HTML`, `false` for `Rd2txt`.
///
/// # Returns
/// Invisible rendered string [`EvalOutput`].
///
/// # Errors
/// Propagates [`rook_error::RookError::RdSyntaxInvalid`] (`E1603`), missing arguments, or I/O errors.
fn eval_rd_convert_fn(vm: &mut Vm, args: &[(Option<String>, RVal)], to_html: bool) -> FlowResult {
    let Some(rd_arg) =
        Vm::arg_by_tag_or_pos(args, "Rd", 0).filter(|v| !matches!(v, RVal::MissingArg))
    else {
        return Err(rt_err("argument 'Rd' is missing in Rd2txt/Rd2HTML").into());
    };
    let rd_input = to_chr_vec(rd_arg)?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
    let out_dest = Vm::arg_by_tag_or_pos(args, "out", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let pkg = Vm::arg_by_tag_or_pos(args, "package", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();

    let trimmed_rd = rd_input.trim_start();
    let is_inline_rd = trimmed_rd.starts_with('\\') || trimmed_rd.starts_with('%');
    let (src_label, raw_rd) = if is_inline_rd {
        ("<Rd>".to_owned(), rd_input)
    } else {
        let resolved = vm.io_host.vfs.resolve_path(&rd_input);
        let bytes = vm.io_host.vfs.read_file(&resolved)?;
        (rd_input, String::from_utf8_lossy(&bytes).into_owned())
    };

    let doc = parse_rd_document(&src_label, &raw_rd)?;
    let pkg_opt = (!pkg.is_empty()).then_some(pkg.as_str());
    let rendered = if to_html {
        render_rd_to_html(&doc, pkg_opt)
    } else {
        render_rd_to_txt(&doc, pkg_opt, false)
    };

    if out_dest.is_empty() {
        vm.emit_stdout_str(&rendered);
    } else {
        let resolved_out = vm.io_host.vfs.resolve_path(&out_dest);
        vm.io_host
            .vfs
            .write_file(&resolved_out, rendered.as_bytes(), false)?;
    }
    Ok(EvalOutput::invis(RVal::scalar_str(rendered)))
}
