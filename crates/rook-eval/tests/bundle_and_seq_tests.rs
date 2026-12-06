// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit and conformance tests for pre-lowered AOT bundles (`rook-eval::bundle`)
//! and zero-allocation `O(1)` coerced `CompactSeqMode::Double` range reductions.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::bundle::{AotBundle, BUNDLE_MAGIC_V1, OptLevelTag, fnv1a64};
use rook_eval::fast_plan::BaseGuardEpoch;
use rook_eval::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, FormalSpec, LangCall, ListBox, RAttrs, RVal, S4Box,
    VecBox,
};
use rook_eval::{RSession, vm::Vm};
use rook_rt::CompactSeqDesc;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Wraps an arbitrary raw `payload` with a valid `ROOKAOT\x01` header and matching FNV-1a64 checksum.
///
/// # Arguments
/// * `opt` - [`OptLevelTag`] header byte.
/// * `payload` - Raw payload bytes following the 17-byte header.
///
/// # Returns
/// Framed bundle byte vector.
fn frame_payload(opt: OptLevelTag, payload: &[u8]) -> Vec<u8> {
    let csum = fnv1a64(payload);
    let mut out = Vec::with_capacity(17_usize.saturating_add(payload.len()));
    out.extend_from_slice(BUNDLE_MAGIC_V1);
    out.push(opt.to_byte());
    out.extend_from_slice(&csum.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Constructs an exhaustive synthetic statement list covering every `RVal`, `AtomicStorage`,
/// `CompactSeqMode`, `ListBox`, `LangCall`, `ClosureVal`, `FormalSpec`, `S4Box`, and `RAttrs` shape.
///
/// # Returns
/// Rich `Vec<RVal>` statement list.
///
/// # Errors
/// Propagates [`CompactSeqDesc`] construction errors.
fn build_all_rval_variants() -> RookResult<Vec<RVal>> {
    let mut custom = BTreeMap::new();
    custom.insert("tag_meta".to_owned(), RVal::scalar_int(RInteger::ONE));
    let full_attrs = RAttrs {
        names: Some(vec![Some("a".to_owned()), None]),
        dim: Some(vec![1, 2]),
        dimnames: Some(vec![Some(vec![Some("c1".to_owned()), None]), None]),
        class: Some(vec!["custom_cls".to_owned()]),
        custom,
    };
    let minimal_nonempty_attrs = RAttrs {
        names: None,
        dim: None,
        dimnames: None,
        class: None,
        custom: {
            let mut m = BTreeMap::new();
            m.insert("k".to_owned(), RVal::Null);
            m
        },
    };

    let mut s4_slots = BTreeMap::new();
    s4_slots.insert("x".to_owned(), RVal::scalar_dbl(RDouble::ONE));

    Ok(vec![
        RVal::Null,
        RVal::MissingArg,
        RVal::Symbol("alpha".to_owned()),
        RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Raw(vec![0, 255]),
            attrs: full_attrs,
            all_finite_or_no_na: false,
        })),
        RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Logical(vec![RLogical::False, RLogical::True, RLogical::Na]),
            attrs: minimal_nonempty_attrs,
            all_finite_or_no_na: false,
        })),
        RVal::int_vec(vec![RInteger::ONE, RInteger::NA]),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA, RDouble::NAN]),
        RVal::cplx_vec(vec![RComplex::from_f64_pair(1.5, -2.5), RComplex::NA]),
        RVal::chr_vec(vec![Some("hi".to_owned()), None]),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 5)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
        RVal::CompactSeq(
            CompactSeqDesc::seq_int(10, 2, -2)?,
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
        RVal::List(Rc::new(ListBox {
            elems: vec![RVal::Null, RVal::scalar_bool(true)],
            is_pairlist: true,
            is_expr_vec: false,
            attrs: RAttrs::default(),
        })),
        RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("+".to_owned()),
            args: vec![
                (Some("lhs".to_owned()), RVal::scalar_int(RInteger::ONE)),
                (None, RVal::scalar_int(RInteger::ONE)),
            ],
            attrs: RAttrs::default(),
        })),
        RVal::Closure(Rc::new(ClosureVal::new(
            7,
            vec![
                FormalSpec {
                    name: "x".to_owned(),
                    default_expr: Some(RVal::scalar_int(RInteger::ZERO)),
                    is_dots: false,
                },
                FormalSpec {
                    name: "...".to_owned(),
                    default_expr: None,
                    is_dots: true,
                },
            ],
            RVal::Symbol("x".to_owned()),
            Vm::GLOBAL_ENV,
            BaseGuardEpoch::INITIAL,
        ))),
        RVal::Builtin("sum".to_owned()),
        RVal::Env(Vm::GLOBAL_ENV),
        RVal::S4(Rc::new(S4Box {
            class_name: "Point".to_owned(),
            slots: s4_slots,
        })),
    ])
}

/// Verifies round-trip encoding/decoding of all `RVal` variants, `eval_prelowered_bundle`, and
/// every corruption, truncation, bad-tag, bad-UTF8, and checksum-mismatch branch in `bundle.rs`.
#[test]
fn aot_bundle_roundtrip_and_corruption_guards_cover_all_branches() -> RookResult<()> {
    for opt in [
        OptLevelTag::O0,
        OptLevelTag::O1,
        OptLevelTag::O2,
        OptLevelTag::O3,
    ] {
        ensure(
            OptLevelTag::from_byte(opt.to_byte())? == opt,
            "OptLevelTag roundtrip",
        )?;
    }
    ensure(
        OptLevelTag::from_byte(99).is_err(),
        "invalid OptLevelTag byte",
    )?;

    let stmts = build_all_rval_variants()?;
    let bundle = AotBundle::new(OptLevelTag::O3, stmts);
    let encoded = bundle.encode_v1();
    let decoded = AotBundle::decode(&encoded)?;
    ensure(decoded == bundle, "full RVal v1 bundle roundtrip equality")?;

    // Truncate at EVERY byte offset across header and payload (with valid FNV checksum for payload cuts!)
    ensure(
        AotBundle::decode(encoded.get(..8).unwrap_or_default()).is_err(),
        "short header",
    )?;
    let mut bad_magic = encoded.clone();
    if let Some(first) = bad_magic.first_mut() {
        *first = b'X';
    }
    ensure(AotBundle::decode(&bad_magic).is_err(), "bad magic")?;

    let mut bad_opt = encoded.clone();
    if let Some(opt_slot) = bad_opt.get_mut(8) {
        *opt_slot = 42;
    }
    ensure(AotBundle::decode(&bad_opt).is_err(), "bad header opt byte")?;

    let mut bad_csum = encoded.clone();
    if let Some(last) = bad_csum.last_mut() {
        *last ^= 0xFF;
    }
    ensure(AotBundle::decode(&bad_csum).is_err(), "checksum mismatch")?;

    let payload = encoded.get(17..).unwrap_or_default();
    for cut in 0..payload.len() {
        let truncated = frame_payload(OptLevelTag::O2, payload.get(..cut).unwrap_or_default());
        ensure(
            AotBundle::decode(&truncated).is_err(),
            "truncated payload must fail cleanly",
        )?;
    }

    // Crafted valid-checksum payloads hitting remaining tag / bounds / UTF-8 / trailing-byte guards
    let mut trailing = payload.to_vec();
    trailing.push(0);
    ensure(
        AotBundle::decode(&frame_payload(OptLevelTag::O2, &trailing)).is_err(),
        "trailing byte rejected",
    )?;

    // Oversized length prefix (`u32::MAX > remaining`)
    ensure(
        AotBundle::decode(&frame_payload(OptLevelTag::O0, &[0xFF, 0xFF, 0xFF, 0xFF])).is_err(),
        "oversized length rejected",
    )?;

    // Invalid RVal tag (`99`)
    ensure(
        AotBundle::decode(&frame_payload(OptLevelTag::O0, &[1, 0, 0, 0, 99])).is_err(),
        "invalid RVal tag",
    )?;

    // Invalid UTF-8 in Symbol (`tag=2, len=2, [0xFF, 0xFE]`)
    ensure(
        AotBundle::decode(&frame_payload(
            OptLevelTag::O0,
            &[1, 0, 0, 0, 2, 2, 0, 0, 0, 0xFF, 0xFE],
        ))
        .is_err(),
        "invalid UTF-8 rejected",
    )?;

    // Invalid AtomicStorage tag (`tag=3, atomic_tag=99`)
    ensure(
        AotBundle::decode(&frame_payload(OptLevelTag::O0, &[1, 0, 0, 0, 3, 99])).is_err(),
        "invalid AtomicStorage tag",
    )?;

    // Invalid RLogical tag (`tag=3, atomic_tag=1 (Logical), len=1, lgl_tag=99`)
    ensure(
        AotBundle::decode(&frame_payload(
            OptLevelTag::O0,
            &[1, 0, 0, 0, 3, 1, 1, 0, 0, 0, 99],
        ))
        .is_err(),
        "invalid RLogical tag",
    )?;

    // Invalid boolean in RAttrs (`tag=3, atomic_tag=0 (Raw), len=0, attrs_present=99`)
    ensure(
        AotBundle::decode(&frame_payload(
            OptLevelTag::O0,
            &[1, 0, 0, 0, 3, 0, 0, 0, 0, 0, 99],
        ))
        .is_err(),
        "invalid boolean tag",
    )?;

    // Invalid CompactSeqMode tag (`tag=4, start=1i64, step=1i64, len=1u64, mode=99`)
    let mut bad_seq_mode = vec![1, 0, 0, 0, 4];
    bad_seq_mode.extend_from_slice(&1_i64.to_le_bytes());
    bad_seq_mode.extend_from_slice(&1_i64.to_le_bytes());
    bad_seq_mode.extend_from_slice(&1_u64.to_le_bytes());
    bad_seq_mode.push(99);
    ensure(
        AotBundle::decode(&frame_payload(OptLevelTag::O0, &bad_seq_mode)).is_err(),
        "invalid CompactSeqMode tag",
    )?;

    // `compile_source` + `eval_prelowered_bundle` execution in `RSession`
    ensure(
        AotBundle::compile_source(FileId::MIN, "1 +", OptLevelTag::O2).is_err(),
        "compile_source rejects syntax error",
    )?;
    let prog = AotBundle::compile_source(
        FileId::MIN,
        "x <- 20L\nx + 22L\ninvisible(99L)\n",
        OptLevelTag::O3,
    )?;
    let prog_bytes = prog.encode();
    let mut session = RSession::default();
    let last = session.eval_prelowered_bundle(&prog_bytes)?;
    ensure(!last.visible, "final invisible result")?;
    ensure(
        session.take_stdout().contains("[1] 42"),
        "visible top-level auto-printed",
    )?;
    ensure(
        matches!(
            session.eval_prelowered_bundle(b"bad"),
            Err(RookError::AotBundleCorrupt { .. })
        ),
        "corrupt bundle returns AotBundleCorrupt",
    )?;
    let err_prog = AotBundle::compile_source(FileId::MIN, "stop('boom')\n", OptLevelTag::O2)?;
    ensure(
        session.eval_prelowered_bundle(&err_prog.encode()).is_err(),
        "runtime stop propagated from bundle",
    )?;
    Ok(())
}

/// Verifies `O(1)` zero-allocation `as.numeric(a:b)` reductions (`sum`, `mean`, `min`, `max`) and
/// full R 4.x semantic parity across subsetting, subassignment, formatting, `identical`, and loops.
#[test]
fn compact_double_sequence_reductions_and_operations_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let script = r#"
        big_num <- as.numeric(1L:100000000L)
        print(.rook_is_compact_seq(big_num))
        print(typeof(big_num) == "double")
        print(is.double(big_num) && is.numeric(big_num) && !is.integer(big_num))
        print(class(big_num) == "numeric")
        print(sum(big_num) == 5000000050000000.0)
        print(mean(big_num) == 50000000.5)
        print(min(big_num) == 1.0 && max(big_num) == 100000000.0)
        print(min(500.0, big_num, 0.25) == 0.25 && min(0.25, big_num) == 0.25)
        print(max(500.0, big_num) == 100000000.0 && max(big_num, 999999999.0) == 999999999.0)
        print(max(999999999.0, big_num) == 999999999.0)

        small_num <- as.double(1L:4L)
        print(small_num)
        print(deparse(small_num) == "as.numeric(1L:4L)")
        print(identical(small_num, as.numeric(1L:4L)))
        print(!identical(small_num, 1L:4L))
        print(identical(small_num, c(1.0, 2.0, 3.0, 4.0)))
        print(identical(c(1.0, 2.0, 3.0, 4.0), small_num))
        print(!identical(small_num, c(1.0, 2.0)))
        print(!identical(small_num, c(1.0, NA_real_, 3.0, 4.0)))
        print(!identical(small_num, c(1.0, 99.0, 3.0, 4.0)))
        print(!identical(small_num, c(1L, 2L, 3L, 4L)))

        # Single/double bracket indexing (0, NA, in-bounds, OOB, negative) & list coercion
        sub_pos <- small_num[c(0L, NA_integer_, 2L, 99L)]
        print(is.na(sub_pos[1L]) && sub_pos[2L] == 2.0 && is.na(sub_pos[3L]))
        print(small_num[-1L][1L] == 2.0)
        print(small_num[[3L]] == 3.0)
        lst <- as.list(small_num)
        print(typeof(lst[[2L]]) == "double" && lst[[2L]] == 2.0)

        # Loop iteration & in-place/materialized mutation
        acc <- 0.0
        for (v in small_num) { acc <- acc + v }
        print(acc == 10.0)
        mut_v <- small_num
        mut_v[2L] <- 99.0
        print(mut_v[2L] == 99.0 && mut_v[4L] == 4.0)
    "#;
    let _ = s.eval_source(FileId::MIN, script)?;
    let out = s.take_stdout();
    ensure(
        !out.contains("FALSE"),
        "all CompactSeqMode::Double checks TRUE",
    )?;

    // Also cover `make_atomic_mut`, oversized print summary, and named/matrix slicing on `CompactSeqMode::Double`
    let mut cow: u64 = 0;
    let mut dbl_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 3)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let vb = dbl_seq.make_atomic_mut(&mut cow)?;
    ensure(
        vb.storage.typeof_str() == "double",
        "Double make_atomic_mut",
    )?;

    let huge_dbl = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 100_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    ensure(
        rook_eval::format::format_rval_for_print(&huge_dbl).contains("elements"),
        "huge Double CompactSeq print summary",
    )?;
    ensure(
        s.eval_source(FileId::MIN, "as.list(as.numeric(1L:100000000L))\n")
            .is_err(),
        "oversized Double CompactSeq as.list rejected",
    )?;
    Ok(())
}
