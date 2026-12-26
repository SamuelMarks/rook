// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sparse S4 matrix (`dgCMatrix` / `lgCMatrix`) registration and [`CscMatrix`] conversion helpers.

use crate::arrays::parse_dimnames_arg;
use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::oop::S4ClassDef;
use crate::value::{DimNamesList, RVal, S4Box, rt_err};
use crate::vm::Vm;
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_linalg::{CscMatrix, slice_get_copy};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Registers `"Matrix"`, `"CsparseMatrix"`, `"dgCMatrix"`, and `"lgCMatrix"` in `vm.s4_classes`.
///
/// # Arguments
/// * `vm` - Target [`Vm`].
pub fn register_builtin_sparse_s4_classes(vm: &mut Vm) {
    let default_dimnames = RVal::list_with_names(vec![RVal::Null, RVal::Null], None);
    let default_dim = RVal::int_vec(vec![RInteger::ZERO, RInteger::ZERO]);
    let default_p = RVal::int_vec(vec![RInteger::ZERO]);

    let mut matrix_slots = BTreeMap::new();
    matrix_slots.insert("Dim".to_owned(), "integer".to_owned());
    matrix_slots.insert("Dimnames".to_owned(), "list".to_owned());
    let mut matrix_proto = BTreeMap::new();
    matrix_proto.insert("Dim".to_owned(), default_dim.clone());
    matrix_proto.insert("Dimnames".to_owned(), default_dimnames.clone());
    vm.s4_classes.insert(
        "Matrix".to_owned(),
        S4ClassDef {
            name: "Matrix".to_owned(),
            slots: matrix_slots,
            contains: Vec::new(),
            is_virtual: true,
            union_members: Vec::new(),
            prototype: matrix_proto,
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );

    let mut csparse_slots = BTreeMap::new();
    csparse_slots.insert("i".to_owned(), "integer".to_owned());
    csparse_slots.insert("p".to_owned(), "integer".to_owned());
    csparse_slots.insert("Dim".to_owned(), "integer".to_owned());
    csparse_slots.insert("Dimnames".to_owned(), "list".to_owned());
    let mut csparse_proto = BTreeMap::new();
    csparse_proto.insert("i".to_owned(), RVal::int_vec(Vec::new()));
    csparse_proto.insert("p".to_owned(), default_p);
    csparse_proto.insert("Dim".to_owned(), default_dim);
    csparse_proto.insert("Dimnames".to_owned(), default_dimnames);
    vm.s4_classes.insert(
        "CsparseMatrix".to_owned(),
        S4ClassDef {
            name: "CsparseMatrix".to_owned(),
            slots: csparse_slots.clone(),
            contains: vec!["Matrix".to_owned()],
            is_virtual: true,
            union_members: Vec::new(),
            prototype: csparse_proto.clone(),
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );

    register_leaf_sparse_s4_classes(vm, csparse_slots, csparse_proto);
}

/// Registers concrete `"dgCMatrix"` and `"lgCMatrix"` classes in `vm.s4_classes`.
///
/// # Arguments
/// * `vm` - Target [`Vm`].
/// * `csparse_slots` - Base `CsparseMatrix` slot schema.
/// * `csparse_proto` - Base `CsparseMatrix` prototype map.
fn register_leaf_sparse_s4_classes(
    vm: &mut Vm,
    csparse_slots: BTreeMap<String, String>,
    csparse_proto: BTreeMap<String, RVal>,
) {
    let mut dgc_slots = csparse_slots.clone();
    dgc_slots.insert("x".to_owned(), "numeric".to_owned());
    dgc_slots.insert("factors".to_owned(), "list".to_owned());
    let mut dgc_proto = csparse_proto.clone();
    dgc_proto.insert("x".to_owned(), RVal::dbl_vec(Vec::new()));
    dgc_proto.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    vm.s4_classes.insert(
        "dgCMatrix".to_owned(),
        S4ClassDef {
            name: "dgCMatrix".to_owned(),
            slots: dgc_slots,
            contains: vec!["CsparseMatrix".to_owned()],
            is_virtual: false,
            union_members: Vec::new(),
            prototype: dgc_proto,
            validity: Some(RVal::Builtin(".rook_validate_sparse_csc".to_owned())),
            sealed: false,
            is_old_class: false,
        },
    );

    let mut lgc_slots = csparse_slots;
    lgc_slots.insert("x".to_owned(), "logical".to_owned());
    lgc_slots.insert("factors".to_owned(), "list".to_owned());
    let mut lgc_proto = csparse_proto;
    lgc_proto.insert("x".to_owned(), RVal::lgl_vec(Vec::new()));
    lgc_proto.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    vm.s4_classes.insert(
        "lgCMatrix".to_owned(),
        S4ClassDef {
            name: "lgCMatrix".to_owned(),
            slots: lgc_slots,
            contains: vec!["CsparseMatrix".to_owned()],
            is_virtual: false,
            union_members: Vec::new(),
            prototype: lgc_proto,
            validity: Some(RVal::Builtin(".rook_validate_sparse_csc".to_owned())),
            sealed: false,
            is_old_class: false,
        },
    );
}

/// Extracts `Some(&Rc<S4Box>)` when `val` is [`RVal::S4`], or `None` for all other variants.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Optional reference to the underlying [`Rc<S4Box>`].
#[must_use]
pub const fn as_s4_rc(val: &RVal) -> Option<&Rc<S4Box>> {
    match val {
        RVal::S4(rc) => Some(rc),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Returns `true` when `val` is an S4 `"dgCMatrix"` or `"lgCMatrix"` instance.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is [`RVal::S4`] with `class_name` `"dgCMatrix"` or `"lgCMatrix"`.
#[must_use]
pub fn is_sparse_s4(val: &RVal) -> bool {
    as_s4_rc(val).is_some_and(|s4| s4.class_name == "dgCMatrix" || s4.class_name == "lgCMatrix")
}

/// Returns `true` when `val` is specifically an S4 `"lgCMatrix"`.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// `true` iff `val` is `"lgCMatrix"`.
#[must_use]
pub fn is_lgc_s4(val: &RVal) -> bool {
    as_s4_rc(val).is_some_and(|s4| s4.class_name == "lgCMatrix")
}

/// Extracted `((nrow, ncol), p, i)` CSC index slots from an [`S4Box`].
type CscIndexSlots = ((usize, usize), Vec<i32>, Vec<i32>);

/// Extracts `(nrow, ncol, p_vec, i_vec)` from the `@Dim`, `@p`, and `@i` slots of an [`S4Box`].
///
/// # Arguments
/// * `s4` - Sparse matrix [`S4Box`].
///
/// # Returns
/// `((nrow, ncol), p, i)`.
///
/// # Errors
/// Returns [`rook_error::RookError`] if `@Dim` does not contain 2 non-negative finite integers or `@i`/`@p` contain `NA`.
fn extract_csc_index_slots(s4: &S4Box) -> RookResult<CscIndexSlots> {
    let mut warns = Vec::new();
    let dim_val = s4.slots.get("Dim").unwrap_or(&RVal::Null);
    let dim_ints = to_int_vec(dim_val, &mut warns)?;
    if dim_ints.len() != 2 {
        return Err(rook_error::RookError::SparseDimensionMismatch {
            detail: format!("'Dim' slot must have length 2 (got {})", dim_ints.len()),
        });
    }
    let nrow = slice_get_copy(&dim_ints, 0, RInteger::NA)
        .to_finite_i32()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
            detail: "negative or NA 'nrow' in @Dim".to_owned(),
        })?;
    let ncol = slice_get_copy(&dim_ints, 1, RInteger::NA)
        .to_finite_i32()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
            detail: "negative or NA 'ncol' in @Dim".to_owned(),
        })?;

    let p_val = s4.slots.get("p").unwrap_or(&RVal::Null);
    let mut p_vec = Vec::new();
    for ri in to_int_vec(p_val, &mut warns)? {
        let v =
            ri.to_finite_i32()
                .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
                    detail: "@p slot cannot contain NA".to_owned(),
                })?;
        p_vec.push(v);
    }

    let i_val = s4.slots.get("i").unwrap_or(&RVal::Null);
    let mut i_vec = Vec::new();
    for ri in to_int_vec(i_val, &mut warns)? {
        let v =
            ri.to_finite_i32()
                .ok_or_else(|| rook_error::RookError::SparseDimensionMismatch {
                    detail: "@i slot cannot contain NA".to_owned(),
                })?;
        i_vec.push(v);
    }
    Ok(((nrow, ncol), p_vec, i_vec))
}

/// Unpacks a `"dgCMatrix"` or `"lgCMatrix"` [`RVal`] into a validated [`CscMatrix<f64>`].
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Validated [`CscMatrix<f64>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::SparseDimensionMismatch`] on invalid slots.
pub fn s4_to_csc_f64(val: &RVal) -> RookResult<CscMatrix<f64>> {
    let RVal::S4(s4) = val else {
        return Err(rt_err("expected a sparse dgCMatrix or lgCMatrix"));
    };
    if s4.class_name == "lgCMatrix" {
        return Ok(s4_to_csc_lgl(val)?.to_f64_csc());
    }
    let (dim, p, i) = extract_csc_index_slots(s4)?;
    let mut warns = Vec::new();
    let x_val = s4.slots.get("x").unwrap_or(&RVal::Null);
    let x: Vec<f64> = to_dbl_vec(x_val, &mut warns)?
        .into_iter()
        .map(RDouble::to_f64)
        .collect();
    CscMatrix::new(dim, p, i, x)
}

/// Unpacks an `"lgCMatrix"` [`RVal`] into a validated [`CscMatrix<RLogical>`].
///
/// # Arguments
/// * `val` - Sparse `"lgCMatrix"` [`RVal`].
///
/// # Returns
/// Validated [`CscMatrix<RLogical>`].
///
/// # Errors
/// Propagates [`rook_error::RookError::SparseDimensionMismatch`] on invalid slots.
pub fn s4_to_csc_lgl(val: &RVal) -> RookResult<CscMatrix<RLogical>> {
    let RVal::S4(s4) = val else {
        return Err(rt_err("expected an lgCMatrix"));
    };
    let (dim, p, i) = extract_csc_index_slots(s4)?;
    let x_val = s4.slots.get("x").unwrap_or(&RVal::Null);
    let x = to_lgl_vec(x_val)?;
    CscMatrix::new(dim, p, i, x)
}

/// Encodes `Option<DimNamesList>` into the canonical length-2 `@Dimnames` S4 slot `list(rn, cn)`.
///
/// # Arguments
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// 2-element `list` [`RVal`].
#[must_use]
pub fn build_s4_dimnames_slot(dimnames: Option<DimNamesList>) -> RVal {
    let mut it = dimnames.unwrap_or_default().into_iter();
    let rn = it.next().flatten().map_or(RVal::Null, RVal::chr_vec);
    let cn = it.next().flatten().map_or(RVal::Null, RVal::chr_vec);
    RVal::list_with_names(vec![rn, cn], None)
}

/// Extracts `Option<DimNamesList>` from a sparse S4 matrix's `@Dimnames` slot.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `Some(vec![rn, cn])` when at least one axis has names, otherwise `None`.
#[must_use]
pub fn extract_sparse_dimnames(val: &RVal) -> Option<DimNamesList> {
    let RVal::S4(s4) = val else {
        return None;
    };
    let Some(RVal::List(lb)) = s4.slots.get("Dimnames") else {
        return None;
    };
    let rn = match lb.elems.first() {
        Some(v) if !matches!(v, RVal::Null) => to_chr_vec(v).ok(),
        _ => None,
    };
    let cn = match lb.elems.get(1) {
        Some(v) if !matches!(v, RVal::Null) => to_chr_vec(v).ok(),
        _ => None,
    };
    if rn.is_none() && cn.is_none() {
        None
    } else {
        Some(vec![rn, cn])
    }
}

/// Wraps a [`CscMatrix<f64>`] as an S4 `"dgCMatrix"` [`RVal`].
///
/// # Arguments
/// * `csc` - Validated numeric [`CscMatrix<f64>`].
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// S4 `"dgCMatrix"` [`RVal`].
#[must_use]
pub fn csc_f64_to_s4(csc: &CscMatrix<f64>, dimnames: Option<DimNamesList>) -> RVal {
    let (nr, nc) = csc.dim();
    let mut slots = BTreeMap::new();
    slots.insert(
        "i".to_owned(),
        RVal::int_vec(csc.i.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "p".to_owned(),
        RVal::int_vec(csc.p.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "x".to_owned(),
        RVal::dbl_vec(csc.x.iter().copied().map(RDouble::from_f64).collect()),
    );
    slots.insert(
        "Dim".to_owned(),
        RVal::int_vec(vec![
            RInteger::from_raw_abi(i32::try_from(nr).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(nc).unwrap_or(0)),
        ]),
    );
    slots.insert("Dimnames".to_owned(), build_s4_dimnames_slot(dimnames));
    slots.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    RVal::S4(Rc::new(S4Box {
        class_name: "dgCMatrix".to_owned(),
        slots,
    }))
}

/// Wraps a [`CscMatrix<RLogical>`] as an S4 `"lgCMatrix"` [`RVal`].
///
/// # Arguments
/// * `csc` - Validated logical [`CscMatrix<RLogical>`].
/// * `dimnames` - Optional `(rownames, colnames)`.
///
/// # Returns
/// S4 `"lgCMatrix"` [`RVal`].
#[must_use]
pub fn csc_lgl_to_s4(csc: &CscMatrix<RLogical>, dimnames: Option<DimNamesList>) -> RVal {
    let (nr, nc) = csc.dim();
    let mut slots = BTreeMap::new();
    slots.insert(
        "i".to_owned(),
        RVal::int_vec(csc.i.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert(
        "p".to_owned(),
        RVal::int_vec(csc.p.iter().copied().map(RInteger::from_raw_abi).collect()),
    );
    slots.insert("x".to_owned(), RVal::lgl_vec(csc.x.clone()));
    slots.insert(
        "Dim".to_owned(),
        RVal::int_vec(vec![
            RInteger::from_raw_abi(i32::try_from(nr).unwrap_or(0)),
            RInteger::from_raw_abi(i32::try_from(nc).unwrap_or(0)),
        ]),
    );
    slots.insert("Dimnames".to_owned(), build_s4_dimnames_slot(dimnames));
    slots.insert(
        "factors".to_owned(),
        RVal::list_with_names(Vec::new(), None),
    );
    RVal::S4(Rc::new(S4Box {
        class_name: "lgCMatrix".to_owned(),
        slots,
    }))
}

/// Returns `dim(x)` (`@Dim`) for a sparse S4 matrix.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `@Dim` integer vector or `NULL`.
#[must_use]
pub fn sparse_dim_rval(val: &RVal) -> RVal {
    as_s4_rc(val)
        .and_then(|s4| s4.slots.get("Dim").cloned())
        .unwrap_or(RVal::Null)
}

/// Returns `nrow * ncol` (`length(x)`) for a sparse S4 matrix.
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// Total matrix cell count.
#[must_use]
pub fn sparse_length_u64(val: &RVal) -> u64 {
    let mut warns = Vec::new();
    as_s4_rc(val)
        .and_then(|s4| s4.slots.get("Dim"))
        .and_then(|d| to_int_vec(d, &mut warns).ok())
        .and_then(|ints| {
            ints.first()
                .and_then(|i| i.to_finite_i32())
                .zip(ints.get(1).and_then(|i| i.to_finite_i32()))
                .map(|(r, c)| {
                    u64::try_from(r)
                        .unwrap_or(0)
                        .saturating_mul(u64::try_from(c).unwrap_or(0))
                })
        })
        .unwrap_or(1)
}

/// Returns `dimnames(x)` for a sparse S4 matrix (`NULL` when both axes are `NULL`).
///
/// # Arguments
/// * `val` - Sparse S4 [`RVal`].
///
/// # Returns
/// `NULL` or 2-element `list` [`RVal`].
#[must_use]
pub fn sparse_dimnames_rval(val: &RVal) -> RVal {
    extract_sparse_dimnames(val).map_or(RVal::Null, |dn| build_s4_dimnames_slot(Some(dn)))
}

/// Updates `@Dimnames` on a sparse S4 matrix (`dimnames(x) <- value`).
///
/// # Arguments
/// * `x` - Sparse S4 [`RVal`].
/// * `val` - Replacement `NULL` or 2-element `list`.
/// * `cow_copies` - COW copy counter.
///
/// # Returns
/// Updated sparse S4 [`RVal`].
///
/// # Errors
/// Propagates invalid `dimnames` length errors.
pub fn set_sparse_dimnames(x: &RVal, val: &RVal, cow_copies: &mut u64) -> RookResult<RVal> {
    let is_shared = as_s4_rc(x).is_some_and(|rc| Rc::strong_count(rc) > 1);
    if is_lgc_s4(x) {
        let csc = s4_to_csc_lgl(x)?;
        let dims: [usize; 2] = csc.dim().into();
        let parsed = parse_dimnames_arg(val, &dims)?;
        *cow_copies = cow_copies.saturating_add(u64::from(is_shared));
        Ok(csc_lgl_to_s4(&csc, parsed))
    } else {
        let csc = s4_to_csc_f64(x)?;
        let dims: [usize; 2] = csc.dim().into();
        let parsed = parse_dimnames_arg(val, &dims)?;
        *cow_copies = cow_copies.saturating_add(u64::from(is_shared));
        Ok(csc_f64_to_s4(&csc, parsed))
    }
}
