// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for `rook-rt-core` `S3`/`S4` OOP dispatch and native C-ABI kernel buffers.

use rook_core::{InternedStr, PointerWidth, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::{
    KernelId, NativeKernelDescriptor, NativeKernelFn, NativeKernelSig, NativeParamAbi,
    NativeRetAbi, alloc_f64_kernel_buf_from_rdouble, rook_rt_alloc_vec, rook_rt_buf_len,
    rook_rt_ensure_unique, rook_rt_fill_zero, rook_rt_matmul_blas, rook_rt_release, rook_rt_retain,
    take_f64_kernel_buf_to_rdouble,
};
use rook_rt_core::oop::{
    effective_classes, inherits_class, is_s4_sexp, old_class, set_s3_class, unclass_sexp,
};
use rook_rt_core::{
    ClosureId, CompactSeqDesc, OpsDoubleDispatch, RtHeap, S3Group, S3Registry, S4ObjId, S4Registry,
    Sexp, SexpTag, VecData, VecFlags, VecId, native_kernel_descriptor_size,
    try_words_for_kernel_buf,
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
    verify_s3_implicit_scalar_and_handle_classes(&mut heap, &interner)?;
    verify_s3_matrix_and_explicit_class_mutations(&mut heap, &mut interner)?;
    verify_s3_usemethod_and_nextmethod_chains(&mut heap)?;
    verify_s3_group_generics_and_ops_double_dispatch(&mut heap)
}

/// Tests `S3Group::classify` and `effective_classes` across scalar, compact-sequence, and handle tags.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all scalar and handle implicit `S3` classes match R 4.x.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_implicit_scalar_and_handle_classes(
    heap: &mut RtHeap,
    interner: &SymbolInterner,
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
        old_class(heap, Sexp::NULL, interner).is_none()
            && effective_classes(heap, bad_sexp, interner) == vec!["NULL"]
            && effective_classes(heap, Sexp::NULL, interner) == vec!["NULL"]
            && effective_classes(heap, Sexp::logical(RLogical::True), interner) == vec!["logical"]
            && effective_classes(heap, Sexp::int(RInteger::ONE), interner)
                == vec!["integer", "numeric"]
            && effective_classes(heap, Sexp::double(RDouble::ONE), interner) == vec!["numeric"]
            && effective_classes(heap, Sexp::raw_byte(RRaw::ZERO), interner) == vec!["raw"]
            && effective_classes(heap, Sexp::str_scalar(InternedStr::Na), interner)
                == vec!["character"],
        "scalar effective_classes",
    )?;

    let (_, seq_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 5)?);
    let (_, seq_i64) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?);
    let pid = heap.promises.alloc(1, heap.envs.global_env);
    let (_, clos1) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    ensure(
        effective_classes(heap, seq_i32, interner) == vec!["integer", "numeric"]
            && effective_classes(heap, seq_i64, interner) == vec!["numeric"]
            && effective_classes(heap, Sexp::environment(heap.envs.global_env), interner)
                == vec!["environment"]
            && effective_classes(heap, Sexp::promise(pid), interner) == vec!["promise"]
            && effective_classes(heap, clos1, interner) == vec!["function"]
            && effective_classes(heap, Sexp::s4_object(S4ObjId::MIN), interner) == vec!["S4"],
        "handle effective_classes",
    )
}

/// Tests `effective_classes` across vectors/matrices/arrays and `set_s3_class` / `unclass_sexp`.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when vector/matrix class queries and mutations pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_matrix_and_explicit_class_mutations(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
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

    let (mvec_id, mvec) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE; 6]));
    {
        let slot = heap.vec_slot_mut(mvec_id)?;
        slot.attrs.dim = Some(vec![2, 3]);
        slot.sync_header();
    }
    ensure(
        effective_classes(heap, mvec, interner) == vec!["matrix", "array"],
        "matrix class",
    )?;
    {
        let slot = heap.vec_slot_mut(mvec_id)?;
        slot.attrs.dim = Some(vec![1, 2, 3]);
        slot.sync_header();
    }
    ensure(
        effective_classes(heap, mvec, interner) == vec!["array"],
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
        set_s3_class(heap, Sexp::NULL, &["x"], interner).is_err()
            && old_class(heap, classed, interner)
                == Some(vec!["sub_c".to_owned(), "base_c".to_owned()])
            && inherits_class(heap, classed, "base_c", interner),
        "oldClass and inherits",
    )?;
    let unclassed = unclass_sexp(heap, classed)?;
    ensure(
        old_class(heap, unclassed, interner).is_none()
            && unclass_sexp(heap, unclassed)? == unclassed
            && unclass_sexp(heap, Sexp::NULL)? == Sexp::NULL
            && unclass_sexp(heap, oob_vec_s).is_err(),
        "unclass branches",
    )?;
    heap.retain_sexp(classed);
    let _ = unclass_sexp(heap, classed)?;
    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    ensure(
        set_s3_class(heap, oob_vec_s, &["x"], interner).is_err()
            && set_s3_class(heap, unclassed, &["z"], &mut zero_int).is_err(),
        "set_s3_class oob and interner cap",
    )
}

/// Tests `S3Registry` `UseMethod` and `NextMethod` dispatch chains.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when `UseMethod` and `NextMethod` chain transitions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_usemethod_and_nextmethod_chains(heap: &mut RtHeap) -> RookResult<()> {
    let (cid1, _) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    let (cid2, _) = heap.alloc_closure(vec![], 2, heap.envs.global_env, vec![]);
    let (cid3, _) = heap.alloc_closure(vec![], 3, heap.envs.global_env, vec![]);
    let mut s3 = S3Registry::new();
    s3.register("fmt_g", "sub_c", cid1);
    s3.register("fmt_g", "base_c", cid2);
    s3.register("fmt_g", "default", cid3);

    ensure(
        s3.resolve_use_method("fmt_g", &["other_c".to_owned()])
            .is_some_and(|c| c.method_name == "fmt_g.default")
            && s3
                .resolve_use_method("no_such_g", &["other_c".to_owned()])
                .is_none(),
        "UseMethod .default and None",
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
        c2.closure == cid3
            && c2.method_name == "fmt_g.default"
            && s3.resolve_next_method(&c2).is_none(),
        "NextMethod default and terminal None",
    )
}

/// Tests `S3Registry` group generics (`Math`) and binary `Ops` double-dispatch rules.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when group generic and `Ops` conflict outcomes match R 4.x.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s3_group_generics_and_ops_double_dispatch(heap: &mut RtHeap) -> RookResult<()> {
    let (cid1, _) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    let (cid2, _) = heap.alloc_closure(vec![], 2, heap.envs.global_env, vec![]);
    let mut s3 = S3Registry::new();
    s3.register("Math", "base_c", cid2);
    s3.register("Ops", "unit_a", cid1);
    s3.register("+", "unit_b", cid2);

    let chain = vec![
        "sub_c".to_owned(),
        "mid_unmatched".to_owned(),
        "base_c".to_owned(),
    ];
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
        s3.resolve_ops_binary("+", &[], &[]) == OpsDoubleDispatch::NoMethod
            && matches!(
                s3.resolve_ops_binary("+", &ua, &[]),
                OpsDoubleDispatch::Selected(_)
            )
            && matches!(
                s3.resolve_ops_binary("+", &[], &ub),
                OpsDoubleDispatch::Selected(_)
            )
            && matches!(
                s3.resolve_ops_binary("+", &ua, &ua),
                OpsDoubleDispatch::Selected(_)
            )
            && s3.resolve_ops_binary("+", &ua, &ub) == OpsDoubleDispatch::ConflictFallbackToBase,
        "Ops double-dispatch cases",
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

    let mp = verify_s4_classes_and_instances(&mut s4, &mut heap, &mut interner)?;
    verify_s4_slots_and_cow_mutations(&s4, &mut heap, &mut interner, mp)?;
    verify_s4_multiple_dispatch(&mut s4, cid1, cid2, cid_def)
}

/// Tests `S4Registry::set_class`, `new_instance`, `value_is`, and interner capacity error paths.
///
/// # Arguments
/// * `s4` - Mutable [`S4Registry`].
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Newly allocated `HeavyPt` [`Sexp`] instance.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s4_classes_and_instances(
    s4: &mut S4Registry,
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<Sexp> {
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
        s4.new_instance("NoSuch", vec![], heap, interner).is_err()
            && s4
                .new_instance(
                    "Pt2D",
                    vec![("bad_s".to_owned(), Sexp::NULL)],
                    heap,
                    interner,
                )
                .is_err()
            && s4
                .new_instance(
                    "Pt2D",
                    vec![("x".to_owned(), Sexp::str_scalar(InternedStr::Na))],
                    heap,
                    interner,
                )
                .is_err(),
        "new_instance error paths",
    )?;

    let (_, mp) = s4.new_instance(
        "HeavyPt",
        vec![
            ("x".to_owned(), Sexp::int(RInteger::ONE)),
            ("y".to_owned(), Sexp::double(RDouble::from_f64(4.0))),
            ("mass".to_owned(), Sexp::double(RDouble::from_f64(2.5))),
        ],
        heap,
        interner,
    )?;
    ensure(
        is_s4_sexp(mp)
            && !is_s4_sexp(Sexp::NULL)
            && old_class(heap, mp, interner) == Some(vec!["HeavyPt".to_owned()])
            && s4.value_is(heap, mp, "Pt2D", interner)
            && !s4.value_is(heap, mp, "character", interner)
            && s4.inheritance_distance("integer", "character").is_none(),
        "S4 predicates and inheritance",
    )?;

    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    let mut one_int = SymbolInterner::with_buckets_and_limit(2, 1);
    let mut cname_only_int = SymbolInterner::with_buckets_and_limit(2, 4);
    for kw in ["pad0", "pad1", "pad2", "HeavyPt"] {
        let _ = cname_only_int.intern(kw)?;
    }
    ensure(
        s4.new_instance("Pt2D", vec![], heap, &mut zero_int)
            .is_err()
            && s4.new_instance("Pt2D", vec![], heap, &mut one_int).is_err()
            && s4
                .set_slot(
                    heap,
                    mp,
                    "mass",
                    Sexp::double(RDouble::ONE),
                    &mut cname_only_int,
                )
                .is_err()
            && s4
                .set_slot(heap, mp, "x", Sexp::int(RInteger::ONE), &mut zero_int)
                .is_err(),
        "interner capacity guards",
    )?;
    Ok(mp)
}

/// Tests `S4Registry::get_slot` and `set_slot` across unique in-place, shared COW, and error paths.
///
/// # Arguments
/// * `s4` - [`S4Registry`].
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `mp` - Target `HeavyPt` [`Sexp`].
///
/// # Returns
/// `Ok(())` when `S4` slot access and COW invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s4_slots_and_cow_mutations(
    s4: &S4Registry,
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
    mp: Sexp,
) -> RookResult<()> {
    let x_sym = interner.intern("x")?;
    let nope_sym = interner.intern("nope")?;
    ensure(
        S4Registry::get_slot(heap, mp, x_sym)? == Sexp::int(RInteger::ONE)
            && S4Registry::get_slot(heap, mp, nope_sym).is_err()
            && S4Registry::get_slot(heap, Sexp::NULL, x_sym).is_err()
            && S4Registry::get_slot(
                heap,
                Sexp::s4_object(S4ObjId::from_zero_index(99).unwrap_or(S4ObjId::MIN)),
                x_sym,
            )
            .is_err(),
        "get_slot valid and error paths",
    )?;

    let mp2 = s4.set_slot(
        heap,
        mp,
        "x",
        Sexp::double(RDouble::from_f64(9.0)),
        interner,
    )?;
    ensure(
        mp2 == mp && heap.cow_copies() == 0,
        "unique S4 slot update 0 copies",
    )?;
    heap.retain_sexp(mp2);
    let mp3 = s4.set_slot(
        heap,
        mp2,
        "x",
        Sexp::double(RDouble::from_f64(12.0)),
        interner,
    )?;
    ensure(
        mp3 != mp2
            && heap.cow_copies() == 1
            && S4Registry::get_slot(heap, mp2, x_sym)? == Sexp::double(RDouble::from_f64(9.0)),
        "shared S4 slot update COW copies and preserves alias",
    )?;

    ensure(
        s4.set_slot(heap, Sexp::NULL, "x", Sexp::NULL, interner)
            .is_err()
            && s4
                .set_slot(
                    heap,
                    Sexp::s4_object(S4ObjId::from_zero_index(99).unwrap_or(S4ObjId::MIN)),
                    "x",
                    Sexp::NULL,
                    interner,
                )
                .is_err()
            && s4.set_slot(heap, mp3, "bad", Sexp::NULL, interner).is_err()
            && s4.set_slot(heap, mp3, "x", Sexp::NULL, interner).is_err(),
        "set_slot error paths",
    )
}

/// Tests `S4Registry::set_generic`, `set_method`, and `dispatch` multiple-dispatch scoring.
///
/// # Arguments
/// * `s4` - Mutable [`S4Registry`].
/// * `cid1` - First method [`ClosureId`].
/// * `cid2` - Second method [`ClosureId`].
/// * `cid_def` - Default generic [`ClosureId`].
///
/// # Returns
/// `Ok(())` when `S4` multiple dispatch selects closest signatures and fallbacks.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_s4_multiple_dispatch(
    s4: &mut S4Registry,
    cid1: ClosureId,
    cid2: ClosureId,
    cid_def: ClosureId,
) -> RookResult<()> {
    ensure(
        s4.set_method("missing_g", vec![], cid1).is_err() && s4.dispatch("missing_g", &[]).is_err(),
        "unknown generic errors",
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
    s4.set_method("interact", vec!["Pt2D".to_owned()], cid1)?;
    s4.set_method("interact", vec!["Pt2D".to_owned(), "ANY".to_owned()], cid1)?;

    ensure(
        s4.dispatch("interact", &["HeavyPt".to_owned(), "numeric".to_owned()])? == cid1
            && s4.dispatch("interact", &["HeavyPt".to_owned(), "HeavyPt".to_owned()])? == cid2
            && s4.dispatch("interact", &["character".to_owned()])? == cid_def,
        "S4 multiple dispatch scoring and default fallback",
    )?;
    s4.set_generic("strict_g", vec!["a".to_owned()], None);
    ensure(
        s4.dispatch("strict_g", &["character".to_owned()]).is_err(),
        "no default err",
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

/// Dummy `extern "C"` binary `i32` kernel for [`NativeKernelFn::I32Binary`].
///
/// # Arguments
/// * `lhs` - Left `i32` operand.
/// * `rhs` - Right `i32` operand.
///
/// # Returns
/// Saturating sum `lhs + rhs`.
const extern "C" fn sample_i32_bin_kernel(lhs: i32, rhs: i32) -> i32 {
    lhs.saturating_add(rhs)
}

/// Dummy `extern "C"` unary `f64` kernel for [`NativeKernelFn::F64Unary`].
///
/// # Arguments
/// * `val` - Input `f64` lane.
///
/// # Returns
/// `val`.
const extern "C" fn sample_f64_un_kernel(val: f64) -> f64 {
    val
}

/// Dummy `extern "C"` binary `f64` kernel for [`NativeKernelFn::F64Binary`].
///
/// # Arguments
/// * `lhs` - Left `f64` operand.
/// * `rhs` - Right `f64` operand.
///
/// # Returns
/// `lhs + rhs`.
extern "C" fn sample_f64_bin_kernel(lhs: f64, rhs: f64) -> f64 {
    lhs + rhs
}

/// Dummy `extern "C"` unary vector-slice kernel for [`NativeKernelFn::Slice1`].
///
/// # Arguments
/// * `buf_a` - First vector buffer pointer.
///
/// # Returns
/// `buf_a`.
const extern "C" fn sample_slice1_kernel(buf_a: *mut u8) -> *mut u8 {
    buf_a
}

/// Dummy `extern "C"` binary vector-slice kernel for [`NativeKernelFn::Slice2`].
///
/// # Arguments
/// * `buf_a` - First vector buffer pointer.
/// * `_buf_b` - Second vector buffer pointer.
///
/// # Returns
/// `buf_a`.
const extern "C" fn sample_slice2_kernel(buf_a: *mut u8, _buf_b: *mut u8) -> *mut u8 {
    buf_a
}

/// Dummy `extern "C"` ternary vector-slice kernel for [`NativeKernelFn::Slice3`].
///
/// # Arguments
/// * `buf_a` - First vector buffer pointer.
/// * `_buf_b` - Second vector buffer pointer.
/// * `_buf_c` - Third vector buffer pointer.
///
/// # Returns
/// `buf_a`.
const extern "C" fn sample_slice3_kernel(
    buf_a: *mut u8,
    _buf_b: *mut u8,
    _buf_c: *mut u8,
) -> *mut u8 {
    buf_a
}

/// Exercises every ABI tag, descriptor validation branch, and C-ABI vector buffer helper in `native_kernel`.
///
/// # Returns
/// `Ok(())` when all native kernel descriptor and buffer invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn native_kernel_descriptors_and_c_abi_vector_runtime_cover_all_branches() -> RookResult<()> {
    verify_native_kernel_abi_tags_and_descriptors()?;
    verify_native_kernel_vec_buffers_and_cow()?;
    verify_native_kernel_matmul_blas()
}

/// Tests `KernelId`, `NativeParamAbi`, `NativeRetAbi`, `NativeKernelSig`, and `NativeKernelDescriptor`.
///
/// # Returns
/// `Ok(())` when all descriptor validation and 32/64-bit size checks hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_native_kernel_abi_tags_and_descriptors() -> RookResult<()> {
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
    ensure(NativeParamAbi::from_tag(6).is_none(), "unknown param tag")?;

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
    ensure(NativeRetAbi::from_tag(99).is_none(), "unknown ret tag")?;

    let sig_a = NativeKernelSig::new(vec![NativeParamAbi::I32], NativeRetAbi::I32);
    let sig_b = NativeKernelSig::new(vec![NativeParamAbi::F64], NativeRetAbi::F64);
    ensure(
        sig_a.sig_hash() != sig_b.sig_hash(),
        "distinct kernel signatures hash distinctly",
    )?;

    verify_descriptor_owned_entries(&sig_a)
}

/// Exercises every [`NativeKernelFn`] variant and its erased `raw_ptr()` conversion.
///
/// # Returns
/// `Ok(())` when all 7 kernel function variants execute and erase to non-null code pointers.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_all_native_kernel_fn_raw_ptrs() -> RookResult<()> {
    ensure(
        sample_native_kernel_entry(4) == 5
            && sample_i32_bin_kernel(2, 3) == 5
            && (sample_f64_un_kernel(1.5) - 1.5).abs() < 1e-12
            && (sample_f64_bin_kernel(1.0, 2.5) - 3.5).abs() < 1e-12
            && sample_slice1_kernel(core::ptr::null_mut()).is_null()
            && sample_slice2_kernel(core::ptr::null_mut(), core::ptr::null_mut()).is_null()
            && sample_slice3_kernel(
                core::ptr::null_mut(),
                core::ptr::null_mut(),
                core::ptr::null_mut(),
            )
            .is_null()
            && !NativeKernelFn::I32Binary(sample_i32_bin_kernel)
                .raw_ptr()
                .is_null()
            && !NativeKernelFn::F64Unary(sample_f64_un_kernel)
                .raw_ptr()
                .is_null()
            && !NativeKernelFn::F64Binary(sample_f64_bin_kernel)
                .raw_ptr()
                .is_null()
            && !NativeKernelFn::Slice1(sample_slice1_kernel)
                .raw_ptr()
                .is_null()
            && !NativeKernelFn::Slice2(sample_slice2_kernel)
                .raw_ptr()
                .is_null()
            && !NativeKernelFn::Slice3(sample_slice3_kernel)
                .raw_ptr()
                .is_null(),
        "all NativeKernelFn variants produce non-null raw_ptr",
    )
}

/// Tests `NativeKernelDescriptor::to_owned_entry` and 32/64-bit buffer word overflow checks.
///
/// # Arguments
/// * `sig_a` - Reference [`NativeKernelSig`].
///
/// # Returns
/// `Ok(())` when all valid and invalid `NativeKernelDescriptor` variants behave as specified.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_descriptor_owned_entries(sig_a: &NativeKernelSig) -> RookResult<()> {
    verify_all_native_kernel_fn_raw_ptrs()?;
    let fn_ptr = NativeKernelFn::I32Unary(sample_native_kernel_entry).raw_ptr();
    let sym_bytes = b"inc_one";
    let bad_utf8 = [0xFF_u8, 0xFE_u8];
    let sym_len = u64::try_from(sym_bytes.len()).unwrap_or(0);
    let sig_hash = sig_a.sig_hash();

    let d_null_fn = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: sym_len,
        fn_ptr: core::ptr::null(),
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    let d_null_sym = NativeKernelDescriptor {
        symbol_name_ptr: core::ptr::null(),
        symbol_name_len: 3,
        fn_ptr,
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    let d_zero_len = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: 0,
        fn_ptr,
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    let d_bad_utf8 = NativeKernelDescriptor {
        symbol_name_ptr: bad_utf8.as_ptr(),
        symbol_name_len: u64::try_from(bad_utf8.len()).unwrap_or(0),
        fn_ptr,
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    let d_huge_len = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: u64::MAX,
        fn_ptr,
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    let d_ok = NativeKernelDescriptor {
        symbol_name_ptr: sym_bytes.as_ptr(),
        symbol_name_len: sym_len,
        fn_ptr,
        arity: 1,
        sig_hash,
        required_base_epoch: 0,
    };
    // SAFETY: Non-null `symbol_name_ptr` slices reference local stack byte arrays of `symbol_name_len`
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
        e1.is_none()
            && e2.is_none()
            && e3.is_none()
            && e4.is_none()
            && e_huge.is_none()
            && e5.as_ref().is_some_and(|e| e.symbol_name == "inc_one")
            && native_kernel_descriptor_size(PointerWidth::Bits32) == 40
            && native_kernel_descriptor_size(PointerWidth::Bits64) == 48
            && try_words_for_kernel_buf(16, 1, PointerWidth::Bits32)? == 2
            && try_words_for_kernel_buf(16, 3, PointerWidth::Bits32)? == 8
            && try_words_for_kernel_buf(500_000_000, 5, PointerWidth::Bits32).is_err()
            && rook_rt_alloc_vec(i64::MAX, 5, true).is_null(),
        "NativeKernelDescriptor validation and 32/64-bit checks",
    )
}

/// Tests `rook_rt_alloc_vec`, `rook_rt_buf_len`, `rook_rt_fill_zero`, `rook_rt_ensure_unique`, and COW splits.
///
/// # Returns
/// `Ok(())` when all vector buffer lifecycle and COW branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_native_kernel_vec_buffers_and_cow() -> RookResult<()> {
    for (len, code) in [(-3_i64, 1_i32), (0, 2), (5, 3), (3, 4), (4, 5)] {
        let p = rook_rt_alloc_vec(len, code, true);
        ensure(
            !p.is_null() && rook_rt_buf_len(p) == len.max(0),
            "alloc & len",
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
    )
}

/// Tests `rook_rt_matmul_blas` guard fallbacks and `2x2` square matrix multiplication.
///
/// # Returns
/// `Ok(())` when all `rook_rt_matmul_blas` guard and product invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_native_kernel_matmul_blas() -> RookResult<()> {
    let mut scratch_byte = 7_u8;
    let unknown_ptr = core::ptr::addr_of_mut!(scratch_byte);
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
