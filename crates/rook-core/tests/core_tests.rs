// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and branch-coverage tests for `rook-core`.

use core::num::NonZeroU32;
use rook_core::{
    ArgId, BindingId, BlockId, CANONICAL_NAN_BITS, DimExtent, EnvId, ExprId, FmaLoweringPolicy,
    FuncId, InstId, IntegerOverflow, InternedStr, MAX_ARRAY_RANK, NA_REAL_BITS, ParamId, PatId,
    PointerWidth, PromiseId, RComplex, RDouble, RInteger, RLogical, RRaw, Rank, RefState, RegionId,
    ReleaseOutcome, Resolved, ResolvedAst, ScopeId, SsaValId, StmtId, SymbolId, Unresolved,
    Unverified, Verified, VerifiedIr, fast_contract_fma_f64,
};
use rook_error::{RookError, RookResult, ensure};

/// Helper macro exercising every method and branch of an entity ID newtype.
macro_rules! verify_entity_id {
    ($ty:ident, $prefix:literal) => {{
        ensure($ty::from_raw(0).is_none(), "zero raw rejected")?;
        let one = $ty::MIN;
        ensure($ty::from_raw(1) == Some(one), "from_raw(1)")?;
        ensure(one.raw() == 1, "raw() == 1")?;
        ensure(one.zero_index() == 0, "zero_index() == 0")?;
        ensure(
            $ty::from_zero_index(0) == Some(one),
            "from_zero_index(0) == 1",
        )?;
        ensure(
            $ty::from_zero_index(usize::MAX).is_none(),
            "from_zero_index(usize::MAX) overflows",
        )?;
        let max_u32_idx = usize::try_from(u32::MAX).unwrap_or(usize::MAX);
        ensure(
            $ty::from_zero_index(max_u32_idx).is_none(),
            "from_zero_index(u32::MAX) checked_add overflows",
        )?;
        ensure(
            one.to_string() == concat!($prefix, "#1"),
            "Display formatting",
        )?;
    }};
}

/// Verifies all 14 entity ID newtypes, `Rank`, and `DimExtent`.
#[test]
fn entity_ids_rank_and_dim_extent_invariants() -> RookResult<()> {
    verify_entity_id!(ScopeId, "scope");
    verify_entity_id!(BindingId, "bind");
    verify_entity_id!(ExprId, "expr");
    verify_entity_id!(StmtId, "stmt");
    verify_entity_id!(PatId, "pat");
    verify_entity_id!(ParamId, "param");
    verify_entity_id!(ArgId, "arg");
    verify_entity_id!(SsaValId, "val");
    verify_entity_id!(InstId, "inst");
    verify_entity_id!(BlockId, "bb");
    verify_entity_id!(RegionId, "reg");
    verify_entity_id!(FuncId, "fn");
    verify_entity_id!(EnvId, "env");
    verify_entity_id!(PromiseId, "prom");

    let r0 = Rank::try_new(0)?;
    ensure(r0 == Rank::SCALAR && r0.is_scalar(), "scalar rank")?;
    ensure(r0.raw() == 0 && r0.to_string() == "rank(0)", "rank(0)")?;

    let r_max = Rank::try_new(MAX_ARRAY_RANK)?;
    ensure(!r_max.is_scalar() && r_max.raw() == MAX_ARRAY_RANK, "max")?;
    ensure(Rank::VECTOR.raw() == 1 && Rank::MATRIX.raw() == 2, "consts")?;
    ensure(
        matches!(
            Rank::try_new(MAX_ARRAY_RANK.saturating_add(1)),
            Err(RookError::Ir { .. })
        ),
        "rank > 64 rejected",
    )?;

    ensure(
        DimExtent::ZERO.is_zero() && DimExtent::ZERO.raw() == 0,
        "zero extent",
    )?;
    let d3 = DimExtent::new(3);
    let d4 = DimExtent::new(4);
    ensure(!d3.is_zero() && d3.to_string() == "3", "d3 display")?;
    ensure(
        DimExtent::checked_product(&[]) == Some(DimExtent::ONE),
        "empty product == 1",
    )?;
    ensure(
        DimExtent::checked_product(&[d3, d4]) == Some(DimExtent::new(12)),
        "3 * 4 == 12",
    )?;
    ensure(
        DimExtent::checked_product(&[DimExtent::new(u64::MAX), DimExtent::new(2)]).is_none(),
        "overflow product None",
    )?;
    Ok(())
}

/// Verifies the full 3x3 Kleene truth tables and coercions for [`RLogical`].
#[test]
fn r_logical_kleene_truth_tables_and_coercions() -> RookResult<()> {
    let f = RLogical::from_bool(false);
    let t = RLogical::from_bool(true);
    let na = RLogical::Na;

    ensure(f.is_false() && !f.is_true() && !f.is_na(), "f flags")?;
    ensure(t.is_true() && !t.is_false() && !t.is_na(), "t flags")?;
    ensure(na.is_na() && !na.is_true() && !na.is_false(), "na flags")?;

    ensure(
        f.to_opt_bool() == Some(false)
            && t.to_opt_bool() == Some(true)
            && na.to_opt_bool().is_none(),
        "to_opt_bool",
    )?;
    ensure(
        f.to_string() == "FALSE" && t.to_string() == "TRUE" && na.to_string() == "NA",
        "Display",
    )?;
    ensure(
        f.kleene_not() == t && t.kleene_not() == f && na.kleene_not() == na,
        "kleene_not",
    )?;

    ensure(
        f.kleene_and(f) == f && f.kleene_and(t) == f && f.kleene_and(na) == f,
        "F & *",
    )?;
    ensure(
        t.kleene_and(f) == f && t.kleene_and(t) == t && t.kleene_and(na) == na,
        "T & *",
    )?;
    ensure(
        na.kleene_and(f) == f && na.kleene_and(t) == na && na.kleene_and(na) == na,
        "NA & *",
    )?;

    ensure(
        t.kleene_or(f) == t && t.kleene_or(t) == t && t.kleene_or(na) == t,
        "T | *",
    )?;
    ensure(
        f.kleene_or(f) == f && f.kleene_or(t) == t && f.kleene_or(na) == na,
        "F | *",
    )?;
    ensure(
        na.kleene_or(f) == na && na.kleene_or(t) == t && na.kleene_or(na) == na,
        "NA | *",
    )?;

    ensure(f.kleene_xor(f) == f && t.kleene_xor(t) == f, "equal xor")?;
    ensure(f.kleene_xor(t) == t && t.kleene_xor(f) == t, "diff xor")?;
    ensure(
        na.kleene_xor(t) == na && t.kleene_xor(na) == na && na.kleene_xor(na) == na,
        "na xor",
    )?;

    ensure(
        f.to_r_integer() == RInteger::ZERO
            && t.to_r_integer() == RInteger::ONE
            && na.to_r_integer() == RInteger::NA,
        "to_r_integer",
    )?;
    ensure(
        f.to_r_double() == RDouble::ZERO
            && t.to_r_double() == RDouble::ONE
            && na.to_r_double() == RDouble::NA,
        "to_r_double",
    )?;
    Ok(())
}

/// Verifies `NA_integer_` (`i32::MIN`) representation and checked `+`, `-`, `*` overflow rules.
#[test]
fn r_integer_checked_add_sub_mul_and_overflow() -> RookResult<()> {
    ensure(RInteger::from_finite_i32(i32::MIN).is_none(), "MIN is NA")?;
    let seven = RInteger::from_finite_i32(7).unwrap_or(RInteger::NA);
    let three = RInteger::from_finite_i32(3).unwrap_or(RInteger::NA);
    let neg_seven = seven.r_neg();

    ensure(
        RInteger::from_raw_abi(i32::MIN).is_na() && RInteger::NA.raw_abi() == i32::MIN,
        "ABI bits",
    )?;
    ensure(
        RInteger::NA.r_neg() == RInteger::NA && neg_seven.to_finite_i32() == Some(-7),
        "negation",
    )?;
    ensure(
        seven.to_string() == "7L" && RInteger::NA.to_string() == "NA_integer_",
        "Display",
    )?;

    ensure(
        seven.checked_r_add(three) == (RInteger::from_raw_abi(10), IntegerOverflow::Exact),
        "7 + 3",
    )?;
    ensure(
        RInteger::MAX_FINITE.checked_r_add(RInteger::ONE)
            == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "MAX + 1 overflows",
    )?;
    ensure(
        RInteger::MIN_FINITE.checked_r_sub(RInteger::ONE)
            == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "MIN_FINITE - 1 hits i32::MIN -> OverflowToNa",
    )?;
    ensure(
        seven.checked_r_sub(three) == (RInteger::from_raw_abi(4), IntegerOverflow::Exact),
        "7 - 3",
    )?;
    ensure(
        seven.checked_r_mul(three) == (RInteger::from_raw_abi(21), IntegerOverflow::Exact),
        "7 * 3",
    )?;
    ensure(
        RInteger::MAX_FINITE.checked_r_mul(three) == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "MAX * 3 overflows",
    )?;

    ensure(
        RInteger::NA.checked_r_add(three) == (RInteger::NA, IntegerOverflow::Exact)
            && three.checked_r_add(RInteger::NA) == (RInteger::NA, IntegerOverflow::Exact),
        "NA add propagation",
    )?;
    ensure(
        RInteger::NA.checked_r_sub(three) == (RInteger::NA, IntegerOverflow::Exact)
            && three.checked_r_sub(RInteger::NA) == (RInteger::NA, IntegerOverflow::Exact),
        "NA sub propagation",
    )?;
    ensure(
        RInteger::NA.checked_r_mul(three) == (RInteger::NA, IntegerOverflow::Exact)
            && three.checked_r_mul(RInteger::NA) == (RInteger::NA, IntegerOverflow::Exact),
        "NA mul propagation",
    )?;
    Ok(())
}

/// Verifies `RInteger` floor division `%/%`, floor modulo `%%`, and widening coercions.
#[test]
fn r_integer_floor_div_mod_and_coercions() -> RookResult<()> {
    let seven = RInteger::from_raw_abi(7);
    let three = RInteger::from_raw_abi(3);
    let neg_seven = seven.r_neg();
    let neg_three = three.r_neg();
    let six = RInteger::from_raw_abi(6);
    let neg_six = RInteger::from_raw_abi(-6);

    ensure(
        seven.r_div_floor(three) == RInteger::from_raw_abi(2),
        "7 %/% 3",
    )?;
    ensure(
        neg_seven.r_div_floor(three) == RInteger::from_raw_abi(-3),
        "-7 %/% 3",
    )?;
    ensure(
        seven.r_div_floor(neg_three) == RInteger::from_raw_abi(-3),
        "7 %/% -3",
    )?;
    ensure(
        neg_seven.r_div_floor(neg_three) == RInteger::from_raw_abi(2),
        "-7 %/% -3",
    )?;
    ensure(
        neg_six.r_div_floor(three) == RInteger::from_raw_abi(-2),
        "-6 %/% 3 exact",
    )?;
    ensure(six.r_div_floor(RInteger::ZERO).is_na(), "div by 0 -> NA")?;
    ensure(
        RInteger::NA.r_div_floor(three).is_na() && three.r_div_floor(RInteger::NA).is_na(),
        "NA div",
    )?;

    ensure(
        seven.r_mod_floor(three) == RInteger::from_raw_abi(1),
        "7 %% 3",
    )?;
    ensure(
        neg_seven.r_mod_floor(three) == RInteger::from_raw_abi(2),
        "-7 %% 3",
    )?;
    ensure(
        seven.r_mod_floor(neg_three) == RInteger::from_raw_abi(-2),
        "7 %% -3",
    )?;
    ensure(
        neg_seven.r_mod_floor(neg_three) == RInteger::from_raw_abi(-1),
        "-7 %% -3",
    )?;
    ensure(
        neg_six.r_mod_floor(three) == RInteger::ZERO,
        "-6 %% 3 exact",
    )?;
    ensure(six.r_mod_floor(RInteger::ZERO).is_na(), "mod by 0 -> NA")?;
    ensure(
        RInteger::NA.r_mod_floor(three).is_na() && three.r_mod_floor(RInteger::NA).is_na(),
        "NA mod",
    )?;

    ensure(
        RInteger::NA.to_r_logical() == RLogical::Na
            && RInteger::ZERO.to_r_logical() == RLogical::False
            && seven.to_r_logical() == RLogical::True,
        "to_r_logical",
    )?;
    ensure(
        RInteger::NA.to_r_double().is_na_real() && seven.to_r_double() == RDouble::from_f64(7.0),
        "to_r_double",
    )?;
    Ok(())
}

/// Verifies `RDouble` `NA_real_` (`0x7ff80000000007a2`) vs `NaN` classification and arithmetic.
#[test]
fn r_double_na_real_vs_nan_precedence() -> RookResult<()> {
    let na = RDouble::NA;
    let nan = RDouble::NAN;
    let two = RDouble::from_f64(2.0);
    let three = RDouble::from_f64(3.0);

    ensure(
        na.to_bits() == NA_REAL_BITS && nan.to_bits() == CANONICAL_NAN_BITS,
        "bits",
    )?;
    ensure(
        na.is_na_real() && !na.is_nan_not_na() && na.is_na_or_nan(),
        "NA_real_ flags",
    )?;
    ensure(
        nan.is_nan_not_na() && !nan.is_na_real() && nan.is_na_or_nan(),
        "NaN flags",
    )?;
    ensure(
        !two.is_na_real() && !two.is_nan_not_na() && !two.is_na_or_nan(),
        "finite not NA",
    )?;
    ensure(two.is_finite() && !two.is_infinite(), "finite flags")?;
    ensure(
        RDouble::POS_INF.is_infinite() && !RDouble::POS_INF.is_finite(),
        "Inf flags",
    )?;

    let signed_na = RDouble::from_raw_bits_normalized(0xfff8_0000_0000_07a2);
    let custom_nan = RDouble::from_raw_bits_normalized(0xfff8_0000_0000_0042);
    let raw_kept = RDouble::from_raw_bits(0x7ff8_0000_0000_0042);
    ensure(
        signed_na == na && custom_nan == nan && raw_kept.is_nan_not_na(),
        "norm",
    )?;

    ensure(
        na.r_neg() == na && nan.r_neg() == nan && two.r_neg() == RDouble::from_f64(-2.0),
        "r_neg",
    )?;
    ensure(
        na.r_add(nan) == na && nan.r_add(na) == na,
        "NA dominates NaN",
    )?;
    ensure(
        two.r_add(nan) == nan && nan.r_add(two) == nan,
        "NaN propagates",
    )?;
    ensure(two.r_add(three) == RDouble::from_f64(5.0), "2 + 3")?;
    ensure(
        three.r_sub(two) == RDouble::ONE && na.r_sub(two) == na,
        "sub",
    )?;
    ensure(
        two.r_mul(three) == RDouble::from_f64(6.0) && two.r_mul(na) == na,
        "mul",
    )?;
    ensure(
        RDouble::ZERO.r_div(RDouble::ZERO) == nan
            && RDouble::from_f64(6.0).r_div(two) == three
            && na.r_div(RDouble::ZERO) == na,
        "div and 0/0 -> NaN",
    )?;

    ensure(
        na.to_string() == "NA_real_"
            && nan.to_string() == "NaN"
            && RDouble::POS_INF.to_string() == "Inf"
            && RDouble::NEG_INF.to_string() == "-Inf"
            && two.to_string() == "2",
        "RDouble Display",
    )?;
    Ok(())
}

/// Verifies `RComplex`, `RRaw`, and `InternedStr` domain operations and `NA` rules.
#[test]
fn r_complex_raw_and_interned_str_semantics() -> RookResult<()> {
    let z1 = RComplex::from_f64_pair(1.0, 2.0);
    let z2 = RComplex::new(RDouble::from_f64(3.0), RDouble::from_f64(4.0));
    let z_partial_na = RComplex::new(RDouble::ONE, RDouble::NA);
    let z_re_na = RComplex::new(RDouble::NA, RDouble::ONE);
    let z_partial_nan = RComplex::new(RDouble::ONE, RDouble::NAN);
    ensure(
        !z1.is_na() && z_partial_na.is_na() && z_re_na.is_na() && z_partial_nan.is_na(),
        "complex is_na",
    )?;
    ensure(z1.r_add(z2) == RComplex::from_f64_pair(4.0, 6.0), "z1 + z2")?;
    ensure(z2.r_sub(z1) == RComplex::from_f64_pair(2.0, 2.0), "z2 - z1")?;
    ensure(
        z1.r_mul(z2) == RComplex::from_f64_pair(-5.0, 10.0),
        "z1 * z2",
    )?;
    ensure(
        z_partial_na.r_add(z1) == RComplex::NA
            && z_re_na.r_add(z1) == RComplex::NA
            && z1.r_add(z_partial_na) == RComplex::NA
            && z_partial_na.r_sub(z1) == RComplex::NA
            && z1.r_sub(z_partial_na) == RComplex::NA
            && z_partial_na.r_mul(z1) == RComplex::NA
            && z1.r_mul(z_partial_na) == RComplex::NA,
        "NA_complex_ propagation",
    )?;
    ensure(
        RComplex::NA.to_string() == "NA_complex_"
            && z_re_na.to_string() == "NA_real_+1i"
            && z1.to_string() == "1+2i",
        "RComplex Display",
    )?;

    let r_a = RRaw::new(0x0f);
    let r_b = RRaw::new(0x33);
    ensure(
        RRaw::ZERO.byte() == 0 && r_a.to_string() == "0f",
        "RRaw display",
    )?;
    ensure(
        r_a.bit_not() == RRaw::new(0xf0)
            && r_a.bit_and(r_b) == RRaw::new(0x03)
            && r_a.bit_or(r_b) == RRaw::new(0x3f)
            && r_a.bit_xor(r_b) == RRaw::new(0x3c),
        "RRaw bitwise ops",
    )?;

    let sym = SymbolId::MIN;
    let s_na = InternedStr::Na;
    let s_ok = InternedStr::Present(sym);
    ensure(s_na.is_na() && s_na.symbol().is_none(), "NA_character_")?;
    ensure(!s_ok.is_na() && s_ok.symbol() == Some(sym), "Present")?;
    ensure(
        s_na.to_string() == "NA_character_" && s_ok.to_string() == "sym#1",
        "InternedStr Display",
    )?;
    Ok(())
}

/// Verifies pipeline typestate wrappers and `RefState` COW reference-count transitions.
#[test]
fn typestates_and_cow_ref_state_machine() -> RookResult<()> {
    let ast_u: Unresolved<u32> = Unresolved::new(42);
    ensure(*ast_u.inner() == 42, "inner")?;
    let ast_r: Resolved<u32> = ast_u.transition::<ResolvedAst>();
    ensure(ast_r.into_inner() == 42, "transition + into_inner")?;

    let ir_u: Unverified<&str> = Unverified::new("module");
    let ir_v: Verified<&str> = ir_u.transition::<VerifiedIr>();
    ensure(*ir_v.inner() == "module", "IR typestate")?;

    let one = NonZeroU32::MIN;
    let two = one.saturating_add(1);
    let three = two.saturating_add(1);
    let almost_max = NonZeroU32::new(u32::MAX.saturating_sub(1)).unwrap_or(one);
    let max_nz = NonZeroU32::MAX;

    ensure(RefState::from_count(one) == RefState::Unique, "count 1")?;
    ensure(
        RefState::from_count(two) == RefState::Shared(two),
        "count 2",
    )?;
    ensure(
        RefState::from_count(max_nz) == RefState::Immutable,
        "count MAX",
    )?;

    let s_u = RefState::Unique;
    ensure(s_u.is_unique() && s_u.to_string() == "unique", "unique")?;
    let s_2 = s_u.retain();
    ensure(
        !s_2.is_unique() && s_2 == RefState::Shared(two) && s_2.to_string() == "shared(2)",
        "s_2",
    )?;
    let s_3 = s_2.retain();
    ensure(s_3 == RefState::Shared(three), "s_3")?;

    let s_imm = RefState::Shared(almost_max).retain();
    ensure(
        s_imm == RefState::Immutable && s_imm.to_string() == "immutable",
        "saturate",
    )?;
    ensure(s_imm.retain() == RefState::Immutable, "immutable retain")?;

    ensure(
        s_3.release() == ReleaseOutcome::Retained(RefState::Shared(two)),
        "3 -> 2",
    )?;
    ensure(
        s_2.release() == ReleaseOutcome::Retained(RefState::Unique),
        "2 -> 1",
    )?;
    ensure(
        RefState::Shared(one).release() == ReleaseOutcome::Retained(RefState::Unique),
        "Shared(1) -> Unique",
    )?;
    ensure(
        s_u.release() == ReleaseOutcome::Deallocate,
        "1 -> Deallocate",
    )?;
    ensure(
        s_imm.release() == ReleaseOutcome::Retained(RefState::Immutable),
        "Immutable -> Immutable",
    )?;
    Ok(())
}

/// Verifies [`PointerWidth`] 32/64-bit classification, bounds checking, and [`FmaLoweringPolicy`] contraction.
#[test]
fn pointer_width_and_fma_lowering_policy_cover_all_branches() -> RookResult<()> {
    let w32 = PointerWidth::from_pointer_bytes(4);
    let w64 = PointerWidth::from_pointer_bytes(8);
    let host_w = PointerWidth::host();
    ensure(
        w32 == PointerWidth::Bits32
            && w64 == PointerWidth::Bits64
            && matches!(host_w, PointerWidth::Bits32 | PointerWidth::Bits64),
        "from_pointer_bytes and host()",
    )?;
    ensure(
        w32.byte_size() == 4
            && w64.byte_size() == 8
            && w32.bit_width() == 32
            && w64.bit_width() == 64
            && w32.llvm_int_ty() == "i32"
            && w64.llvm_int_ty() == "i64",
        "PointerWidth metadata",
    )?;
    ensure(
        w32.check_alloc_bytes(1024, 8)? == 8192
            && w32.try_len_to_usize(1024, 8)? == 1024
            && w64.check_alloc_bytes(1024, 8)? == 8192
            && w64.try_len_to_usize(1024, 8)? == 1024,
        "valid alloc bounds",
    )?;
    ensure(
        matches!(
            w32.check_alloc_bytes(PointerWidth::MAX_BITS32_ALLOC_BYTES.saturating_add(1), 1),
            Err(RookError::WasmMemoryLimitExceeded { .. })
        ),
        "elem_count > 32-bit limit rejected",
    )?;
    ensure(
        matches!(
            w32.try_len_to_usize(400_000_000, 8),
            Err(RookError::WasmMemoryLimitExceeded { .. })
        ),
        "total > 32-bit limit rejected",
    )?;
    ensure(
        matches!(
            w64.check_alloc_bytes(PointerWidth::MAX_BITS64_ALLOC_BYTES, 8),
            Err(RookError::WasmMemoryLimitExceeded { .. })
        ),
        "u64 checked_mul overflow rejected",
    )?;

    let hw = FmaLoweringPolicy::for_target_capabilities(false, true);
    let no_fma = FmaLoweringPolicy::for_target_capabilities(false, false);
    let wasm_no_fma = FmaLoweringPolicy::for_target_capabilities(true, false);
    let wasm_with_flag = FmaLoweringPolicy::for_target_capabilities(true, true);
    ensure(
        hw == FmaLoweringPolicy::HardwareSingleRounded
            && no_fma == FmaLoweringPolicy::ContractedMulAdd
            && wasm_no_fma == FmaLoweringPolicy::ContractedMulAdd
            && wasm_with_flag == FmaLoweringPolicy::ContractedMulAdd,
        "FmaLoweringPolicy matrix",
    )?;
    ensure(
        (hw.eval_f64(2.5, 4.0, 1.5) - 11.5).abs() == 0.0
            && (no_fma.eval_f64(2.5, 4.0, 1.5) - 11.5).abs() == 0.0
            && (fast_contract_fma_f64(3.0, 5.0, -2.0) - 13.0).abs() == 0.0
            && matches!(
                FmaLoweringPolicy::host(),
                FmaLoweringPolicy::HardwareSingleRounded | FmaLoweringPolicy::ContractedMulAdd
            ),
        "eval_f64 and fast_contract_fma_f64",
    )
}
