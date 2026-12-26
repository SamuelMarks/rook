// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Compile-time scalar constant folding, constant `hlrir.scf.if` simplification, and static
//! shape / `GuaranteedNoNa` propagation (`rook-hlrir::passes::const_shape_fold`).

use super::{first_result_val, map_val, substitute_operands};
use crate::ir::{HlArithOp, HlInst, HlMathOp, HlModule, HlOp, HlScalar, HlType, HlUnaryOp, ValId};
use crate::verify::verify_hlrir;
use rook_core::{DimExtent, InstId, RDouble, RInteger, RLogical, RegionId, Unverified, Verified};
use rook_error::RookResult;
use rook_sema::{NaState, ObjectState, RDataType, ShapeDims, ShapeState};
use std::collections::BTreeMap;

/// Folds scalar constants (preserving `NA_real_` `1954` and checked `i32` overflow), folds constant
/// `hlrir.scf.if` branches, and propagates static shapes and `GuaranteedNoNa` facts.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Folded and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass verification errors.
pub fn fold_constants_and_propagate_facts(
    verified: Verified<HlModule>,
) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    fold_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs constant folding, shape inference, and `GuaranteedNoNa` propagation in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub(super) fn fold_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut consts = BTreeMap::new();
        let mut types = BTreeMap::new();
        let mut subst = BTreeMap::new();
        fold_region(module, root_reg, &mut consts, &mut types, &mut subst);
    }
}

/// Recursively folds constants and refines result types across `reg_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `consts` - Known scalar constant table `ValId -> HlScalar`.
/// * `types` - Known SSA [`HlType`] table `ValId -> HlType`.
/// * `subst` - Function-wide SSA substitution map from folded `scf.if` results.
fn fold_region(
    module: &mut HlModule,
    reg_id: RegionId,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        for p in module.block_params(bb_id) {
            types.insert(p.val, p.ty.clone());
        }
        let orig = module.collect_block_insts(bb_id);
        let mut updated_insts = Vec::with_capacity(orig.len());

        for mut inst in orig {
            substitute_operands(&mut inst.op, subst);
            if let HlOp::ScfIf {
                cond,
                then_region,
                else_region,
            } = inst.op
                && let Some(HlScalar::Logical(RLogical::True | RLogical::False)) =
                    consts.get(&cond).copied()
            {
                let chosen = if consts.get(&cond) == Some(&HlScalar::Logical(RLogical::True)) {
                    then_region
                } else {
                    else_region
                };
                if let Some(inlined) =
                    try_inline_const_scf_if(module, chosen, &inst.results, subst, consts, types)
                {
                    updated_insts.extend(inlined);
                    continue;
                }
            }

            if let Some(folded_scalar) = try_fold_scalar_op(&inst.op, consts) {
                let (dt, na) = folded_scalar.lattice_type_and_na();
                inst.op = HlOp::ConstScalar(folded_scalar);
                let _ = inst
                    .results
                    .first_mut()
                    .map(|(_, rty)| *rty = HlType::scalar_tensor(dt, na));
            } else {
                refine_inst_types_and_children(module, &mut inst, consts, types, subst);
            }

            if let HlOp::ConstScalar(s) = inst.op {
                consts.insert(first_result_val(&inst), s);
            }
            for (rv, rty) in &inst.results {
                types.insert(*rv, rty.clone());
            }
            let iid = inst.id;
            module.update_inst(iid, |slot| *slot = inst);
            updated_insts.push(iid);
        }
        module.set_block_insts(bb_id, updated_insts);
    }
}

/// Inlines the selected arm of a constant-condition `hlrir.scf.if` when single-block.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `chosen_reg` - Taken branch [`RegionId`].
/// * `if_results` - `(ValId, HlType)` results of the `ScfIf`.
/// * `subst` - Function-wide value substitution map.
/// * `consts` - Scalar constant map.
/// * `types` - SSA type map.
///
/// # Returns
/// `Some(inlined_inst_ids)` when single-block, else `None`.
fn try_inline_const_scf_if(
    module: &mut HlModule,
    chosen_reg: RegionId,
    if_results: &[(ValId, HlType)],
    subst: &mut BTreeMap<ValId, ValId>,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
) -> Option<Vec<InstId>> {
    fold_region(module, chosen_reg, consts, types, subst);
    let [only_bb] = module.region_blocks(chosen_reg) else {
        return None;
    };
    let mut inlined = Vec::new();
    for binst in module.collect_block_insts(*only_bb) {
        if let HlOp::Yield { values } = &binst.op {
            for ((out_v, _), &yv) in if_results.iter().zip(values.iter()) {
                let mut resolved = yv;
                map_val(&mut resolved, subst);
                subst.insert(*out_v, resolved);
            }
        } else {
            inlined.push(binst.id);
        }
    }
    Some(inlined)
}

/// Evaluates compile-time scalar folding for `Unary`, `Arith`, and `Math` operations.
///
/// # Arguments
/// * `op` - Candidate [`HlOp`].
/// * `consts` - Known scalar constants.
///
/// # Returns
/// `Some(HlScalar)` when foldable at compile time, otherwise `None`.
fn try_fold_scalar_op(op: &HlOp, consts: &BTreeMap<ValId, HlScalar>) -> Option<HlScalar> {
    if let HlOp::Unary { op: uop, input } = op {
        fold_unary_scalar(*uop, *consts.get(input)?)
    } else if let HlOp::Arith { op: aop, lhs, rhs } = op {
        fold_binary_scalar(*aop, *consts.get(lhs)?, *consts.get(rhs)?)
    } else if let HlOp::Math { op: mop, input } = op {
        fold_math_scalar(*mop, *consts.get(input)?)
    } else {
        None
    }
}

/// Folds unary scalar constants (`+`, `-`, `!`).
///
/// # Arguments
/// * `op` - [`HlUnaryOp`].
/// * `val` - Input [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar)` when foldable.
fn fold_unary_scalar(op: HlUnaryOp, val: HlScalar) -> Option<HlScalar> {
    match (op, val) {
        (HlUnaryOp::Plus, HlScalar::Int(i)) => Some(HlScalar::Int(i)),
        (HlUnaryOp::Plus, HlScalar::Double(d)) => Some(HlScalar::Double(d)),
        (HlUnaryOp::Plus, HlScalar::Logical(l)) => Some(HlScalar::Int(l.to_r_integer())),
        (HlUnaryOp::Neg, HlScalar::Int(i)) => Some(HlScalar::Int(i.r_neg())),
        (HlUnaryOp::Neg, HlScalar::Double(d)) => Some(HlScalar::Double(d.r_neg())),
        (HlUnaryOp::Not, HlScalar::Logical(l)) => Some(HlScalar::Logical(l.kleene_not())),
        (HlUnaryOp::Not, HlScalar::Int(i)) => {
            Some(HlScalar::Logical(i.to_r_logical().kleene_not()))
        }
        _ => None,
    }
}

/// Folds binary scalar constants (`+`, `-`, `*`, `/`, `%/%`, `%%`, comparisons, Kleene `&`/`|`).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `lhs` - Left [`HlScalar`].
/// * `rhs` - Right [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar)` when foldable.
fn fold_binary_scalar(op: HlArithOp, lhs: HlScalar, rhs: HlScalar) -> Option<HlScalar> {
    match (lhs, rhs) {
        (HlScalar::Int(a), HlScalar::Int(b)) => fold_int_pair(op, a, b),
        (HlScalar::Double(a), HlScalar::Double(b)) => fold_double_pair(op, a, b),
        (HlScalar::Int(a), HlScalar::Double(b)) => fold_double_pair(op, a.to_r_double(), b),
        (HlScalar::Double(a), HlScalar::Int(b)) => fold_double_pair(op, a, b.to_r_double()),
        (HlScalar::Logical(a), HlScalar::Logical(b)) => {
            if op == HlArithOp::And {
                Some(HlScalar::Logical(a.kleene_and(b)))
            } else if op == HlArithOp::Or {
                Some(HlScalar::Logical(a.kleene_or(b)))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Folds binary operations over two [`RInteger`] scalars (with checked `NA_integer_` overflow).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `a` - Left [`RInteger`].
/// * `b` - Right [`RInteger`].
///
/// # Returns
/// `Some(HlScalar)` when supported.
fn fold_int_pair(op: HlArithOp, a: RInteger, b: RInteger) -> Option<HlScalar> {
    match op {
        HlArithOp::Add => Some(HlScalar::Int(a.checked_r_add(b).0)),
        HlArithOp::Sub => Some(HlScalar::Int(a.checked_r_sub(b).0)),
        HlArithOp::Mul => Some(HlScalar::Int(a.checked_r_mul(b).0)),
        HlArithOp::Div => Some(HlScalar::Double(a.to_r_double().r_div(b.to_r_double()))),
        HlArithOp::IntDiv => Some(HlScalar::Int(a.r_div_floor(b))),
        HlArithOp::Modulo => Some(HlScalar::Int(a.r_mod_floor(b))),
        HlArithOp::Eq => Some(fold_int_cmp(a, b, |x, y| x == y)),
        HlArithOp::Ne => Some(fold_int_cmp(a, b, |x, y| x != y)),
        HlArithOp::Lt => Some(fold_int_cmp(a, b, |x, y| x < y)),
        HlArithOp::Le => Some(fold_int_cmp(a, b, |x, y| x <= y)),
        HlArithOp::Gt => Some(fold_int_cmp(a, b, |x, y| x > y)),
        HlArithOp::Ge => Some(fold_int_cmp(a, b, |x, y| x >= y)),
        HlArithOp::Pow | HlArithOp::And | HlArithOp::Or => None,
    }
}

/// Evaluates an `RInteger` relational predicate, yielding `RLogical::Na` if either operand is `NA_integer_`.
///
/// # Arguments
/// * `a` - Left [`RInteger`].
/// * `b` - Right [`RInteger`].
/// * `pred` - Finite `i32` comparison function pointer.
///
/// # Returns
/// [`HlScalar::Logical`].
fn fold_int_cmp(a: RInteger, b: RInteger, pred: fn(i32, i32) -> bool) -> HlScalar {
    let (Some(fa), Some(fb)) = (a.to_finite_i32(), b.to_finite_i32()) else {
        return HlScalar::Logical(RLogical::Na);
    };
    HlScalar::Logical(RLogical::from_bool(pred(fa, fb)))
}

/// Folds binary operations over two [`RDouble`] scalars (preserving `NA_real_` `1954` > `NaN`).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `a` - Left [`RDouble`].
/// * `b` - Right [`RDouble`].
///
/// # Returns
/// `Some(HlScalar)` when supported.
fn fold_double_pair(op: HlArithOp, a: RDouble, b: RDouble) -> Option<HlScalar> {
    match op {
        HlArithOp::Add => Some(HlScalar::Double(a.r_add(b))),
        HlArithOp::Sub => Some(HlScalar::Double(a.r_sub(b))),
        HlArithOp::Mul => Some(HlScalar::Double(a.r_mul(b))),
        HlArithOp::Div => Some(HlScalar::Double(a.r_div(b))),
        HlArithOp::Pow
        | HlArithOp::IntDiv
        | HlArithOp::Modulo
        | HlArithOp::Eq
        | HlArithOp::Ne
        | HlArithOp::Lt
        | HlArithOp::Le
        | HlArithOp::Gt
        | HlArithOp::Ge
        | HlArithOp::And
        | HlArithOp::Or => None,
    }
}

/// Folds unary math intrinsics (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `trunc`) on constant scalars.
///
/// # Arguments
/// * `op` - [`HlMathOp`].
/// * `val` - Input [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar::Double)` when foldable.
fn fold_math_scalar(op: HlMathOp, val: HlScalar) -> Option<HlScalar> {
    let d = match val {
        HlScalar::Double(d) => d,
        HlScalar::Int(i) => i.to_r_double(),
        HlScalar::Null
        | HlScalar::Logical(_)
        | HlScalar::Complex(_)
        | HlScalar::Str(_)
        | HlScalar::Raw(_) => return None,
    };
    if d.is_na_real() {
        return Some(HlScalar::Double(RDouble::NA));
    }
    if d.is_nan_not_na() {
        return Some(HlScalar::Double(RDouble::NAN));
    }
    let f = d.to_f64();
    let res = match op {
        HlMathOp::Sqrt => f.sqrt(),
        HlMathOp::Abs => f.abs(),
        HlMathOp::Sin => f.sin(),
        HlMathOp::Cos => f.cos(),
        HlMathOp::Exp => f.exp(),
        HlMathOp::Log => f.ln(),
        HlMathOp::Floor => f.floor(),
        HlMathOp::Ceiling => f.ceil(),
        HlMathOp::Trunc => f.trunc(),
    };
    Some(HlScalar::Double(RDouble::from_f64(res)))
}

/// Propagates refined `ShapeState` and `GuaranteedNoNa` facts across non-constant instructions
/// and recurses into nested regions.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `inst` - Mutable [`HlInst`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
/// * `subst` - Function-wide SSA substitution map.
fn refine_inst_types_and_children(
    module: &mut HlModule,
    inst: &mut HlInst,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    for child in inst.op.child_regions() {
        fold_region(module, child, consts, types, subst);
    }

    if let HlOp::CompactSeq { start, end } = inst.op {
        if let (Some(HlScalar::Int(a)), Some(HlScalar::Int(b))) =
            (consts.get(&start), consts.get(&end))
            && let (Some(fa), Some(fb)) = (a.to_finite_i32(), b.to_finite_i32())
        {
            let diff = i64::from(fb).saturating_sub(i64::from(fa)).unsigned_abs();
            let len = diff.saturating_add(1);
            let _ = inst.results.first_mut().map(|(_, rty)| {
                let _ = rty.as_tensor_mut().map(|lat| {
                    lat.shape = ShapeState::KnownLen(DimExtent::new(len));
                    lat.na = NaState::GuaranteedNoNa;
                });
            });
        }
    } else if let HlOp::Transpose { input } = inst.op {
        if let Some(in_lat) = types.get(&input).and_then(HlType::as_tensor)
            && let ShapeState::KnownDims(dims) = &in_lat.shape
            && let [r, c] = dims.as_slice()
        {
            let na = in_lat.na;
            let transposed = ShapeState::KnownDims(ShapeDims::Rank2([*c, *r]));
            let _ = inst.results.first_mut().map(|(_, rty)| {
                let _ = rty.as_tensor_mut().map(|out_lat| {
                    out_lat.shape = transposed;
                    out_lat.na = na;
                });
            });
        }
    } else if let HlOp::Arith { op: aop, lhs, rhs } = inst.op {
        refine_scalar_arith_no_na(inst, aop, lhs, rhs, consts, types);
    } else if let HlOp::MatMul { lhs, rhs } = inst.op {
        refine_matmul_shape_and_na(inst, lhs, rhs, types);
    } else if let HlOp::Elemental {
        ref inputs, body, ..
    } = inst.op
    {
        let in_copy = inputs.clone();
        refine_elemental_shape_and_na(module, inst, &in_copy, body, types);
    }
}

/// Checks whether `val` is a finite scalar constant or an unclassed `GuaranteedNoNa` `Double` scalar.
///
/// # Arguments
/// * `val` - Operand [`ValId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
///
/// # Returns
/// `Some(RDataType)` (`Double` or `Int`) when `val` cannot introduce `NA` or `NaN` in `Double` `+`/`-`/`*`.
fn finite_or_no_na_double_scalar_dt(
    val: ValId,
    consts: &BTreeMap<ValId, HlScalar>,
    types: &BTreeMap<ValId, HlType>,
) -> Option<RDataType> {
    if let Some(&sc) = consts.get(&val) {
        return match sc {
            HlScalar::Double(d) if !d.is_na_or_nan() && !d.is_infinite() => Some(RDataType::Double),
            HlScalar::Int(i) if !i.is_na() => Some(RDataType::Int),
            HlScalar::Null
            | HlScalar::Logical(_)
            | HlScalar::Int(_)
            | HlScalar::Double(_)
            | HlScalar::Complex(_)
            | HlScalar::Str(_)
            | HlScalar::Raw(_) => None,
        };
    }
    let lat = types.get(&val).and_then(HlType::as_tensor)?;
    (lat.data_type == RDataType::Double
        && matches!(lat.shape, ShapeState::Scalar)
        && lat.object == ObjectState::GuaranteedUnclassed
        && lat.na == NaState::GuaranteedNoNa)
        .then_some(RDataType::Double)
}

/// Propagates `ShapeState::Scalar`, `ObjectState::GuaranteedUnclassed`, and `NaState::GuaranteedNoNa`
/// across `HlOp::Arith` (`Add`, `Sub`, `Mul`) on finite constants or `GuaranteedNoNa` `Double` scalars.
///
/// # Arguments
/// * `inst` - Mutable `Arith` [`HlInst`].
/// * `aop` - Arithmetic opcode.
/// * `lhs` - Left operand [`ValId`].
/// * `rhs` - Right operand [`ValId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
pub(super) fn refine_scalar_arith_no_na(
    inst: &mut HlInst,
    aop: HlArithOp,
    lhs: ValId,
    rhs: ValId,
    consts: &BTreeMap<ValId, HlScalar>,
    types: &BTreeMap<ValId, HlType>,
) {
    if !matches!(aop, HlArithOp::Add | HlArithOp::Sub | HlArithOp::Mul) {
        return;
    }
    let (Some(ldt), Some(rdt)) = (
        finite_or_no_na_double_scalar_dt(lhs, consts, types),
        finite_or_no_na_double_scalar_dt(rhs, consts, types),
    ) else {
        return;
    };
    if ldt == RDataType::Double || rdt == RDataType::Double {
        let _ = inst.results.first_mut().map(|(_, rty)| {
            *rty = HlType::scalar_tensor(RDataType::Double, NaState::GuaranteedNoNa);
        });
    }
}

/// Refines `hlrir.matmul` output shape (`[M, K] x [K, N] -> [M, N]`).
///
/// # Arguments
/// * `inst` - Mutable `MatMul` [`HlInst`].
/// * `lhs` - LHS [`ValId`].
/// * `rhs` - RHS [`ValId`].
/// * `types` - Known SSA types.
fn refine_matmul_shape_and_na(
    inst: &mut HlInst,
    lhs: ValId,
    rhs: ValId,
    types: &BTreeMap<ValId, HlType>,
) {
    if let Some((ll, rl)) = types
        .get(&lhs)
        .and_then(HlType::as_tensor)
        .zip(types.get(&rhs).and_then(HlType::as_tensor))
        && let (ShapeState::KnownDims(ld), ShapeState::KnownDims(rd)) = (&ll.shape, &rl.shape)
        && let ([m, k1], [k2, n]) = (ld.as_slice(), rd.as_slice())
        && k1 == k2
    {
        let prod_shape = ShapeState::KnownDims(ShapeDims::Rank2([*m, *n]));
        let _ = inst.results.first_mut().map(|(_, rty)| {
            let _ = rty
                .as_tensor_mut()
                .map(|out_lat| out_lat.shape = prod_shape);
        });
    }
}

/// Propagates recycled shape and `GuaranteedNoNa` from elemental inputs and body yield onto `inst`.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `inst` - Mutable `Elemental` [`HlInst`].
/// * `inputs` - Input [`ValId`]s.
/// * `body` - Elemental [`RegionId`].
/// * `types` - Known SSA types.
fn refine_elemental_shape_and_na(
    module: &HlModule,
    inst: &mut HlInst,
    inputs: &[ValId],
    body: RegionId,
    types: &BTreeMap<ValId, HlType>,
) {
    let mut acc_shape: Option<ShapeState> = None;
    let mut all_inputs_no_na = !inputs.is_empty();
    for &iv in inputs {
        let _ = types.get(&iv).and_then(HlType::as_tensor).map(|ilat| {
            acc_shape = Some(acc_shape.clone().map_or_else(
                || ilat.shape.clone(),
                |prev| prev.recycle_binary(&ilat.shape),
            ));
            if ilat.na != NaState::GuaranteedNoNa {
                all_inputs_no_na = false;
            }
        });
    }

    let body_preserve_no_na = elemental_body_preserves_no_na(module, body);
    let _ = inst.results.first_mut().map(|(_, rty)| {
        let _ = rty.as_tensor_mut().map(|out_lat| {
            if let Some(s) = acc_shape {
                out_lat.shape = s;
            }
            if all_inputs_no_na
                && body_preserve_no_na
                && out_lat.object == ObjectState::GuaranteedUnclassed
            {
                out_lat.na = NaState::GuaranteedNoNa;
            }
        });
    });
}

/// Checks whether an `hlrir.elemental` body only uses operations that preserve `GuaranteedNoNa`
/// on `double` (`+`, `-`, `*`, `abs`, `exp`, `floor`, `ceiling`, `trunc`).
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `body` - Elemental [`RegionId`].
///
/// # Returns
/// `true` if `GuaranteedNoNa` is preserved unconditionally.
fn elemental_body_preserves_no_na(module: &HlModule, body: RegionId) -> bool {
    for &bb_id in module.region_blocks(body) {
        for inst in module.collect_block_insts(bb_id) {
            let op = &inst.op;
            if let HlOp::ConstScalar(s) = op {
                if s.lattice_type_and_na().1 != NaState::GuaranteedNoNa {
                    return false;
                }
            } else if let HlOp::Arith { op: aop, .. } = op {
                if matches!(aop, HlArithOp::Div | HlArithOp::IntDiv | HlArithOp::Modulo) {
                    return false;
                }
            } else if let HlOp::Math { op: mop, .. } = op {
                if matches!(
                    mop,
                    HlMathOp::Sqrt | HlMathOp::Log | HlMathOp::Sin | HlMathOp::Cos
                ) {
                    return false;
                }
            } else if !matches!(
                op,
                HlOp::ElemAt { .. } | HlOp::Unary { .. } | HlOp::Yield { .. }
            ) {
                return false;
            }
        }
    }
    true
}
