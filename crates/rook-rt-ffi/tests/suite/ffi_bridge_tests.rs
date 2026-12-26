// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for the clean-room foreign C-ABI (`rook-rt-ffi::ffi_bridge`).

use rook_core::{EnvId, InternedStr, PointerWidth, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::{SeqId, Sexp, SexpTag, VecFlags, VecId};
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::CompactSeqDesc;
use rook_rt_ffi::{
    ForeignCallable, MAX_FFI_ALLOC_ELEMS, RookFfiContext, RookFfiTypeTag, check_ffi_alloc_len,
    rook_ffi_alloc_dbl, rook_ffi_alloc_int, rook_ffi_dbl_ptr, rook_ffi_has_error, rook_ffi_int_ptr,
    rook_ffi_len, rook_ffi_set_error, rook_ffi_type_tag,
};

/// Sample `extern "C"` kernel scaling a `double` input vector by `2.5` into a COW-unique output.
///
/// # Arguments
/// * `ctx` - Mutable [`RookFfiContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptr` - Argument slice pointer.
///
/// # Returns
/// Newly allocated `Double` [`Sexp`].
///
/// # Safety
/// Test harness passes valid `ctx` and `arg_ptr`.
unsafe extern "C" fn c_scale_dbl(
    ctx: *mut RookFfiContext,
    arg_count: usize,
    arg_ptr: *const Sexp,
) -> Sexp {
    if arg_count == 0 || arg_ptr.is_null() {
        // SAFETY: `ctx` is valid.
        unsafe { rook_ffi_set_error(ctx, b"missing arg".as_ptr(), 11) };
        return Sexp::NULL;
    }
    // SAFETY: `arg_count >= 1` and `arg_ptr` is valid.
    let x = unsafe { *arg_ptr };
    // SAFETY: `ctx` is valid.
    let len = unsafe { rook_ffi_len(ctx.cast_const(), x) };
    // SAFETY: `ctx` is valid.
    let src = unsafe { rook_ffi_dbl_ptr(ctx, x) };
    if src.is_null() {
        // SAFETY: `ctx` is valid.
        unsafe { rook_ffi_set_error(ctx, core::ptr::null(), 0) };
        return Sexp::NULL;
    }
    let mut dst: *mut f64 = core::ptr::null_mut();
    // SAFETY: `ctx` and `&mut dst` are valid.
    let out = unsafe { rook_ffi_alloc_dbl(ctx, len, &raw mut dst) };
    let n = usize::try_from(len).unwrap_or(0);
    for i in 0..n {
        // SAFETY: `src` and `dst` each have `n` initialized elements.
        unsafe {
            *dst.add(i) = (*src.add(i)) * 2.5;
        }
    }
    out
}

/// Sample zero-arg `extern "C"` kernel allocating a 2-element integer vector `[10, 20]`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookFfiContext`].
/// * `_arg_count` - Unused count.
/// * `_arg_ptr` - Unused pointer.
///
/// # Returns
/// Allocated `Integer` [`Sexp`].
///
/// # Safety
/// Test harness passes valid `ctx`.
unsafe extern "C" fn c_make_int_pair(
    ctx: *mut RookFfiContext,
    _arg_count: usize,
    _arg_ptr: *const Sexp,
) -> Sexp {
    let mut dst: *mut i32 = core::ptr::null_mut();
    // SAFETY: `ctx` and `&mut dst` are valid.
    let out = unsafe { rook_ffi_alloc_int(ctx, 2, &raw mut dst) };
    // SAFETY: `dst` has length 2.
    unsafe {
        *dst = 10;
        *dst.add(1) = 20;
    }
    out
}

/// Exercises `RookFfiTypeTag` across all scalar, sequence, vector, stale, and null-ctx branches.
#[test]
fn ffi_type_tag_covers_all_branches() -> RookResult<()> {
    let mut ctx = RookFfiContext::new();
    // SAFETY: Null pointer handling is explicitly tested.
    unsafe {
        ensure(
            rook_ffi_type_tag(core::ptr::null(), Sexp::NULL) == RookFfiTypeTag::Other
                && rook_ffi_dbl_ptr(core::ptr::null_mut(), Sexp::NULL).is_null()
                && rook_ffi_int_ptr(core::ptr::null_mut(), Sexp::NULL).is_null()
                && !rook_ffi_has_error(core::ptr::null()),
            "null ctx guards",
        )?;
    }

    let (_, v_lgl) = ctx.heap.alloc_vec(VecData::Logical(vec![RLogical::True]));
    let (_, v_int) = ctx.heap.alloc_vec(VecData::Int(vec![RInteger::ONE]));
    let (_, v_dbl) = ctx.heap.alloc_vec(VecData::Double(vec![RDouble::ONE]));
    let (_, v_cplx) = ctx.heap.alloc_vec(VecData::Complex(vec![RComplex::NA]));
    let (_, v_raw) = ctx.heap.alloc_vec(VecData::Raw(vec![RRaw::ZERO]));
    let (_, v_chr) = ctx
        .heap
        .alloc_vec(VecData::Character(vec![InternedStr::Na]));
    let (_, v_lst) = ctx.heap.alloc_vec(VecData::List(vec![Sexp::NULL]));
    let (_, s_seq) = ctx.heap.alloc_seq(CompactSeqDesc::colon(3, 5)?);
    let dead_vec = Sexp::vector(
        VecId::from_raw(999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    let bad_sexp = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::new(false, false),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    let env_sexp = Sexp::environment(EnvId::MIN);

    let cp = core::ptr::from_ref(&ctx);
    // SAFETY: `cp` points to `ctx`.
    unsafe {
        ensure(
            rook_ffi_type_tag(cp, Sexp::NULL) == RookFfiTypeTag::Null
                && rook_ffi_type_tag(cp, Sexp::logical(RLogical::True)) == RookFfiTypeTag::Logical
                && rook_ffi_type_tag(cp, Sexp::int(RInteger::ONE)) == RookFfiTypeTag::Integer
                && rook_ffi_type_tag(cp, s_seq) == RookFfiTypeTag::Integer
                && rook_ffi_type_tag(cp, Sexp::double(RDouble::ONE)) == RookFfiTypeTag::Double
                && rook_ffi_type_tag(cp, Sexp::raw_byte(RRaw::ZERO)) == RookFfiTypeTag::Raw
                && rook_ffi_type_tag(cp, Sexp::str_scalar(InternedStr::Na))
                    == RookFfiTypeTag::Character
                && rook_ffi_type_tag(cp, v_lgl) == RookFfiTypeTag::Logical
                && rook_ffi_type_tag(cp, v_int) == RookFfiTypeTag::Integer
                && rook_ffi_type_tag(cp, v_dbl) == RookFfiTypeTag::Double
                && rook_ffi_type_tag(cp, v_cplx) == RookFfiTypeTag::Complex
                && rook_ffi_type_tag(cp, v_raw) == RookFfiTypeTag::Raw
                && rook_ffi_type_tag(cp, v_chr) == RookFfiTypeTag::Character
                && rook_ffi_type_tag(cp, v_lst) == RookFfiTypeTag::List
                && rook_ffi_type_tag(cp, dead_vec) == RookFfiTypeTag::Other
                && rook_ffi_type_tag(cp, env_sexp) == RookFfiTypeTag::Other
                && rook_ffi_type_tag(cp, bad_sexp) == RookFfiTypeTag::Other,
            "rook_ffi_type_tag covers every tag",
        )
    }
}

/// Exercises `rook_ffi_len` across null context, `NULL`, invalid, scalar, sequence, and vector handles.
#[test]
fn ffi_len_covers_all_branches() -> RookResult<()> {
    let mut ctx = RookFfiContext::new();
    let (_, v_dbl) = ctx.heap.alloc_vec(VecData::Double(vec![RDouble::ONE]));
    let (_, s_seq) = ctx.heap.alloc_seq(CompactSeqDesc::colon(3, 5)?);
    let dead_vec = Sexp::vector(
        VecId::from_raw(999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    let dead_seq = Sexp::compact_seq(SeqId::from_raw(999).unwrap_or(SeqId::MIN));
    let bad_sexp = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::new(false, false),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    let env_sexp = Sexp::environment(EnvId::MIN);

    let cp = core::ptr::from_ref(&ctx);
    // SAFETY: Null and valid `cp` pointers are tested deterministically.
    unsafe {
        ensure(
            rook_ffi_len(core::ptr::null(), Sexp::NULL) == 0
                && rook_ffi_len(cp, Sexp::NULL) == 0
                && rook_ffi_len(cp, bad_sexp) == 0
                && rook_ffi_len(cp, Sexp::int(RInteger::ONE)) == 1
                && rook_ffi_len(cp, env_sexp) == 1
                && rook_ffi_len(cp, s_seq) == 3
                && rook_ffi_len(cp, dead_seq) == 0
                && rook_ffi_len(cp, v_dbl) == 1
                && rook_ffi_len(cp, dead_vec) == 0,
            "rook_ffi_len covers every tag",
        )
    }
}

/// Exercises `rook_ffi_dbl_ptr` and `rook_ffi_int_ptr` across scalars, sequences, and vectors.
#[test]
fn ffi_slice_views_cover_all_branches() -> RookResult<()> {
    let mut ctx = RookFfiContext::new();
    let (_, v_int) = ctx.heap.alloc_vec(VecData::Int(vec![RInteger::ONE]));
    let (_, v_dbl) = ctx.heap.alloc_vec(VecData::Double(vec![RDouble::ONE]));
    let (_, s_seq) = ctx.heap.alloc_seq(CompactSeqDesc::colon(3, 5)?);
    let (_, s_huge) = ctx
        .heap
        .alloc_seq(CompactSeqDesc::seq_int(i64::MAX - 2, i64::MAX, 1)?);
    let dead_vec = Sexp::vector(
        VecId::from_raw(999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    let dead_seq = Sexp::compact_seq(SeqId::from_raw(999).unwrap_or(SeqId::MIN));

    let mp = core::ptr::from_mut(&mut ctx);
    // SAFETY: `mp` points to `ctx`.
    unsafe {
        let ds1 = rook_ffi_dbl_ptr(mp, Sexp::double(RDouble::from_f64(3.5)));
        let ds2 = rook_ffi_dbl_ptr(mp, Sexp::double(RDouble::from_f64(3.5)));
        let dv1 = rook_ffi_dbl_ptr(mp, v_dbl);
        ensure(
            !ds1.is_null()
                && ds1 == ds2
                && (*ds1 - 3.5).abs() < 1e-12
                && !dv1.is_null()
                && rook_ffi_dbl_ptr(mp, v_int).is_null()
                && rook_ffi_dbl_ptr(mp, dead_vec).is_null()
                && rook_ffi_dbl_ptr(mp, Sexp::NULL).is_null(),
            "rook_ffi_dbl_ptr scalar, vector, cache, and non-double null",
        )?;

        let is1 = rook_ffi_int_ptr(mp, Sexp::int(RInteger::ONE));
        let is2 = rook_ffi_int_ptr(mp, Sexp::int(RInteger::ONE));
        let iv1 = rook_ffi_int_ptr(mp, v_int);
        let iv2 = rook_ffi_int_ptr(mp, v_int);
        let iq1 = rook_ffi_int_ptr(mp, s_seq);
        let iq2 = rook_ffi_int_ptr(mp, s_seq);
        ensure(
            !is1.is_null()
                && is1 == is2
                && *is1 == 1
                && !iv1.is_null()
                && iv1 == iv2
                && !iq1.is_null()
                && iq1 == iq2
                && *iq1 == 3
                && rook_ffi_int_ptr(mp, s_huge).is_null()
                && rook_ffi_int_ptr(mp, dead_seq).is_null()
                && rook_ffi_int_ptr(mp, v_dbl).is_null()
                && rook_ffi_int_ptr(mp, dead_vec).is_null()
                && rook_ffi_int_ptr(mp, Sexp::NULL).is_null(),
            "rook_ffi_int_ptr scalar, seq, vector, cache, overflow, and non-int null",
        )
    }
}

/// Exercises `rook_ffi_alloc_*`, `rook_ffi_set_error`, `ForeignCallable`, and `invoke`.
#[test]
fn ffi_allocators_error_reporting_and_invoke_cover_all_branches() -> RookResult<()> {
    let callable = ForeignCallable::new("scale_dbl", Some(1), c_scale_dbl);
    let cloned = callable.clone();
    ensure(
        format!("{cloned:?}").contains(&callable.name) && cloned.arity == Some(1),
        "ForeignCallable Debug and Clone",
    )?;

    let mut ctx = RookFfiContext::new();
    let mut d_ptr: *mut f64 = core::ptr::dangling_mut();
    let mut i_ptr: *mut i32 = core::ptr::dangling_mut();
    // SAFETY: Null and valid local pointers are tested deterministically.
    unsafe {
        rook_ffi_set_error(core::ptr::null_mut(), core::ptr::null(), 0);
        let chk_has_err: unsafe extern "C" fn(*const RookFfiContext) -> bool = rook_ffi_has_error;
        ensure(
            rook_ffi_alloc_dbl(core::ptr::null_mut(), 2, core::ptr::null_mut()).is_null()
                && rook_ffi_alloc_dbl(core::ptr::null_mut(), 2, &raw mut d_ptr).is_null()
                && d_ptr.is_null()
                && rook_ffi_alloc_int(core::ptr::null_mut(), 2, core::ptr::null_mut()).is_null()
                && rook_ffi_alloc_int(core::ptr::null_mut(), 2, &raw mut i_ptr).is_null()
                && i_ptr.is_null()
                && !chk_has_err(core::ptr::null()),
            "null ctx alloc resets out_ptr and returns NULL",
        )?;

        let mp = core::ptr::from_mut(&mut ctx);
        rook_ffi_set_error(mp, b"x".as_ptr(), 0);
        d_ptr = core::ptr::dangling_mut();
        i_ptr = core::ptr::dangling_mut();
        let over = MAX_FFI_ALLOC_ELEMS.saturating_add(1);
        ensure(
            rook_ffi_alloc_dbl(mp, over, core::ptr::null_mut()).is_null()
                && rook_ffi_alloc_dbl(mp, over, &raw mut d_ptr).is_null()
                && d_ptr.is_null()
                && rook_ffi_alloc_int(mp, over, core::ptr::null_mut()).is_null()
                && rook_ffi_alloc_int(mp, over, &raw mut i_ptr).is_null()
                && i_ptr.is_null()
                && chk_has_err(core::ptr::from_ref(&ctx))
                && ctx.pending_error().is_some(),
            "oversized alloc sets pending_error and nulls out_ptr",
        )?;
        ensure(
            !rook_ffi_alloc_dbl(mp, 1, core::ptr::null_mut()).is_null()
                && !rook_ffi_alloc_int(mp, 1, core::ptr::null_mut()).is_null(),
            "alloc with null out_ptr succeeds",
        )?;
    }

    let (_, in_dbl) = ctx
        .heap
        .alloc_vec(VecData::Double(vec![RDouble::from_f64(2.0), RDouble::NA]));
    let out_dbl = ctx.invoke(c_scale_dbl, &[in_dbl])?;
    let out_int = ctx.invoke(c_make_int_pair, &[])?;
    ensure(
        check_ffi_alloc_len(16, 8, PointerWidth::Bits32)? == 16
            && check_ffi_alloc_len(
                MAX_FFI_ALLOC_ELEMS.saturating_add(1),
                8,
                PointerWidth::Bits64,
            )
            .is_err()
            && check_ffi_alloc_len(MAX_FFI_ALLOC_ELEMS, 32, PointerWidth::Bits32).is_err(),
        "check_ffi_alloc_len 32/64-bit checks",
    )?;
    ensure(
        !out_dbl.is_null()
            && !out_int.is_null()
            && ctx.invoke(c_scale_dbl, &[]).is_err()
            && ctx.invoke(c_scale_dbl, &[Sexp::NULL]).is_err(),
        "RookFfiContext::invoke ok (f64 + i32) and structured error paths",
    )
}
