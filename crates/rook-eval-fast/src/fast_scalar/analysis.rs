// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Intraprocedural definite-initialization dataflow and small-vector SROA slot classification.

use super::{SmallAxpyMatch, set_slice_at, unwrap_parens};
use rook_eval_core::fast_ir::indices::LocalSlotIdx;
use rook_eval_core::fast_ir::opcodes::FastArithKind;
use rook_eval_core::fast_ir::scalar_ir::{
    F64RegIdx, FastMath1Op, I32RegIdx, MAX_SMALL_F64_VEC_LEN, SlotStaticRep, SlotStoragePlan,
    SmallVecSlotIdx, UnboxedSlotSync, literal_finite_i32, literal_scalar_f64,
};
use rook_eval_core::value::{LangCall, RVal};
use std::collections::BTreeSet;

/// Raw candidate classification prior to fixed-point validation and register assignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CandidateRep {
    /// General `RVal` slot.
    Dynamic,
    /// Candidate unboxed `f64` scalar.
    F64Scalar,
    /// Candidate unboxed `i32` scalar (`positive_1_based` when `>= 1`).
    I32Scalar {
        /// Proven `>= 1`.
        positive_1_based: bool,
    },
    /// Candidate fixed-length `double` vector (`1..=8`).
    FixedF64Vec {
        /// Vector length.
        len: u16,
    },
}

/// Infers static unboxed scalar and small-vector slot representations for an eligible closure body.
///
/// # Arguments
/// * `body` - Validated closure body [`RVal`].
/// * `param_count` - Number of formal parameters (`0..=slot_names.len()`).
/// * `slot_names` - Ordered local slot names.
///
/// # Returns
/// Sound [`SlotStoragePlan`] preserving R 4.x observable semantics.
#[must_use]
pub fn classify_closure_slots(
    body: &RVal,
    param_count: usize,
    slot_names: &[String],
) -> SlotStoragePlan {
    let n = slot_names.len();
    let mut def_init = BTreeSet::new();
    let mut disqualified = BTreeSet::new();
    for idx in 0..param_count.min(n) {
        disqualified.insert(idx);
    }
    check_definite_init(body, slot_names, &mut def_init, &mut disqualified);

    let mut cands = vec![CandidateRep::Dynamic; n];
    let mut assign_counts = vec![0_usize; n];
    seed_initial_candidates(
        body,
        slot_names,
        &disqualified,
        &mut cands,
        &mut assign_counts,
    );

    let mut unmutated_formals = BTreeSet::new();
    for p_idx in 0..param_count.min(n) {
        if assign_counts.get(p_idx).copied().unwrap_or(0) == 0 {
            unmutated_formals.insert(LocalSlotIdx::from_raw(u16::try_from(p_idx).unwrap_or(0)));
        }
    }

    loop {
        let prev = cands.clone();
        validate_candidates_in_expr(body, slot_names, &mut cands);
        if cands == prev {
            break;
        }
    }

    finalize_slot_storage_plan(cands, unmutated_formals)
}

/// Assigns concrete unboxed register and small-vector indices from validated `cands`.
///
/// # Arguments
/// * `cands` - Fixed-point validated candidate representations.
/// * `unmutated_formals` - Formal parameter slots never mutated inside `body`.
///
/// # Returns
/// Finalized [`SlotStoragePlan`].
fn finalize_slot_storage_plan(
    cands: Vec<CandidateRep>,
    unmutated_formals: BTreeSet<LocalSlotIdx>,
) -> SlotStoragePlan {
    let mut reps = Vec::with_capacity(cands.len());
    let mut f64_slot_count: u16 = 0;
    let mut int_slot_count: u16 = 0;
    let mut sv_count: u16 = 0;
    let mut sync_entries = Vec::new();
    for (idx, cand) in cands.into_iter().enumerate() {
        let slot = LocalSlotIdx::from_raw(u16::try_from(idx).unwrap_or(0));
        match cand {
            CandidateRep::Dynamic => reps.push(SlotStaticRep::Dynamic),
            CandidateRep::F64Scalar => {
                let reg = F64RegIdx::from_raw(f64_slot_count);
                f64_slot_count = f64_slot_count.saturating_add(1);
                reps.push(SlotStaticRep::UnboxedF64(reg));
                sync_entries.push((slot, UnboxedSlotSync::F64(reg)));
            }
            CandidateRep::I32Scalar { positive_1_based } => {
                let reg = I32RegIdx::from_raw(int_slot_count);
                int_slot_count = int_slot_count.saturating_add(1);
                reps.push(SlotStaticRep::UnboxedI32 {
                    reg,
                    positive_1_based,
                });
                sync_entries.push((slot, UnboxedSlotSync::I32(reg)));
            }
            CandidateRep::FixedF64Vec { len } => {
                let sv = SmallVecSlotIdx::from_raw(sv_count);
                sv_count = sv_count.saturating_add(1);
                reps.push(SlotStaticRep::FixedF64Vec { len, sv });
                sync_entries.push((slot, UnboxedSlotSync::SmallVec(sv)));
            }
        }
    }
    SlotStoragePlan {
        reps,
        reserved_f64_regs: f64_slot_count,
        reserved_i32_regs: int_slot_count,
        small_vec_count: sv_count,
        unmutated_formals,
        sync_entries,
    }
}

/// Resolves `name` to its 0-based index in `slot_names`.
///
/// # Arguments
/// * `slot_names` - Ordered local slot names.
/// * `name` - Variable identifier.
///
/// # Returns
/// `Some(index)` when present.
fn find_slot_index(slot_names: &[String], name: &str) -> Option<usize> {
    slot_names.iter().position(|s| s == name)
}

/// Extracts a symbol slice from `val` when `val` is [`RVal::Symbol`], else `""`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Symbol slice or `""`.
pub(super) const fn sym_text(val: &RVal) -> &str {
    if let RVal::Symbol(s) = val {
        s.as_str()
    } else {
        ""
    }
}

/// Walks `expr` disqualifying any local variable read before definite local initialization.
///
/// # Arguments
/// * `expr` - Current AST expression.
/// * `slot_names` - Ordered local slot names.
/// * `init` - Set of slot indices definitely initialized at this program point.
/// * `disq` - Accumulated set of disqualified slot indices.
fn check_definite_init(
    expr: &RVal,
    slot_names: &[String],
    init: &mut BTreeSet<usize>,
    disq: &mut BTreeSet<usize>,
) {
    match expr {
        RVal::Symbol(s) => {
            if let Some(idx) = find_slot_index(slot_names, s)
                && !init.contains(&idx)
            {
                disq.insert(idx);
            }
        }
        RVal::Call(lc) => check_definite_init_call(lc, slot_names, init, disq),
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

/// Helper checking definite initialization across a [`LangCall`].
///
/// # Arguments
/// * `lc` - Call node.
/// * `slot_names` - Ordered local slot names.
/// * `init` - Definitely initialized slot indices.
/// * `disq` - Disqualified slot indices.
fn check_definite_init_call(
    lc: &LangCall,
    slot_names: &[String],
    init: &mut BTreeSet<usize>,
    disq: &mut BTreeSet<usize>,
) {
    let head = sym_text(&lc.head);
    match head {
        "<-" | ":=" | "=" => {
            let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            if let RVal::Symbol(vname) = lhs {
                check_definite_init(rhs, slot_names, init, disq);
                let _ = find_slot_index(slot_names, vname).map(|idx| init.insert(idx));
            } else {
                check_definite_init(lhs, slot_names, init, disq);
                check_definite_init(rhs, slot_names, init, disq);
            }
        }
        "if" => {
            let cond_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let then_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            check_definite_init(cond_expr, slot_names, init, disq);
            let mut then_init = init.clone();
            check_definite_init(then_expr, slot_names, &mut then_init, disq);
            if let Some((_, else_expr)) = lc.args.get(2) {
                let mut else_init = init.clone();
                check_definite_init(else_expr, slot_names, &mut else_init, disq);
                *init = then_init.intersection(&else_init).copied().collect();
            }
        }
        "for" => {
            let var_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
            let seq_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
            let body_expr = lc.args.get(2).map_or(&RVal::Null, |(_, v)| v);
            check_definite_init(seq_expr, slot_names, init, disq);
            let mut body_init = init.clone();
            let _ =
                find_slot_index(slot_names, sym_text(var_expr)).map(|idx| body_init.insert(idx));
            check_definite_init(body_expr, slot_names, &mut body_init, disq);
        }
        "while" | "repeat" => {
            let mut loop_init = init.clone();
            for (_, a) in &lc.args {
                check_definite_init(a, slot_names, &mut loop_init, disq);
            }
        }
        _ => {
            for (_, a) in &lc.args {
                check_definite_init(a, slot_names, init, disq);
            }
        }
    }
}

/// Seeds initial optimistic `CandidateRep` classifications from assignments and `for` headers.
///
/// # Arguments
/// * `expr` - Closure body expression.
/// * `slot_names` - Ordered local slot names.
/// * `disq` - Pre-disqualified slot indices.
/// * `cands` - Mutable candidate representation array.
/// * `assign_counts` - Accumulated explicit `<-` / `[<-` mutation count per slot.
fn seed_initial_candidates(
    expr: &RVal,
    slot_names: &[String],
    disq: &BTreeSet<usize>,
    cands: &mut [CandidateRep],
    assign_counts: &mut [usize],
) {
    let mut for_vars = BTreeSet::new();
    collect_seed_facts(expr, slot_names, disq, cands, assign_counts, &mut for_vars);
    for idx in for_vars {
        if assign_counts.get(idx).copied().unwrap_or(0) > 0 {
            set_slice_at(cands, idx, CandidateRep::Dynamic);
        }
    }
}

/// Recursively collects initial candidate shapes (`c(...)` lengths, `for (k in a:b)`, scalar `<-`).
///
/// # Arguments
/// * `expr` - Current AST node.
/// * `slot_names` - Ordered local slot names.
/// * `disq` - Disqualified slot indices.
/// * `cands` - Candidate slot representations.
/// * `assign_counts` - Count of explicit `<-` / `[<-` mutations per slot.
/// * `for_vars` - Slot indices bound as `for` induction variables.
fn collect_seed_facts(
    expr: &RVal,
    slot_names: &[String],
    disq: &BTreeSet<usize>,
    cands: &mut [CandidateRep],
    assign_counts: &mut [usize],
    for_vars: &mut BTreeSet<usize>,
) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "<-" | ":=" | "=") {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let RVal::Symbol(vname) = lhs
            && let Some(idx) = find_slot_index(slot_names, vname)
        {
            let _ = assign_counts
                .get_mut(idx)
                .map(|cnt| *cnt = cnt.saturating_add(1));
            if !disq.contains(&idx) {
                seed_var_assignment(idx, rhs, cands);
            }
        } else if let RVal::Call(sub_lc) = lhs
            && let Some((_, RVal::Symbol(vname))) = sub_lc.args.first()
            && let Some(idx) = find_slot_index(slot_names, vname)
        {
            let _ = assign_counts
                .get_mut(idx)
                .map(|cnt| *cnt = cnt.saturating_add(1));
        }
    } else if head == "for" {
        let var_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let seq_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let Some(idx) = find_slot_index(slot_names, sym_text(var_expr)) {
            for_vars.insert(idx);
            if !disq.contains(&idx)
                && let RVal::Call(seq_lc) = seq_expr
                && sym_text(&seq_lc.head) == ":"
            {
                set_slice_at(
                    cands,
                    idx,
                    CandidateRep::I32Scalar {
                        positive_1_based: true,
                    },
                );
            }
        }
    }
    for (_, a) in &lc.args {
        collect_seed_facts(a, slot_names, disq, cands, assign_counts, for_vars);
    }
}

/// Updates initial candidate slot `idx` from an explicit `var <- rhs` assignment.
///
/// # Arguments
/// * `idx` - Target local slot index.
/// * `rhs` - Assigned RHS expression.
/// * `cands` - Candidate slot representations.
fn seed_var_assignment(idx: usize, rhs: &RVal, cands: &mut [CandidateRep]) {
    if let RVal::Call(c_lc) = rhs
        && sym_text(&c_lc.head) == "c"
        && !c_lc.args.is_empty()
        && c_lc.args.len() <= MAX_SMALL_F64_VEC_LEN
        && c_lc.args.iter().all(|(t, _)| t.is_none())
    {
        let k = u16::try_from(c_lc.args.len()).unwrap_or(1);
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        let next = match cur {
            CandidateRep::Dynamic => CandidateRep::FixedF64Vec { len: k },
            CandidateRep::FixedF64Vec { len } if len == k => CandidateRep::FixedF64Vec { len },
            CandidateRep::FixedF64Vec { .. }
            | CandidateRep::F64Scalar
            | CandidateRep::I32Scalar { .. } => CandidateRep::Dynamic,
        };
        set_slice_at(cands, idx, next);
        return;
    }
    if matches!(cands.get(idx), Some(CandidateRep::Dynamic)) {
        let next =
            literal_finite_i32(rhs).map_or(CandidateRep::F64Scalar, |v| CandidateRep::I32Scalar {
                positive_1_based: v >= 1,
            });
        set_slice_at(cands, idx, next);
    }
}

/// Validates assignments, subassignments, and `for` bounds across `expr`, demoting invalid slots.
///
/// # Arguments
/// * `expr` - AST expression to validate.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Mutable candidate representations.
fn validate_candidates_in_expr(expr: &RVal, slot_names: &[String], cands: &mut [CandidateRep]) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "<-" | ":=" | "=") {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        validate_assignment_node(lhs, rhs, slot_names, cands);
    } else if head == "for" {
        let var_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let seq_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let Some(idx) = find_slot_index(slot_names, sym_text(var_expr))
            && matches!(cands.get(idx), Some(CandidateRep::I32Scalar { .. }))
        {
            let next = if let RVal::Call(seq_lc) = seq_expr
                && sym_text(&seq_lc.head) == ":"
                && let [(None, a0), (None, a1)] = seq_lc.args.as_slice()
                && let (Some(p0), Some(p1)) = (
                    infer_i32_expr_pos(a0, slot_names, cands),
                    infer_i32_expr_pos(a1, slot_names, cands),
                ) {
                CandidateRep::I32Scalar {
                    positive_1_based: p0 && p1,
                }
            } else {
                CandidateRep::Dynamic
            };
            set_slice_at(cands, idx, next);
        }
    }
    for (_, a) in &lc.args {
        validate_candidates_in_expr(a, slot_names, cands);
    }
}

/// Validates a single `lhs <- rhs` variable assignment or `var[idx] <- rhs` subassignment.
///
/// # Arguments
/// * `lhs` - Assignment target expression.
/// * `rhs` - Assignment value expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Mutable candidate representations.
fn validate_assignment_node(
    lhs: &RVal,
    rhs: &RVal,
    slot_names: &[String],
    cands: &mut [CandidateRep],
) {
    if let RVal::Symbol(vname) = lhs {
        let Some(idx) = find_slot_index(slot_names, vname) else {
            return;
        };
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        let next = match cur {
            CandidateRep::Dynamic => CandidateRep::Dynamic,
            CandidateRep::F64Scalar => {
                if is_valid_f64_scalar_expr(rhs, slot_names, cands) {
                    CandidateRep::F64Scalar
                } else {
                    CandidateRep::Dynamic
                }
            }
            CandidateRep::I32Scalar { positive_1_based } => {
                infer_i32_expr_pos(rhs, slot_names, cands).map_or(CandidateRep::Dynamic, |pos| {
                    CandidateRep::I32Scalar {
                        positive_1_based: positive_1_based && pos,
                    }
                })
            }
            CandidateRep::FixedF64Vec { len } => {
                if is_valid_fixed_vec_rhs(rhs, len, slot_names, cands) {
                    CandidateRep::FixedF64Vec { len }
                } else {
                    CandidateRep::Dynamic
                }
            }
        };
        set_slice_at(cands, idx, next);
        return;
    }

    if let RVal::Call(sub_lc) = lhs
        && let Some((_, RVal::Symbol(vname))) = sub_lc.args.first()
        && let Some(idx) = find_slot_index(slot_names, vname)
    {
        let cur = cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic);
        if let CandidateRep::FixedF64Vec { len } = cur {
            let sub_ok = if sym_text(&sub_lc.head) == "["
                && let [(None, _), (None, ie)] = sub_lc.args.as_slice()
            {
                infer_i32_expr_bounded(ie, len, slot_names, cands)
                    && is_valid_f64_scalar_expr(rhs, slot_names, cands)
            } else {
                false
            };
            if !sub_ok {
                set_slice_at(cands, idx, CandidateRep::Dynamic);
            }
        } else {
            set_slice_at(cands, idx, CandidateRep::Dynamic);
        }
    }
}

/// Checks whether `expr` is a pure unboxed `i32` scalar expression and returns `Some(is_positive)`.
///
/// # Arguments
/// * `expr` - Candidate integer expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `Some(true)` if proven `>= 1`, `Some(false)` if general `i32`, or `None` if not an `i32` scalar.
fn infer_i32_expr_pos(expr: &RVal, slot_names: &[String], cands: &[CandidateRep]) -> Option<bool> {
    let expr = unwrap_parens(expr);
    if let Some(lit) = literal_finite_i32(expr) {
        return Some(lit >= 1);
    }
    if let RVal::Symbol(s) = expr {
        let idx = find_slot_index(slot_names, s)?;
        return match cands.get(idx).copied().unwrap_or(CandidateRep::Dynamic) {
            CandidateRep::I32Scalar { positive_1_based } => Some(positive_1_based),
            CandidateRep::Dynamic | CandidateRep::F64Scalar | CandidateRep::FixedF64Vec { .. } => {
                None
            }
        };
    }
    let RVal::Call(lc) = expr else {
        return None;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "+" | "-")
        && let [(None, a0), (None, a1)] = lc.args.as_slice()
    {
        if let Some(imm) = literal_finite_i32(a1) {
            let base_pos = infer_i32_expr_pos(a0, slot_names, cands)?;
            let eff_imm = if head == "+" {
                imm
            } else {
                imm.saturating_neg()
            };
            return Some(base_pos && eff_imm >= 0);
        }
        if head == "+"
            && let Some(imm) = literal_finite_i32(a0)
        {
            let base_pos = infer_i32_expr_pos(a1, slot_names, cands)?;
            return Some(base_pos && imm >= 0);
        }
    }
    None
}

/// Checks whether `expr` is an `i32` scalar proven in `1..=max_len` so `[<-` cannot resize the slot.
///
/// # Arguments
/// * `expr` - Subscript expression.
/// * `max_len` - Fixed vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `expr` has `positive_1_based` guarantee and literal bound `<= max_len`.
fn infer_i32_expr_bounded(
    expr: &RVal,
    max_len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> bool {
    if let Some(lit) = literal_finite_i32(expr) {
        return lit >= 1 && lit <= i32::from(max_len);
    }
    infer_i32_expr_pos(expr, slot_names, cands) == Some(true)
}

/// Checks whether `expr` is statically guaranteed to produce an unattributed scalar `double`.
///
/// # Arguments
/// * `expr` - Candidate scalar `double` expression.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `expr` can be lowered directly to an [`F64RegIdx`].
fn is_valid_f64_scalar_expr(expr: &RVal, slot_names: &[String], cands: &[CandidateRep]) -> bool {
    let expr = unwrap_parens(expr);
    if literal_scalar_f64(expr).is_some() {
        return true;
    }
    if let RVal::Symbol(s) = expr {
        return find_slot_index(slot_names, s)
            .and_then(|i| cands.get(i))
            .is_some_and(|c| matches!(c, CandidateRep::F64Scalar));
    }
    let RVal::Call(lc) = expr else {
        return false;
    };
    let head = sym_text(&lc.head);
    if matches!(head, "+" | "-")
        && let [(None, inner)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(inner, slot_names, cands);
    }
    if FastArithKind::from_op_str(head).is_some()
        && let [(None, a0), (None, a1)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(a0, slot_names, cands)
            && is_valid_f64_scalar_expr(a1, slot_names, cands);
    }
    if FastMath1Op::from_name(head).is_some()
        && let [(None, a0)] = lc.args.as_slice()
    {
        return is_valid_f64_scalar_expr(a0, slot_names, cands);
    }
    if head == "["
        && let [(None, RVal::Symbol(vname)), (None, idx_e)] = lc.args.as_slice()
        && let Some(v_idx) = find_slot_index(slot_names, vname)
        && matches!(cands.get(v_idx), Some(CandidateRep::FixedF64Vec { .. }))
    {
        return infer_i32_expr_pos(idx_e, slot_names, cands) == Some(true);
    }
    false
}

/// Checks whether `rhs` preserves a `FixedF64Vec { len }` invariant (`c(e1..ek)` or `x +/- alpha * y`).
///
/// # Arguments
/// * `rhs` - Assigned RHS expression.
/// * `len` - Expected vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Current candidate representations.
///
/// # Returns
/// `true` when `rhs` matches `c(e1..ek)` or small-vector `AXPY` (`x +/- alpha * y`).
fn is_valid_fixed_vec_rhs(
    rhs: &RVal,
    len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> bool {
    let RVal::Call(lc) = rhs else {
        return false;
    };
    let head = sym_text(&lc.head);
    if head == "c"
        && lc.args.len() == usize::from(len)
        && lc
            .args
            .iter()
            .all(|(t, a)| t.is_none() && is_valid_f64_scalar_expr(a, slot_names, cands))
    {
        return true;
    }
    match_small_axpy_pattern(rhs, len, slot_names, cands).is_some()
}

/// Recognizes `x + alpha * y`, `x - alpha * y`, or `alpha * y + x` on fixed-length `double` slots.
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `slot_names` - Ordered local slot names.
/// * `is_fixed_vec` - Predicate testing whether a slot index has `FixedF64Vec { len }`.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when matched.
fn match_small_axpy_with<'a>(
    rhs: &'a RVal,
    slot_names: &[String],
    is_fixed_vec: &dyn Fn(usize) -> bool,
) -> Option<SmallAxpyMatch<'a>> {
    let RVal::Call(lc) = rhs else {
        return None;
    };
    let head = sym_text(&lc.head);
    if !matches!(head, "+" | "-") {
        return None;
    }
    let [(None, a0), (None, a1)] = lc.args.as_slice() else {
        return None;
    };
    let negate_term = head == "-";

    if let RVal::Symbol(x_nm) = a0
        && let Some(x_idx) = find_slot_index(slot_names, x_nm)
        && is_fixed_vec(x_idx)
        && let Some((alpha_expr, y_idx)) = extract_scalar_times_vec(a1, slot_names, is_fixed_vec)
    {
        return Some(SmallAxpyMatch {
            x_slot: LocalSlotIdx::from_raw(u16::try_from(x_idx).unwrap_or(0)),
            alpha_expr,
            y_slot: LocalSlotIdx::from_raw(u16::try_from(y_idx).unwrap_or(0)),
            negate_term,
        });
    }
    if !negate_term
        && let RVal::Symbol(x_nm) = a1
        && let Some(x_idx) = find_slot_index(slot_names, x_nm)
        && is_fixed_vec(x_idx)
        && let Some((alpha_expr, y_idx)) = extract_scalar_times_vec(a0, slot_names, is_fixed_vec)
    {
        return Some(SmallAxpyMatch {
            x_slot: LocalSlotIdx::from_raw(u16::try_from(x_idx).unwrap_or(0)),
            alpha_expr,
            y_slot: LocalSlotIdx::from_raw(u16::try_from(y_idx).unwrap_or(0)),
            negate_term: false,
        });
    }
    None
}

/// Matches `alpha * y` or `y * alpha` where `y` satisfies `is_fixed_vec` and `alpha` does not.
///
/// # Arguments
/// * `mul_expr` - Candidate `*` call expression.
/// * `slot_names` - Ordered local slot names.
/// * `is_fixed_vec` - Predicate testing whether a slot index is a `FixedF64Vec` of matching length.
///
/// # Returns
/// `Some((alpha_expr, y_slot_idx))` when matched.
fn extract_scalar_times_vec<'a>(
    mul_expr: &'a RVal,
    slot_names: &[String],
    is_fixed_vec: &dyn Fn(usize) -> bool,
) -> Option<(&'a RVal, usize)> {
    let RVal::Call(mul_lc) = mul_expr else {
        return None;
    };
    if sym_text(&mul_lc.head) != "*" {
        return None;
    }
    let [(None, m0), (None, m1)] = mul_lc.args.as_slice() else {
        return None;
    };
    if let RVal::Symbol(y_nm) = m1
        && let Some(y_idx) = find_slot_index(slot_names, y_nm)
        && is_fixed_vec(y_idx)
        && !matches!(m0, RVal::Symbol(s) if find_slot_index(slot_names, s).is_some_and(is_fixed_vec))
    {
        return Some((m0, y_idx));
    }
    if let RVal::Symbol(y_nm) = m0
        && let Some(y_idx) = find_slot_index(slot_names, y_nm)
        && is_fixed_vec(y_idx)
        && !matches!(m1, RVal::Symbol(s) if find_slot_index(slot_names, s).is_some_and(is_fixed_vec))
    {
        return Some((m1, y_idx));
    }
    None
}

/// Internal candidate-phase wrapper around [`match_small_axpy_with`].
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `len` - Expected vector length.
/// * `slot_names` - Ordered local slot names.
/// * `cands` - Candidate representations.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when matched.
fn match_small_axpy_pattern<'a>(
    rhs: &'a RVal,
    len: u16,
    slot_names: &[String],
    cands: &[CandidateRep],
) -> Option<SmallAxpyMatch<'a>> {
    match_small_axpy_with(
        rhs,
        slot_names,
        &|idx| matches!(cands.get(idx), Some(CandidateRep::FixedF64Vec { len: l }) if *l == len),
    )
}

/// Public lowering-phase matcher for `x +/- alpha * y` on proven `SlotStaticRep::FixedF64Vec` slots.
///
/// # Arguments
/// * `rhs` - Candidate RHS expression.
/// * `len` - Expected vector length (`1..=8`).
/// * `slot_names` - Ordered local slot names.
/// * `reps` - Finalized [`SlotStaticRep`] slice.
///
/// # Returns
/// `Some(SmallAxpyMatch)` when `rhs` is an eligible small-vector `AXPY` expression.
#[must_use]
pub fn match_small_axpy_reps<'a>(
    rhs: &'a RVal,
    len: u16,
    slot_names: &[String],
    reps: &[SlotStaticRep],
) -> Option<SmallAxpyMatch<'a>> {
    match_small_axpy_with(
        rhs,
        slot_names,
        &|idx| matches!(reps.get(idx), Some(SlotStaticRep::FixedF64Vec { len: l, .. }) if *l == len),
    )
}
