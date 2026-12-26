// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for `ROOKAOT\x02` portable bytecode bundles (`bundle_plan.rs`)
//! and `precompile_bundle_closures` top-level closure compilation.

use super::{build_exhaustive_compiled_plan, frame_v2_payload};
use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::bundle::{AotBundle, BUNDLE_MAGIC, OptLevelTag, precompile_bundle_closures};
use rook_eval::bundle_plan::{push_uleb128, push_zigzag_i64};
use rook_eval::fast_plan::ClosurePurityTier;
use rook_eval::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_rt::{CompactSeqDesc, RefCountWord};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Builds paired `(fast_plan, dynamic_fallback)` [`ClosureVal`] fixtures for v2 bundle tests.
///
/// # Returns
/// Tuple of `(cl_fast, cl_dyn)`.
fn build_v2_test_closures() -> (ClosureVal, ClosureVal) {
    let cl_fast = ClosureVal {
        id: 101,
        params: vec![FormalSpec {
            name: "x".to_owned(),
            default_expr: None,
            is_dots: false,
        }],
        body: RVal::Symbol("x".to_owned()),
        env_id: 2,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(Rc::new(build_exhaustive_compiled_plan())),
        attrs: RAttrs::default(),
    };
    let cl_dyn = ClosureVal {
        id: 102,
        params: vec![FormalSpec {
            name: "...".to_owned(),
            default_expr: Some(RVal::Null),
            is_dots: true,
        }],
        body: RVal::Null,
        env_id: 2,
        purity_tier: ClosurePurityTier::DynamicFallbackOnly,
        fast_plan: None,
        attrs: RAttrs::default(),
    };
    (cl_fast, cl_dyn)
}

/// Builds the three representative [`RAttrs`] variants tested by v2 [`AotBundle`] encoding.
///
/// # Returns
/// Tuple of `(full_attrs, custom_only_attrs, names_only_attrs)`.
fn build_v2_sample_attrs() -> (RAttrs, RAttrs, RAttrs) {
    let mut custom = BTreeMap::new();
    custom.insert("meta".to_owned(), RVal::scalar_int(RInteger::ONE));
    let full_attrs = RAttrs {
        names: Some(vec![Some("a".to_owned()), None]),
        dim: Some(vec![1, 2]),
        dimnames: Some(vec![Some(vec![Some("c1".to_owned()), None]), None]),
        class: Some(vec!["cls".to_owned()]),
        custom,
    };
    let mut custom_map = BTreeMap::new();
    custom_map.insert("k".to_owned(), RVal::Null);
    let custom_only_attrs = RAttrs {
        names: None,
        dim: None,
        dimnames: None,
        class: None,
        custom: custom_map,
    };
    let names_only_attrs = RAttrs {
        names: Some(vec![Some("a".to_owned())]),
        dim: None,
        dimnames: None,
        class: None,
        custom: BTreeMap::new(),
    };
    (full_attrs, custom_only_attrs, names_only_attrs)
}

/// Builds a comprehensive v2 [`AotBundle`] covering every [`RVal`], [`RAttrs`], and plan shape.
///
/// # Returns
/// [`AotBundle`] ready for round-trip and byte-by-byte truncation testing.
fn build_v2_comprehensive_bundle() -> AotBundle {
    let (full_attrs, custom_only_attrs, names_only_attrs) = build_v2_sample_attrs();
    let mut s4_slots = BTreeMap::new();
    s4_slots.insert("x".to_owned(), RVal::scalar_dbl(RDouble::ONE));
    let (cl_fast, cl_dyn) = build_v2_test_closures();

    let stmts = vec![
        RVal::Null,
        RVal::MissingArg,
        RVal::Symbol("dup_sym".to_owned()),
        RVal::Symbol("dup_sym".to_owned()),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Raw(vec![1, 2]),
            full_attrs,
            true,
        ))),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Logical(vec![RLogical::False, RLogical::True, RLogical::Na]),
            custom_only_attrs,
            false,
        ))),
        RVal::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Integer(vec![RInteger::ONE, RInteger::NA]),
            names_only_attrs,
            false,
        ))),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA, RDouble::NAN]),
        RVal::cplx_vec(vec![RComplex::from_f64_pair(1.0, -1.0)]),
        RVal::chr_vec(vec![Some("dup_sym".to_owned()), None]),
        RVal::CompactSeq(
            CompactSeqDesc {
                start: i64::MIN,
                step: 1,
                len: u64::MAX,
                refcount: RefCountWord::UNIQUE,
            },
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
        RVal::CompactSeq(
            CompactSeqDesc {
                start: 10,
                step: -2,
                len: 4,
                refcount: RefCountWord::UNIQUE,
            },
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
        RVal::List(Rc::new(ListBox {
            elems: vec![RVal::Null],
            is_pairlist: true,
            is_expr_vec: false,
            attrs: RAttrs::default(),
        })),
        RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("+".to_owned()),
            args: vec![(Some("lhs".to_owned()), RVal::Null), (None, RVal::Null)],
            attrs: RAttrs::default(),
        })),
        RVal::Closure(Rc::new(cl_fast)),
        RVal::Closure(Rc::new(cl_dyn)),
        RVal::Builtin("sum".to_owned()),
        RVal::Env(2),
        RVal::S4(Rc::new(S4Box {
            class_name: "Pt".to_owned(),
            slots: s4_slots,
        })),
    ];
    AotBundle::new(OptLevelTag::O3, stmts)
}

/// Verifies `ROOKAOT\x02` round-trip equality, byte-by-byte truncation, and trailing-byte rejection.
///
/// # Returns
/// `Ok(())` when v2 round-trip and truncation checks pass.
///
/// # Errors
/// Propagates unexpected bundle decode or assertion errors.
#[test]
fn rookaot_v2_roundtrip_and_byte_truncation_cover_all_branches() -> RookResult<()> {
    let bundle = build_v2_comprehensive_bundle();
    let encoded = bundle.encode();
    ensure(
        encoded.starts_with(BUNDLE_MAGIC),
        "encode emits ROOKAOT\\x02",
    )?;
    let decoded = AotBundle::decode(&encoded)?;
    ensure(decoded == bundle, "full v2 bundle round-trip equality")?;

    let payload = encoded.get(17..).unwrap_or_default();
    for cut in 0..payload.len() {
        let trunc = frame_v2_payload(OptLevelTag::O2, payload.get(..cut).unwrap_or_default());
        ensure(
            AotBundle::decode(&trunc).is_err(),
            "truncated v2 payload rejected",
        )?;
    }

    let mut trailing = payload.to_vec();
    trailing.push(0);
    ensure(
        AotBundle::decode(&frame_v2_payload(OptLevelTag::O2, &trailing)).is_err(),
        "trailing byte rejected",
    )
}

/// Verifies every malformed varint, string-index, sync-tag, and opcode-tag corruption arm in v2 decode.
///
/// # Returns
/// `Ok(())` when every malformed v2 payload is rejected cleanly.
///
/// # Errors
/// Propagates unexpected decode success.
#[test]
fn rookaot_v2_malformed_varint_and_opcode_tags_cover_all_branches() -> RookResult<()> {
    let mut uleb_ovf = vec![0xFF; 10];
    let mut signed32_ovf = vec![0, 1, 3, 2, 1, 0];
    push_zigzag_i64(&mut signed32_ovf, i64::from(i32::MAX).saturating_add(10));
    let mut unsigned32_ovf = vec![0, 1, 9];
    push_uleb128(&mut unsigned32_ovf, u64::from(u32::MAX).saturating_add(10));

    let plan_prefix = |extra: &[u8]| -> Vec<u8> {
        let mut p = vec![
            0, 1, 7, 1, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        p.extend_from_slice(extra);
        p
    };

    let mut u16_ovf = plan_prefix(&[1]);
    push_uleb128(&mut u16_ovf, 70_000);

    let op_prefix = |op_bytes: &[u8]| -> Vec<u8> {
        let mut s = vec![0, 0, 0, 0, 0, 1];
        s.extend_from_slice(op_bytes);
        plan_prefix(&s)
    };

    let mut opt_reg_ovf = op_prefix(&[5, 0, 0]);
    push_uleb128(&mut opt_reg_ovf, 80_000);
    let mut lc_ovf = op_prefix(&[24, 0]);
    push_uleb128(&mut lc_ovf, 80_000);

    let bad_payloads: Vec<Vec<u8>> = vec![
        core::mem::take(&mut uleb_ovf),
        vec![0x7F],
        vec![1, 2, 0xFF, 0xFE, 0],
        vec![0, 1, 2, 5],
        vec![0, 1, 3, 5, 1, 5, 0],
        vec![0, 1, 5, 0, 99],
        signed32_ovf,
        unsigned32_ovf,
        u16_ovf,
        opt_reg_ovf,
        lc_ovf,
        vec![0, 1, 3, 0, 0, 0x80],
        vec![0, 1, 3, 1, 1, 99, 0],
        vec![0, 1, 3, 99],
        vec![0, 1, 4, 0, 2, 1, 99],
        vec![0, 1, 7, 1, 0, 0, 2, 99],
        vec![0, 1, 99],
        plan_prefix(&[0, 1, 0, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 2, 0, 99]),
        plan_prefix(&[0, 0, 1, 1, 1, 1, 3, 99]),
        op_prefix(&[99]),
        op_prefix(&[6, 0, 99]),
        op_prefix(&[7, 0, 99]),
        op_prefix(&[8, 0, 99]),
        op_prefix(&[9, 0, 99]),
        op_prefix(&[17, 99]),
        op_prefix(&[36, 0, 99]),
        op_prefix(&[38, 0, 99]),
    ];

    for bad in bad_payloads {
        ensure(
            AotBundle::decode(&frame_v2_payload(OptLevelTag::O1, &bad)).is_err(),
            "malformed v2 payload must return AotBundleCorrupt",
        )?;
    }
    Ok(())
}

/// Verifies `precompile_bundle_closures` across recursive, non-recursive, shadowed, super-assigned,
/// and synthetic malformed top-level statement shapes.
///
/// # Returns
/// `Ok(())` when all precompiled and synthetic top-level closure shapes succeed.
///
/// # Errors
/// Propagates bundle compilation or evaluation errors.
#[test]
fn precompile_bundle_closures_covers_all_top_level_shapes() -> RookResult<()> {
    let script = r"
        42L
        x <- c(1L, 2L)
        x[1L] <- 9L
        print(x[1L])
        h <<- function(z) z
        fib <- function(n) if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
        helper <- function(a, b = 10L, ...) a + b
        print(fib(10L) == 55L)
        `+` <- function(a, b) a - b
        after_shadow <- function(v) v + 1L
        print(after_shadow(5L) == 4L)
    ";
    let bundle = AotBundle::compile_source(FileId::MIN, script, OptLevelTag::O3)?;
    let bytes = bundle.encode();
    let mut s = RSession::default();
    let _ = s.eval_prelowered_bundle(&bytes)?;
    let out = s.take_stdout();
    ensure(!out.contains("FALSE"), "precompiled & shadowed semantics")?;

    let mut syn = vec![
        RVal::make_call(RVal::Null, vec![]),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![
                (None, RVal::Symbol("f_empty".to_owned())),
                (
                    None,
                    RVal::make_call(RVal::Symbol("function".to_owned()), vec![]),
                ),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("<-".to_owned()),
            vec![
                (None, RVal::Symbol("f_noname".to_owned())),
                (
                    None,
                    RVal::make_call(
                        RVal::Symbol("function".to_owned()),
                        vec![
                            (
                                None,
                                RVal::List(Rc::new(ListBox {
                                    elems: vec![RVal::MissingArg],
                                    is_pairlist: true,
                                    is_expr_vec: false,
                                    attrs: RAttrs::default(),
                                })),
                            ),
                            (None, RVal::Null),
                        ],
                    ),
                ),
            ],
        ),
    ];
    precompile_bundle_closures(&mut syn);
    ensure(syn.len() == 3, "synthetic precompile_bundle_closures ok")
}
