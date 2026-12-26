// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 32-bit bitwise intrinsics (`bitw*`), session `options`/`getOption`, and R 4.6 metadata builtins.

use crate::coerce::{to_chr_vec, to_int_vec};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use core::fmt::Write as _;
use rook_core::{RInteger, RLanguageVersion, RLogical};
use rook_error::RookResult;
use std::rc::Rc;

/// Canonical R 4.6 version banner string reported by `R.version.string` and `R.Version()$version.string`.
pub const ROOK_R_VERSION_STRING: &str = "R version 4.6.0 (2026-04-24) [rook]";

/// Dispatches 32-bit bitwise intrinsics, session options, and R 4.6 metadata builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates missing argument, coercion, or option validation errors.
pub(super) fn dispatch_bitwise_meta_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "bitwNot" | "bitwAnd" | "bitwOr" | "bitwXor" | "bitwShiftL" | "bitwShiftR" => {
            Ok(EvalOutput::vis(eval_bitwise_builtin(name, &args, warns)?))
        }
        "options" => eval_options_builtin(vm, args),
        "getOption" => Ok(EvalOutput::vis(eval_get_option_builtin(vm, &args)?)),
        "R.Version" => Ok(EvalOutput::vis(build_r_version_list_for_standard(
            vm.lang_version,
        ))),
        "capabilities" => Ok(EvalOutput::vis(eval_capabilities_builtin(&args)?)),
        "extSoftVersion" => Ok(EvalOutput::vis(build_ext_soft_version_rval())),
        _ => {
            // `print.simple.list`
            let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if let RVal::List(lb) = &x {
                let nms = lb.attrs.names.clone().unwrap_or_default();
                let width = nms
                    .iter()
                    .filter_map(|o| o.as_ref().map(String::len))
                    .max()
                    .unwrap_or(0);
                for (i, el) in lb.elems.iter().enumerate() {
                    let k = nms.get(i).and_then(Option::as_deref).unwrap_or("");
                    let v_str = to_chr_vec(el)
                        .unwrap_or_default()
                        .first()
                        .cloned()
                        .flatten()
                        .unwrap_or_default();
                    let _ = writeln!(vm.stdout, "{k:<width$} {v_str}");
                }
            }
            Ok(EvalOutput::invis(x))
        }
    }
}

/// Reinterprets a signed `i32` as raw two's-complement `u32` bits without `as` casts.
///
/// # Arguments
/// * `v` - Signed 32-bit integer.
///
/// # Returns
/// Unsigned 32-bit pattern.
#[must_use]
const fn i32_to_u32_bits(v: i32) -> u32 {
    u32::from_ne_bytes(v.to_ne_bytes())
}

/// Reinterprets raw `u32` bits as signed two's-complement `i32` without `as` casts.
///
/// # Arguments
/// * `bits` - Unsigned 32-bit pattern.
///
/// # Returns
/// Signed 32-bit integer (`i32::MIN` maps to `RInteger::NA` via `RInteger::from_raw_abi`).
#[must_use]
const fn u32_bits_to_i32(bits: u32) -> i32 {
    i32::from_ne_bytes(bits.to_ne_bytes())
}

/// Evaluates `bitwNot(a)`, `bitwAnd(a, b)`, `bitwOr(a, b)`, `bitwXor(a, b)`,
/// `bitwShiftL(a, n)`, and `bitwShiftR(a, n)` matching R 4.6 32-bit integer semantics.
///
/// # Arguments
/// * `name` - Bitwise builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// `integer` vector [`RVal`].
///
/// # Errors
/// Propagates missing argument or integer coercion errors.
fn eval_bitwise_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let a_val = Vm::arg_by_tag_or_pos(args, "a", 0)
        .ok_or_else(|| rt_err("argument \"a\" is missing, with no default"))?;
    let a_vec = to_int_vec(a_val, warns)?;

    if name == "bitwNot" {
        let out: Vec<RInteger> = a_vec
            .into_iter()
            .map(|ri| {
                ri.to_finite_i32()
                    .map_or(RInteger::NA, |v| RInteger::from_raw_abi(!v))
            })
            .collect();
        return Ok(RVal::int_vec(out));
    }

    let second_tag = if matches!(name, "bitwShiftL" | "bitwShiftR") {
        "n"
    } else {
        "b"
    };
    let b_val = Vm::arg_by_tag_or_pos(args, second_tag, 1).ok_or_else(|| {
        rt_err(format!(
            "argument \"{second_tag}\" is missing, with no default"
        ))
    })?;
    let b_vec = to_int_vec(b_val, warns)?;

    if a_vec.is_empty() || b_vec.is_empty() {
        return Ok(RVal::int_vec(Vec::new()));
    }

    let out_len = a_vec.len().max(b_vec.len());
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let ai = a_vec
            .get(idx.checked_rem(a_vec.len()).unwrap_or(0))
            .and_then(|r| r.to_finite_i32());
        let bi = b_vec
            .get(idx.checked_rem(b_vec.len()).unwrap_or(0))
            .and_then(|r| r.to_finite_i32());
        out.push(eval_bitwise_pair(name, ai, bi));
    }
    Ok(RVal::int_vec(out))
}

/// Evaluates a single binary bitwise operation on optional finite `i32` operands.
///
/// # Arguments
/// * `name` - Binary bitwise builtin name.
/// * `ai` - Optional finite left `i32`.
/// * `bi` - Optional finite right/shift `i32`.
///
/// # Returns
/// Resulting [`RInteger`] (`RInteger::NA` on `NA` input or invalid shift width `> 31` / `< 0`).
#[must_use]
fn eval_bitwise_pair(name: &str, ai: Option<i32>, bi: Option<i32>) -> RInteger {
    let (Some(av), Some(bv)) = (ai, bi) else {
        return RInteger::NA;
    };
    match name {
        "bitwAnd" => RInteger::from_raw_abi(av & bv),
        "bitwOr" => RInteger::from_raw_abi(av | bv),
        "bitwXor" => RInteger::from_raw_abi(av ^ bv),
        "bitwShiftL" => {
            if let Ok(sh) = u32::try_from(bv)
                && sh <= 31
            {
                let shifted = i32_to_u32_bits(av).checked_shl(sh).unwrap_or(0);
                RInteger::from_raw_abi(u32_bits_to_i32(shifted))
            } else {
                RInteger::NA
            }
        }
        _ => {
            if let Ok(sh) = u32::try_from(bv)
                && sh <= 31
            {
                let shifted = i32_to_u32_bits(av).checked_shr(sh).unwrap_or(0);
                RInteger::from_raw_abi(u32_bits_to_i32(shifted))
            } else {
                RInteger::NA
            }
        }
    }
}

/// Constructs R's `.Platform` named `list` for the given target `(os, is_windows, is_big_endian)`.
///
/// # Arguments
/// * `os` - Target operating system name (e.g. `"macos"`, `"linux"`, `"windows"`).
/// * `is_windows` - Whether the target platform uses Windows path/OS conventions.
/// * `is_big_endian` - Whether the target CPU is big-endian.
///
/// # Returns
/// `.Platform` [`RVal::List`].
#[must_use]
pub fn build_platform_list_for_target(os: &str, is_windows: bool, is_big_endian: bool) -> RVal {
    let os_type = if is_windows { "windows" } else { "unix" };
    let dynlib_ext = if os == "macos" {
        ".dylib"
    } else if is_windows {
        ".dll"
    } else {
        ".so"
    };
    let path_sep = if is_windows { ";" } else { ":" };
    let endian = if is_big_endian { "big" } else { "little" };
    let entries: &[(&str, &str)] = &[
        ("OS.type", os_type),
        ("file.sep", "/"),
        ("dynlib.ext", dynlib_ext),
        ("GUI", "unknown"),
        ("endian", endian),
        ("pkgType", "source"),
        ("path.sep", path_sep),
        ("r_arch", ""),
    ];
    let elems = entries.iter().map(|(_, v)| RVal::scalar_str(*v)).collect();
    let names = entries.iter().map(|(k, _)| Some((*k).to_owned())).collect();
    RVal::list_with_names(elems, Some(names))
}

/// Constructs R's `.Platform` named `list` for the active target architecture/OS.
///
/// # Returns
/// `.Platform` [`RVal::List`].
#[must_use]
pub fn build_platform_list_rval() -> RVal {
    let os = std::env::consts::OS;
    build_platform_list_for_target(os, os == "windows", u16::from_ne_bytes([1, 0]) == 0x0100)
}

/// Constructs R's `R.version` / `R.Version()` `"simple.list"` reporting R 4.6.0 compatibility metadata.
///
/// # Returns
/// `"simple.list"`-classed [`RVal::List`].
#[must_use]
pub fn build_r_version_list_rval() -> RVal {
    build_r_version_list_for_standard(RLanguageVersion::R4_6)
}

/// Constructs R's `R.version` / `R.Version()` `"simple.list"` reporting compatibility metadata for `lang_version`.
///
/// # Arguments
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// `"simple.list"`-classed [`RVal::List`] matching `lang_version`.
#[must_use]
pub fn build_r_version_list_for_standard(lang_version: RLanguageVersion) -> RVal {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let system_pair = format!("{arch}, {os}");
    let platform_triple = format!("{arch}-unknown-{os}");
    let (year, month, day) = lang_version.release_ymd();
    let entries: Vec<(&str, String)> = vec![
        ("platform", platform_triple),
        ("arch", arch.to_owned()),
        ("os", os.to_owned()),
        ("system", system_pair),
        ("status", String::new()),
        ("major", "4".to_owned()),
        ("minor", lang_version.minor_patch_str().to_owned()),
        ("year", year.to_owned()),
        ("month", month.to_owned()),
        ("day", day.to_owned()),
        ("svn rev", "0".to_owned()),
        ("language", "R".to_owned()),
        ("version.string", lang_version.version_banner().to_owned()),
        ("nickname", "Rook Clean-Room".to_owned()),
    ];
    let elems = entries
        .iter()
        .map(|(_, v)| RVal::scalar_str(v.clone()))
        .collect();
    let names = entries
        .into_iter()
        .map(|(k, _)| Some(k.to_owned()))
        .collect();
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["simple.list".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Evaluates `options(...)` (querying all/named options, or mutating options and returning old values invisibly).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Visible `list` on read-only queries; invisible `list` of previous values on mutations.
///
/// # Errors
/// Propagates invalid unnamed non-character/non-list arguments.
fn eval_options_builtin(vm: &mut Vm, args: Vec<(Option<String>, RVal)>) -> FlowResult {
    if args.is_empty() {
        let mut elems = Vec::with_capacity(vm.options.len());
        let mut names = Vec::with_capacity(vm.options.len());
        for (k, v) in &vm.options {
            names.push(Some(k.clone()));
            elems.push(v.clone());
        }
        return Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))));
    }

    let unpacked = if let [(None, RVal::List(lb))] = args.as_slice() {
        if lb.elems.is_empty() {
            return Ok(EvalOutput::invis(RVal::list_with_names(Vec::new(), None)));
        }
        let Some(ref nms) = lb.attrs.names else {
            return Err(rt_err("unnamed elements in list passed to 'options'").into());
        };
        let mut pairs = Vec::with_capacity(lb.elems.len());
        for (i, el) in lb.elems.iter().enumerate() {
            let key = nms
                .get(i)
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("unnamed elements in list passed to 'options'"))?;
            pairs.push((Some(key), el.clone()));
        }
        pairs
    } else {
        args
    };

    let any_named = unpacked
        .iter()
        .any(|(t, _)| t.as_deref().is_some_and(|s| !s.is_empty()));
    if !any_named {
        return query_named_options(vm, &unpacked);
    }

    let mut prev_elems = Vec::with_capacity(unpacked.len());
    let mut prev_names = Vec::with_capacity(unpacked.len());
    for (tag_opt, new_val) in unpacked {
        let key = tag_opt
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("all arguments must be named when setting 'options'"))?;
        let old = if matches!(new_val, RVal::Null) {
            vm.options.remove(&key).unwrap_or(RVal::Null)
        } else {
            vm.options
                .insert(key.clone(), new_val)
                .unwrap_or(RVal::Null)
        };
        prev_names.push(Some(key));
        prev_elems.push(old);
    }
    Ok(EvalOutput::invis(RVal::list_with_names(
        prev_elems,
        Some(prev_names),
    )))
}

/// Queries named options by character vector keys (`options("digits", "width")`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `unpacked` - Unnamed `(None, character_rval)` arguments.
///
/// # Returns
/// Visible named `list` [`EvalOutput`].
///
/// # Errors
/// Returns error if an unnamed argument is not `character` or contains `NA`.
fn query_named_options(vm: &Vm, unpacked: &[(Option<String>, RVal)]) -> FlowResult {
    let mut elems = Vec::new();
    let mut names = Vec::new();
    for (_, v) in unpacked {
        if v.typeof_str() != "character" {
            return Err(rt_err("invalid unnamed argument in 'options'").into());
        }
        for key_opt in to_chr_vec(v).unwrap_or_default() {
            let key = key_opt.ok_or_else(|| rt_err("invalid NA option name"))?;
            let cur = vm.options.get(&key).cloned().unwrap_or(RVal::Null);
            names.push(Some(key));
            elems.push(cur);
        }
    }
    Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))))
}

/// Evaluates `getOption(x, default = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Current option [`RVal`] or `default`.
///
/// # Errors
/// Returns runtime error if `x` is missing or not a non-`NA` scalar character string.
fn eval_get_option_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if x.typeof_str() != "character" {
        return Err(rt_err("'x' must be a character string"));
    }
    let chrs = to_chr_vec(x).unwrap_or_default();
    let [Some(key)] = chrs.as_slice() else {
        return Err(rt_err("'x' must be a character string of length 1"));
    };
    let default_val = Vm::arg_by_tag_or_pos(args, "default", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .cloned()
        .unwrap_or(RVal::Null);
    Ok(vm.options.get(key).cloned().unwrap_or(default_val))
}

/// Constructs the named `character` vector returned by `extSoftVersion()`.
///
/// # Returns
/// Named `character` [`RVal`].
#[must_use]
fn build_ext_soft_version_rval() -> RVal {
    let soft: &[(&str, &str)] = &[
        ("zlib", "1.3.1-cleanroom"),
        ("bzlib", "1.0.8-cleanroom"),
        ("xz", "5.6.0-cleanroom"),
        ("PCRE", "10.44-cleanroom"),
        ("ICU", "76.1-cleanroom"),
        ("TRE", "0.8.0-cleanroom"),
        ("iconv", "rook-cleanroom-1.0"),
        ("BLAS", "rook-rt-dense"),
        ("LAPACK", "rook-rt-dense"),
    ];
    let vals = soft.iter().map(|(_, v)| Some((*v).to_owned())).collect();
    let names = soft.iter().map(|(k, _)| Some((*k).to_owned())).collect();
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    )))
}

/// Evaluates `capabilities(what = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Named `logical` [`RVal`].
///
/// # Errors
/// Propagates non-character `what` errors.
fn eval_capabilities_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let caps: &[(&str, bool)] = &[
        ("jpeg", false),
        ("png", true),
        ("tiff", false),
        ("tcltk", false),
        ("X11", false),
        ("aqua", cfg!(target_os = "macos")),
        ("http/ftp", false),
        ("sockets", true),
        ("libxml", false),
        ("fifo", cfg!(unix)),
        ("cledit", true),
        ("iconv", true),
        ("NLS", true),
        ("Rprof", true),
        ("profmem", true),
        ("cairo", true),
        ("ICU", true),
        ("long.double", false),
        ("libcurl", false),
    ];

    if let Some(what_v) = Vm::arg_by_tag_or_pos(args, "what", 0)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        if what_v.typeof_str() != "character" {
            return Err(rt_err("'what' must be a character vector"));
        }
        let wanted = to_chr_vec(what_v).unwrap_or_default();
        let mut vals = Vec::with_capacity(wanted.len());
        let mut names = Vec::with_capacity(wanted.len());
        for w_opt in wanted {
            if let Some(w) = w_opt
                && let Some(&(k, b)) = caps.iter().find(|&&(ck, _)| ck == w)
            {
                vals.push(RLogical::from_bool(b));
                names.push(Some(k.to_owned()));
            } else {
                vals.push(RLogical::Na);
                names.push(None);
            }
        }
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Logical(vals),
            RAttrs {
                names: Some(names),
                ..RAttrs::default()
            },
        ))));
    }

    let vals = caps.iter().map(|&(_, b)| RLogical::from_bool(b)).collect();
    let names = caps.iter().map(|&(k, _)| Some(k.to_owned())).collect();
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    ))))
}
