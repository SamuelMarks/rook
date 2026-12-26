// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and branch-coverage tests for `rook-core`.

use core::num::NonZeroU32;
use rook_core::{
    ActiveBindingId, AltRepClassId, AltRepInstanceId, ArgId, BindingId, BlockId, BreakpointId,
    CANONICAL_NAN_BITS, ClosedConn, ConnectionId, DimExtent, DisplayListNodeId, EncodingTag, EnvId,
    EpochDays, EpochSeconds, ExportTableId, ExprId, FfiHandleId, FfiPinScopeId, FinalizerId,
    FmaLoweringPolicy, FuncId, GraphicsDeviceId, InstId, IntegerOverflow, InternedStr,
    MAX_ARRAY_RANK, NA_REAL_BITS, NamespaceId, NamespaceUnit, PackageId, ParamId, PatId,
    PointerWidth, ProbScale, Probability, ProfileSampleId, PromiseId, RComplex, RDouble, RInteger,
    RLogical, RRaw, Rank, ReadWriteConn, ReadableConn, RefState, RegionId, ReleaseOutcome,
    Resolved, ResolvedAst, ScopeId, SealedNamespace, SrcRefId, SsaValId, StmtId, SymbolId,
    TailSide, TimeUnit, TimeZoneId, TypedConn, Unresolved, UnsealedNamespace, Unverified, Verified,
    VerifiedIr, WeakRefId, WritableConn, fast_contract_fma_f64,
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

/// Helper macro exercising every method and branch of a generational ID newtype.
macro_rules! verify_generational_id {
    ($ty:ident, $prefix:literal) => {{
        ensure($ty::from_raw_parts(0, 1).is_none(), "zero slot rejected")?;
        ensure($ty::from_raw_parts(1, 0).is_none(), "zero gen rejected")?;
        let min_h = $ty::MIN;
        let two = NonZeroU32::new(2).unwrap_or(NonZeroU32::MIN);
        let three = NonZeroU32::new(3).unwrap_or(NonZeroU32::MIN);
        let h23 = $ty::new(two, three);
        ensure(
            $ty::from_raw_parts(2, 3) == Some(h23),
            "from_raw_parts(2, 3)",
        )?;
        ensure(
            h23.slot() == two && h23.generation() == three && h23.zero_index() == 1,
            "slot/generation/zero_index",
        )?;
        ensure(
            min_h.to_string() == concat!($prefix, "#1@1")
                && h23.to_string() == concat!($prefix, "#2@3"),
            "Display",
        )?;
        let packed = h23.pack_u64();
        ensure(
            $ty::unpack_u64(packed) == Some(h23),
            "pack/unpack roundtrip",
        )?;
        ensure($ty::unpack_u64(0).is_none(), "unpack_u64(0) None")?;
    }};
}

/// Verifies all Phase 0.1/0.2 entity IDs, generational handles, `TypedConn<Mode>`, and `EncodingTag`.
#[test]
fn r46_entity_generational_ids_typestates_and_encoding() -> RookResult<()> {
    verify_entity_id!(NamespaceId, "ns");
    verify_entity_id!(PackageId, "pkg");
    verify_entity_id!(ExportTableId, "exp");
    verify_entity_id!(AltRepClassId, "altcls");
    verify_entity_id!(AltRepInstanceId, "altvec");
    verify_entity_id!(GraphicsDeviceId, "dev");
    verify_entity_id!(DisplayListNodeId, "grob");
    verify_entity_id!(ActiveBindingId, "actbind");
    verify_entity_id!(WeakRefId, "wref");
    verify_entity_id!(FinalizerId, "fin");
    verify_entity_id!(SrcRefId, "srcref");
    verify_entity_id!(BreakpointId, "bp");
    verify_entity_id!(ProfileSampleId, "prof");

    verify_generational_id!(ConnectionId, "conn");
    verify_generational_id!(FfiHandleId, "ffi");
    verify_generational_id!(FfiPinScopeId, "ffiscope");

    let closed: TypedConn<ClosedConn> = TypedConn::new_closed(ConnectionId::MIN);
    ensure(closed.id() == ConnectionId::MIN, "closed id")?;
    let read_only: TypedConn<ReadableConn> = closed.open_read();
    let write_only: TypedConn<WritableConn> = read_only.close().open_write();
    let duplex: TypedConn<ReadWriteConn> = write_only.close().open_read_write();
    let reclosed = duplex.close();
    ensure(reclosed == closed, "TypedConn lifecycle transitions")?;

    let unsealed_ns: NamespaceUnit<UnsealedNamespace> =
        NamespaceUnit::new_unsealed(NamespaceId::MIN, PackageId::MIN, ExportTableId::MIN);
    ensure(
        unsealed_ns.namespace_id() == NamespaceId::MIN
            && unsealed_ns.package_id() == PackageId::MIN
            && unsealed_ns.exports_id() == ExportTableId::MIN,
        "NamespaceUnit<UnsealedNamespace> accessors",
    )?;
    let sealed_ns: NamespaceUnit<SealedNamespace> = unsealed_ns.seal();
    ensure(
        sealed_ns.namespace_id() == NamespaceId::MIN
            && sealed_ns.package_id() == PackageId::MIN
            && sealed_ns.exports_id() == ExportTableId::MIN,
        "NamespaceUnit<SealedNamespace> seal transition",
    )?;

    ensure(
        EncodingTag::default() == EncodingTag::NativeUtf8,
        "default enc",
    )?;
    for (lbl, expected, utf8_ok) in [
        ("unknown", EncodingTag::NativeUtf8, true),
        ("UTF-8", EncodingTag::Utf8, true),
        ("latin1", EncodingTag::Latin1, false),
        ("bytes", EncodingTag::Bytes, false),
    ] {
        let parsed = EncodingTag::from_r_label(lbl)?;
        ensure(
            parsed == expected
                && parsed.as_r_label() == lbl
                && parsed.to_string() == lbl
                && parsed.is_utf8_compatible() == utf8_ok,
            "EncodingTag roundtrip",
        )?;
    }
    ensure(
        matches!(
            EncodingTag::from_r_label("EBCDIC"),
            Err(RookError::EncodingConversionFailed { .. })
        ),
        "invalid encoding rejected",
    )?;
    let all_encs = [
        EncodingTag::NativeUtf8,
        EncodingTag::Utf8,
        EncodingTag::Latin1,
        EncodingTag::Bytes,
    ];
    for lhs in all_encs {
        for rhs in all_encs {
            let res = lhs.unify(rhs);
            let illegal_bytes_mix = (lhs == EncodingTag::Bytes
                && matches!(rhs, EncodingTag::Utf8 | EncodingTag::Latin1))
                || (rhs == EncodingTag::Bytes
                    && matches!(lhs, EncodingTag::Utf8 | EncodingTag::Latin1));
            ensure(
                res.is_err() == illegal_bytes_mix,
                "EncodingTag::unify matrix",
            )?;
        }
    }
    Ok(())
}

/// Verifies `TimeUnit`, `EpochDays`, `EpochSeconds`, `ProbScale`, `TailSide`, `Probability`, and `RLogical` ABI helpers.
#[test]
fn r46_temporal_probability_and_logical_ffi_domains() -> RookResult<()> {
    ensure(TimeUnit::default() == TimeUnit::Secs, "default TimeUnit")?;
    for (u_str, expected_u, secs) in [
        ("secs", TimeUnit::Secs, 1.0),
        ("mins", TimeUnit::Mins, 60.0),
        ("hours", TimeUnit::Hours, 3_600.0),
        ("days", TimeUnit::Days, 86_400.0),
        ("weeks", TimeUnit::Weeks, 604_800.0),
    ] {
        let tu = TimeUnit::from_r_str(u_str)?;
        ensure(
            tu == expected_u
                && tu.as_r_str() == u_str
                && tu.to_string() == u_str
                && (tu.seconds_per_unit() - secs).abs() == 0.0,
            "TimeUnit roundtrip",
        )?;
    }
    ensure(
        matches!(
            TimeUnit::from_r_str("fortnights"),
            Err(RookError::TemporalParseInvalid { .. })
        ),
        "invalid TimeUnit rejected",
    )?;

    let tz = TimeZoneId::new(SymbolId::MIN);
    ensure(tz.symbol() == SymbolId::MIN, "TimeZoneId symbol")?;

    let d0 = EpochDays::UNIX_EPOCH;
    let d10 = EpochDays::new(RDouble::from_f64(10.0));
    ensure(
        d0.raw() == RDouble::ZERO
            && d0.add_days(RDouble::from_f64(10.0)) == d10
            && d10.diff_days(d0) == RDouble::from_f64(10.0)
            && d10.to_epoch_seconds() == EpochSeconds::new(RDouble::from_f64(864_000.0))
            && EpochDays::NA.raw().is_na_real(),
        "EpochDays arithmetic",
    )?;

    let s0 = EpochSeconds::UNIX_EPOCH;
    let s3600 = s0.add_seconds(RDouble::from_f64(3_600.0));
    ensure(
        s3600.raw() == RDouble::from_f64(3_600.0)
            && s3600.diff_in_unit(s0, TimeUnit::Hours) == RDouble::ONE
            && EpochSeconds::NA.raw().is_na_real(),
        "EpochSeconds arithmetic",
    )?;

    ensure(
        ProbScale::default() == ProbScale::Linear
            && ProbScale::from_log_flag(false) == ProbScale::Linear
            && ProbScale::from_log_flag(true) == ProbScale::Log
            && (ProbScale::Linear.project_from_log_density(0.0) - 1.0).abs() == 0.0
            && (ProbScale::Log.project_from_log_density(-2.5) + 2.5).abs() == 0.0,
        "ProbScale methods",
    )?;
    ensure(
        TailSide::default() == TailSide::Lower
            && TailSide::from_lower_tail_flag(true) == TailSide::Lower
            && TailSide::from_lower_tail_flag(false) == TailSide::Upper
            && TailSide::Lower.opposite() == TailSide::Upper
            && TailSide::Upper.opposite() == TailSide::Lower,
        "TailSide methods",
    )?;

    let p_quarter = Probability::try_from_scaled(0.25, ProbScale::Linear, "norm")?;
    ensure(
        (p_quarter.get() - 0.25).abs() == 0.0
            && (p_quarter.complement().get() - 0.75).abs() == 0.0
            && Probability::ZERO.get() == 0.0
            && (Probability::HALF.get() - 0.5).abs() == 0.0
            && (Probability::ONE.get() - 1.0).abs() == 0.0,
        "Probability linear",
    )?;
    let p_log_one = Probability::try_from_scaled(0.0, ProbScale::Log, "norm")?;
    ensure((p_log_one.get() - 1.0).abs() == 0.0, "Probability log(1)=0")?;
    ensure(
        Probability::try_from_scaled(1.5, ProbScale::Linear, "norm").is_err()
            && Probability::try_from_scaled(-0.1, ProbScale::Linear, "norm").is_err()
            && Probability::try_from_scaled(0.1, ProbScale::Log, "norm").is_err(),
        "out-of-domain Probability rejected",
    )?;
    ensure(
        RLogical::False.to_ffi_u8() == 0
            && RLogical::True.to_ffi_u8() == 1
            && RLogical::Na.to_ffi_u8() == 2
            && RLogical::from_ffi_u8(0) == RLogical::False
            && RLogical::from_ffi_u8(1) == RLogical::True
            && RLogical::from_ffi_u8(2) == RLogical::Na
            && RLogical::from_ffi_u8(99) == RLogical::Na
            && RLogical::False.to_compat_i32() == 0
            && RLogical::True.to_compat_i32() == 1
            && RLogical::Na.to_compat_i32() == i32::MIN
            && RLogical::from_compat_i32(0) == RLogical::False
            && RLogical::from_compat_i32(1) == RLogical::True
            && RLogical::from_compat_i32(-7) == RLogical::True
            && RLogical::from_compat_i32(i32::MIN) == RLogical::Na
            && rook_core::RLanguageVersion::from_token("r4.6")?
                == rook_core::RLanguageVersion::R4_6,
        "RLogical C23 and compat i32 ABI round-trips + RLanguageVersion re-export",
    )
}
