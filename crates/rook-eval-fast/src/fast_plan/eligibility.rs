// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! AST/closure purity scanner, lexical upvalue resolver, and strict/eager call-argument helpers.

use super::indices::{BaseGuardEpoch, ClosurePurityTier};
use rook_eval_core::arith::{eval_binary_arith_owned, eval_unary_op};
use rook_eval_core::fast_ir::is_guarded_base_primitive;
use rook_eval_core::value::{AtomicStorage, FormalSpec, LangCall, RVal};
use rook_eval_core::vm::{EnvGenId, VarSlot, Vm};

/// Maximum number of local slots compiled into a `CompiledClosurePlan`.
pub const MAX_FAST_PLAN_SLOTS: usize = 512;

/// Returns `true` when `name` is a guarded `base` builtin dispatched via `FastRegOp::CallBuiltin`.
///
/// # Arguments
/// * `name` - Candidate builtin symbol.
///
/// # Returns
/// `true` when eligible for `FastRegOp::CallBuiltin`.
pub(super) fn is_direct_fast_builtin(name: &str) -> bool {
    is_guarded_base_primitive(name) && !matches!(name, "[" | "[[" | "[<-" | "[[<-" | "$" | "$<-")
}

/// Returns `true` when `name` is an NSE, introspection, condition-frame, or escaping special form.
///
/// # Arguments
/// * `name` - Call head symbol.
///
/// # Returns
/// `true` when `name` forces [`ClosurePurityTier::DynamicFallbackOnly`].
pub(super) fn is_disqualifying_head(name: &str) -> bool {
    name.starts_with("sys.")
        || matches!(
            name,
            "function"
                | "eval"
                | "evalq"
                | "local"
                | "substitute"
                | "bquote"
                | "quote"
                | "expression"
                | "missing"
                | "assign"
                | "delayedAssign"
                | "makeActiveBinding"
                | "bindingIsActive"
                | "lockEnvironment"
                | "environmentIsLocked"
                | "lockBinding"
                | "unlockBinding"
                | "bindingIsLocked"
                | "gc"
                | "get"
                | "rm"
                | "ls"
                | "environment"
                | "parent.frame"
                | "on.exit"
                | "UseMethod"
                | "NextMethod"
                | "~"
                | "::"
                | ":::"
                | "@"
                | "@<-"
                | "slot"
                | "slot<-"
                | "Recall"
                | "Tailcall"
                | "declare"
                | "match.call"
                | "do.call"
                | "standardGeneric"
                | "callNextMethod"
                | "callGeneric"
                | "callSuper"
                | "switch"
                | "tryCatch"
                | "withCallingHandlers"
                | "withRestarts"
                | "suppressWarnings"
                | "suppressMessages"
                | "invokeRestart"
                | "globalCallingHandlers"
                | "browser"
                | "browserText"
                | "browserCondition"
                | "debug"
                | "debugonce"
                | "undebug"
                | "isdebugged"
                | "trace"
                | "untrace"
                | "traceback"
                | "recover"
                | "Rprof"
                | "summaryRprof"
                | "Rprofmem"
                | "tracemem"
                | "untracemem"
                | "retracemem"
                | "with"
                | "within"
                | "subset"
                | "transform"
                | "curve"
                | "xtabs"
                | "aggregate"
                | "system.time"
                | "eapply"
                | ".rook_vectorize_exec"
                | "...length"
                | "...elt"
                | "...names"
        )
}

/// Checks whether `name` is a valid non-dotted, non-primitive-shadowing local slot identifier.
///
/// # Arguments
/// * `name` - Candidate variable name.
///
/// # Returns
/// `true` when safe to store in an indexed local slot.
pub(super) fn is_valid_local_slot_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('.') && !is_guarded_base_primitive(name)
}

/// Pushes `name` onto `slot_names` if not already present.
///
/// # Arguments
/// * `slot_names` - Ordered unique local slot names.
/// * `name` - Variable name to register.
fn register_slot_name(slot_names: &mut Vec<String>, name: &str) {
    if !slot_names.iter().any(|s| s == name) {
        slot_names.push(name.to_owned());
    }
}

/// Extracts the string text of an `RVal::Symbol`, returning `""` for non-symbols.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Symbol text or `""`.
pub(super) const fn sym_str(val: &RVal) -> &str {
    match val {
        RVal::Symbol(s) => s.as_str(),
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
        | RVal::WeakRef(_) => "",
    }
}

/// Extracts the field name from a 2-argument `base$field` [`LangCall`] when valid.
///
/// # Arguments
/// * `lc` - Dollar [`LangCall`].
///
/// # Returns
/// `Some(field_name)` when `lc.args` is `[base, non_empty_symbol_or_string]`, else `None`.
pub(super) fn dollar_field_name(lc: &LangCall) -> Option<&str> {
    let [_, (_, field_arg)] = lc.args.as_slice() else {
        return None;
    };
    match field_arg {
        RVal::Symbol(s) => (!s.is_empty()).then_some(s.as_str()),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Character(v) => match v.as_slice() {
                [Some(s)] if !s.is_empty() => Some(s.as_str()),
                _ => None,
            },
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Double(_)
            | AtomicStorage::Complex(_) => None,
        },
        RVal::Null
        | RVal::MissingArg
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Extracts `(bracket_op, target_var_name, index_expr)` from a 1-D `var[idx]` or `var[[idx]]` LHS.
///
/// # Arguments
/// * `lhs` - Assignment left-hand side expression.
///
/// # Returns
/// `Some((op_str, var_name, idx_expr))` when `lhs` is an untagged 1-D local subscript call.
pub(super) fn extract_subassign_lhs(lhs: &RVal) -> Option<(&str, &str, &RVal)> {
    let RVal::Call(sub_lc) = lhs else {
        return None;
    };
    let sub_head = sym_str(&sub_lc.head);
    if !matches!(sub_head, "[" | "[[") {
        return None;
    }
    let [(None, RVal::Symbol(var_name)), (None, idx_expr)] = sub_lc.args.as_slice() else {
        return None;
    };
    Some((sub_head, var_name.as_str(), idx_expr))
}

/// Walks `expr` checking [`ClosurePurityTier`] eligibility and collecting local variable names.
///
/// # Arguments
/// * `expr` - Closure body sub-expression.
/// * `loop_depth` - Enclosing loop depth (`> 0` required for `break`/`next`).
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected literal string arguments passed to `exists(...)`.
///
/// # Returns
/// `true` when `expr` is eligible for fast-plan lowering.
fn scan_expr_eligibility(
    expr: &RVal,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    match expr {
        RVal::MissingArg => false,
        RVal::Symbol(s) => {
            !s.is_empty()
                && s != "..."
                && s != ".Generic"
                && s != ".Method"
                && s != ".Class"
                && !s.starts_with("..")
        }
        RVal::Call(lc) => scan_call_eligibility(lc, loop_depth, slot_names, exists_probes),
        RVal::Null
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => true,
    }
}

/// Walks a [`LangCall`] checking fast-plan eligibility and registering assigned local variables.
///
/// # Arguments
/// * `lc` - Call node.
/// * `loop_depth` - Enclosing loop depth.
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected literal string arguments passed to `exists(...)`.
///
/// # Returns
/// `true` when `lc` is eligible for fast-plan lowering.
fn scan_call_eligibility(
    lc: &LangCall,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    let head = sym_str(&lc.head);
    if head.is_empty() || is_disqualifying_head(head) {
        return false;
    }
    match head {
        "<<-" | "<-" | ":=" | "=" => {
            scan_assign_eligibility(head, lc, loop_depth, slot_names, exists_probes)
        }
        "if" => {
            (2..=3).contains(&lc.args.len())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "while" | "repeat" | "for" => {
            scan_loop_eligibility(head, lc, loop_depth, slot_names, exists_probes)
        }
        "break" | "next" => loop_depth > 0 && lc.args.is_empty(),
        "return" => {
            lc.args.len() <= 1
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "(" | "!" => {
            lc.args.len() == 1
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "$" => {
            dollar_field_name(lc).is_some()
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth,
                    slot_names,
                    exists_probes,
                )
        }
        "exists" => scan_exists_eligibility(lc, loop_depth, slot_names, exists_probes),
        "[" | "[[" => {
            lc.args.len() == 2
                && lc.args.first().is_some_and(|(t, _)| t.is_none())
                && lc.args.get(1).is_some_and(|(t, _)| t.is_none())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "+" | "-" => {
            (1..=2).contains(&lc.args.len())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "&&" | "||" | "*" | "/" | "^" | "%%" | "%/%" | "==" | "!=" | "<" | "<=" | ">" | ">="
        | "&" | "|" | ":" => {
            lc.args.len() == 2
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        _ => lc
            .args
            .iter()
            .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes)),
    }
}

/// Checks fast-plan eligibility of `<-`, `=`, `:=`, and `<<-` calls.
///
/// # Arguments
/// * `head` - Assignment operator text.
/// * `lc` - Call node.
/// * `loop_depth` - Enclosing loop depth.
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected `exists(...)` probe literals.
///
/// # Returns
/// `true` when eligible.
fn scan_assign_eligibility(
    head: &str,
    lc: &LangCall,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    if lc.args.len() != 2 {
        return false;
    }
    let lhs = lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v);
    let rhs = lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
    if head == "<<-" {
        let RVal::Symbol(var_name) = lhs else {
            return false;
        };
        return is_valid_local_slot_name(var_name)
            && scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes);
    }
    if let RVal::Symbol(var_name) = lhs {
        if !is_valid_local_slot_name(var_name) {
            return false;
        }
        register_slot_name(slot_names, var_name);
        return scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes);
    }
    let Some((_, var_name, idx_expr)) = extract_subassign_lhs(lhs) else {
        return false;
    };
    if !is_valid_local_slot_name(var_name) {
        return false;
    }
    register_slot_name(slot_names, var_name);
    scan_expr_eligibility(idx_expr, loop_depth, slot_names, exists_probes)
        && scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes)
}

/// Checks fast-plan eligibility of `while`, `repeat`, and `for` loop calls.
///
/// # Arguments
/// * `head` - Loop keyword (`"while"`, `"repeat"`, `"for"`).
/// * `lc` - Loop call node.
/// * `loop_depth` - Enclosing loop depth.
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected `exists(...)` probe literals.
///
/// # Returns
/// `true` when eligible.
fn scan_loop_eligibility(
    head: &str,
    lc: &LangCall,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    let inner_depth = loop_depth.saturating_add(1);
    match head {
        "while" => {
            lc.args.len() == 2
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth,
                    slot_names,
                    exists_probes,
                )
                && scan_expr_eligibility(
                    lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v),
                    inner_depth,
                    slot_names,
                    exists_probes,
                )
        }
        "repeat" => {
            lc.args.len() == 1
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    inner_depth,
                    slot_names,
                    exists_probes,
                )
        }
        _ => {
            if lc.args.len() != 3 {
                return false;
            }
            let Some((_, RVal::Symbol(vname))) = lc.args.first() else {
                return false;
            };
            if !is_valid_local_slot_name(vname) {
                return false;
            }
            register_slot_name(slot_names, vname);
            let seq_e = lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
            let body_e = lc.args.get(2).map_or(&RVal::MissingArg, |(_, v)| v);
            scan_expr_eligibility(seq_e, loop_depth, slot_names, exists_probes)
                && scan_expr_eligibility(body_e, inner_depth, slot_names, exists_probes)
        }
    }
}

/// Checks fast-plan eligibility of `exists("sym", [mode = ...])` calls.
///
/// # Arguments
/// * `lc` - `exists` call node.
/// * `loop_depth` - Enclosing loop depth.
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected `exists(...)` probe literals.
///
/// # Returns
/// `true` when eligible.
fn scan_exists_eligibility(
    lc: &LangCall,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    let Some((tag0, RVal::Atomic(vb))) = lc.args.first() else {
        return false;
    };
    if tag0.as_deref().is_some_and(|t| t != "x") || lc.args.len() > 2 {
        return false;
    }
    if let Some((t1, _)) = lc.args.get(1)
        && t1.as_deref() != Some("mode")
    {
        return false;
    }
    let AtomicStorage::Character(chrs) = &vb.storage else {
        return false;
    };
    let [Some(probed_sym)] = chrs.as_slice() else {
        return false;
    };
    exists_probes.push(probed_sym.clone());
    lc.args
        .iter()
        .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
}

/// Classifies whether `(params, body)` qualifies for [`ClosurePurityTier::EligibleFastPlan`].
///
/// # Arguments
/// * `params` - Formal parameter list.
/// * `body` - Closure body expression.
///
/// # Returns
/// [`ClosurePurityTier::EligibleFastPlan`] or [`ClosurePurityTier::DynamicFallbackOnly`].
#[must_use]
pub fn classify_closure_purity(params: &[FormalSpec], body: &RVal) -> ClosurePurityTier {
    let mut slots = Vec::new();
    if collect_eligible_slots(params, body, &mut slots) {
        ClosurePurityTier::EligibleFastPlan
    } else {
        ClosurePurityTier::DynamicFallbackOnly
    }
}

/// Validates `params` and `body`, populating `slot_names` when eligible.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `slot_names` - Output ordered local slot names.
///
/// # Returns
/// `true` when eligible for `CompiledClosurePlan` compilation.
pub(super) fn collect_eligible_slots(
    params: &[FormalSpec],
    body: &RVal,
    slot_names: &mut Vec<String>,
) -> bool {
    for p in params {
        if p.is_dots
            || p.default_expr.is_some()
            || !is_valid_local_slot_name(&p.name)
            || slot_names.iter().any(|s| s == &p.name)
        {
            return false;
        }
        slot_names.push(p.name.clone());
    }
    let mut exists_probes = Vec::new();
    if !scan_expr_eligibility(body, 0, slot_names, &mut exists_probes) {
        return false;
    }
    slot_names.len() <= MAX_FAST_PLAN_SLOTS
        && exists_probes
            .iter()
            .all(|lit| !slot_names.iter().any(|s| s == lit))
}

/// Collects all guarded `base` operator/primitive names referenced in `expr` into `out`.
///
/// # Arguments
/// * `expr` - Closure body expression subtree.
/// * `out` - Deduplicated output list of guarded `base` symbols.
pub(super) fn collect_guarded_syms(expr: &RVal, out: &mut Vec<String>) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_str(&lc.head);
    if is_guarded_base_primitive(head) && !out.iter().any(|s| s == head) {
        out.push(head.to_owned());
    }
    if matches!(head, "<-" | ":=" | "=")
        && let Some((sub_op, _, _)) = lc.args.first().and_then(|(_, v)| extract_subassign_lhs(v))
    {
        let setter = if sub_op == "[[" { "[[<-" } else { "[<-" };
        if !out.iter().any(|s| s == setter) {
            out.push(setter.to_owned());
        }
    }
    for (_, a) in &lc.args {
        collect_guarded_syms(a, out);
    }
}

/// Collects all non-local free variable names read or `<<-`-mutated inside `expr` into `out`.
///
/// # Arguments
/// * `expr` - Closure body expression subtree.
/// * `slot_names` - Closure formal and local variable slot names.
/// * `out` - Deduplicated output list of captured free symbol names.
pub fn collect_free_upvalue_names(expr: &RVal, slot_names: &[String], out: &mut Vec<String>) {
    match expr {
        RVal::Symbol(s) => {
            if !s.is_empty() && !slot_names.iter().any(|n| n == s) && !out.iter().any(|n| n == s) {
                out.push(s.clone());
            }
        }
        RVal::Call(lc) => {
            let head = sym_str(&lc.head);
            if head == "<<-" {
                if let Some((_, RVal::Symbol(lhs_s))) = lc.args.first()
                    && !out.iter().any(|n| n == lhs_s)
                {
                    out.push(lhs_s.clone());
                }
                if let Some((_, rhs)) = lc.args.get(1) {
                    collect_free_upvalue_names(rhs, slot_names, out);
                }
            } else if head == "$" {
                if let Some((_, base_e)) = lc.args.first() {
                    collect_free_upvalue_names(base_e, slot_names, out);
                }
            } else {
                for (_, a) in &lc.args {
                    collect_free_upvalue_names(a, slot_names, out);
                }
            }
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {}
    }
}

/// Checks whether any symbol in `guarded_syms` is shadowed between `start_env` and `baseenv()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `start_env` - Starting enclosing environment id.
/// * `guarded_syms` - Guarded `base` operator/primitive names used by a plan.
///
/// # Returns
/// `true` when at least one guarded symbol is shadowed by a user callable or promise.
#[must_use]
pub fn is_any_guarded_sym_shadowed(vm: &Vm, start_env: u32, guarded_syms: &[String]) -> bool {
    if guarded_syms.is_empty() {
        return false;
    }
    let mut cur = Some(start_env);
    while let Some(eid) = cur {
        if eid == Vm::BASE_ENV {
            break;
        }
        let Some(env) = usize::try_from(eid).ok().and_then(|i| vm.envs.get(i)) else {
            break;
        };
        if guarded_syms.iter().any(|sym| {
            matches!(
                env.bindings.get(sym),
                Some(VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_)) | VarSlot::Promise { .. })
            )
        }) {
            return true;
        }
        cur = env.parent;
    }
    false
}

/// Resolves owning generational [`EnvGenId`] handles for captured lexical upvalues in `(params, body)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `enclosing_env` - Defining lexical environment id.
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
///
/// # Returns
/// Vector of `(symbol_name, owning_env_gen)` pairs for non-`baseenv` lexical bindings.
#[must_use]
pub fn resolve_lexical_upvalues(
    vm: &Vm,
    enclosing_env: u32,
    params: &[FormalSpec],
    body: &RVal,
) -> Vec<(String, EnvGenId)> {
    if enclosing_env == Vm::GLOBAL_ENV {
        return Vec::new();
    }
    let mut slot_names = Vec::new();
    if !collect_eligible_slots(params, body, &mut slot_names) {
        return Vec::new();
    }
    let mut free_syms = Vec::new();
    collect_free_upvalue_names(body, &slot_names, &mut free_syms);
    let mut resolved = Vec::with_capacity(free_syms.len());
    for sym in free_syms {
        let owner = vm.find_binding_env(enclosing_env, &sym, false);
        let target_slot = if owner == Vm::BASE_ENV
            || Some(owner) == vm.namespaces.base_ns_env_id
            || vm.namespaces.is_attached_search_env(owner)
        {
            enclosing_env
        } else {
            owner
        };
        if let Some(gen_id) = vm.env_gen_id(target_slot) {
            resolved.push((sym, gen_id));
        }
    }
    resolved
}

/// Matches a full set of supplied `(optional_tag, RVal)` actuals against strict `params`.
///
/// # Arguments
/// * `params` - Closure formal parameters (with `is_dots == false` and `default_expr == None`).
/// * `supplied` - Supplied `(optional_tag, RVal)` items.
///
/// # Returns
/// `Some(Vec<RVal>)` ordered by `params` index when every formal is uniquely matched, else `None`.
#[must_use]
pub fn match_strict_args(
    params: &[FormalSpec],
    supplied: Vec<(Option<String>, RVal)>,
) -> Option<Vec<RVal>> {
    if supplied.len() != params.len() {
        return None;
    }
    if supplied
        .iter()
        .all(|(t, _)| t.as_ref().is_none_or(String::is_empty))
    {
        return Some(supplied.into_iter().map(|(_, v)| v).collect());
    }

    let n = params.len();
    let mut matched: Vec<Option<RVal>> = (0..n).map(|_| None).collect();
    let mut unnamed = Vec::new();

    for (stag, val) in supplied {
        if let Some(t) = stag.filter(|s| !s.is_empty()) {
            let pos = find_unique_param_match(params, &matched, &t)?;
            if matched.get(pos).and_then(Option::as_ref).is_some() {
                return None;
            }
            let _ = matched.get_mut(pos).map(|slot| *slot = Some(val));
        } else {
            unnamed.push(val);
        }
    }

    let mut unnamed_iter = unnamed.into_iter();
    for slot in &mut matched {
        if slot.is_none() {
            *slot = unnamed_iter.next();
        }
    }
    matched.into_iter().collect()
}

/// Finds the exact or unique unmatched prefix formal parameter index for `tag`.
///
/// # Arguments
/// * `params` - Formal parameter list.
/// * `matched` - Currently bound formal slots.
/// * `tag` - Supplied argument name.
///
/// # Returns
/// `Some(index)` when uniquely matched, else `None`.
fn find_unique_param_match(
    params: &[FormalSpec],
    matched: &[Option<RVal>],
    tag: &str,
) -> Option<usize> {
    if let Some(exact) = params.iter().position(|p| p.name == tag) {
        return Some(exact);
    }
    let mut prefix_hit: Option<usize> = None;
    for (pi, p) in params.iter().enumerate() {
        if matched.get(pi).and_then(Option::as_ref).is_none() && p.name.starts_with(tag) {
            if prefix_hit.is_some() {
                return None;
            }
            prefix_hit = Some(pi);
        }
    }
    prefix_hit
}

/// Evaluates a call-site argument expression eagerly without promise allocation when pure and safe.
///
/// # Arguments
/// * `expr` - Raw argument expression at the call site.
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `Some(RVal)` when `expr` evaluates purely and warning-free, else `None`.
#[must_use]
pub fn try_eval_pure_call_arg(expr: &RVal, vm: &Vm, caller_env: u32) -> Option<RVal> {
    match expr {
        RVal::Null
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Some(expr.clone()),
        RVal::Symbol(s) => {
            (!s.is_empty() && s != "..." && !s.starts_with("..") && vm.has_eager_var(caller_env, s))
                .then(|| vm.read_eager_var(caller_env, s))
        }
        RVal::MissingArg => None,
        RVal::Call(lc) => try_eval_pure_arith_call(lc, vm, caller_env),
    }
}

/// Evaluates an untagged pure guarded `base` parenthesized, unary, or binary arithmetic call.
///
/// # Arguments
/// * `lc` - Candidate [`LangCall`].
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `Some(RVal)` when `lc` reduces purely with zero warnings, else `None`.
fn try_eval_pure_arith_call(lc: &LangCall, vm: &Vm, caller_env: u32) -> Option<RVal> {
    if vm.base_guard_epoch() != BaseGuardEpoch::INITIAL {
        return None;
    }
    let RVal::Symbol(op) = &lc.head else {
        return None;
    };
    match (op.as_str(), lc.args.as_slice()) {
        ("(", [(None, inner)]) => try_eval_pure_call_arg(inner, vm, caller_env),
        ("+" | "-", [(None, a0)]) => {
            let v0 = try_eval_pure_call_arg(a0, vm, caller_env)?;
            if v0.is_object() {
                return None;
            }
            let mut warns = Vec::new();
            eval_unary_op(op, &v0, &mut warns).ok()
        }
        ("+" | "-" | "*" | "/", [(None, a0), (None, a1)]) => {
            let left_v = try_eval_pure_call_arg(a0, vm, caller_env)?;
            let right_v = try_eval_pure_call_arg(a1, vm, caller_env)?;
            if left_v.is_object() || right_v.is_object() {
                return None;
            }
            let mut warns = Vec::new();
            let res = eval_binary_arith_owned(op, left_v, right_v, &mut warns).ok()?;
            warns.is_empty().then_some(res)
        }
        _ => None,
    }
}

/// Checks whether a raw call-site argument expression can be evaluated eagerly without promise allocation.
///
/// # Arguments
/// * `expr` - Raw argument expression at the call site.
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `true` when `expr` is a self-evaluating literal, eager symbol, or pure arithmetic call.
#[must_use]
pub fn is_eager_safe_raw_arg(expr: &RVal, vm: &Vm, caller_env: u32) -> bool {
    try_eval_pure_call_arg(expr, vm, caller_env).is_some()
}

/// Evaluates a raw argument previously verified via [`is_eager_safe_raw_arg`] without promises.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `expr` - Verified literal, eager symbol, or pure arithmetic expression.
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// Evaluated [`RVal`].
#[must_use]
pub fn eval_verified_eager_arg(vm: &Vm, expr: &RVal, caller_env: u32) -> RVal {
    try_eval_pure_call_arg(expr, vm, caller_env).unwrap_or(RVal::Null)
}
