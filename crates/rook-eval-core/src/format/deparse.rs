// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Homoiconic R source `deparse()`, symbol quoting, and closure display (`rook-eval-core::format::deparse`).

use super::{format_complex_slice, format_real_slice, format_rval_for_print};
use crate::core_types::is_sparse_s4;
use crate::ports::default_domain_ports;
use crate::value::{AtomicStorage, ClosureVal, CompactSeqMode, LangCall, ListBox, RVal, S4Box};
use core::fmt::Write as _;
use rook_core::{RComplex, RDouble, RInteger, RLogical};

/// Escapes a UTF-8 string into an R double-quoted literal `"..."`.
///
/// # Arguments
/// * `s` - Raw UTF-8 string.
///
/// # Returns
/// Double-quoted R string literal.
#[must_use]
pub fn quote_r_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len().saturating_add(2));
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\x0b' => out.push_str("\\v"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// Returns `true` iff `name` is a valid unquoted R syntactic identifier.
///
/// # Arguments
/// * `name` - Candidate symbol text.
///
/// # Returns
/// `true` when `name` needs no backticks in R syntax.
#[must_use]
pub fn is_syntactic_ident(name: &str) -> bool {
    if matches!(
        name,
        "if" | "else"
            | "repeat"
            | "while"
            | "function"
            | "for"
            | "in"
            | "next"
            | "break"
            | "TRUE"
            | "FALSE"
            | "NULL"
            | "Inf"
            | "NaN"
            | "NA"
            | "NA_integer_"
            | "NA_real_"
            | "NA_complex_"
            | "NA_character_"
    ) {
        return false;
    }
    if name == "..." {
        return true;
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if first == '.' {
        if let Some(second) = chars.clone().next()
            && second.is_ascii_digit()
        {
            return false;
        }
    } else if !first.is_alphabetic() {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || c == '.' || c == '_')
}

/// Formats a symbol identifier, adding backticks when non-syntactic.
///
/// # Arguments
/// * `name` - Symbol text.
///
/// # Returns
/// Syntactic or backtick-quoted identifier string.
#[must_use]
pub fn format_symbol_ident(name: &str) -> String {
    if is_syntactic_ident(name) {
        name.to_owned()
    } else {
        let escaped = name.replace('\\', "\\\\").replace('`', "\\`");
        format!("`{escaped}`")
    }
}

/// Formats a [`ClosureVal`] into R source text (`format(fn)`).
///
/// # Arguments
/// * `cl` - [`ClosureVal`].
///
/// # Returns
/// Formatted closure definition string.
#[must_use]
pub fn format_closure(cl: &ClosureVal) -> String {
    let params_str = cl
        .params
        .iter()
        .map(|p| match &p.default_expr {
            None | Some(RVal::MissingArg) => format_symbol_ident(&p.name),
            Some(def) => format!("{} = {}", format_symbol_ident(&p.name), deparse_val(def)),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("function({params_str}) {}", deparse_val(&cl.body))
}

/// Returns R operator precedence tier (`1..=18`) for infix operators during [`deparse_val`].
///
/// # Arguments
/// * `op` - Operator name.
///
/// # Returns
/// `Some((tier, right_assoc))` when `op` is a binary infix operator, otherwise `None`.
fn infix_prec(op: &str) -> Option<(u8, bool)> {
    match op {
        "::" | ":::" => Some((18, false)),
        "$" | "@" => Some((17, false)),
        "^" => Some((15, true)),
        ":" => Some((13, false)),
        "*" | "/" => Some((11, false)),
        "+" | "-" => Some((10, false)),
        "<" | "<=" | ">" | ">=" | "==" | "!=" => Some((9, false)),
        "&" | "&&" => Some((7, false)),
        "|" | "||" => Some((6, false)),
        "~" => Some((5, false)),
        "<-" | "<<-" | ":=" => Some((3, true)),
        "=" => Some((2, true)),
        "?" => Some((1, false)),
        s if s.starts_with('%') && s.ends_with('%') => Some((12, false)),
        _ => None,
    }
}

/// Deparses a call argument list `(tag, val)` into comma-separated R syntax.
///
/// # Arguments
/// * `args` - Argument slice.
///
/// # Returns
/// Formatted argument list string.
fn deparse_args(args: &[(Option<String>, RVal)]) -> String {
    args.iter()
        .map(|(tag, v)| {
            let vs = deparse_val(v);
            match tag {
                Some(t) if !t.is_empty() => format!("{} = {vs}", format_symbol_ident(t)),
                _ => vs,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Deparses special syntactic forms `(`, `{`, `[`, `[[`, `if`, `while`, `repeat`, `for`, `function`.
///
/// # Arguments
/// * `op` - Head symbol name.
/// * `lc` - [`LangCall`] node.
///
/// # Returns
/// `Some(deparsed)` when `op` matches a special syntactic construct, else `None`.
fn deparse_special_form(op: &str, lc: &LangCall) -> Option<String> {
    if op == "(" && lc.args.len() == 1 {
        let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        return Some(format!("({})", deparse_val(inner)));
    }
    if op == "{" {
        let body = lc
            .args
            .iter()
            .map(|(_, v)| deparse_val(v))
            .collect::<Vec<_>>()
            .join("; ");
        return Some(format!("{{ {body} }}"));
    }
    if op == "[" || op == "[[" {
        let close = if op == "[" { "]" } else { "]]" };
        let base = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rest = lc.args.get(1..).unwrap_or_default();
        return Some(format!(
            "{}{op}{}{close}",
            deparse_inner(base, 16),
            deparse_args(rest)
        ));
    }
    if op == "if" {
        let cond = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let then_br = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let Some((_, else_br)) = lc.args.get(2) {
            return Some(format!(
                "if ({}) {} else {}",
                deparse_val(cond),
                deparse_val(then_br),
                deparse_val(else_br)
            ));
        }
        return Some(format!(
            "if ({}) {}",
            deparse_val(cond),
            deparse_val(then_br)
        ));
    }
    if op == "while" && lc.args.len() == 2 {
        let cond = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let body = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        return Some(format!(
            "while ({}) {}",
            deparse_val(cond),
            deparse_val(body)
        ));
    }
    if op == "repeat" && lc.args.len() == 1 {
        let body = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        return Some(format!("repeat {}", deparse_val(body)));
    }
    if op == "for" && lc.args.len() == 3 {
        let var_sym = lc.args.first().map_or(&RVal::Null, |(_, x)| x);
        let seq_expr = lc.args.get(1).map_or(&RVal::Null, |(_, x)| x);
        let body = lc.args.get(2).map_or(&RVal::Null, |(_, x)| x);
        return Some(format!(
            "for ({} in {}) {}",
            deparse_val(var_sym),
            deparse_val(seq_expr),
            deparse_val(body)
        ));
    }
    if op == "function" && (lc.args.len() == 2 || lc.args.len() == 3) {
        return Some(deparse_function_ast(lc));
    }
    None
}

/// Deparses an unevaluated `function(pairlist, body)` AST call node.
///
/// # Arguments
/// * `lc` - `function` [`LangCall`] node.
///
/// # Returns
/// Deparsed `function(...) ...` string.
fn deparse_function_ast(lc: &LangCall) -> String {
    let pl = lc.args.first().map_or(&RVal::Null, |(_, x)| x);
    let body = lc.args.get(1).map_or(&RVal::Null, |(_, x)| x);
    let p_str = if let RVal::List(lb) = pl {
        lb.elems
            .iter()
            .enumerate()
            .map(|(i, def)| {
                let nm = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .and_then(Option::as_deref)
                    .unwrap_or("");
                if matches!(def, RVal::MissingArg) {
                    format_symbol_ident(nm)
                } else {
                    format!("{} = {}", format_symbol_ident(nm), deparse_val(def))
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        String::new()
    };
    format!("function({p_str}) {}", deparse_val(body))
}

/// Deparses prefix unary or binary infix operator calls with minimal parentheses.
///
/// # Arguments
/// * `op` - Operator symbol text.
/// * `lc` - [`LangCall`] node.
/// * `parent_prec` - Enclosing precedence tier.
///
/// # Returns
/// `Some(deparsed)` when `lc` is a prefix/infix operator call, else `None`.
fn deparse_operator_call(op: &str, lc: &LangCall, parent_prec: u8) -> Option<String> {
    if lc.args.len() == 1 && matches!(op, "+" | "-" | "!" | "~") {
        let tier: u8 = match op {
            "+" | "-" => 14,
            "!" => 8,
            _ => 5,
        };
        let arg = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rendered = format!("{op}{}", deparse_inner(arg, tier));
        return Some(if tier < parent_prec {
            format!("({rendered})")
        } else {
            rendered
        });
    }
    if lc.args.len() == 2
        && lc.args.iter().all(|(t, _)| t.is_none())
        && let Some((tier, right_assoc)) = infix_prec(op)
    {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let left_min = if right_assoc {
            tier.saturating_add(1)
        } else {
            tier
        };
        let right_min = if right_assoc {
            tier
        } else {
            tier.saturating_add(1)
        };
        let left_str = deparse_inner(lhs, left_min);
        let right_str = deparse_inner(rhs, right_min);
        let joined = if matches!(op, "^" | ":" | "$" | "@" | "::" | ":::") {
            format!("{left_str}{op}{right_str}")
        } else {
            format!("{left_str} {op} {right_str}")
        };
        return Some(if tier < parent_prec {
            format!("({joined})")
        } else {
            joined
        });
    }
    None
}

/// Deparses a [`LangCall`] into canonical R source syntax (no spaces around `^`, `:`, `$`, `@`, `::`).
///
/// # Arguments
/// * `lc` - [`LangCall`] node.
/// * `parent_prec` - Enclosing precedence tier (`0` at root).
///
/// # Returns
/// Deparsed R expression string.
fn deparse_call(lc: &LangCall, parent_prec: u8) -> String {
    if let RVal::Symbol(op) = &lc.head {
        if let Some(special) = deparse_special_form(op, lc) {
            return special;
        }
        if let Some(op_s) = deparse_operator_call(op, lc, parent_prec) {
            return op_s;
        }
    }
    let head_s = match &lc.head {
        RVal::Symbol(s) => format_symbol_ident(s),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => format!("({})", deparse_val(&lc.head)),
    };
    format!("{head_s}({})", deparse_args(&lc.args))
}

/// Recursive helper for [`deparse_val`] tracking parent operator precedence `parent_prec`.
///
/// # Arguments
/// * `val` - [`RVal`] to deparse.
/// * `parent_prec` - Minimum precedence required without parentheses.
///
/// # Returns
/// Deparsed R expression string.
fn deparse_inner(val: &RVal, parent_prec: u8) -> String {
    match val {
        RVal::Null => "NULL".to_owned(),
        RVal::MissingArg => String::new(),
        RVal::Symbol(s) => format_symbol_ident(s),
        RVal::Call(lc) => deparse_call(lc, parent_prec),
        RVal::CompactSeq(seq, mode, _) => {
            let end = i128::from(seq.start).saturating_add(
                i128::from(seq.step).saturating_mul(i128::from(seq.len.saturating_sub(1))),
            );
            let base_s = if seq.step == 1 || seq.step == -1 {
                format!("{}L:{end}L", seq.start)
            } else {
                format!("seq.int({}L, {end}L, {}L)", seq.start, seq.step)
            };
            match mode {
                CompactSeqMode::Integer => base_s,
                CompactSeqMode::Double => format!("as.numeric({base_s})"),
            }
        }
        RVal::Atomic(vb) => deparse_atomic(&vb.storage),
        RVal::AltRep(ab) => {
            if ab.vec.len() <= 256
                && let Ok(st) = ab.materialize_storage()
            {
                deparse_atomic(&st)
            } else {
                format!("<altrep:{}:{}>", ab.vec.typeof_str(), ab.vec.len())
            }
        }
        RVal::List(lb) => {
            let fn_name = if lb.is_pairlist {
                "pairlist"
            } else if lb.is_expr_vec {
                "expression"
            } else {
                "list"
            };
            let parts = lb
                .elems
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let es = deparse_val(e);
                    if let Some(Some(nm)) = lb.attrs.names.as_ref().and_then(|n| n.get(i))
                        && !nm.is_empty()
                    {
                        format!("{} = {es}", format_symbol_ident(nm))
                    } else {
                        es
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{fn_name}({parts})")
        }
        RVal::Closure(cl) => format_closure(cl),
        RVal::Builtin(name) => format!(".Primitive(\"{name}\")"),
        RVal::Env(id) => format!("<environment: #{id}>"),
        RVal::S4(s4) => format!("new(\"{}\")", s4.class_name),
        RVal::ExternalPtr(ep) => format!("<pointer: 0x{:x}>", ep.raw_addr()),
        RVal::WeakRef(wid) => format!("<weakref: #{}>", wid.raw()),
    }
}

/// Deparses a `double` atomic slice into valid R code (`numeric(0)`, `NA_real_`, `c(...)`).
///
/// # Arguments
/// * `v` - Double vector slice.
///
/// # Returns
/// Deparsed R code string.
fn deparse_double_slice(v: &[RDouble]) -> String {
    if v.is_empty() {
        return "numeric(0)".to_owned();
    }
    let strs = format_real_slice(v);
    let parts: Vec<String> = v
        .iter()
        .zip(&strs)
        .map(|(d, s)| {
            if d.is_na_real() {
                "NA_real_".to_owned()
            } else {
                s.clone()
            }
        })
        .collect();
    if let [single] = parts.as_slice() {
        single.clone()
    } else {
        format!("c({})", parts.join(", "))
    }
}

/// Deparses a `complex` atomic slice into valid R code (`complex(0)`, `NA_complex_`, `c(...)`).
///
/// # Arguments
/// * `v` - Complex vector slice.
///
/// # Returns
/// Deparsed R code string.
fn deparse_complex_slice(v: &[RComplex]) -> String {
    if v.is_empty() {
        return "complex(0)".to_owned();
    }
    let strs = format_complex_slice(v);
    if let [single] = strs.as_slice() {
        if v.first().is_some_and(|z| z.is_na()) {
            "NA_complex_".to_owned()
        } else {
            single.trim().to_owned()
        }
    } else {
        format!("c({})", strs.join(", "))
    }
}

/// Deparses an [`AtomicStorage`] into valid R code (`10L`, `c(1L, 2L)`, `"txt"`, `NA_real_`).
///
/// # Arguments
/// * `storage` - Atomic vector payload.
///
/// # Returns
/// Deparsed R code string.
fn deparse_atomic(storage: &AtomicStorage) -> String {
    match storage {
        AtomicStorage::Logical(v) => {
            if v.is_empty() {
                return "logical(0)".to_owned();
            }
            let render = |l: &RLogical| match l {
                RLogical::True => "TRUE",
                RLogical::False => "FALSE",
                RLogical::Na => "NA",
            };
            if let [single] = v.as_slice() {
                render(single).to_owned()
            } else {
                format!("c({})", v.iter().map(render).collect::<Vec<_>>().join(", "))
            }
        }
        AtomicStorage::Integer(v) => {
            if v.is_empty() {
                return "integer(0)".to_owned();
            }
            let render = |i: &RInteger| {
                i.to_finite_i32()
                    .map_or_else(|| "NA_integer_".to_owned(), |n| format!("{n}L"))
            };
            if let [single] = v.as_slice() {
                render(single)
            } else {
                format!("c({})", v.iter().map(render).collect::<Vec<_>>().join(", "))
            }
        }
        AtomicStorage::Double(v) => deparse_double_slice(v),
        AtomicStorage::Complex(v) => deparse_complex_slice(v),
        AtomicStorage::Character(v) => {
            if v.is_empty() {
                return "character(0)".to_owned();
            }
            let render = |o: &Option<String>| {
                o.as_deref()
                    .map_or_else(|| "NA_character_".to_owned(), quote_r_string)
            };
            if let [single] = v.as_slice() {
                render(single)
            } else {
                format!("c({})", v.iter().map(render).collect::<Vec<_>>().join(", "))
            }
        }
        AtomicStorage::Raw(v) => {
            if v.is_empty() {
                "raw(0)".to_owned()
            } else {
                let ints = v
                    .iter()
                    .map(|b| format!("{b}L"))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("as.raw(c({ints}))")
            }
        }
    }
}

/// Deparses any [`RVal`] into canonical R expression syntax (`deparse(expr)`).
///
/// # Arguments
/// * `val` - Homoiconic R expression or value.
///
/// # Returns
/// Canonical single-string R syntax representation.
#[must_use]
pub fn deparse_val(val: &RVal) -> String {
    deparse_inner(val, 0)
}

/// Formats a generic `list`, `pairlist`, or `expression` vector for `print()`.
///
/// # Arguments
/// * `lb` - [`ListBox`].
/// * `prefix` - Path prefix for nested lists (`""` at root).
///
/// # Returns
/// Formatted list display string.
pub(super) fn format_list_box(lb: &ListBox, prefix: &str) -> String {
    if lb.is_expr_vec {
        let inner = lb
            .elems
            .iter()
            .map(deparse_val)
            .collect::<Vec<_>>()
            .join(", ");
        return format!("expression({inner})");
    }
    if lb.elems.is_empty() {
        return if lb.attrs.names.is_some() {
            "named list()".to_owned()
        } else {
            "list()".to_owned()
        };
    }
    let mut blocks = Vec::with_capacity(lb.elems.len());
    for (idx, elem) in lb.elems.iter().enumerate() {
        let name_opt = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(idx))
            .and_then(Option::as_deref)
            .filter(|s| !s.is_empty());
        let hdr = name_opt.map_or_else(
            || format!("{prefix}[[{}]]", idx.saturating_add(1)),
            |nm| format!("{prefix}${}", format_symbol_ident(nm)),
        );
        let body = if let RVal::List(child_lb) = elem
            && !child_lb.is_expr_vec
            && !child_lb.elems.is_empty()
        {
            format_list_box(child_lb, &hdr)
        } else {
            format_rval_for_print(elem)
        };
        blocks.push(format!("{hdr}\n{body}"));
    }
    blocks.join("\n\n")
}

/// Formats an [`S4Box`] (`show(object)` default output).
///
/// # Arguments
/// * `val` - Enclosing [`RVal`] (tested via [`is_sparse_s4`]).
/// * `s4` - [`S4Box`] instance.
///
/// # Returns
/// Multi-line S4 object representation.
pub(super) fn format_s4_box(val: &RVal, s4: &S4Box) -> String {
    if is_sparse_s4(val) {
        return default_domain_ports().stats.format_sparse_s4(s4);
    }
    let mut out = format!("An object of class \"{}\"", s4.class_name);
    for (k, v) in &s4.slots {
        let _ = write!(out, "\nSlot \"{k}\":\n{}", format_rval_for_print(v));
    }
    out
}
