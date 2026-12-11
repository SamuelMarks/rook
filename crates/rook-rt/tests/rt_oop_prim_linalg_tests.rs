// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for `rook-rt` `S3`/`S4` OOP, base primitives, and `Accelerate` `BLAS` linear algebra.
#![allow(clippy::too_many_lines)]

use rook_core::{InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_rt::linalg::{
    backsolve, chol, crossprod, det, eigen_symmetric, invert, matmul, qr, solve, svd, tcrossprod,
};
use rook_rt::oop::{
    effective_classes, inherits_class, is_s4_sexp, old_class, set_s3_class, unclass_sexp,
};
use rook_rt::primitives::{
    SprintfArg, format_r_double, prim_as_double_scalar, prim_as_int_scalar, prim_as_logical_scalar,
    prim_as_raw_scalar, prim_attr, prim_attributes, prim_c, prim_dim, prim_dimnames, prim_dput,
    prim_duplicated, prim_grep, prim_gsub, prim_length, prim_list, prim_match_keys, prim_mode,
    prim_names, prim_order_doubles, prim_paste, prim_print, prim_set_attr, prim_set_dim,
    prim_set_dimnames, prim_set_names, prim_sort_doubles, prim_sprintf, prim_storage_mode,
    prim_str, prim_sub, prim_typeof, prim_unique, prim_unlist,
};
use rook_rt::{
    CompactSeqDesc, DenseMatrix, OpsDoubleDispatch, RtHeap, S3Group, S3Registry, S4ObjId,
    S4Registry, SeqId, Sexp, SexpTag, VecData, VecFlags, VecId,
};
use rook_source::SymbolInterner;

/// Verifies `S3` implicit/explicit classes, `UseMethod`, `NextMethod`, group generics, and `Ops` conflicts.
///
/// # Returns
/// `Ok(())` when all `S3` class and method resolution invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn s3_classes_usemethod_nextmethod_and_group_generics_conformance() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut heap = RtHeap::new();
    verify_s3_implicit_and_explicit_classes(&mut heap, &mut interner)?;
    verify_s3_dispatch_and_group_generics(&mut heap)
}

/// Tests `S3` implicit class derivation, `set_s3_class`, `old_class`, `inherits_class`, and `unclass_sexp`.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all `S3` class queries pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_implicit_and_explicit_classes(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    ensure(S3Group::classify("sqrt") == Some(S3Group::Math), "Math")?;
    ensure(S3Group::classify("+") == Some(S3Group::Ops), "Ops")?;
    ensure(
        S3Group::classify("sum") == Some(S3Group::Summary),
        "Summary",
    )?;
    ensure(
        S3Group::classify("Conj") == Some(S3Group::Complex),
        "Complex",
    )?;
    ensure(S3Group::classify("paste").is_none(), "non-group")?;
    ensure(
        S3Group::Summary.as_str() == "Summary" && S3Group::Complex.as_str() == "Complex",
        "str",
    )?;

    let bad_sexp = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    ensure(
        old_class(heap, Sexp::NULL, interner).is_none(),
        "NULL oldClass None",
    )?;
    ensure(
        effective_classes(heap, bad_sexp, interner) == vec!["NULL"],
        "bad sexp class",
    )?;
    ensure(
        effective_classes(heap, Sexp::NULL, interner) == vec!["NULL"],
        "NULL class",
    )?;
    ensure(
        effective_classes(heap, Sexp::logical(RLogical::True), interner) == vec!["logical"],
        "logi",
    )?;
    ensure(
        effective_classes(heap, Sexp::int(RInteger::ONE), interner) == vec!["integer", "numeric"],
        "int class",
    )?;
    ensure(
        effective_classes(heap, Sexp::double(RDouble::ONE), interner) == vec!["numeric"],
        "dbl",
    )?;
    ensure(
        effective_classes(heap, Sexp::raw_byte(RRaw::ZERO), interner) == vec!["raw"],
        "raw",
    )?;
    ensure(
        effective_classes(heap, Sexp::str_scalar(InternedStr::Na), interner) == vec!["character"],
        "chr",
    )?;

    let (_, seq_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 5)?);
    let (_, seq_i64) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?);
    ensure(
        effective_classes(heap, seq_i32, interner) == vec!["integer", "numeric"],
        "seq i32",
    )?;
    ensure(
        effective_classes(heap, seq_i64, interner) == vec!["numeric"],
        "seq i64",
    )?;
    ensure(
        effective_classes(heap, Sexp::environment(heap.envs.global_env), interner)
            == vec!["environment"],
        "env class",
    )?;
    let pid = heap.promises.alloc(1, heap.envs.global_env);
    ensure(
        effective_classes(heap, Sexp::promise(pid), interner) == vec!["promise"],
        "prom",
    )?;
    let (_, clos1) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    ensure(
        effective_classes(heap, clos1, interner) == vec!["function"],
        "fn",
    )?;
    ensure(
        effective_classes(heap, Sexp::s4_object(S4ObjId::MIN), interner) == vec!["S4"],
        "dead s4 fallback",
    )?;
    let oob_vec_s = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    ensure(
        effective_classes(heap, oob_vec_s, interner) == vec!["NULL"],
        "dead vec fallback",
    )?;

    for (vd, expected_first) in [
        (VecData::Logical(vec![RLogical::True]), "logical"),
        (VecData::Int(vec![RInteger::ONE]), "integer"),
        (VecData::Double(vec![RDouble::ONE]), "numeric"),
        (VecData::Complex(vec![RComplex::NA]), "complex"),
        (VecData::Raw(vec![RRaw::ZERO]), "raw"),
        (VecData::Character(vec![InternedStr::Na]), "character"),
        (VecData::List(vec![]), "list"),
    ] {
        let (_, vs) = heap.alloc_vec(vd);
        ensure(
            effective_classes(heap, vs, interner)
                .first()
                .map(String::as_str)
                == Some(expected_first),
            "vec cls",
        )?;
    }
    let (_, mvec) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE; 6]));
    let mat2d = prim_set_dim(heap, mvec, Some(vec![2, 3]))?;
    ensure(
        effective_classes(heap, mat2d, interner) == vec!["matrix", "array"],
        "matrix class",
    )?;
    let arr3d = prim_set_dim(heap, mat2d, Some(vec![1, 2, 3]))?;
    ensure(
        effective_classes(heap, arr3d, interner) == vec!["array"],
        "3D array class",
    )?;
    let (empty_dim_vid, empty_dim_s) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE]));
    heap.vec_slot_mut(empty_dim_vid)?.attrs.dim = Some(Vec::new());
    ensure(
        effective_classes(heap, empty_dim_s, interner) == vec!["integer", "numeric"],
        "empty dim",
    )?;

    let classed = set_s3_class(
        heap,
        Sexp::int(RInteger::ONE),
        &["sub_c", "base_c"],
        interner,
    )?;
    let _ = set_s3_class(heap, Sexp::double(RDouble::ONE), &[], interner)?;
    ensure(
        set_s3_class(heap, Sexp::NULL, &["x"], interner).is_err(),
        "NULL set class err",
    )?;
    ensure(
        old_class(heap, classed, interner) == Some(vec!["sub_c".to_owned(), "base_c".to_owned()]),
        "oldClass",
    )?;
    ensure(
        inherits_class(heap, classed, "base_c", interner),
        "inherits true",
    )?;
    let unclassed = unclass_sexp(heap, classed)?;
    ensure(
        old_class(heap, unclassed, interner).is_none(),
        "unclass clears",
    )?;
    ensure(
        unclass_sexp(heap, unclassed)? == unclassed,
        "unclass already unclassed vec",
    )?;
    ensure(
        unclass_sexp(heap, Sexp::NULL)? == Sexp::NULL,
        "unclass NULL",
    )?;
    ensure(
        unclass_sexp(heap, oob_vec_s).is_err(),
        "unclass oob vec err",
    )?;
    heap.retain_sexp(classed);
    let _ = unclass_sexp(heap, classed)?;
    ensure(
        set_s3_class(heap, oob_vec_s, &["x"], interner).is_err(),
        "set_s3_class oob",
    )?;
    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        set_s3_class(heap, unclassed, &["z"], &mut zero_int).is_err(),
        "set_s3_class int cap",
    )
}

/// Tests `S3Registry` `UseMethod`, `NextMethod`, group generics, and binary `Ops` conflict rules.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when all `S3` dispatch chains and `Ops` conflict outcomes match R 4.x.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_dispatch_and_group_generics(heap: &mut RtHeap) -> RookResult<()> {
    let (cid1, _) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    let (cid2, _) = heap.alloc_closure(vec![], 2, heap.envs.global_env, vec![]);
    let (cid3, _) = heap.alloc_closure(vec![], 3, heap.envs.global_env, vec![]);
    let mut s3 = S3Registry::new();
    s3.register("fmt_g", "sub_c", cid1);
    s3.register("fmt_g", "base_c", cid2);
    s3.register("fmt_g", "default", cid3);
    s3.register("Math", "base_c", cid2);
    s3.register("Ops", "unit_a", cid1);
    s3.register("+", "unit_b", cid2);

    ensure(
        s3.resolve_use_method("fmt_g", &["other_c".to_owned()])
            .is_some_and(|c| c.method_name == "fmt_g.default"),
        "UseMethod hits .default directly",
    )?;
    ensure(
        s3.resolve_use_method("no_such_g", &["other_c".to_owned()])
            .is_none(),
        "UseMethod None",
    )?;

    let chain = vec![
        "sub_c".to_owned(),
        "mid_unmatched".to_owned(),
        "base_c".to_owned(),
    ];
    let c0 =
        s3.resolve_use_method("fmt_g", &chain)
            .ok_or_else(|| rook_error::RookError::Runtime {
                message: "c0".to_owned(),
                span: None,
            })?;
    ensure(
        c0.closure == cid1 && c0.method_name == "fmt_g.sub_c",
        "first method",
    )?;
    let c1 = s3
        .resolve_next_method(&c0)
        .ok_or_else(|| rook_error::RookError::Runtime {
            message: "c1".to_owned(),
            span: None,
        })?;
    ensure(
        c1.closure == cid2 && c1.method_name == "fmt_g.base_c",
        "NextMethod 1",
    )?;
    let c2 = s3
        .resolve_next_method(&c1)
        .ok_or_else(|| rook_error::RookError::Runtime {
            message: "c2".to_owned(),
            span: None,
        })?;
    ensure(
        c2.closure == cid3 && c2.method_name == "fmt_g.default",
        "NextMethod default",
    )?;
    ensure(
        s3.resolve_next_method(&c2).is_none(),
        "after default is None",
    )?;

    let m0 =
        s3.resolve_use_method("sqrt", &chain)
            .ok_or_else(|| rook_error::RookError::Runtime {
                message: "math".to_owned(),
                span: None,
            })?;
    ensure(m0.method_name == "Math.base_c", "Math group resolved")?;
    s3.register("sqrt", "sub_c", cid1);
    let m_sub =
        s3.resolve_use_method("sqrt", &chain)
            .ok_or_else(|| rook_error::RookError::Runtime {
                message: "sqrt.sub_c".to_owned(),
                span: None,
            })?;
    let m_next = s3
        .resolve_next_method(&m_sub)
        .ok_or_else(|| rook_error::RookError::Runtime {
            message: "NextMethod Math".to_owned(),
            span: None,
        })?;
    ensure(
        m_next.method_name == "Math.base_c",
        "NextMethod hits group generic",
    )?;

    let ua = vec!["unit_a".to_owned()];
    let ub = vec!["unit_b".to_owned()];
    ensure(
        s3.resolve_ops_binary("+", &[], &[]) == OpsDoubleDispatch::NoMethod,
        "unclassed Ops",
    )?;
    ensure(
        matches!(
            s3.resolve_ops_binary("+", &ua, &[]),
            OpsDoubleDispatch::Selected(_)
        ),
        "lhs Ops",
    )?;
    ensure(
        matches!(
            s3.resolve_ops_binary("+", &[], &ub),
            OpsDoubleDispatch::Selected(_)
        ),
        "rhs Ops",
    )?;
    ensure(
        matches!(
            s3.resolve_ops_binary("+", &ua, &ua),
            OpsDoubleDispatch::Selected(_)
        ),
        "unanimous Ops",
    )?;
    ensure(
        s3.resolve_ops_binary("+", &ua, &ub) == OpsDoubleDispatch::ConflictFallbackToBase,
        "conflicting Ops warns + falls back",
    )
}

/// Verifies `S4` `setClass`, inheritance, `new`, `slot` / `@<-` with `COW`, and multiple dispatch.
///
/// # Returns
/// `Ok(())` when all `S4` class, slot, and multiple-dispatch rules pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn s4_classes_slots_cow_and_multiple_dispatch_conformance() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut heap = RtHeap::new();
    let mut s4 = S4Registry::new();
    let (cid1, _) = heap.alloc_closure(vec![], 10, heap.envs.global_env, vec![]);
    let (cid2, _) = heap.alloc_closure(vec![], 20, heap.envs.global_env, vec![]);
    let (cid_def, _) = heap.alloc_closure(vec![], 30, heap.envs.global_env, vec![]);

    ensure(
        s4.set_class("BadSub", vec![], vec!["MissingParent".to_owned()])
            .is_err(),
        "undefined superclass rejected",
    )?;
    s4.set_class(
        "Pt2D",
        vec![
            ("x".to_owned(), "numeric".to_owned()),
            ("y".to_owned(), "numeric".to_owned()),
        ],
        vec![],
    )?;
    s4.set_class(
        "MassPt2D",
        vec![("mass".to_owned(), "numeric".to_owned())],
        vec!["Pt2D".to_owned()],
    )?;
    s4.set_class(
        "HeavyPt",
        vec![],
        vec!["Pt2D".to_owned(), "MassPt2D".to_owned()],
    )?;

    ensure(
        s4.new_instance("NoSuch", vec![], &mut heap, &mut interner)
            .is_err(),
        "unknown class",
    )?;
    ensure(
        s4.new_instance(
            "Pt2D",
            vec![("bad_s".to_owned(), Sexp::NULL)],
            &mut heap,
            &mut interner,
        )
        .is_err(),
        "unknown slot",
    )?;
    ensure(
        s4.new_instance(
            "Pt2D",
            vec![("x".to_owned(), Sexp::str_scalar(InternedStr::Na))],
            &mut heap,
            &mut interner,
        )
        .is_err(),
        "bad slot type",
    )?;

    let (_, mp) = s4.new_instance(
        "HeavyPt",
        vec![
            ("x".to_owned(), Sexp::int(RInteger::ONE)), // integer satisfies numeric!
            ("y".to_owned(), Sexp::double(RDouble::from_f64(4.0))),
            ("mass".to_owned(), Sexp::double(RDouble::from_f64(2.5))),
        ],
        &mut heap,
        &mut interner,
    )?;
    ensure(is_s4_sexp(mp) && !is_s4_sexp(Sexp::NULL), "isS4")?;
    ensure(
        old_class(&heap, mp, &interner) == Some(vec!["HeavyPt".to_owned()]),
        "S4 oldClass",
    )?;
    ensure(s4.value_is(&heap, mp, "Pt2D", &interner), "is(mp, Pt2D)")?;
    ensure(
        !s4.value_is(&heap, mp, "character", &interner),
        "!is(mp, character)",
    )?;
    ensure(
        s4.inheritance_distance("integer", "character").is_none(),
        "int !is chr",
    )?;
    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        s4.new_instance("Pt2D", vec![], &mut heap, &mut zero_int)
            .is_err(),
        "new_instance int cap 0",
    )?;
    let mut one_int = SymbolInterner::with_buckets_and_limit(2, 1);
    ensure(
        s4.new_instance("Pt2D", vec![], &mut heap, &mut one_int)
            .is_err(),
        "new_instance int cap 1",
    )?;
    let mut cname_only_int = SymbolInterner::with_buckets_and_limit(2, 4);
    for kw in ["pad0", "pad1", "pad2", "HeavyPt"] {
        let _ = cname_only_int.intern(kw)?;
    }
    ensure(
        s4.set_slot(
            &mut heap,
            mp,
            "mass",
            Sexp::double(RDouble::ONE),
            &mut cname_only_int,
        )
        .is_err(),
        "set_slot slot_name int cap",
    )?;
    ensure(
        s4.set_slot(&mut heap, mp, "x", Sexp::int(RInteger::ONE), &mut zero_int)
            .is_err(),
        "set_slot unknown sym",
    )?;

    let x_sym = interner.intern("x")?;
    let nope_sym = interner.intern("nope")?;
    ensure(
        S4Registry::get_slot(&heap, mp, x_sym)? == Sexp::int(RInteger::ONE),
        "get_slot x",
    )?;
    ensure(
        S4Registry::get_slot(&heap, mp, nope_sym).is_err(),
        "missing slot err",
    )?;
    ensure(
        S4Registry::get_slot(&heap, Sexp::NULL, x_sym).is_err(),
        "non-S4 get_slot",
    )?;
    ensure(
        S4Registry::get_slot(
            &heap,
            Sexp::s4_object(S4ObjId::from_zero_index(99).unwrap_or(S4ObjId::MIN)),
            x_sym,
        )
        .is_err(),
        "oob S4 get_slot",
    )?;

    // Unique in-place set_slot (0 COW copies) vs Shared set_slot (1 COW copy) + error paths
    let mp2 = s4.set_slot(
        &mut heap,
        mp,
        "x",
        Sexp::double(RDouble::from_f64(9.0)),
        &mut interner,
    )?;
    ensure(
        mp2 == mp && heap.cow_copies() == 0,
        "unique S4 slot update 0 copies",
    )?;
    heap.retain_sexp(mp2);
    let mp3 = s4.set_slot(
        &mut heap,
        mp2,
        "x",
        Sexp::double(RDouble::from_f64(12.0)),
        &mut interner,
    )?;
    ensure(
        mp3 != mp2 && heap.cow_copies() == 1,
        "shared S4 slot update COW copies",
    )?;
    ensure(
        S4Registry::get_slot(&heap, mp2, x_sym)? == Sexp::double(RDouble::from_f64(9.0)),
        "alias preserved",
    )?;

    ensure(
        s4.set_slot(&mut heap, Sexp::NULL, "x", Sexp::NULL, &mut interner)
            .is_err(),
        "non-S4 set",
    )?;
    ensure(
        s4.set_slot(
            &mut heap,
            Sexp::s4_object(S4ObjId::from_zero_index(99).unwrap_or(S4ObjId::MIN)),
            "x",
            Sexp::NULL,
            &mut interner,
        )
        .is_err(),
        "oob S4 set",
    )?;
    ensure(
        s4.set_slot(&mut heap, mp3, "bad", Sexp::NULL, &mut interner)
            .is_err(),
        "unknown slot set",
    )?;
    ensure(
        s4.set_slot(&mut heap, mp3, "x", Sexp::NULL, &mut interner)
            .is_err(),
        "bad type set",
    )?;

    // Multiple dispatch + ANY padding + method replacement + default fallback
    ensure(
        s4.set_method("missing_g", vec![], cid1).is_err(),
        "setMethod before setGeneric",
    )?;
    ensure(
        s4.dispatch("missing_g", &[]).is_err(),
        "dispatch unknown generic",
    )?;
    s4.set_generic(
        "interact",
        vec!["a".to_owned(), "b".to_owned()],
        Some(cid_def),
    );
    s4.set_method(
        "interact",
        vec!["MassPt2D".to_owned(), "MassPt2D".to_owned()],
        cid2,
    )?;
    s4.set_method("interact", vec!["Pt2D".to_owned()], cid1)?; // pads 2nd arg with "ANY" (worse score than MassPt2D!)
    s4.set_method("interact", vec!["Pt2D".to_owned(), "ANY".to_owned()], cid1)?; // replaces existing

    ensure(
        s4.dispatch("interact", &["HeavyPt".to_owned(), "numeric".to_owned()])? == cid1,
        "(HeavyPt, numeric) -> (Pt2D, ANY)",
    )?;
    ensure(
        s4.dispatch("interact", &["HeavyPt".to_owned(), "HeavyPt".to_owned()])? == cid2,
        "(HeavyPt, HeavyPt) -> closer (MassPt2D, MassPt2D)",
    )?;
    ensure(
        s4.dispatch("interact", &["character".to_owned()])? == cid_def,
        "unmatched falls back to default closure",
    )?;
    s4.set_generic("strict_g", vec!["a".to_owned()], None);
    ensure(
        s4.dispatch("strict_g", &["character".to_owned()]).is_err(),
        "no default err",
    )
}

/// Verifies all base primitives in `primitives.rs`.
///
/// # Returns
/// `Ok(())` when all coercion, attribute, search, regex, and printing primitives pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn base_primitives_coercion_attributes_sorting_regex_and_formatting() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let mut heap = RtHeap::new();
    verify_primitive_types_and_coercions(&mut heap, &mut interner)?;
    verify_primitive_attributes(&mut heap, &mut interner)?;
    verify_primitive_search_and_strings()?;
    verify_primitive_deparsing(&mut heap, &mut interner)
}

/// Tests `typeof`/`mode`/`storage.mode`/`length`, `c`, `list`, `unlist`, and scalar coercions.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all type and coercion primitives match R 4.x.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_types_and_coercions(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let bad_s = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    ensure(
        prim_typeof(heap, bad_s) == "NULL" && prim_length(heap, bad_s) == 0,
        "bad sexp",
    )?;
    let dead_v = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    ensure(prim_typeof(heap, dead_v) == "NULL", "dead vec typeof")?;

    ensure(
        prim_mode(heap, Sexp::int(RInteger::ONE)) == "numeric",
        "int mode",
    )?;
    ensure(
        prim_storage_mode(heap, Sexp::int(RInteger::ONE)) == "integer",
        "int storage.mode",
    )?;
    let (_, clos) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    ensure(
        prim_mode(heap, clos) == "function" && prim_storage_mode(heap, clos) == "function",
        "clos mode",
    )?;
    ensure(
        prim_mode(heap, Sexp::NULL) == "NULL" && prim_storage_mode(heap, Sexp::NULL) == "NULL",
        "null mode",
    )?;
    ensure(
        prim_length(heap, Sexp::NULL) == 0 && prim_length(heap, clos) == 1,
        "null/clos len",
    )?;
    ensure(
        prim_length(heap, Sexp::environment(heap.envs.global_env)) == 0,
        "env len",
    )?;

    let (_, s_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let (_, s_i64) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?);
    ensure(
        prim_typeof(heap, s_i32) == "integer" && prim_length(heap, s_i32) == 3,
        "seq i32",
    )?;
    ensure(prim_typeof(heap, s_i64) == "double", "seq i64")?;

    ensure(
        prim_c(heap, &[Sexp::NULL, bad_s], interner)?.is_null(),
        "c(NULL) == NULL",
    )?;
    let c_raw = prim_c(
        heap,
        &[Sexp::raw_byte(RRaw::new(1)), Sexp::raw_byte(RRaw::new(2))],
        interner,
    )?;
    ensure(prim_typeof(heap, c_raw) == "raw", "c raw")?;
    let c_log = prim_c(heap, &[c_raw, Sexp::logical(RLogical::True)], interner)?;
    ensure(prim_typeof(heap, c_log) == "logical", "c logical")?;
    let c_int = prim_c(
        heap,
        &[c_log, s_i32, Sexp::raw_byte(RRaw::new(3))],
        interner,
    )?;
    ensure(prim_typeof(heap, c_int) == "integer", "c integer")?;
    let c_dbl = prim_c(
        heap,
        &[
            c_int,
            s_i64,
            Sexp::logical(RLogical::False),
            Sexp::raw_byte(RRaw::ZERO),
        ],
        interner,
    )?;
    let c_dbl2 = prim_c(heap, &[c_dbl], interner)?;
    ensure(prim_typeof(heap, c_dbl2) == "double", "c double")?;
    let (_, cplx_v) = heap.alloc_vec(VecData::Complex(vec![RComplex::from_f64_pair(1.0, 2.0)]));
    let (_, cplx_na) = heap.alloc_vec(VecData::Complex(vec![RComplex::NA]));
    let (_, cplx_im_na) = heap.alloc_vec(VecData::Complex(vec![RComplex::new(
        RDouble::ONE,
        RDouble::NA,
    )]));
    let c_cplx = prim_c(
        heap,
        &[
            cplx_v,
            Sexp::double(RDouble::NA),
            Sexp::double(RDouble::ONE),
        ],
        interner,
    )?;
    ensure(prim_typeof(heap, c_cplx) == "complex", "c complex")?;
    let a_sym = interner.intern("hi")?;
    let c_chr = prim_c(
        heap,
        &[
            Sexp::str_scalar(InternedStr::Present(a_sym)),
            Sexp::logical(RLogical::Na),
            Sexp::logical(RLogical::True),
            Sexp::int(RInteger::NA),
            Sexp::int(RInteger::ONE),
            Sexp::double(RDouble::NA),
            Sexp::double(RDouble::ONE),
            Sexp::raw_byte(RRaw::new(0x0f)),
            cplx_v,
            cplx_na,
            cplx_im_na,
        ],
        interner,
    )?;
    ensure(prim_typeof(heap, c_chr) == "character", "c character")?;
    let (_, chr_vec) = heap.alloc_vec(VecData::Character(vec![InternedStr::Na]));
    let lst = prim_list(heap, vec![c_int, chr_vec, clos], None)?;
    let lst_bad = prim_list(heap, vec![dead_v], None)?;
    ensure(
        prim_unlist(heap, lst_bad, interner).is_err(),
        "unlist nested dead vec err",
    )?;

    verify_scalar_and_list_coercions(heap, interner, cplx_v, lst, clos, dead_v)
}

/// Exercises `prim_as_*_scalar` helpers, `c(list, ...)`, and `prim_c`/`prim_unlist` error branches.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `cplx_v` - Sample complex vector [`Sexp`].
/// * `lst` - Sample list [`Sexp`].
/// * `clos` - Sample closure [`Sexp`].
/// * `dead_v` - Invalid [`VecId`] [`Sexp`].
///
/// # Returns
/// `Ok(())` when all scalar/list coercions and error paths succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_scalar_and_list_coercions(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
    cplx_v: Sexp,
    lst: Sexp,
    clos: Sexp,
    dead_v: Sexp,
) -> RookResult<()> {
    ensure(
        prim_as_raw_scalar(Sexp::logical(RLogical::True)) == RRaw::new(1),
        "as.raw(TRUE)",
    )?;
    ensure(
        prim_as_raw_scalar(Sexp::int(RInteger::ONE)) == RRaw::new(1),
        "as.raw(1L)",
    )?;
    ensure(prim_as_raw_scalar(Sexp::NULL) == RRaw::ZERO, "as.raw(NULL)")?;
    ensure(
        prim_as_logical_scalar(Sexp::int(RInteger::ONE)) == RLogical::True,
        "as.logical(1L)",
    )?;
    ensure(
        prim_as_logical_scalar(Sexp::double(RDouble::NA)) == RLogical::Na,
        "as.logical(NA_real_)",
    )?;
    ensure(
        prim_as_logical_scalar(Sexp::double(RDouble::ONE)) == RLogical::True,
        "as.logical(1.0)",
    )?;
    ensure(
        prim_as_logical_scalar(Sexp::NULL) == RLogical::Na,
        "as.logical(NULL)",
    )?;
    ensure(
        prim_as_int_scalar(Sexp::NULL) == RInteger::NA,
        "as.integer(NULL)",
    )?;
    ensure(
        prim_as_double_scalar(Sexp::NULL) == RDouble::NA,
        "as.double(NULL)",
    )?;
    let empty_lst = prim_list(heap, vec![], None)?;
    let _ = prim_c(heap, &[empty_lst], interner)?;
    let c_lst = prim_c(
        heap,
        &[
            Sexp::raw_byte(RRaw::ZERO),
            Sexp::logical(RLogical::True),
            Sexp::int(RInteger::ONE),
            Sexp::double(RDouble::ONE),
            cplx_v,
            Sexp::str_scalar(InternedStr::Na),
            lst,
            clos,
        ],
        interner,
    )?;
    ensure(prim_typeof(heap, c_lst) == "list", "c list")?;
    ensure(prim_c(heap, &[dead_v], interner).is_err(), "c dead vec err")?;
    let dead_seq_s = Sexp::compact_seq(SeqId::from_zero_index(999).unwrap_or(SeqId::MIN));
    ensure(
        prim_c(heap, &[dead_seq_s], interner).is_err(),
        "c dead seq err",
    )?;
    let (_, huge_seq_s) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 4_000_000_000)?);
    ensure(
        prim_c(heap, &[huge_seq_s], interner).is_err(),
        "c oversized seq err",
    )?;
    ensure(
        prim_unlist(heap, Sexp::NULL, interner)?.is_null(),
        "unlist NULL",
    )?;
    ensure(
        prim_unlist(heap, dead_v, interner).is_err(),
        "unlist dead vec err",
    )?;
    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        prim_c(
            heap,
            &[Sexp::str_scalar(InternedStr::Na), Sexp::int(RInteger::ONE)],
            &mut zero_int,
        )
        .is_err(),
        "c str interner cap err",
    )?;
    for bad_atom in [
        Sexp::logical(RLogical::True),
        Sexp::double(RDouble::ONE),
        Sexp::raw_byte(RRaw::ZERO),
        cplx_v,
    ] {
        ensure(
            prim_c(
                heap,
                &[Sexp::str_scalar(InternedStr::Na), bad_atom],
                &mut zero_int,
            )
            .is_err(),
            "c atom->str interner cap err",
        )?;
    }
    let unl = prim_unlist(heap, lst, interner)?;
    ensure(
        prim_typeof(heap, unl) == "character",
        "unlist coerces to character",
    )
}

/// Tests `names`, `dim`, `dimnames`, `attr`, and `attributes` readers and COW mutators.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all attribute invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_attributes(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    let a_sym = interner.intern("hi")?;
    let (_, s_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let dead_v = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    let bad_s = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };

    ensure(
        prim_names(heap, Sexp::NULL).is_null() && prim_names(heap, dead_v).is_null(),
        "names",
    )?;
    ensure(
        prim_set_names(heap, Sexp::NULL, None).is_err(),
        "names(NULL)<- err",
    )?;
    let named = prim_set_names(heap, s_i32, Some(vec![InternedStr::Present(a_sym)]))?;
    ensure(!prim_names(heap, named).is_null(), "names set")?;
    ensure(
        prim_set_names(heap, named, Some(vec![InternedStr::Na; 10])).is_err(),
        "too many names err",
    )?;
    let cleared_n = prim_set_names(heap, named, None)?;
    ensure(prim_names(heap, cleared_n).is_null(), "names cleared")?;
    for sc in [
        Sexp::int(RInteger::ONE),
        Sexp::double(RDouble::ONE),
        Sexp::logical(RLogical::True),
        Sexp::str_scalar(InternedStr::Na),
        Sexp::raw_byte(RRaw::ZERO),
    ] {
        let _ = prim_set_names(heap, sc, None)?;
    }

    ensure(
        prim_dim(heap, Sexp::NULL).is_null()
            && prim_dim(heap, dead_v).is_null()
            && prim_dim(heap, cleared_n).is_null(),
        "dim(NULL/dead/unattributed)",
    )?;
    ensure(
        prim_set_dim(heap, Sexp::NULL, None).is_err(),
        "set_dim NULL err",
    )?;
    ensure(
        prim_set_dim(heap, cleared_n, Some(vec![])).is_err(),
        "empty dim err",
    )?;
    ensure(
        prim_set_dim(heap, cleared_n, Some(vec![u64::MAX, 2])).is_err(),
        "dim prod ov",
    )?;
    ensure(
        prim_set_dim(heap, cleared_n, Some(vec![2, 2])).is_err(),
        "dim mismatch",
    )?;
    let (_, v4) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 4]));
    let m22 = prim_set_dim(heap, v4, Some(vec![2, 2]))?;
    ensure(!prim_dim(heap, m22).is_null(), "dim [2,2]")?;
    ensure(
        prim_dimnames(heap, Sexp::NULL).is_none() && prim_dimnames(heap, dead_v).is_none(),
        "dimnames None",
    )?;
    ensure(
        prim_set_dimnames(heap, Sexp::NULL, None).is_err(),
        "dimnames NULL err",
    )?;
    ensure(
        prim_set_dimnames(heap, cleared_n, None).is_err(),
        "dimnames on non-array",
    )?;
    ensure(
        prim_set_dimnames(heap, m22, Some(vec![None])).is_err(),
        "dimnames rank err",
    )?;
    ensure(
        prim_set_dimnames(heap, m22, Some(vec![Some(vec![InternedStr::Na]), None])).is_err(),
        "dimnames extent err",
    )?;
    let m22_dn = prim_set_dimnames(
        heap,
        m22,
        Some(vec![
            Some(vec![InternedStr::Present(a_sym), InternedStr::Na]),
            None,
        ]),
    )?;
    ensure(prim_dimnames(heap, m22_dn).is_some(), "dimnames read")?;
    let m22_dn_cleared = prim_set_dimnames(heap, m22_dn, None)?;
    let stripped_d = prim_set_dim(heap, m22_dn_cleared, None)?;
    ensure(
        prim_attributes(heap, stripped_d).is_none(),
        "attributes empty after strip",
    )?;
    ensure(
        prim_attributes(heap, dead_v).is_none() && prim_attributes(heap, bad_s).is_none(),
        "attrs dead/bad",
    )?;
    ensure(prim_dimnames(heap, bad_s).is_none(), "dimnames bad_s")?;

    let k_sym = interner.intern("tag_k")?;
    ensure(
        prim_attr(heap, stripped_d, k_sym).is_null()
            && prim_attr(heap, Sexp::NULL, k_sym).is_null()
            && prim_attr(heap, dead_v, k_sym).is_null(),
        "missing/NULL/dead attr",
    )?;
    ensure(
        prim_set_attr(heap, Sexp::NULL, k_sym, Sexp::NULL).is_err(),
        "set_attr NULL err",
    )?;
    let with_a = prim_set_attr(heap, stripped_d, k_sym, Sexp::int(RInteger::ONE))?;
    let with_a2 = prim_set_attr(heap, with_a, k_sym, Sexp::int(RInteger::ZERO))?;
    ensure(
        prim_attr(heap, with_a2, k_sym) == Sexp::int(RInteger::ZERO),
        "attr read",
    )?;
    ensure(
        prim_attributes(heap, with_a2).is_some(),
        "attributes non-empty",
    )?;
    let no_a = prim_set_attr(heap, with_a2, k_sym, Sexp::NULL)?;
    ensure(
        prim_attr(heap, no_a, k_sym).is_null() && prim_attributes(heap, Sexp::NULL).is_none(),
        "attr removed",
    )
}

/// Tests `match`, `unique`, `duplicated`, `sort`, `order`, `paste`, `sprintf`, and `sub`/`gsub`/`grep`.
///
/// # Returns
/// `Ok(())` when all search, ordering, string, and regex primitives pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_search_and_strings() -> RookResult<()> {
    let tbl = [RDouble::NA, RDouble::NAN, RDouble::ONE, RDouble::ONE];
    let m = prim_match_keys(
        &[RDouble::NAN, RDouble::NA, RDouble::ZERO],
        &tbl,
        RInteger::NA,
    );
    ensure(
        m == vec![
            RInteger::from_raw_abi(2),
            RInteger::from_raw_abi(1),
            RInteger::NA,
        ],
        "match distinguishes NA_real_ from NaN",
    )?;
    ensure(
        prim_unique(&tbl).len() == 3,
        "unique keeps NA_real_ and NaN distinct",
    )?;
    ensure(
        prim_duplicated(&tbl)
            == vec![
                RLogical::False,
                RLogical::False,
                RLogical::False,
                RLogical::True,
            ],
        "duplicated",
    )?;

    let uns = [
        RDouble::from_f64(3.0),
        RDouble::NA,
        RDouble::from_f64(1.0),
        RDouble::from_f64(1.0),
    ];
    ensure(
        prim_sort_doubles(&uns, false, None).len() == 3,
        "sort drops NA + preserves ties",
    )?;
    ensure(
        prim_sort_doubles(&uns, true, Some(true)).last() == Some(&RDouble::NA),
        "na.last=TRUE",
    )?;
    ensure(
        prim_sort_doubles(&uns, false, Some(false)).first() == Some(&RDouble::NA),
        "na.last=FALSE",
    )?;
    ensure(
        prim_order_doubles(&uns, false, Some(true)).len() == 4,
        "order",
    )?;

    ensure(prim_paste(&[], " ", None).is_empty(), "paste empty")?;
    ensure(
        prim_paste(&[vec![]], " ", Some(",")) == vec![String::new()],
        "paste empty collapse",
    )?;
    ensure(
        prim_paste(
            &[vec!["a".to_owned(), "b".to_owned()], vec!["1".to_owned()]],
            "-",
            None,
        ) == vec!["a-1".to_owned(), "b-1".to_owned()],
        "paste recycled",
    )?;
    ensure(
        prim_paste(&[vec!["x".to_owned(), "y".to_owned()]], "", Some("|"))
            == vec!["x|y".to_owned()],
        "paste collapse",
    )?;

    let sp = prim_sprintf(
        "val=%d pct=100%% pi=%.2f default=%f name=%s",
        &[
            SprintfArg::Int(7),
            SprintfArg::Float(core::f64::consts::PI),
            SprintfArg::Float(1.5),
            SprintfArg::Str("rook".to_owned()),
        ],
    )?;
    ensure(
        sp.contains("val=7 pct=100% pi=3.14") && sp.ends_with("name=rook"),
        "sprintf",
    )?;
    ensure(prim_sprintf("%", &[]).is_err(), "unterminated %")?;
    ensure(prim_sprintf("%d", &[]).is_err(), "missing arg")?;
    ensure(
        prim_sprintf("%q", &[SprintfArg::Int(1)]).is_err(),
        "bad spec",
    )?;

    let rx_in = [Some("aba".to_owned()), None, Some("xyz".to_owned())];
    ensure(
        prim_sub("a", "Z", &rx_in)? == vec![Some("Zba".to_owned()), None, Some("xyz".to_owned())],
        "sub",
    )?;
    ensure(
        prim_gsub("a", "Z", &rx_in)? == vec![Some("ZbZ".to_owned()), None, Some("xyz".to_owned())],
        "gsub",
    )?;
    ensure(prim_grep("a", &rx_in)? == vec![RInteger::ONE], "grep")?;
    ensure(prim_sub("[", "", &rx_in).is_err(), "bad sub regex")?;
    ensure(prim_gsub("[", "", &rx_in).is_err(), "bad gsub regex")?;
    ensure(prim_grep("[", &rx_in).is_err(), "bad grep regex")
}

/// Tests `format_r_double`, `prim_print`, `prim_str`, and `prim_dput` across all `Sexp` domains.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all formatting and deparsing primitives succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_deparsing(heap: &mut RtHeap, interner: &mut SymbolInterner) -> RookResult<()> {
    ensure(format_r_double(RDouble::NA) == "NA", "fmt NA")?;
    ensure(format_r_double(RDouble::NAN) == "NaN", "fmt NaN")?;
    ensure(format_r_double(RDouble::POS_INF) == "Inf", "fmt Inf")?;
    ensure(format_r_double(RDouble::NEG_INF) == "-Inf", "fmt -Inf")?;
    ensure(format_r_double(RDouble::from_f64(-0.0)) == "-0", "fmt -0.0")?;
    ensure(format_r_double(RDouble::ZERO) == "0", "fmt +0.0")?;

    let q_sym = interner.intern("a\"b\\c")?;
    let (_, s1) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let (_, s2) = heap.alloc_seq(CompactSeqDesc::seq_int(1, 5, 2)?);
    let dead_seq = Sexp::compact_seq(SeqId::from_zero_index(999).unwrap_or(SeqId::MIN));
    let dead_vec = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    let (_, empty_int) = heap.alloc_vec(VecData::Int(vec![]));
    let (_, v_log) = heap.alloc_vec(VecData::Logical(vec![RLogical::True, RLogical::False]));
    let (_, v_int) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE, RInteger::NA]));
    let (_, v_dbl) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE, RDouble::NA]));
    let (_, v_cplx) = heap.alloc_vec(VecData::Complex(vec![RComplex::from_f64_pair(1.0, 2.0)]));
    let (_, v_raw) = heap.alloc_vec(VecData::Raw(vec![RRaw::new(0x2a)]));
    let (_, v_chr) = heap.alloc_vec(VecData::Character(vec![
        InternedStr::Present(q_sym),
        InternedStr::Na,
    ]));
    let v_lst = prim_list(heap, vec![Sexp::int(RInteger::ONE)], None)?;
    let pid = heap.promises.alloc(1, heap.envs.global_env);
    let (_, clos) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    let bad_s = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };

    for v in [
        bad_s,
        Sexp::NULL,
        Sexp::logical(RLogical::True),
        Sexp::int(RInteger::ONE),
        Sexp::int(RInteger::NA),
        Sexp::double(RDouble::ONE),
        Sexp::raw_byte(RRaw::new(7)),
        Sexp::str_scalar(InternedStr::Na),
        Sexp::str_scalar(InternedStr::Present(q_sym)),
        s1,
        s2,
        dead_seq,
        dead_vec,
        empty_int,
        v_log,
        v_int,
        v_dbl,
        v_cplx,
        v_raw,
        v_chr,
        v_lst,
        Sexp::environment(heap.envs.global_env),
        Sexp::promise(pid),
        clos,
        Sexp::s4_object(S4ObjId::MIN),
    ] {
        ensure(!prim_print(heap, v, interner).is_empty(), "print non-empty")?;
        ensure(!prim_str(heap, v, interner).is_empty(), "str non-empty")?;
        ensure(!prim_dput(heap, v, interner).is_empty(), "dput non-empty")?;
    }
    Ok(())
}

/// Verifies `Accelerate` BLAS `matmul`/`crossprod`/`tcrossprod` and `solve`/`chol`/`qr`/`eigen`/`svd`.
///
/// # Returns
/// `Ok(())` when all linear algebra routines and decompositions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn linalg_accelerate_blas_and_decompositions_are_accurate() -> RookResult<()> {
    verify_linalg_blas_and_solvers()?;
    verify_linalg_decompositions()
}

/// Tests `DenseMatrix`, `matmul`, `crossprod`, `tcrossprod`, `solve`, `invert`, `det`, and `backsolve`.
///
/// # Returns
/// `Ok(())` when all BLAS and linear solver operations pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_linalg_blas_and_solvers() -> RookResult<()> {
    ensure(
        DenseMatrix::new(usize::MAX, 2, vec![]).is_err(),
        "dim mul overflow",
    )?;
    ensure(DenseMatrix::new(2, 2, vec![1.0]).is_err(), "len mismatch")?;

    let mut a = DenseMatrix::new(2, 2, vec![4.0, 1.0, 2.0, 3.0])?;
    a.set(99, 99, 1.0);
    let b = DenseMatrix::new(2, 1, vec![9.0, 7.0])?;
    let x = solve(&a, &b)?;
    let ax = matmul(&a, &x)?;
    ensure(
        (ax.get(0, 0) - 9.0).abs() < 1e-12 && (ax.get(1, 0) - 7.0).abs() < 1e-12,
        "solve Ax=b",
    )?;

    let a_inv = invert(&a)?;
    let id = matmul(&a_inv, &a)?;
    ensure(
        (id.get(0, 0) - 1.0).abs() < 1e-12 && id.get(0, 1).abs() < 1e-12,
        "invert",
    )?;
    ensure((det(&a)? - 10.0).abs() < 1e-12, "det == 10")?;

    let swap_m = DenseMatrix::new(2, 2, vec![0.0, 2.0, 1.0, 3.0])?;
    ensure(
        (det(&swap_m)? - (-2.0)).abs() < 1e-12,
        "det with pivot swap",
    )?;

    let sing = DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?;
    ensure(
        det(&sing)?.abs() < 1e-12 && solve(&sing, &b).is_err(),
        "singular",
    )?;
    ensure(
        solve(&a, &DenseMatrix::zeros(3, 1)).is_err(),
        "solve non-conformable",
    )?;
    ensure(
        solve(&DenseMatrix::zeros(2, 3), &b).is_err(),
        "solve non-square",
    )?;
    ensure(
        invert(&DenseMatrix::zeros(2, 3)).is_err(),
        "invert non-square",
    )?;
    ensure(det(&DenseMatrix::zeros(0, 0)).is_err(), "0x0 det")?;
    ensure(det(&DenseMatrix::zeros(2, 3)).is_err(), "non-square det")?;

    let upper = DenseMatrix::new(2, 2, vec![2.0, 0.0, 3.0, 4.0])?;
    let bs = backsolve(&upper, &[11.0, 8.0])?;
    ensure(
        bs.first().is_some_and(|&v| (v - 2.5).abs() < 1e-12),
        "backsolve",
    )?;
    ensure(
        backsolve(&DenseMatrix::zeros(2, 3), &[1.0, 2.0]).is_err(),
        "backsolve non-square",
    )?;
    ensure(backsolve(&upper, &[1.0]).is_err(), "backsolve dim err")?;
    ensure(
        backsolve(&DenseMatrix::zeros(2, 2), &[1.0, 1.0]).is_err(),
        "backsolve singular",
    )?;

    let cp = crossprod(&a, &a)?;
    let tcp = tcrossprod(&a, &a)?;
    ensure(cp.rows == 2 && tcp.rows == 2, "crossprod/tcrossprod")?;
    ensure(
        matmul(&DenseMatrix::zeros(0, 2), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty matmul",
    )?;
    ensure(
        crossprod(&DenseMatrix::zeros(2, 0), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty cp",
    )?;
    ensure(
        tcrossprod(&DenseMatrix::zeros(0, 2), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty tcp",
    )?;
    ensure(matmul(&a, &DenseMatrix::zeros(3, 1)).is_err(), "bad matmul")?;
    ensure(crossprod(&a, &DenseMatrix::zeros(3, 1)).is_err(), "bad cp")?;
    ensure(
        tcrossprod(&a, &DenseMatrix::zeros(1, 3)).is_err(),
        "bad tcp",
    )?;

    let na_f = RDouble::NA.to_f64();
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, na_f, 0.0, 1.0])?;
    let prod_na = matmul(&na_mat, &a)?;
    let _ = crossprod(&na_mat, &a)?;
    let _ = tcrossprod(&na_mat, &a)?;
    ensure(
        RDouble::from_raw_bits(prod_na.get(1, 0).to_bits()).is_na_real(),
        "NA_real_ preserved in matmul!",
    )?;
    ensure(det(&na_mat).is_err(), "det NA err")?;
    ensure(solve(&na_mat, &b).is_err(), "solve coef NA err")?;
    ensure(
        solve(&a, &DenseMatrix::new(2, 1, vec![na_f, 1.0])?).is_err(),
        "solve rhs NA err",
    )?;
    ensure(backsolve(&na_mat, &[1.0, 1.0]).is_err(), "backsolve NA err")?;

    // Verify clean_room_tiled_dgemm_finite across multi-block (99x259 * 259x131 > MC=96, KC=256, NC=128),
    // prime (37x53 * 53x29), and skinny/tall (1x64 * 64x1) shapes + all four transpose modes!
    for (m_rows, k_dim, n_cols) in [(99_usize, 259_usize, 131_usize), (37, 53, 29), (1, 64, 1)] {
        let lhs_big = DenseMatrix::new(
            m_rows,
            k_dim,
            (0..m_rows.saturating_mul(k_dim))
                .map(|i| {
                    f64::from(u16::try_from(i.checked_rem(17).unwrap_or(0)).unwrap_or(0))
                        .mul_add(0.25, -1.5)
                })
                .collect(),
        )?;
        let rhs_big = DenseMatrix::new(
            k_dim,
            n_cols,
            (0..k_dim.saturating_mul(n_cols))
                .map(|i| {
                    f64::from(u16::try_from(i.checked_rem(13).unwrap_or(0)).unwrap_or(0))
                        .mul_add(0.5, -2.0)
                })
                .collect(),
        )?;
        let ref_nn = matmul(&lhs_big, &rhs_big)?;
        let prod_direct = rook_rt::clean_room_tiled_dgemm_finite(&lhs_big, false, &rhs_big, false);
        let prod_left_tr =
            rook_rt::clean_room_tiled_dgemm_finite(&lhs_big.transpose(), true, &rhs_big, false);
        let prod_right_tr =
            rook_rt::clean_room_tiled_dgemm_finite(&lhs_big, false, &rhs_big.transpose(), true);
        let prod_both_tr = rook_rt::clean_room_tiled_dgemm_finite(
            &lhs_big.transpose(),
            true,
            &rhs_big.transpose(),
            true,
        );
        for (r_chk, c_chk) in [
            (0, 0),
            (m_rows / 2, n_cols / 2),
            (m_rows.saturating_sub(1), n_cols.saturating_sub(1)),
        ] {
            let exp = ref_nn.get(r_chk, c_chk);
            ensure(
                (prod_direct.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_left_tr.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_right_tr.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_both_tr.get(r_chk, c_chk) - exp).abs() < 1e-9,
                "clean_room_tiled_dgemm_finite matches reference across all transpose & remainder tiles",
            )?;
        }
    }

    let ext_blas = rook_rt::ExternalCblasProvider::new(mock_cblas_dgemm_entry);
    let ext_direct = ext_blas.gemm_finite(&a, false, &a, false);
    let ext_both_t = ext_blas.gemm_finite(&a, true, &a, true);
    ensure(
        ext_direct.rows == 2 && ext_both_t.cols == 2 && (ext_direct.get(0, 0) - 18.0).abs() < 1e-12,
        "ExternalCblasProvider gemm_finite",
    )
}

/// Pure-Rust `extern "C"` `cblas_dgemm` test shim exercising [`rook_rt::ExternalCblasProvider`].
///
/// # Arguments
/// * `_order` - `CBLAS` storage order (`102`).
/// * `trans_a` - `112` when `A` is transposed, `111` otherwise.
/// * `trans_b` - `112` when `B` is transposed, `111` otherwise.
/// * `rows_m` - Output row count.
/// * `cols_n` - Output column count.
/// * `inner_k` - Shared inner dimension.
/// * `alpha` - Product scalar multiplier.
/// * `lhs_ptr` - Column-major `A` buffer pointer.
/// * `lda` - Leading dimension of `A`.
/// * `rhs_ptr` - Column-major `B` buffer pointer.
/// * `ldb` - Leading dimension of `B`.
/// * `beta` - Accumulator scalar multiplier.
/// * `out_ptr` - Column-major output `C` buffer pointer.
/// * `ldc` - Leading dimension of `C`.
///
/// # Safety
/// Caller guarantees `lhs_ptr`, `rhs_ptr`, and `out_ptr` reference valid column-major buffers.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn mock_cblas_dgemm_entry(
    _order: i32,
    trans_a: i32,
    trans_b: i32,
    rows_m: i32,
    cols_n: i32,
    inner_k: i32,
    alpha: f64,
    lhs_ptr: *const f64,
    lda: i32,
    rhs_ptr: *const f64,
    ldb: i32,
    beta: f64,
    out_ptr: *mut f64,
    ldc: i32,
) {
    let row_cnt = usize::try_from(rows_m).unwrap_or(0);
    let col_cnt = usize::try_from(cols_n).unwrap_or(0);
    let shared_cnt = usize::try_from(inner_k).unwrap_or(0);
    let stride_lhs = usize::try_from(lda).unwrap_or(1);
    let stride_rhs = usize::try_from(ldb).unwrap_or(1);
    let stride_out = usize::try_from(ldc).unwrap_or(1);
    for col in 0..col_cnt {
        for row in 0..row_cnt {
            let mut sum = 0.0_f64;
            for step in 0..shared_cnt {
                let lhs_off = if trans_a == 112 {
                    row.saturating_mul(stride_lhs).saturating_add(step)
                } else {
                    step.saturating_mul(stride_lhs).saturating_add(row)
                };
                let rhs_off = if trans_b == 112 {
                    step.saturating_mul(stride_rhs).saturating_add(col)
                } else {
                    col.saturating_mul(stride_rhs).saturating_add(step)
                };
                // SAFETY: `lhs_off` lies within caller-validated `A` extent.
                let av = unsafe { *lhs_ptr.add(lhs_off) };
                // SAFETY: `rhs_off` lies within caller-validated `B` extent.
                let bv = unsafe { *rhs_ptr.add(rhs_off) };
                sum = av.mul_add(bv, sum);
            }
            let out_off = col.saturating_mul(stride_out).saturating_add(row);
            // SAFETY: `out_off` lies within caller-validated mutable `C` extent.
            unsafe {
                let prev = *out_ptr.add(out_off);
                *out_ptr.add(out_off) = alpha.mul_add(sum, beta * prev);
            }
        }
    }
}

/// Tests `chol`, `qr`, `eigen_symmetric`, and `svd` matrix decompositions and error paths.
///
/// # Returns
/// `Ok(())` when all matrix factorizations reconstruct accurately.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_linalg_decompositions() -> RookResult<()> {
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    ensure(chol(&DenseMatrix::zeros(2, 3)).is_err(), "chol non-square")?;
    ensure(chol(&na_mat).is_err(), "chol NA err")?;
    ensure(
        qr(&DenseMatrix::zeros(2, 0)).is_err() && qr(&na_mat).is_err(),
        "qr 2x0 & NA err",
    )?;
    ensure(
        eigen_symmetric(&DenseMatrix::zeros(2, 3)).is_err(),
        "eigen non-square",
    )?;
    ensure(svd(&DenseMatrix::zeros(2, 0)).is_err(), "svd 2x0 err")?;

    let spd = DenseMatrix::new(2, 2, vec![4.0, 2.0, 2.0, 5.0])?;
    let r_ch = chol(&spd)?;
    let recon_ch = crossprod(&r_ch, &r_ch)?;
    ensure(
        (recon_ch.get(0, 0) - 4.0).abs() < 1e-12 && (recon_ch.get(1, 1) - 5.0).abs() < 1e-12,
        "chol",
    )?;
    ensure(
        chol(&DenseMatrix::new(2, 2, vec![-1.0, 0.0, 0.0, 1.0])?).is_err(),
        "non-PD chol err",
    )?;

    ensure(qr(&DenseMatrix::zeros(0, 2)).is_err(), "empty qr err")?;
    let tall = DenseMatrix::new(3, 2, vec![1.0, 2.0, 2.0, -1.0, 0.0, 2.0])?;
    let qf = qr(&tall)?;
    let recon_qr = matmul(&qf.q, &qf.r)?;
    ensure(
        qf.rank == 2 && (recon_qr.get(0, 0) - 1.0).abs() < 1e-12,
        "QR tall",
    )?;
    let zero_col = DenseMatrix::new(2, 2, vec![0.0, 0.0, 0.0, 3.0])?;
    ensure(qr(&zero_col)?.rank <= 1, "QR zero column")?;
    let e1_col = DenseMatrix::new(2, 2, vec![-2.0, 0.0, 1.0, 3.0])?;
    ensure(qr(&e1_col)?.rank == 2, "QR x0 < 0 branch")?;

    let sym3_sparse = DenseMatrix::new(3, 3, vec![4.0, 0.0, 1.0, 0.0, 3.0, 0.0, 1.0, 0.0, 2.0])?;
    let _ = eigen_symmetric(&sym3_sparse)?;
    let sym3 = DenseMatrix::new(3, 3, vec![6.0, 2.0, -1.0, 2.0, 3.0, 1.0, -1.0, 1.0, 5.0])?;
    let eg = eigen_symmetric(&sym3)?;
    let mut diag_e = DenseMatrix::zeros(3, 3);
    for (idx, &ev) in eg.values.iter().enumerate() {
        diag_e.set(idx, idx, ev);
    }
    let recon_eg = matmul(&matmul(&eg.vectors, &diag_e)?, &eg.vectors.transpose())?;
    ensure((recon_eg.get(0, 0) - 6.0).abs() < 1e-10, "3x3 Jacobi eigen")?;

    ensure(svd(&DenseMatrix::zeros(0, 2)).is_err(), "empty svd err")?;
    ensure(svd(&na_mat).is_err(), "NA svd err")?;
    ensure(
        eigen_symmetric(&DenseMatrix::new(2, 2, vec![1.0, f64::INFINITY, 0.0, 1.0])?).is_err(),
        "Inf eigen",
    )?;

    let sv_tall = svd(&tall)?;
    ensure(sv_tall.d.len() == 2, "svd tall")?;
    let sv_wide = svd(&tall.transpose())?;
    ensure(sv_wide.d.len() == 2, "svd wide")?;
    let rank_def = DenseMatrix::new(3, 2, vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?;
    let sv_def = svd(&rank_def)?;
    ensure(
        sv_def.u.rows == 3 && sv_def.u.cols == 2,
        "svd rank-deficient completion",
    )
}

/// Dummy `extern "C"` entrypoint used to populate non-null `NativeKernelDescriptor::fn_ptr` in tests.
///
/// # Arguments
/// * `x` - Input `i32` lane.
///
/// # Returns
/// `x + 1`.
const extern "C" fn sample_native_kernel_entry(x: i32) -> i32 {
    x.saturating_add(1)
}

/// Exercises every method, ABI tag, descriptor validation branch, and thread-local buffer runtime
/// helper in `rook_rt::native_kernel`.
///
/// # Returns
/// `Ok(())` when all native kernel descriptor and buffer invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn native_kernel_descriptors_and_c_abi_vector_runtime_cover_all_branches() -> RookResult<()> {
    use rook_rt::abi::{
        KernelId, NativeKernelDescriptor, NativeKernelFn, NativeKernelSig, NativeParamAbi,
        NativeRetAbi, alloc_f64_kernel_buf_from_rdouble, rook_rt_alloc_vec, rook_rt_buf_len,
        rook_rt_ensure_unique, rook_rt_fill_zero, rook_rt_matmul_blas, rook_rt_release,
        rook_rt_retain, take_f64_kernel_buf_to_rdouble,
    };

    let kid = KernelId::from_raw(7);
    ensure(
        kid.raw() == 7 && kid.index() == 7 && kid.to_string() == "kernel#7",
        "KernelId accessors and Display",
    )?;

    for (idx, p) in [
        (0_u8, NativeParamAbi::SexpVal),
        (1_u8, NativeParamAbi::I32),
        (2_u8, NativeParamAbi::F64),
        (3_u8, NativeParamAbi::F64SliceMut),
        (4_u8, NativeParamAbi::F64SliceRef),
        (5_u8, NativeParamAbi::LenU64),
    ] {
        ensure(
            p.tag() == idx && NativeParamAbi::from_tag(idx) == Some(p),
            "NativeParamAbi tag round-trip",
        )?;
    }
    ensure(
        NativeParamAbi::from_tag(6).is_none(),
        "unknown NativeParamAbi tag",
    )?;

    for (idx, r) in [
        (0_u8, NativeRetAbi::SexpVal),
        (1_u8, NativeRetAbi::I32),
        (2_u8, NativeRetAbi::F64),
        (3_u8, NativeRetAbi::F64SliceMut),
        (4_u8, NativeRetAbi::F64SliceRef),
        (5_u8, NativeRetAbi::LenU64),
    ] {
        ensure(
            r.tag() == idx && NativeRetAbi::from_tag(idx) == Some(r),
            "NativeRetAbi tag round-trip",
        )?;
    }
    ensure(
        NativeRetAbi::from_tag(99).is_none(),
        "unknown NativeRetAbi tag",
    )?;

    let sig_a = NativeKernelSig::new(vec![NativeParamAbi::I32], NativeRetAbi::I32);
    let sig_b = NativeKernelSig::new(vec![NativeParamAbi::F64], NativeRetAbi::F64);
    ensure(
        sig_a.sig_hash() != sig_b.sig_hash(),
        "distinct kernel signatures hash distinctly",
    )?;

    let fn_ptr = NativeKernelFn::I32Unary(sample_native_kernel_entry).raw_ptr();
    let sym_bytes = b"inc_one";
    let bad_utf8 = [0xFF_u8, 0xFE_u8];

    let d_null_fn = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: u64::try_from(sym_bytes.len()).unwrap_or(0),
        fn_ptr: core::ptr::null(),
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    let d_null_sym = NativeKernelDescriptor {
        symbol_name_ptr: core::ptr::null(),
        symbol_name_len: 3,
        fn_ptr,
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    let d_zero_len = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: 0,
        fn_ptr,
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    let d_bad_utf8 = NativeKernelDescriptor {
        symbol_name_ptr: bad_utf8.as_ptr(),
        symbol_name_len: u64::try_from(bad_utf8.len()).unwrap_or(0),
        fn_ptr,
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    let d_huge_len = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: u64::MAX,
        fn_ptr,
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    let d_ok = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: u64::try_from(sym_bytes.len()).unwrap_or(0),
        fn_ptr,
        arity: 1,
        sig_hash: sig_a.sig_hash(),
        required_base_epoch: 0,
    };
    // SAFETY: All non-null `symbol_name_ptr` slices reference local stack byte arrays of `symbol_name_len`
    // (or `u64::MAX`, which `to_owned_entry` rejects before forming a slice).
    let (e1, e2, e3, e4, e_huge, e5) = unsafe {
        (
            d_null_fn.to_owned_entry(),
            d_null_sym.to_owned_entry(),
            d_zero_len.to_owned_entry(),
            d_bad_utf8.to_owned_entry(),
            d_huge_len.to_owned_entry(),
            d_ok.to_owned_entry(),
        )
    };
    ensure(
        e_huge.is_none()
            && rook_rt::native_kernel_descriptor_size(rook_core::PointerWidth::Bits32) == 40
            && rook_rt::native_kernel_descriptor_size(rook_core::PointerWidth::Bits64) == 48
            && rook_rt::try_words_for_kernel_buf(16, 1, rook_core::PointerWidth::Bits32)? == 2
            && rook_rt::try_words_for_kernel_buf(16, 3, rook_core::PointerWidth::Bits32)? == 8
            && rook_rt::try_words_for_kernel_buf(500_000_000, 5, rook_core::PointerWidth::Bits32)
                .is_err()
            && rook_rt::abi::rook_rt_alloc_vec(i64::MAX, 5, true).is_null(),
        "32/64-bit NativeKernelDescriptor size and kernel buffer overflow checks",
    )?;
    ensure(
        e1.is_none()
            && e2.is_none()
            && e3.is_none()
            && e4.is_none()
            && e5.as_ref().is_some_and(|e| e.symbol_name == "inc_one"),
        "NativeKernelDescriptor::to_owned_entry validates all fields",
    )?;

    // Allocate across all element codes (`1`, `2`, `3`, `4`, `5`) and negative/zero lengths
    for (len, code) in [(-3_i64, 1_i32), (0, 2), (5, 3), (3, 4), (4, 5)] {
        let p = rook_rt_alloc_vec(len, code, true);
        ensure(!p.is_null(), "rook_rt_alloc_vec non-null")?;
        ensure(
            rook_rt_buf_len(p) == len.max(0),
            "rook_rt_buf_len matches clamped len",
        )?;
        rook_rt_fill_zero(p);
        rook_rt_release(p);
    }

    let mut scratch_byte = 7_u8;
    let unknown_ptr = core::ptr::addr_of_mut!(scratch_byte);
    ensure(
        rook_rt_buf_len(core::ptr::null_mut()) == 0 && rook_rt_buf_len(unknown_ptr) == 0,
        "null and unknown pointers have buf_len 0",
    )?;
    rook_rt_fill_zero(core::ptr::null_mut());
    rook_rt_fill_zero(unknown_ptr);
    rook_rt_retain(core::ptr::null_mut());
    rook_rt_retain(unknown_ptr);
    rook_rt_release(core::ptr::null_mut());
    rook_rt_release(unknown_ptr);
    ensure(
        rook_rt_ensure_unique(core::ptr::null_mut()).is_null()
            && rook_rt_ensure_unique(unknown_ptr) == unknown_ptr,
        "ensure_unique preserves null and unknown pointers",
    )?;

    // COW unique vs shared buffer splitting
    let p_base =
        alloc_f64_kernel_buf_from_rdouble(&[RDouble::from_f64(2.0), RDouble::from_f64(4.0)], true);
    let p_same = rook_rt_ensure_unique(p_base);
    ensure(p_same == p_base, "unique buffer stays in place")?;
    rook_rt_retain(p_base);
    let p_split = rook_rt_ensure_unique(p_base);
    ensure(p_split != p_base, "shared buffer clones on ensure_unique")?;
    rook_rt_retain(p_split);
    rook_rt_release(p_split);
    let out_split = take_f64_kernel_buf_to_rdouble(p_split);
    let out_base = take_f64_kernel_buf_to_rdouble(p_base);
    ensure(
        out_split.is_some_and(|(v, no_na)| v.len() == 2 && no_na)
            && out_base.is_some_and(|(v, no_na)| v.len() == 2 && no_na),
        "both COW split buffers retain elements",
    )?;

    let p_empty = alloc_f64_kernel_buf_from_rdouble(&[], false);
    ensure(
        take_f64_kernel_buf_to_rdouble(p_empty).is_some_and(|(v, no_na)| v.is_empty() && !no_na)
            && take_f64_kernel_buf_to_rdouble(core::ptr::null_mut()).is_none()
            && take_f64_kernel_buf_to_rdouble(unknown_ptr).is_none(),
        "empty, null, and unknown take_f64_kernel_buf_to_rdouble branches",
    )?;

    // `rook_rt_matmul_blas` guard & success branches
    let m_zero = rook_rt_alloc_vec(0, 5, true);
    let m_nonsq =
        alloc_f64_kernel_buf_from_rdouble(&[RDouble::ONE, RDouble::ONE, RDouble::ONE], true);
    let m_2x2_a = alloc_f64_kernel_buf_from_rdouble(
        &[
            RDouble::from_f64(1.0),
            RDouble::from_f64(2.0),
            RDouble::from_f64(3.0),
            RDouble::from_f64(4.0),
        ],
        true,
    );
    let m_2x2_b = alloc_f64_kernel_buf_from_rdouble(
        &[
            RDouble::from_f64(1.0),
            RDouble::from_f64(0.0),
            RDouble::from_f64(0.0),
            RDouble::from_f64(1.0),
        ],
        false,
    );
    ensure(
        rook_rt_matmul_blas(core::ptr::null_mut(), m_2x2_a).is_null()
            && rook_rt_matmul_blas(m_2x2_a, core::ptr::null_mut()) == m_2x2_a
            && rook_rt_matmul_blas(unknown_ptr, m_2x2_a) == unknown_ptr
            && rook_rt_matmul_blas(m_2x2_a, unknown_ptr) == m_2x2_a
            && rook_rt_matmul_blas(m_zero, m_zero) == m_zero
            && rook_rt_matmul_blas(m_2x2_a, m_nonsq) == m_2x2_a
            && rook_rt_matmul_blas(m_nonsq, m_nonsq) == m_nonsq,
        "matmul_blas guard fallbacks",
    )?;
    let m_prod_both_ok = rook_rt_matmul_blas(m_2x2_a, m_2x2_a);
    let _ = take_f64_kernel_buf_to_rdouble(m_prod_both_ok);
    let m_prod_lhs_na = rook_rt_matmul_blas(m_2x2_b, m_2x2_a);
    let _ = take_f64_kernel_buf_to_rdouble(m_prod_lhs_na);
    let m_prod = rook_rt_matmul_blas(m_2x2_a, m_2x2_b);
    let prod_vals = take_f64_kernel_buf_to_rdouble(m_prod);
    rook_rt_release(m_zero);
    rook_rt_release(m_nonsq);
    rook_rt_release(m_2x2_a);
    rook_rt_release(m_2x2_b);
    ensure(
        prod_vals.is_some_and(|(v, no_na)| {
            !no_na && v.len() == 4 && (v.first().map_or(0.0, |d| d.to_f64()) - 1.0).abs() < 1e-12
        }),
        "2x2 matmul_blas computes identity product",
    )
}
