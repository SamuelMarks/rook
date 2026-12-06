// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core R 4.x base primitives, operators, predicates, coercions, and attribute setters (`rook-eval::builtins`).
//!
//! Dispatches S3 internal/group generics before primitive fast paths and delegates extended
//! sequence, string, NSE, environment, OOP, and linear algebra builtins to `builtins_ext`.

use crate::arith::{
    eval_binary_arith, eval_binary_arith_owned, eval_cumulative, eval_math_unary,
    eval_math_unary_owned, eval_min_max, eval_pmin_pmax, eval_relational, eval_sum, eval_unary_op,
    eval_vec_logic, round_half_even, signif_half_even,
};
use crate::arrays::{eval_kronecker, eval_matmul_r, parse_dimnames_arg};
use crate::coerce::{
    combine_c, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems,
    to_raw_vec,
};
use crate::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
};
use crate::value::{
    AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox,
    rt_err,
};
use crate::vm::{S3ActiveContext, Vm};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Names of all built-in functions populated into `baseenv()` on [`Vm`] startup.
const BASE_BUILTIN_NAMES: &[&str] = &[
    "+",
    "-",
    "*",
    "/",
    "^",
    "%%",
    "%/%",
    ":",
    "%*%",
    "%o%",
    "%x%",
    "%in%",
    "!",
    "&",
    "|",
    "xor",
    "<",
    "<=",
    ">",
    ">=",
    "==",
    "!=",
    "[",
    "[[",
    "[<-",
    "[[<-",
    "$<-",
    "@<-",
    "c",
    "list",
    "pairlist",
    "expression",
    "unlist",
    "length",
    "typeof",
    "mode",
    "storage.mode",
    "class",
    "class<-",
    "oldClass",
    "oldClass<-",
    "unclass",
    "inherits",
    "is.object",
    "is.null",
    "is.na",
    "is.nan",
    "is.infinite",
    "is.finite",
    "is.logical",
    "is.integer",
    "is.double",
    "is.numeric",
    "is.complex",
    "is.character",
    "is.raw",
    "is.list",
    "is.atomic",
    "is.matrix",
    "is.array",
    "is.function",
    "is.symbol",
    "is.call",
    "is.language",
    "is.environment",
    "isTRUE",
    "isFALSE",
    "as.logical",
    "as.integer",
    "as.double",
    "as.numeric",
    "as.complex",
    "as.character",
    "as.raw",
    "as.list",
    "as.pairlist",
    "as.symbol",
    "as.name",
    "as.call",
    "as.environment",
    "logical",
    "integer",
    "numeric",
    "double",
    "complex",
    "character",
    "raw",
    "sqrt",
    "abs",
    "sign",
    "sin",
    "cos",
    "tan",
    "asin",
    "acos",
    "atan",
    "exp",
    "expm1",
    "log",
    "log1p",
    "log2",
    "log10",
    "floor",
    "ceiling",
    "trunc",
    "round",
    "signif",
    "Re",
    "Im",
    "Mod",
    "Arg",
    "Conj",
    "sum",
    "prod",
    "min",
    "max",
    "range",
    "mean",
    "any",
    "all",
    "cumsum",
    "cumprod",
    "cummin",
    "cummax",
    "pmin",
    "pmax",
    "names",
    "names<-",
    "unname",
    "setNames",
    "dim",
    "dim<-",
    "nrow",
    "ncol",
    "dimnames",
    "dimnames<-",
    "rownames",
    "rownames<-",
    "colnames",
    "colnames<-",
    "attr",
    "attr<-",
    "attributes",
    "structure",
    "levels",
    "levels<-",
    "factor",
    "seq",
    "seq.int",
    "seq_len",
    "seq_along",
    "rep",
    "rep.int",
    "rep_len",
    "rev",
    "head",
    "tail",
    "sort",
    "order",
    "unique",
    "duplicated",
    "anyDuplicated",
    "match",
    "tabulate",
    "which",
    "which.min",
    "which.max",
    "ifelse",
    "matrix",
    "array",
    "cbind",
    "rbind",
    "t",
    "aperm",
    "drop",
    "crossprod",
    "tcrossprod",
    "outer",
    "kronecker",
    "rowSums",
    "colSums",
    "rowMeans",
    "colMeans",
    "diag",
    "diag<-",
    "upper.tri",
    "lower.tri",
    "sweep",
    "apply",
    "lapply",
    "vapply",
    "sapply",
    "solve",
    "det",
    "backsolve",
    "chol",
    "qr",
    "qr.Q",
    "qr.R",
    "eigen",
    "svd",
    "paste",
    "paste0",
    "sprintf",
    "nchar",
    "substr",
    "substring",
    "toupper",
    "tolower",
    "trimws",
    "grep",
    "grepl",
    "sub",
    "gsub",
    "strsplit",
    "print",
    "print.default",
    "cat",
    "format",
    "deparse",
    "str",
    "dput",
    "show",
    "call",
    "eval",
    "do.call",
    "match.call",
    "Recall",
    "sys.nframe",
    "sys.parent",
    "sys.function",
    "sys.call",
    "sys.frame",
    "parent.frame",
    "...length",
    "...elt",
    "...names",
    "new.env",
    "emptyenv",
    "baseenv",
    "globalenv",
    "environment",
    "ls",
    "get",
    "exists",
    "rm",
    "formals",
    "stop",
    "warning",
    "message",
    "simpleError",
    "simpleWarning",
    "simpleMessage",
    "conditionMessage",
    "invokeRestart",
    "globalCallingHandlers",
    "UseMethod",
    "NextMethod",
    "registerS3method",
    "setClass",
    "setGeneric",
    "standardGeneric",
    "signature",
    "setMethod",
    "new",
    "slot",
    "slot<-",
    "isS4",
    "is",
    "identical",
    "all.equal",
    "writeBin",
    "invisible",
    "trace",
    "commandArgs",
    ".rook_cow_copies",
    ".rook_is_compact_seq",
    ".RookCall",
];

impl Vm {
    /// Populates `baseenv()` with all built-in functions and standard R constants (`pi`, `T`, `F`, `letters`, `LETTERS`).
    pub fn populate_base_env(&mut self) {
        for &name in BASE_BUILTIN_NAMES {
            self.set_var(
                Self::BASE_ENV,
                name.to_owned(),
                RVal::Builtin(name.to_owned()),
            );
        }
        self.set_var(
            Self::BASE_ENV,
            "pi".to_owned(),
            RVal::scalar_dbl(RDouble::from_f64(core::f64::consts::PI)),
        );
        self.set_var(Self::BASE_ENV, "T".to_owned(), RVal::scalar_bool(true));
        self.set_var(Self::BASE_ENV, "F".to_owned(), RVal::scalar_bool(false));
        let lower: Vec<Option<String>> = ('a'..='z').map(|c| Some(c.to_string())).collect();
        let upper: Vec<Option<String>> = ('A'..='Z').map(|c| Some(c.to_string())).collect();
        self.set_var(Self::BASE_ENV, "letters".to_owned(), RVal::chr_vec(lower));
        self.set_var(Self::BASE_ENV, "LETTERS".to_owned(), RVal::chr_vec(upper));
    }

    /// Finds an argument by `tag` or falls back to `pos` among unnamed arguments.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` slice.
    /// * `tag` - Formal parameter name.
    /// * `pos` - 0-based positional index among unnamed arguments.
    ///
    /// # Returns
    /// Optional reference to matched [`RVal`].
    #[must_use]
    pub fn arg_by_tag_or_pos<'a>(
        args: &'a [(Option<String>, RVal)],
        tag: &str,
        pos: usize,
    ) -> Option<&'a RVal> {
        if let Some((_, v)) = args.iter().find(|(t, _)| t.as_deref() == Some(tag)) {
            return Some(v);
        }
        args.iter()
            .filter(|(t, _)| t.as_deref().is_none_or(str::is_empty))
            .nth(pos)
            .map(|(_, v)| v)
    }

    /// Extracts an optional `usize` parameter (`NULL` / `MissingArg` -> `None`).
    ///
    /// # Arguments
    /// * `val_opt` - Optional argument [`RVal`].
    /// * `env_id` - Active environment id for coercion warnings.
    ///
    /// # Returns
    /// `Option<usize>`.
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] on negative or `NA` sizes.
    pub fn opt_usize_arg(
        &mut self,
        val_opt: Option<&RVal>,
        env_id: u32,
    ) -> FlowResult<Option<usize>> {
        let Some(val) = val_opt else {
            return Ok(None);
        };
        if matches!(val, RVal::Null | RVal::MissingArg) {
            return Ok(None);
        }
        let mut warns = Vec::new();
        let ints = to_int_vec(val, &mut warns)?;
        self.flush_warnings(warns, env_id)?;
        let Some(i) = ints.first().and_then(|x| x.to_finite_i32()) else {
            return Err(rt_err("invalid size/length argument").into());
        };
        usize::try_from(i)
            .ok()
            .filter(|&n| {
                u64::try_from(n).unwrap_or(u64::MAX) <= CompactSeqDesc::MAX_MATERIALIZE_LEN
            })
            .map(Some)
            .ok_or_else(|| rt_err("negative or oversized length/extent is not allowed").into())
    }

    /// Dispatches a built-in R primitive or base function.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` pairs.
    /// * `env_id` - Caller environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime or control-flow errors.
    #[allow(clippy::too_many_lines)]
    pub fn call_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        if name == ".rook_muffle_warning" {
            return self.invoke_restart_by_name("muffleWarning", Vec::new());
        }
        if name == ".rook_muffle_message" {
            return self.invoke_restart_by_name("muffleMessage", Vec::new());
        }

        // 1. S3 Internal Generics (`[`, `[[`, `[<-`, `[[<-`, `$<-`, `length`, `c`, `rep`, `as.character`, `is.na`, `names`, `names<-`)
        if matches!(
            name,
            "[" | "[["
                | "[<-"
                | "[[<-"
                | "$<-"
                | "length"
                | "c"
                | "rep"
                | "as.character"
                | "is.na"
                | "is.nan"
                | "names"
                | "names<-"
        ) && let Some((_, first_v)) = args.first()
            && first_v.is_object()
            && !matches!(first_v, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group(name, None, first_v, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        // 2. S3 `Ops` binary/unary group generics
        if matches!(
            name,
            "+" | "-"
                | "*"
                | "/"
                | "^"
                | "%%"
                | "%/%"
                | "!"
                | "&"
                | "|"
                | "<"
                | "<="
                | ">"
                | ">="
                | "=="
                | "!="
        ) {
            if let [(_, a0)] = args.as_slice()
                && let Some((mname, mfn, rem)) =
                    self.find_s3_op_or_group(name, Some("Ops"), a0, env_id)
            {
                let ctx = S3ActiveContext {
                    generic: name.to_owned(),
                    method_name: mname,
                    remaining_classes: rem,
                    forwarded_args: args,
                    search_env: env_id,
                };
                return self.invoke_s3_method_with_ctx(mfn, ctx);
            }
            if let [(_, a0), (_, a1)] = args.as_slice()
                && let Some(out) = self.try_s3_binary_ops(name, a0, a1, env_id)?
            {
                return Ok(out);
            }
        }

        // 3. S3 `Math` & `Complex` unary group generics
        if matches!(
            name,
            "sqrt"
                | "abs"
                | "sign"
                | "sin"
                | "cos"
                | "tan"
                | "asin"
                | "acos"
                | "atan"
                | "exp"
                | "expm1"
                | "log"
                | "log1p"
                | "log2"
                | "log10"
                | "floor"
                | "ceiling"
                | "trunc"
                | "round"
                | "signif"
                | "cumsum"
                | "cumprod"
                | "cummax"
                | "cummin"
        ) && let Some((_, a0)) = args.first()
            && let Some((mname, mfn, rem)) =
                self.find_s3_op_or_group(name, Some("Math"), a0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        if matches!(name, "Re" | "Im" | "Mod" | "Arg" | "Conj")
            && let Some((_, a0)) = args.first()
            && let Some((mname, mfn, rem)) =
                self.find_s3_op_or_group(name, Some("Complex"), a0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        // 4. S3 `Summary` group generics
        if matches!(
            name,
            "sum" | "prod" | "min" | "max" | "range" | "any" | "all"
        ) && let Some((_, a0)) = args.iter().find(|(t, _)| t.as_deref() != Some("na.rm"))
            && let Some((mname, mfn, rem)) =
                self.find_s3_op_or_group(name, Some("Summary"), a0, env_id)
        {
            let ctx = S3ActiveContext {
                generic: name.to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: args,
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }

        match name {
            "+" | "-" if args.len() == 1 => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_unary_op(name, a0, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "!" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_unary_op("!", a0, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "+" | "-" | "*" | "/" | "^" | "%%" | "%/%" => {
                let mut iter = args.into_iter();
                let lhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let rhs = iter.next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_binary_arith_owned(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "<" | "<=" | ">" | ">=" | "==" | "!=" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_relational(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "&" | "|" | "xor" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_vec_logic(name, lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            ":" => self.eval_colon_op(&args, env_id),
            "%*%" => {
                let lhs = args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_matmul_r(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "%x%" | "kronecker" => {
                let lhs = Self::arg_by_tag_or_pos(&args, "X", 0).unwrap_or(&RVal::Null);
                let rhs = Self::arg_by_tag_or_pos(&args, "Y", 1).unwrap_or(&RVal::Null);
                let mut warns = Vec::new();
                let res = eval_kronecker(lhs, rhs, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "[" => {
                let base = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut drop = true;
                let mut subs = Vec::new();
                for (t, v) in args.iter().skip(1) {
                    if t.as_deref() == Some("drop") {
                        drop = self.eval_scalar_cond(v)?;
                    } else {
                        subs.push(v.clone());
                    }
                }
                let mut warns = Vec::new();
                let res = eval_subset_single(base, &subs, drop, &mut warns)?;
                Ok(EvalOutput::vis(res))
            }
            "[[" => {
                let base = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut exact = true;
                let mut subs = Vec::new();
                for (t, v) in args.iter().skip(1) {
                    if t.as_deref() == Some("exact") {
                        exact = self.eval_scalar_cond(v)?;
                    } else {
                        subs.push(v.clone());
                    }
                }
                let mut warns = Vec::new();
                let res = eval_subset_double(base, &subs, exact, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "[<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mid_end = args.len().saturating_sub(1);
                let subs: Vec<RVal> = args
                    .get(1..mid_end)
                    .unwrap_or_default()
                    .iter()
                    .map(|(_, v)| v.clone())
                    .collect();
                let mut warns = Vec::new();
                apply_subassign_single(&mut target, &subs, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            "[[<-" | "$<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let idx = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let rhs = args.last().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                apply_subassign_double(&mut target, idx, rhs, &mut self.cow_copies, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::invis(target))
            }
            "@<-" | "slot<-" => {
                let mut target = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let sname = args
                    .get(1)
                    .and_then(|(_, v)| to_chr_vec(v).ok())
                    .and_then(|v| v.first().cloned().flatten())
                    .unwrap_or_default();
                let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                self.apply_s4_slot_assign(&mut target, &sname, rhs)?;
                Ok(EvalOutput::invis(target))
            }
            "c" => {
                let mut warns = Vec::new();
                combine_c(&args, &mut warns)
                    .map_err(EvalFlow::from)
                    .and_then(|res| {
                        self.flush_warnings(warns, env_id)
                            .map(|()| EvalOutput::vis(res))
                    })
            }
            "list" | "pairlist" => {
                let is_pl = name == "pairlist";
                if is_pl && args.is_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let any_named = args
                    .iter()
                    .any(|(t, _)| t.as_ref().is_some_and(|s| !s.is_empty()));
                let names = any_named.then(|| {
                    args.iter()
                        .map(|(t, _)| Some(t.clone().unwrap_or_default()))
                        .collect()
                });
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: is_pl,
                    is_expr_vec: false,
                    attrs: RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                }))))
            }
            "expression" => {
                let elems = args.into_iter().map(|(_, v)| v).collect();
                Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
                    elems,
                    is_pairlist: false,
                    is_expr_vec: true,
                    attrs: RAttrs::default(),
                }))))
            }
            "length" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let len = v.r_len_u64();
                if let Ok(i32_len) = i32::try_from(len) {
                    return Ok(EvalOutput::vis(RVal::scalar_int(RInteger::from_raw_abi(
                        i32_len,
                    ))));
                }
                let f = len.to_string().parse::<f64>().unwrap_or(0.0);
                Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(f))))
            }
            "typeof" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                Ok(EvalOutput::vis(RVal::scalar_str(v.typeof_str())))
            }
            "mode" | "storage.mode" => {
                let v = args.first().map_or(&RVal::Null, |(_, x)| x);
                let m = match v.typeof_str() {
                    "integer" | "double" => {
                        if name == "mode" {
                            "numeric"
                        } else {
                            v.typeof_str()
                        }
                    }
                    "closure" | "builtin" => "function",
                    "symbol" => "name",
                    "language" => "call",
                    other => other,
                };
                Ok(EvalOutput::vis(RVal::scalar_str(m)))
            }
            "sqrt" | "abs" | "sign" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "exp"
            | "expm1" | "log" | "log1p" | "log2" | "log10" | "floor" | "ceiling" | "trunc"
            | "Re" | "Im" | "Mod" | "Arg" | "Conj" => {
                if name == "log"
                    && let Some(base_v) = Self::arg_by_tag_or_pos(&args, "base", 1)
                {
                    let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mut warns = Vec::new();
                    let ln_x = eval_math_unary("log", a0, &mut warns)?;
                    let ln_b = eval_math_unary("log", base_v, &mut warns)?;
                    let ratio = eval_binary_arith("/", &ln_x, &ln_b, &mut warns)?;
                    self.flush_warnings(warns, env_id)?;
                    return Ok(EvalOutput::vis(ratio));
                }
                let owned_a0 = args.into_iter().next().map_or(RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_math_unary_owned(name, owned_a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "round" | "signif" => {
                let a0 = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let default_dig = if name == "signif" { 6 } else { 0 };
                let mut warns = Vec::new();
                let digits = if let Some(dv) = Self::arg_by_tag_or_pos(&args, "digits", 1) {
                    to_int_vec(dv, &mut warns)?
                        .first()
                        .and_then(|i| i.to_finite_i32())
                        .unwrap_or(default_dig)
                } else {
                    default_dig
                };
                let dbls = to_dbl_vec(a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                let attrs = a0.attrs().cloned().unwrap_or_default();
                let out = dbls
                    .into_iter()
                    .map(|d| {
                        if d.is_na_or_nan() || d.is_infinite() {
                            d
                        } else if name == "round" {
                            RDouble::from_f64(round_half_even(d.to_f64(), digits))
                        } else {
                            RDouble::from_f64(signif_half_even(d.to_f64(), digits))
                        }
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(out),
                    attrs,
                    a0.is_no_na_dbl(),
                )))))
            }
            "sum" | "prod" | "min" | "max" | "range" | "mean" | "any" | "all" => {
                self.eval_summary_builtin(name, &args, env_id)
            }
            "cumsum" | "cumprod" | "cummin" | "cummax" => {
                let a0 = args.first().map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let res = eval_cumulative(name, a0, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "pmin" | "pmax" => {
                let mut na_rm = false;
                let mut vecs = Vec::new();
                for (t, v) in args {
                    if t.as_deref() == Some("na.rm") {
                        na_rm = self.eval_scalar_cond(&v)?;
                    } else {
                        vecs.push(v);
                    }
                }
                let mut warns = Vec::new();
                let res = eval_pmin_pmax(&vecs, name == "pmax", na_rm, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                Ok(EvalOutput::vis(res))
            }
            "is.na" | "is.nan" | "is.infinite" | "is.finite" | "is.null" | "is.object"
            | "is.logical" | "is.integer" | "is.double" | "is.numeric" | "is.complex"
            | "is.character" | "is.raw" | "is.list" | "is.atomic" | "is.matrix" | "is.array"
            | "is.function" | "is.symbol" | "is.call" | "is.language" | "is.environment"
            | "isTRUE" | "isFALSE" => self.eval_predicate_builtin(name, &args),
            "as.logical" | "as.integer" | "as.double" | "as.numeric" | "as.complex"
            | "as.character" | "as.raw" | "as.list" | "as.pairlist" | "as.symbol" | "as.name"
            | "as.call" | "as.environment" | "logical" | "integer" | "numeric" | "double"
            | "complex" | "character" | "raw" => {
                self.eval_coerce_alloc_builtin(name, &args, env_id)
            }
            "names" | "names<-" | "unname" | "setNames" | "dim" | "dim<-" | "nrow" | "ncol"
            | "dimnames" | "dimnames<-" | "rownames" | "rownames<-" | "colnames" | "colnames<-"
            | "attr" | "attr<-" | "attributes" | "structure" | "class" | "class<-" | "oldClass"
            | "oldClass<-" | "unclass" | "inherits" | "levels" | "levels<-" | "factor" => {
                self.eval_attr_class_builtin(name, args, env_id)
            }
            _ => self.call_builtin_ext(name, args, env_id),
        }
    }

    /// Evaluates R's colon sequence `a:b` (producing `CompactSeq` on exact integer bounds!).
    ///
    /// # Arguments
    /// * `args` - `[from, to]`.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `CompactSeq` or `double` vector [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on `NA`/`NaN`/`Inf` or empty endpoints!
    pub fn eval_colon_op(&mut self, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
        let a = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let (RVal::Atomic(avb), RVal::Atomic(bvb)) = (a, b)
            && let (AtomicStorage::Integer(av), AtomicStorage::Integer(bv)) =
                (&avb.storage, &bvb.storage)
            && let ([ai], [bi]) = (av.as_slice(), bv.as_slice())
            && let (Some(fa), Some(fb)) = (ai.to_finite_i32(), bi.to_finite_i32())
        {
            return CompactSeqDesc::colon(i64::from(fa), i64::from(fb))
                .map(|seq| {
                    EvalOutput::vis(RVal::CompactSeq(
                        seq,
                        CompactSeqMode::Integer,
                        Rc::new(RAttrs::default()),
                    ))
                })
                .map_err(EvalFlow::from);
        }
        let mut warns = Vec::new();
        let da = to_dbl_vec(a, &mut warns)?;
        let db = to_dbl_vec(b, &mut warns)?;
        if da.len() > 1 || db.len() > 1 {
            warns.push("numerical expression has > 1 elements: only the first used");
        }
        self.flush_warnings(warns, env_id)?;
        let (Some(&fa), Some(&fb)) = (da.first(), db.first()) else {
            return Err(rt_err("argument of length 0").into());
        };
        if fa.is_na_or_nan() || fb.is_na_or_nan() || fa.is_infinite() || fb.is_infinite() {
            return Err(rt_err("NA/NaN argument").into());
        }
        let va = fa.to_f64();
        let vb = fb.to_f64();
        // If `va` is an exact integer in `i32` range and `vb` fits `i64`, construct `O(1)` `CompactSeqDesc`!
        if va.fract() == 0.0
            && (-2_147_483_647.0..=2_147_483_647.0).contains(&va)
            && (-9e15..=9e15).contains(&vb)
        {
            let step_f = if va <= vb { 1.0 } else { -1.0 };
            let n_steps = ((vb - va) * step_f).floor().max(0.0);
            let end_f = n_steps.mul_add(step_f, va);
            let from64 = format!("{va:.0}").parse::<i64>().unwrap_or(0);
            let to64 = format!("{end_f:.0}").parse::<i64>().unwrap_or(0);
            if (-2_147_483_647.0..=2_147_483_647.0).contains(&end_f) {
                return CompactSeqDesc::colon(from64, to64)
                    .map(|seq| {
                        EvalOutput::vis(RVal::CompactSeq(
                            seq,
                            CompactSeqMode::Integer,
                            Rc::new(RAttrs::default()),
                        ))
                    })
                    .map_err(EvalFlow::from);
            }
        }
        let step = if va <= vb { 1.0 } else { -1.0 };
        let count_f = ((vb - va) * step).floor() + 1.0;
        if count_f > 4_194_304.0 {
            return Err(rt_err("result would be too long a vector").into());
        }
        let count = format!("{count_f:.0}").parse::<usize>().unwrap_or(0);
        let mut out = Vec::with_capacity(count);
        for k in 0..count {
            let kf = k.to_string().parse::<f64>().unwrap_or(0.0);
            out.push(RDouble::from_f64(kf.mul_add(step, va)));
        }
        Ok(EvalOutput::vis(RVal::dbl_vec(out)))
    }

    /// Evaluates `sum`, `prod`, `min`, `max`, `range`, `mean`, `any`, and `all`.
    ///
    /// # Arguments
    /// * `name` - Reduction function name.
    /// * `args` - `(tag, RVal)` arguments.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Reduced [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates type or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_summary_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut na_rm = false;
        let mut vals = Vec::new();
        for (t, v) in args {
            if t.as_deref() == Some("na.rm") {
                na_rm = self.eval_scalar_cond(v)?;
            } else {
                vals.push(v.clone());
            }
        }
        let mut warns = Vec::new();
        let res = match name {
            "sum" => eval_sum(&vals, na_rm, &mut warns)?,
            "min" => eval_min_max(&vals, false, na_rm, &mut warns)?,
            "max" => eval_min_max(&vals, true, na_rm, &mut warns)?,
            "range" => eval_min_max(&vals, false, na_rm, &mut warns).and_then(|lo| {
                eval_min_max(&vals, true, na_rm, &mut warns)
                    .and_then(|hi| combine_c(&[(None, lo), (None, hi)], &mut warns))
            })?,
            "prod" => {
                let mut acc = RDouble::ONE;
                for v in &vals {
                    for d in to_dbl_vec(v, &mut warns)? {
                        if d.is_na_or_nan() {
                            if !na_rm {
                                self.flush_warnings(warns, env_id)?;
                                return Ok(EvalOutput::vis(RVal::scalar_dbl(d)));
                            }
                        } else {
                            acc = RDouble::from_f64(acc.to_f64() * d.to_f64());
                        }
                    }
                }
                RVal::scalar_dbl(acc)
            }
            "mean" => {
                let Some(first) = vals.first() else {
                    return Err(rt_err("argument \"x\" is missing").into());
                };
                if let RVal::CompactSeq(seq, ..) = first {
                    let nf =
                        rook_rt::seq::i64_to_f64_approx(i64::try_from(seq.len).unwrap_or(i64::MAX));
                    let m = seq.sum_f64().to_f64() / nf;
                    return Ok(EvalOutput::vis(RVal::scalar_dbl(RDouble::from_f64(m))));
                }
                let mut sum = 0.0_f64;
                let mut cnt: usize = 0;
                for d in to_dbl_vec(first, &mut warns)? {
                    if d.is_na_or_nan() {
                        if !na_rm {
                            self.flush_warnings(warns, env_id)?;
                            return Ok(EvalOutput::vis(RVal::scalar_dbl(d)));
                        }
                    } else {
                        sum += d.to_f64();
                        cnt = cnt.saturating_add(1);
                    }
                }
                if cnt == 0 {
                    RVal::scalar_dbl(RDouble::NAN)
                } else {
                    let cf = cnt.to_string().parse::<f64>().unwrap_or(1.0);
                    RVal::scalar_dbl(RDouble::from_f64(sum / cf))
                }
            }
            "any" => {
                let mut seen_na = false;
                for v in &vals {
                    for l in to_lgl_vec(v)? {
                        match l {
                            RLogical::True => return Ok(EvalOutput::vis(RVal::scalar_bool(true))),
                            RLogical::False => {}
                            RLogical::Na => {
                                if !na_rm {
                                    seen_na = true;
                                }
                            }
                        }
                    }
                }
                RVal::scalar_lgl(if seen_na {
                    RLogical::Na
                } else {
                    RLogical::False
                })
            }
            _ => {
                let mut seen_na = false;
                for v in &vals {
                    for l in to_lgl_vec(v)? {
                        match l {
                            RLogical::False => {
                                return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
                            }
                            RLogical::True => {}
                            RLogical::Na => {
                                if !na_rm {
                                    seen_na = true;
                                }
                            }
                        }
                    }
                }
                RVal::scalar_lgl(if seen_na {
                    RLogical::Na
                } else {
                    RLogical::True
                })
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates type/value predicates (`is.na`, `is.nan`, `is.finite`, `is.infinite`, `isTRUE`, `isFALSE`, `is.*`).
    ///
    /// # Arguments
    /// * `name` - Predicate name.
    /// * `args` - Argument slice.
    ///
    /// # Returns
    /// Logical [`EvalOutput`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] when `is.finite`/`is.infinite`/`is.nan` is called on non-atomic types!
    #[allow(clippy::too_many_lines, clippy::self_only_used_in_recursion)]
    fn eval_predicate_builtin(&self, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = args.first().map_or(&RVal::Null, |(_, v)| v);
        match name {
            "is.null" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(x, RVal::Null)))),
            "is.object" => Ok(EvalOutput::vis(RVal::scalar_bool(x.is_object()))),
            "is.logical" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "logical",
            ))),
            "is.integer" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "integer"
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor")),
            ))),
            "is.double" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "double",
            ))),
            "is.numeric" => Ok(EvalOutput::vis(RVal::scalar_bool(
                matches!(x.typeof_str(), "integer" | "double")
                    && !x
                        .attrs()
                        .and_then(|a| a.class.as_ref())
                        .is_some_and(|c| c.iter().any(|s| s == "factor")),
            ))),
            "is.complex" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "complex",
            ))),
            "is.character" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.typeof_str() == "character",
            ))),
            "is.raw" => Ok(EvalOutput::vis(RVal::scalar_bool(x.typeof_str() == "raw"))),
            "is.list" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x.typeof_str(),
                "list" | "pairlist"
            )))),
            "is.atomic" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Atomic(_) | RVal::CompactSeq(..)
            )))),
            "is.matrix" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.attrs()
                    .and_then(|a| a.dim.as_ref())
                    .is_some_and(|d| d.len() == 2),
            ))),
            "is.array" => Ok(EvalOutput::vis(RVal::scalar_bool(
                x.attrs()
                    .and_then(|a| a.dim.as_ref())
                    .is_some_and(|d| !d.is_empty()),
            ))),
            "is.function" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Closure(_) | RVal::Builtin(_)
            )))),
            "is.symbol" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Symbol(_) | RVal::MissingArg
            )))),
            "is.call" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Call(_)
            )))),
            "is.language" => Ok(EvalOutput::vis(RVal::scalar_bool(
                matches!(x, RVal::Symbol(_) | RVal::Call(_))
                    || matches!(x, RVal::List(lb) if lb.is_expr_vec),
            ))),
            "is.environment" => Ok(EvalOutput::vis(RVal::scalar_bool(matches!(
                x,
                RVal::Env(_)
            )))),
            "isTRUE" | "isFALSE" => {
                // Ignore `names`, reject `is.object(x)` or length != 1 or non-logical!
                let ok = if x.is_object() {
                    false
                } else if let RVal::Atomic(vb) = x
                    && let AtomicStorage::Logical(v) = &vb.storage
                    && let [only] = v.as_slice()
                {
                    if name == "isTRUE" {
                        only.is_true()
                    } else {
                        only.is_false()
                    }
                } else {
                    false
                };
                Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
            }
            "is.na" => {
                let keep_attrs = RAttrs {
                    names: x.attrs().and_then(|a| a.names.clone()),
                    dim: x.attrs().and_then(|a| a.dim.clone()),
                    dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
                    ..RAttrs::default()
                };
                let out: Vec<RLogical> = match x {
                    RVal::Null => Vec::new(),
                    RVal::CompactSeq(seq, ..) => {
                        let n = usize::try_from(seq.len).unwrap_or(0);
                        vec![RLogical::False; n]
                    }
                    RVal::Atomic(vb) => match &vb.storage {
                        AtomicStorage::Raw(v) => vec![RLogical::False; v.len()],
                        AtomicStorage::Logical(v) => {
                            v.iter().map(|l| RLogical::from_bool(l.is_na())).collect()
                        }
                        AtomicStorage::Integer(v) => {
                            v.iter().map(|i| RLogical::from_bool(i.is_na())).collect()
                        }
                        AtomicStorage::Double(v) => v
                            .iter()
                            .map(|d| RLogical::from_bool(d.is_na_or_nan()))
                            .collect(),
                        AtomicStorage::Complex(v) => {
                            v.iter().map(|z| RLogical::from_bool(z.is_na())).collect()
                        }
                        AtomicStorage::Character(v) => {
                            v.iter().map(|s| RLogical::from_bool(s.is_none())).collect()
                        }
                    },
                    RVal::List(lb) => lb
                        .elems
                        .iter()
                        .map(|e| {
                            if e.r_len_u64() == 1
                                && self
                                    .eval_predicate_builtin("is.na", &[(None, e.clone())])
                                    .ok()
                                    .and_then(|eo| to_lgl_vec(&eo.value).ok())
                                    .and_then(|lv| lv.first().copied())
                                    == Some(RLogical::True)
                            {
                                RLogical::True
                            } else {
                                RLogical::False
                            }
                        })
                        .collect(),
                    RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_) => vec![RLogical::False],
                };
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Logical(out),
                    keep_attrs,
                    true,
                )))))
            }
            _ => {
                // `is.nan`, `is.infinite`, `is.finite` MUST error on `closure` / `list` / `environment` / `S4`!
                let keep_attrs = RAttrs {
                    names: x.attrs().and_then(|a| a.names.clone()),
                    dim: x.attrs().and_then(|a| a.dim.clone()),
                    dimnames: x.attrs().and_then(|a| a.dimnames.clone()),
                    ..RAttrs::default()
                };
                let out: Vec<RLogical> = match x {
                    RVal::Null => Vec::new(),
                    RVal::CompactSeq(seq, ..) => {
                        let n = usize::try_from(seq.len).unwrap_or(0);
                        vec![RLogical::from_bool(name == "is.finite"); n]
                    }
                    RVal::Atomic(vb) => match &vb.storage {
                        AtomicStorage::Raw(v) => {
                            vec![RLogical::from_bool(name == "is.finite"); v.len()]
                        }
                        AtomicStorage::Character(v) => vec![RLogical::False; v.len()],
                        AtomicStorage::Logical(v) => v
                            .iter()
                            .map(|l| RLogical::from_bool(name == "is.finite" && !l.is_na()))
                            .collect(),
                        AtomicStorage::Integer(v) => v
                            .iter()
                            .map(|i| RLogical::from_bool(name == "is.finite" && !i.is_na()))
                            .collect(),
                        AtomicStorage::Double(v) => v
                            .iter()
                            .map(|d| {
                                let b = match name {
                                    "is.nan" => d.is_nan_not_na(),
                                    "is.infinite" => d.is_infinite(),
                                    _ => !d.is_na_or_nan() && !d.is_infinite(),
                                };
                                RLogical::from_bool(b)
                            })
                            .collect(),
                        AtomicStorage::Complex(v) => v
                            .iter()
                            .map(|z| {
                                let b = match name {
                                    "is.nan" => {
                                        (z.re.is_nan_not_na() || z.im.is_nan_not_na())
                                            && !z.re.is_na_real()
                                            && !z.im.is_na_real()
                                    }
                                    "is.infinite" => z.re.is_infinite() || z.im.is_infinite(),
                                    _ => !z.is_na() && !z.re.is_infinite() && !z.im.is_infinite(),
                                };
                                RLogical::from_bool(b)
                            })
                            .collect(),
                    },
                    RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::List(_)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::Env(_)
                    | RVal::S4(_) => {
                        return Err(rt_err(format!(
                            "default method not implemented for type '{}'",
                            x.typeof_str()
                        ))
                        .into());
                    }
                };
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Logical(out),
                    keep_attrs,
                    true,
                )))))
            }
        }
    }

    /// Evaluates explicit `as.*` coercions and zero-filled vector constructors (`integer(n)`, `numeric(n)`, `complex(...)`).
    ///
    /// # Arguments
    /// * `name` - Function name.
    /// * `args` - Argument slice.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// Coerced or allocated [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates invalid size or coercion errors.
    #[allow(clippy::too_many_lines)]
    fn eval_coerce_alloc_builtin(
        &mut self,
        name: &str,
        args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let mut warns = Vec::new();
        let res = match name {
            "as.logical" => {
                RVal::lgl_vec(to_lgl_vec(args.first().map_or(&RVal::Null, |(_, v)| v))?)
            }
            "as.integer" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::CompactSeq(seq, ..) = x
                    && seq.fits_in_i32()
                {
                    RVal::CompactSeq(*seq, CompactSeqMode::Integer, Rc::new(RAttrs::default()))
                } else {
                    RVal::int_vec(to_int_vec(x, &mut warns)?)
                }
            }
            "as.double" | "as.numeric" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::CompactSeq(seq, ..) = x {
                    RVal::CompactSeq(*seq, CompactSeqMode::Double, Rc::new(RAttrs::default()))
                } else {
                    RVal::dbl_vec(to_dbl_vec(x, &mut warns)?)
                }
            }
            "as.complex" => RVal::cplx_vec(to_cplx_vec(
                args.first().map_or(&RVal::Null, |(_, v)| v),
                &mut warns,
            )?),
            "as.character" => {
                RVal::chr_vec(to_chr_vec(args.first().map_or(&RVal::Null, |(_, v)| v))?)
            }
            "as.raw" => RVal::raw_vec(to_raw_vec(
                args.first().map_or(&RVal::Null, |(_, v)| v),
                &mut warns,
            )?),
            "as.list" | "as.pairlist" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if name == "as.pairlist" && x.r_len_u64() == 0 {
                    RVal::Null
                } else {
                    let elems = to_list_elems(x)?;
                    let names = x.attrs().and_then(|a| a.names.clone());
                    RVal::List(Rc::new(ListBox {
                        elems,
                        is_pairlist: name == "as.pairlist",
                        is_expr_vec: false,
                        attrs: RAttrs {
                            names,
                            ..RAttrs::default()
                        },
                    }))
                }
            }
            "as.symbol" | "as.name" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let s = to_chr_vec(x)?
                    .first()
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| rt_err("attempt to use zero-length variable name"))?;
                RVal::Symbol(s)
            }
            "as.call" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let elems = to_list_elems(x)?;
                let Some(head) = elems.first().cloned() else {
                    return Err(rt_err("invalid length 0 argument to 'as.call'").into());
                };
                let nms = x.attrs().and_then(|a| a.names.clone());
                let call_args = elems
                    .into_iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, e)| {
                        let tag = nms
                            .as_ref()
                            .and_then(|n| n.get(i))
                            .cloned()
                            .flatten()
                            .filter(|s| !s.is_empty());
                        (tag, e)
                    })
                    .collect();
                RVal::make_call(head, call_args)
            }
            "as.environment" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                match x {
                    RVal::Env(eid) => RVal::Env(*eid),
                    RVal::List(lb) => {
                        let eid = self.alloc_env(Some(Self::EMPTY_ENV));
                        if let Some(nms) = &lb.attrs.names {
                            for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                                if let Some(nm) = nm_opt
                                    && !nm.is_empty()
                                {
                                    self.set_var(eid, nm.clone(), val.clone());
                                }
                            }
                        }
                        RVal::Env(eid)
                    }
                    RVal::Null
                    | RVal::MissingArg
                    | RVal::Symbol(_)
                    | RVal::Atomic(_)
                    | RVal::CompactSeq(..)
                    | RVal::Call(_)
                    | RVal::Closure(_)
                    | RVal::Builtin(_)
                    | RVal::S4(_) => {
                        return Err(rt_err("invalid object for 'as.environment'").into());
                    }
                }
            }
            "complex" => {
                let len_opt =
                    self.opt_usize_arg(Self::arg_by_tag_or_pos(args, "length.out", 0), env_id)?;
                let re_opt = Self::arg_by_tag_or_pos(args, "real", 1);
                let im_opt = Self::arg_by_tag_or_pos(args, "imaginary", 2);
                if re_opt.is_none() && im_opt.is_none() {
                    let n = len_opt.unwrap_or(0);
                    RVal::cplx_vec(vec![RComplex::new(RDouble::ZERO, RDouble::ZERO); n])
                } else {
                    let rv = re_opt
                        .map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, &mut warns))?;
                    let iv = im_opt
                        .map_or_else(|| Ok(vec![RDouble::ZERO]), |v| to_dbl_vec(v, &mut warns))?;
                    let n = len_opt.unwrap_or_else(|| rv.len().max(iv.len()));
                    let mut out = Vec::with_capacity(n);
                    for i in 0..n {
                        let r = rv
                            .get(i.checked_rem(rv.len().max(1)).unwrap_or(0))
                            .copied()
                            .unwrap_or(RDouble::ZERO);
                        let im = iv
                            .get(i.checked_rem(iv.len().max(1)).unwrap_or(0))
                            .copied()
                            .unwrap_or(RDouble::ZERO);
                        if r.is_na_real() || im.is_na_real() {
                            out.push(RComplex::NA);
                        } else {
                            out.push(RComplex::new(r, im));
                        }
                    }
                    RVal::cplx_vec(out)
                }
            }
            _ => {
                let n = self
                    .opt_usize_arg(args.first().map(|(_, v)| v), env_id)?
                    .unwrap_or(0);
                match name {
                    "logical" => RVal::lgl_vec(vec![RLogical::False; n]),
                    "integer" => RVal::int_vec(vec![RInteger::ZERO; n]),
                    "numeric" | "double" => RVal::dbl_vec_no_na(vec![RDouble::ZERO; n]),
                    "character" => RVal::chr_vec(vec![Some(String::new()); n]),
                    _ => RVal::raw_vec(vec![0_u8; n]),
                }
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Evaluates attribute, dimension, and S3 class builtins (`names`, `dim`, `dimnames`, `attr`, `structure`, `class`, `factor`).
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(tag, RVal)` pairs.
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `NULL` attribute errors or dimension mismatches.
    #[allow(clippy::too_many_lines)]
    fn eval_attr_class_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        match name {
            "names" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let RVal::Env(eid) = x {
                    let nms = usize::try_from(*eid)
                        .ok()
                        .and_then(|i| self.envs.get(i))
                        .map_or_default(|e| e.bindings.keys().cloned().map(Some).collect());
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                if let Some(nms) = x.attrs().and_then(|a| a.names.clone()) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "names<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(x, RVal::Null) {
                    if matches!(val, RVal::Null) {
                        return Ok(EvalOutput::invis(RVal::Null));
                    }
                    return Err(rt_err("attempt to set an attribute on NULL").into());
                }
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.names = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut nms = to_chr_vec(val)?;
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if nms.len() > x_len {
                    return Err(
                        rt_err("'names' attribute must be the same length as the vector").into(),
                    );
                }
                if nms.len() < x_len {
                    nms.resize(x_len, None);
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.names = Some(nms);
                Ok(EvalOutput::invis(x))
            }
            "unname" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let Ok(at) = x.attrs_mut(&mut self.cow_copies) {
                    at.names = None;
                    at.dimnames = None;
                }
                Ok(EvalOutput::vis(x))
            }
            "setNames" => {
                let obj = Self::arg_by_tag_or_pos(&args, "object", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let nm = Self::arg_by_tag_or_pos(&args, "nm", 1)
                    .cloned()
                    .unwrap_or(RVal::Null);
                let out = self.eval_attr_class_builtin(
                    "names<-",
                    vec![(None, obj), (Some("value".to_owned()), nm)],
                    env_id,
                )?;
                Ok(EvalOutput::vis(out.value))
            }
            "dim" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(dims) = x.attrs().and_then(|a| a.dim.as_ref()) {
                    let ints = dims
                        .iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::int_vec(ints)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "nrow" | "ncol" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "ncol");
                if let Some(d) = x.attrs().and_then(|a| a.dim.as_ref()?.get(ax).copied()) {
                    let ri = RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                        .unwrap_or(RInteger::NA);
                    return Ok(EvalOutput::vis(RVal::scalar_int(ri)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "dim<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                if matches!(val, RVal::Null) {
                    let at = x.attrs_mut(&mut self.cow_copies)?;
                    at.dim = None;
                    at.dimnames = None;
                    return Ok(EvalOutput::invis(x));
                }
                let mut warns = Vec::new();
                let ints = to_int_vec(val, &mut warns)?;
                self.flush_warnings(warns, env_id)?;
                if ints.is_empty() {
                    return Err(rt_err("length-0 dimension vector is invalid").into());
                }
                let mut dims = Vec::with_capacity(ints.len());
                let mut prod: usize = 1;
                for item in ints {
                    let Some(k) = item.to_finite_i32() else {
                        return Err(rt_err("the dims contain missing values").into());
                    };
                    let uk = usize::try_from(k)
                        .map_err(|_| rt_err("the dims contain negative values"))?;
                    prod = prod
                        .checked_mul(uk)
                        .ok_or_else(|| rt_err("too many elements"))?;
                    dims.push(uk);
                }
                let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
                if prod != x_len {
                    return Err(rt_err("dims do not match the length of object").into());
                }
                let at = x.attrs_mut(&mut self.cow_copies)?;
                at.dim = Some(dims);
                at.dimnames = None;
                at.names = None;
                Ok(EvalOutput::invis(x))
            }
            "dimnames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(dn) = x.attrs().and_then(|a| a.dimnames.as_ref()) {
                    let elems = dn
                        .iter()
                        .map(|opt| {
                            opt.as_ref()
                                .map_or(RVal::Null, |v| RVal::chr_vec(v.clone()))
                        })
                        .collect();
                    return Ok(EvalOutput::vis(RVal::list_with_names(elems, None)));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "dimnames<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err("'dimnames' applied to non-array").into());
                };
                let parsed = parse_dimnames_arg(val, &dims)?;
                let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
                    at.dimnames = parsed;
                });
                Ok(EvalOutput::invis(x))
            }
            "rownames" | "colnames" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "colnames");
                if let Some(Some(nms)) = x.attrs().and_then(|a| a.dimnames.as_ref()?.get(ax)) {
                    return Ok(EvalOutput::vis(RVal::chr_vec(nms.clone())));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "rownames<-" | "colnames<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let ax = usize::from(name == "colnames<-");
                let Some(dims) = x.attrs().and_then(|a| a.dim.clone()) else {
                    return Err(rt_err(
                        "attempt to set rownames/colnames on an object with no dimensions",
                    )
                    .into());
                };
                if ax >= dims.len() {
                    return Err(rt_err(
                        "attempt to set colnames on an object with less than two dimensions",
                    )
                    .into());
                }
                let new_ax = if matches!(val, RVal::Null) {
                    None
                } else {
                    let ch = to_chr_vec(val)?;
                    if ch.len() != dims.get(ax).copied().unwrap_or(0) {
                        return Err(rt_err("length of 'dimnames' not equal to array extent").into());
                    }
                    Some(ch)
                };
                let _ = x.attrs_mut(&mut self.cow_copies).map(|at| {
                    let dn = at.dimnames.get_or_insert_with(|| vec![None; dims.len()]);
                    let _ = dn.get_mut(ax).map(|slot| *slot = new_ax);
                    if dn.iter().all(Option::is_none) {
                        at.dimnames = None;
                    }
                });
                Ok(EvalOutput::invis(x))
            }
            "attr" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let which_v = Self::arg_by_tag_or_pos(&args, "which", 1).unwrap_or(&RVal::Null);
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be of mode character"))?;
                if matches!(x, RVal::Null) {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let res = match key.as_str() {
                    "names" => self
                        .eval_attr_class_builtin("names", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "dim" => self
                        .eval_attr_class_builtin("dim", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "dimnames" => self
                        .eval_attr_class_builtin("dimnames", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    "class" => self
                        .eval_attr_class_builtin("oldClass", vec![(None, x.clone())], env_id)
                        .map_or(RVal::Null, |o| o.value),
                    _ => x
                        .attrs()
                        .and_then(|a| a.custom.get(&key).cloned())
                        .unwrap_or(RVal::Null),
                };
                Ok(EvalOutput::vis(res))
            }
            "attr<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let which_v = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                let key = to_chr_vec(which_v)?
                    .first()
                    .cloned()
                    .flatten()
                    .ok_or_else(|| rt_err("'which' must be non-empty string"))?;
                self.set_single_attr(&mut x, &key, val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            "attributes" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let Some(at) = x.attrs() else {
                    return Ok(EvalOutput::vis(RVal::Null));
                };
                if at.is_completely_empty() {
                    return Ok(EvalOutput::vis(RVal::Null));
                }
                let mut elems = Vec::new();
                let mut keys = Vec::new();
                if let Some(nms) = &at.names {
                    keys.push(Some("names".to_owned()));
                    elems.push(RVal::chr_vec(nms.clone()));
                }
                if let Some(dims) = &at.dim {
                    keys.push(Some("dim".to_owned()));
                    let iv = dims
                        .iter()
                        .map(|&d| {
                            RInteger::from_finite_i32(i32::try_from(d).unwrap_or(0))
                                .unwrap_or(RInteger::NA)
                        })
                        .collect();
                    elems.push(RVal::int_vec(iv));
                }
                if let Some(cls) = &at.class {
                    keys.push(Some("class".to_owned()));
                    elems.push(RVal::chr_vec(cls.iter().cloned().map(Some).collect()));
                }
                for (k, v) in &at.custom {
                    keys.push(Some(k.clone()));
                    elems.push(v.clone());
                }
                Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(keys))))
            }
            "structure" => {
                let mut data = Self::arg_by_tag_or_pos(&args, ".Data", 0)
                    .cloned()
                    .unwrap_or(RVal::Null);
                for (idx, (tag, val)) in args.into_iter().enumerate() {
                    if idx == 0 && tag.as_deref().is_none_or(|t| t == ".Data") {
                        continue;
                    }
                    if let Some(k) = tag
                        && k != ".Data"
                    {
                        self.set_single_attr(&mut data, &k, val, env_id)?;
                    }
                }
                Ok(EvalOutput::vis(data))
            }
            "oldClass" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                if let Some(cls) = x.attrs().and_then(|a| a.class.as_ref())
                    && !cls.is_empty()
                {
                    return Ok(EvalOutput::vis(RVal::chr_vec(
                        cls.iter().cloned().map(Some).collect(),
                    )));
                }
                Ok(EvalOutput::vis(RVal::Null))
            }
            "class" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let cls = self.class_of(x);
                Ok(EvalOutput::vis(RVal::chr_vec(
                    cls.into_iter().map(Some).collect(),
                )))
            }
            "class<-" | "oldClass<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(&RVal::Null, |(_, v)| v);
                let at = x.attrs_mut(&mut self.cow_copies)?;
                if matches!(val, RVal::Null) {
                    at.class = None;
                } else {
                    let ch = to_chr_vec(val)?;
                    let clean: Vec<String> = ch.into_iter().flatten().collect();
                    at.class = (!clean.is_empty()).then_some(clean);
                }
                Ok(EvalOutput::invis(x))
            }
            "unclass" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if !matches!(x, RVal::Null)
                    && let Ok(at) = x.attrs_mut(&mut self.cow_copies)
                {
                    at.class = None;
                }
                Ok(EvalOutput::vis(x))
            }
            "inherits" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let what_v = Self::arg_by_tag_or_pos(&args, "what", 1).unwrap_or(&RVal::Null);
                let which = if let Some(wv) = Self::arg_by_tag_or_pos(&args, "which", 2) {
                    self.eval_scalar_cond(wv)?
                } else {
                    false
                };
                let what = to_chr_vec(what_v)?;
                Ok(EvalOutput::vis(self.eval_inherits(x, &what, which)))
            }
            "levels" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let lv = x
                    .attrs()
                    .and_then(|a| a.custom.get("levels").cloned())
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(lv))
            }
            "levels<-" => {
                let mut x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());
                self.set_single_attr(&mut x, "levels", val, env_id)?;
                Ok(EvalOutput::invis(x))
            }
            _ => {
                // `factor(x = character(), levels)`
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let chrs = to_chr_vec(x)?;
                let lvls: Vec<String> =
                    if let Some(lv_arg) = Self::arg_by_tag_or_pos(&args, "levels", 1) {
                        to_chr_vec(lv_arg)?.into_iter().flatten().collect()
                    } else {
                        let mut uniq: Vec<String> = chrs.iter().flatten().cloned().collect();
                        uniq.sort();
                        uniq.dedup();
                        uniq
                    };
                let codes: Vec<RInteger> = chrs
                    .into_iter()
                    .map(|opt| {
                        opt.and_then(|s| lvls.iter().position(|l| *l == s))
                            .and_then(|p| i32::try_from(p.saturating_add(1)).ok())
                            .and_then(RInteger::from_finite_i32)
                            .unwrap_or(RInteger::NA)
                    })
                    .collect();
                let mut fac = RVal::int_vec(codes);
                let mut cow: u64 = 0;
                let _ = fac.attrs_mut(&mut cow).map(|at| {
                    at.custom.insert(
                        "levels".to_owned(),
                        RVal::chr_vec(lvls.into_iter().map(Some).collect()),
                    );
                    at.class = Some(vec!["factor".to_owned()]);
                });
                Ok(EvalOutput::vis(fac))
            }
        }
    }

    /// Sets a single named attribute (`names`, `dim`, `dimnames`, `class`, or custom) on `target`.
    ///
    /// # Arguments
    /// * `target` - Mutable [`RVal`].
    /// * `key` - Attribute key.
    /// * `val` - Attribute value (`NULL` removes attribute).
    /// * `env_id` - Active environment id.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates `NULL` target or invalid attribute errors.
    pub fn set_single_attr(
        &mut self,
        target: &mut RVal,
        key: &str,
        val: RVal,
        env_id: u32,
    ) -> FlowResult<()> {
        match key {
            "names" => {
                *target = self
                    .eval_attr_class_builtin(
                        "names<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "dim" => {
                *target = self
                    .eval_attr_class_builtin(
                        "dim<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "dimnames" => {
                *target = self
                    .eval_attr_class_builtin(
                        "dimnames<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            "class" => {
                *target = self
                    .eval_attr_class_builtin(
                        "class<-",
                        vec![(None, target.clone()), (Some("value".to_owned()), val)],
                        env_id,
                    )?
                    .value;
            }
            _ => {
                if matches!(target, RVal::Null) && matches!(val, RVal::Null) {
                    return Ok(());
                }
                let at = target.attrs_mut(&mut self.cow_copies)?;
                if matches!(val, RVal::Null) {
                    at.custom.remove(key);
                } else {
                    at.custom.insert(key.to_owned(), val);
                }
            }
        }
        Ok(())
    }
}
