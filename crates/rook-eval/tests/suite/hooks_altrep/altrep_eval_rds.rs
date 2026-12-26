// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 9.1 `AltRep` protocol tests covering built-in classes (`ConstantRep`, `DeferredCoerce`,
//! `ReadOnlySliceView`), custom Rust [`AltRepBacking`], C23 `.Call` zero-copy slice borrowing,
//! streamed reductions, `AotBundle` v1/v2 fallback encoding, and `RDS` v3 round-trips.

use super::{
    C_ALTREP_FIN_CALLS, EdgeCaseAltRepBacking, QuadraticRustAltRep, SyntheticVecDataBacking,
    assert_session_errs, deser_quadratic, make_plain_extptr_kernel, phase9_ffi_altrep_kernel,
    phase9_ffi_edge_kernel,
};
use rook_core::{
    AltRepClassId, AltRepInstanceId, FileId, PointerWidth, RComplex, RDouble, RInteger, RRaw,
    WeakRefId,
};
use rook_error::{RookResult, ensure};
use rook_eval::{
    RSession,
    bundle::{AotBundle, OptLevelTag},
    coerce::{materialize_altrep_to_atomic, rank_of},
    ffi_eval::{EXTPTR_ATTR_KEY, extract_extptr_id, make_extptr_rval},
    oop::{ClassSignatureId, implicit_unclassed_s3_class},
    value::{AltRepBox, AtomicStorage, ExtPtrBox, RAttrs, RVal, VecBox},
    vm::Vm,
};
use rook_rt::{
    AltRepVector, CompressionKind, ForeignCallable, RdsAttrs, RdsDocument, RdsFormatVersion,
    RdsValue, RdsWireFormat, VecData, VecElemKind, encode_rds,
};
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// Verifies `AltRepBox` (`materialize_storage`, `PartialEq`), `ExtPtrBox`, and `extract_extptr_id`.
///
/// # Returns
/// `Ok(())` when all direct `AltRepBox` and `ExtPtrBox` unit invariants hold.
///
/// # Errors
/// Propagates materialization or assertion failures.
fn verify_altrep_box_and_extptr_unit_invariants() -> RookResult<()> {
    let make_syn = |inst: u32, kind: VecElemKind, payload: Option<VecData>| {
        AltRepBox::new(AltRepVector::new(
            AltRepInstanceId::from_raw(inst).unwrap_or(AltRepInstanceId::MIN),
            AltRepClassId::MIN,
            "syn",
            "pkg",
            Rc::new(SyntheticVecDataBacking { kind, payload }),
        ))
    };
    let ab_cplx = make_syn(
        1,
        VecElemKind::Complex,
        Some(VecData::Complex(vec![RComplex::new(
            RDouble::ONE,
            RDouble::ZERO,
        )])),
    );
    let ab_raw = make_syn(1, VecElemKind::Raw, Some(VecData::Raw(vec![RRaw::new(7)])));
    let ab_bad_list = make_syn(2, VecElemKind::List, Some(VecData::List(Vec::new())));
    let ab_fail_first = make_syn(3, VecElemKind::Double, None);
    let ab_fail_second = make_syn(4, VecElemKind::Double, None);
    let mut ab_raw_attr = ab_raw.clone();
    ab_raw_attr.attrs.class = Some(vec!["tagged".to_owned()]);
    ensure(
        matches!(ab_cplx.materialize_storage()?, AtomicStorage::Complex(_))
            && matches!(ab_raw.materialize_storage()?, AtomicStorage::Raw(v) if v == vec![7])
            && ab_bad_list.materialize_storage().is_err()
            && ab_raw == ab_raw.clone()
            && ab_raw != ab_raw_attr
            && ab_raw != ab_cplx
            && ab_fail_first != ab_fail_second,
        "AltRepBox materialize_storage and PartialEq cover all arms",
    )?;

    let extptr_one = ExtPtrBox::dangling(1);
    let extptr_two = ExtPtrBox::dangling(2);
    ensure(
        extptr_one.raw_addr() == 0 && extptr_one == extptr_one.clone() && extptr_one != extptr_two,
        "ExtPtrBox::dangling, raw_addr, and PartialEq",
    )?;

    let mut legacy_attrs = RAttrs::default();
    legacy_attrs.custom.insert(
        EXTPTR_ATTR_KEY.to_owned(),
        RVal::scalar_int(RInteger::from_finite_i32(7).unwrap_or(RInteger::ONE)),
    );
    let legacy_ep = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(Vec::new()),
        legacy_attrs,
    )));
    ensure(
        extract_extptr_id(&make_extptr_rval(9)) == Some(9)
            && extract_extptr_id(&legacy_ep) == Some(7)
            && extract_extptr_id(&RVal::Null).is_none(),
        "extract_extptr_id covers first-class ExternalPtr and legacy attr fallback",
    )
}

/// Evaluates built-in `AltRep` constructors, COW mutation, C23 `.Call`, and `RDS` v3 round-trips.
///
/// # Arguments
/// * `s` - Session with `phase9_ffi_altrep`, `quad_700`, and `quad_noser` registered.
///
/// # Returns
/// `Ok(())` when all R-level `AltRep` and `saveRDS`/`readRDS` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_altrep_protocol_script_in_session(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        r_dbl <- rep(2.5, 2000L)
        r_int <- rep.int(7L, 1500L)
        r_lgl <- rep_len(TRUE, 1200L)
        r_chr <- rep(" item ", 1050L)
        stopifnot(
            .rook_is_altrep(r_dbl), .rook_is_altrep(r_int), .rook_is_altrep(r_lgl), .rook_is_altrep(r_chr),
            identical(.rook_altrep_class(r_dbl), c("base", "constant_rep")),
            identical(.rook_altrep_class(1L:10L), c("base", "compact_arith_seq")),
            is.null(.rook_altrep_class(c(1.0, 2.0))),
            sum(r_dbl) == 5000.0, min(r_dbl) == 2.5, max(r_dbl) == 2.5,
            r_chr[1050L] == " item ", r_chr[[1L]] == " item "
        )

        r_copy <- r_dbl
        r_copy[1L] <- 100.0
        stopifnot(.rook_is_altrep(r_dbl), !.rook_is_altrep(r_copy), r_copy[1L] == 100.0, r_dbl[1L] == 2.5)

        dc_chr <- as.character(1L:2000L)
        raw_iv <- as.integer(seq_len(1200L))
        attr(raw_iv, "k") <- 1L; attr(raw_iv, "k") <- NULL
        dc_dbl <- .rook_deferred_coerce(1L:1500L, "double")
        dc_iv_chr <- .rook_deferred_coerce(c(10L, NA_integer_, 30L), "character")
        stopifnot(
            .rook_is_altrep(dc_chr),
            identical(.rook_altrep_class(dc_chr), c("base", "deferred_coerce")),
            dc_chr[1999L] == "1999", dc_chr[[2000L]] == "2000",
            sum(dc_dbl) == 1500.0 * 1501.0 / 2.0,
            is.na(dc_iv_chr[2L]), dc_iv_chr[3L] == "30"
        )

        sv_d <- .rook_slice_view(c(10.5, 20.5, 30.5))
        sv_i <- .rook_slice_view(c(4L, 5L, 6L))
        sv_raw <- .rook_slice_view(as.raw(rep(0L, 16L)))
        cr_d <- .rook_constant_rep(4.0, 3L)
        c_foreign <- .Call("phase9_ffi_altrep", 1L:5L, sv_d, sv_i, cr_d)
        stopifnot(
            .rook_is_altrep(sv_d), .rook_is_altrep(sv_i), .rook_is_altrep(sv_raw), length(sv_raw) == 2L,
            .rook_is_altrep(c_foreign),
            identical(.rook_altrep_class(c_foreign), c("c_ext_pkg", "c_triples")),
            sum(c_foreign) == 45.0, min(c_foreign) == 3.0, max(c_foreign) == 15.0
        )

        expected_sq_sum <- 700.0 * 701.0 * 1401.0 / 6.0
        stopifnot(
            abs(sum(quad_700) - expected_sq_sum) < 1e-6,
            min(quad_700) == 1.0, max(quad_700) == 490000.0,
            min(quad_noser) == -32.0, max(quad_noser) == -2.0
        )

        saveRDS(list(a = r_dbl, b = dc_chr, c = sv_d, d = quad_700, e = quad_noser), "/altrep_test.rds")
        restored <- readRDS("/altrep_test.rds")
        stopifnot(
            .rook_is_altrep(restored$a), .rook_is_altrep(restored$b),
            .rook_is_altrep(restored$c), .rook_is_altrep(restored$d),
            !.rook_is_altrep(restored$e),
            sum(restored$a) == 5000.0, restored$b[1500L] == "1500",
            abs(sum(restored$d) - expected_sq_sum) < 1e-6, sum(restored$e) == -60.0
        )
        "#,
    )?;
    Ok(())
}

/// Exercises Phase 9.1 `AltRep` end-to-end across built-in classes, custom Rust [`AltRepBacking`],
/// C23 `.Call` zero-copy slice views & COW materialization, streamed reductions, and `RDS` v3.
///
/// # Returns
/// `Ok(())` when all Phase 9.1 assertions and deterministic C finalizer checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase9_1_altrep_protocol_builtins_ffi_and_rds_roundtrip() -> RookResult<()> {
    C_ALTREP_FIN_CALLS.store(0, Ordering::Relaxed);
    verify_altrep_box_and_extptr_unit_invariants()?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "phase9_ffi_altrep",
        None,
        phase9_ffi_altrep_kernel,
    ));

    let quad_cid =
        s.vm.register_altrep_class("quad_seq", "embed_pkg", Some(deser_quadratic))?;
    let transient_cid =
        s.vm.register_altrep_class("transient_seq", "embed_pkg", None)?;
    let quad_val = s.vm.make_altrep_rval(
        quad_cid,
        Rc::new(QuadraticRustAltRep {
            count: 700,
            scale: 1.0,
            serializable: true,
        }),
    )?;
    let quad_unserial = s.vm.make_altrep_rval(
        transient_cid,
        Rc::new(QuadraticRustAltRep {
            count: 4,
            scale: -2.0,
            serializable: false,
        }),
    )?;
    s.vm.set_var(Vm::GLOBAL_ENV, "quad_700".to_owned(), quad_val);
    s.vm.set_var(Vm::GLOBAL_ENV, "quad_noser".to_owned(), quad_unserial);

    verify_altrep_protocol_script_in_session(&mut s)?;

    let rds_bytes = s.vm.io_host.vfs.read_file("/altrep_test.rds")?;
    let mut fresh_s = RSession::with_in_memory_io(Vec::new());
    fresh_s
        .vm
        .io_host
        .vfs
        .write_file("/altrep_test.rds", &rds_bytes, false)?;
    ensure(
        fresh_s
            .eval_source(FileId::MIN, "readRDS('/altrep_test.rds')")
            .is_err(),
        "unregistered custom AltRep class in RDS raises structured error",
    )?;

    assert_session_errs(
        &mut s,
        &[
            ".rook_constant_rep(list(1), 5L)",
            ".rook_constant_rep(c(1L, 2L), 5L)",
            ".rook_constant_rep(as.raw(1L), 5L)",
            ".rook_deferred_coerce(1L:5L, 'bogus')",
            ".rook_deferred_coerce(c(1.0, 2.0), 'character')",
            ".rook_deferred_coerce(list(1L), 'double')",
            ".rook_slice_view(list(1.0))",
            ".rook_slice_view(c('a', 'b'))",
            ".rook_slice_view(as.raw(c(1L, 2L, 3L)))",
        ],
    )?;

    drop(s);
    ensure(
        C_ALTREP_FIN_CALLS.load(Ordering::Relaxed) == 1,
        "C23 foreign AltRep state finalizer ran deterministically on drop",
    )
}

/// Registers all 12 [`EdgeCaseAltRepBacking`] fixtures and binds them into `s` `.GlobalEnv`.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `edge_cid` - Registered custom [`AltRepClassId`].
///
/// # Returns
/// Tuple of `(alt_raw, alt_cplx, alt_list, alt_fail_dbl, alt_chr_get_err)` handles for unit checks.
///
/// Constructs an [`EdgeCaseAltRepBacking`] fixture from compact flag and payload parameters.
///
/// # Arguments
/// * `kind` - Logical `AltRep` element kind.
/// * `count` - Logical element count.
/// * `flags` - `(no_na, extract_mode, getter_err, serialize_err)` tuple.
/// * `fast_sum_opt` - Optional fast `sum()` override.
/// * `payload` - Optional materialization [`VecData`].
///
/// # Returns
/// Configured [`EdgeCaseAltRepBacking`] instance.
const fn edge_backing(
    kind: VecElemKind,
    count: u64,
    flags: (bool, u8, bool, bool),
    fast_sum_opt: Option<RDouble>,
    payload: Option<VecData>,
) -> EdgeCaseAltRepBacking {
    EdgeCaseAltRepBacking {
        kind,
        count,
        no_na: flags.0,
        fast_sum_opt,
        extract_mode: flags.1,
        getter_err: flags.2,
        serialize_err: flags.3,
        payload,
    }
}

/// Allocates and binds all [`EdgeCaseAltRepBacking`] fixtures in `s`, returning 5 direct samples.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `edge_cid` - Registered [`AltRepClassId`] for [`EdgeCaseAltRepBacking`].
///
/// # Returns
/// `(alt_raw, alt_cplx, alt_list, alt_fail_dbl, alt_chr_get_err)` sample [`RVal`] tuple.
///
/// # Errors
/// Propagates `make_altrep_rval` allocation errors.
fn bind_edge_altrep_fixtures(
    s: &mut RSession,
    edge_cid: AltRepClassId,
) -> RookResult<(RVal, RVal, RVal, RVal, RVal)> {
    let mk =
        |sess: &mut RSession, b: EdgeCaseAltRepBacking| sess.make_altrep_rval(edge_cid, Rc::new(b));
    let raw_data = Some(VecData::Raw(vec![RRaw::new(3), RRaw::new(4)]));
    let cplx_data = Some(VecData::Complex(vec![
        RComplex::new(RDouble::ONE, RDouble::ZERO),
        RComplex::new(RDouble::ONE, RDouble::ONE),
    ]));
    let alt_raw = mk(
        s,
        edge_backing(VecElemKind::Raw, 2, (true, 0, false, false), None, raw_data),
    )?;
    let alt_cplx = mk(
        s,
        edge_backing(
            VecElemKind::Complex,
            2,
            (true, 0, false, false),
            None,
            cplx_data,
        ),
    )?;
    let alt_list = mk(
        s,
        edge_backing(
            VecElemKind::List,
            1,
            (false, 0, false, false),
            None,
            Some(VecData::List(Vec::new())),
        ),
    )?;
    let alt_fail_dbl = mk(
        s,
        edge_backing(VecElemKind::Double, 3, (false, 0, false, false), None, None),
    )?;
    let alt_chr_get_err = mk(
        s,
        edge_backing(
            VecElemKind::Character,
            2,
            (false, 0, true, false),
            None,
            None,
        ),
    )?;
    bind_named_edge_altrep_globals(s, edge_cid)?;
    for (nm, rv) in [
        ("alt_raw", alt_raw.clone()),
        ("alt_cplx", alt_cplx.clone()),
        ("alt_list", alt_list.clone()),
        ("alt_fail_dbl", alt_fail_dbl.clone()),
        ("alt_chr_get_err", alt_chr_get_err.clone()),
    ] {
        s.vm.set_var(Vm::GLOBAL_ENV, nm.to_owned(), rv);
    }
    Ok((alt_raw, alt_cplx, alt_list, alt_fail_dbl, alt_chr_get_err))
}

/// Allocates and binds the 7 secondary [`EdgeCaseAltRepBacking`] globals in `s`.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `edge_cid` - Registered [`AltRepClassId`].
///
/// # Returns
/// `Ok(())` when all 7 named `AltRep` globals are bound in `.GlobalEnv`.
///
/// # Errors
/// Propagates `make_altrep_rval` allocation errors.
fn bind_named_edge_altrep_globals(s: &mut RSession, edge_cid: AltRepClassId) -> RookResult<()> {
    for (nm, backing) in [
        (
            "alt_fail_raw",
            edge_backing(VecElemKind::Raw, 1, (false, 0, false, false), None, None),
        ),
        (
            "alt_ser_err",
            edge_backing(
                VecElemKind::Double,
                2,
                (true, 1, false, true),
                None,
                Some(VecData::Double(vec![RDouble::ONE, RDouble::ONE])),
            ),
        ),
        (
            "alt_extract_err",
            edge_backing(VecElemKind::Double, 4, (false, 2, true, false), None, None),
        ),
        (
            "alt_fast_na",
            edge_backing(
                VecElemKind::Double,
                2,
                (false, 0, false, false),
                Some(RDouble::NA),
                None,
            ),
        ),
        (
            "alt_int_no_fast",
            edge_backing(
                VecElemKind::Int,
                2,
                (true, 0, false, false),
                None,
                Some(VecData::Int(vec![RInteger::ONE, RInteger::ONE])),
            ),
        ),
        (
            "alt_int_get_err",
            edge_backing(VecElemKind::Int, 2, (false, 0, true, false), None, None),
        ),
        (
            "alt_lgl_get_err",
            edge_backing(VecElemKind::Logical, 2, (false, 0, true, false), None, None),
        ),
    ] {
        let rv = s.make_altrep_rval(edge_cid, Rc::new(backing))?;
        s.vm.set_var(Vm::GLOBAL_ENV, nm.to_owned(), rv);
    }
    Ok(())
}

/// Verifies `make_altrep_rval` guards, COW `attrs_mut`, `make_atomic_mut`, and `AotBundle` v1/v2.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `edge_cid` - Registered custom [`AltRepClassId`].
/// * `alt_int_first` - Materializable integer `AltRep` sample.
/// * `alt_fail_dbl` - Failing double `AltRep` sample.
///
/// # Returns
/// `Ok(())` when all registration guards, COW checks, and bundle round-trips pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_altrep_guards_cow_attrs_and_bundles(
    s: &mut RSession,
    edge_cid: AltRepClassId,
    alt_int_first: RVal,
    alt_fail_dbl: RVal,
) -> RookResult<()> {
    let unknown_cid = AltRepClassId::from_raw(999).unwrap_or(AltRepClassId::MIN);
    ensure(
        s.make_altrep_rval(
            unknown_cid,
            Rc::new(QuadraticRustAltRep {
                count: 2,
                scale: 1.0,
                serializable: false,
            }),
        )
        .is_err(),
        "unknown AltRepClassId rejected by make_altrep_rval",
    )?;
    s.set_pointer_width(PointerWidth::Bits32);
    ensure(
        s.make_altrep_rval(
            edge_cid,
            Rc::new(QuadraticRustAltRep {
                count: 3_000_000_000,
                scale: 1.0,
                serializable: false,
            }),
        )
        .is_err(),
        "32-bit E0906 enforced by make_altrep_rval",
    )?;
    s.set_pointer_width(PointerWidth::Bits64);

    let mut single_owner_alt = s
        .eval_source(FileId::MIN, ".rook_constant_rep(9L, 2L)")?
        .value;
    let mut single_owner_fn = s.eval_source(FileId::MIN, "function(x) x")?.value;
    let mut cow_zero = 0_u64;
    ensure(
        single_owner_alt.attrs_mut(&mut cow_zero).is_ok()
            && single_owner_fn.attrs_mut(&mut cow_zero).is_ok()
            && cow_zero == 0,
        "single-owner AltRep and Closure attrs_mut incur zero COW copies",
    )?;
    let mut fail_clone = alt_fail_dbl.clone();
    let mut cow_cnt = 0_u64;
    ensure(
        fail_clone.make_atomic_mut(&mut cow_cnt).is_err()
            && s.vm.env_attrs_mut(Vm::EMPTY_ENV).is_err()
            && s.vm.env_attrs_mut(999_999).is_err(),
        "make_atomic_mut and env_attrs_mut error paths",
    )?;

    let aot = AotBundle::new(OptLevelTag::O2, vec![alt_int_first, alt_fail_dbl]);
    let encoded_v2 = aot.encode();
    let encoded_v1 = aot.encode_v1();
    ensure(
        AotBundle::decode(&encoded_v2).is_ok() && AotBundle::decode(&encoded_v1).is_ok(),
        "AotBundle v1 and v2 encode/decode handle materializable and fallback AltRep values",
    )
}

/// Verifies OOP classification, coercion rank, COW `attrs_mut`, `AotBundle` v1/v2, and corrupt RDS setup.
///
/// # Arguments
/// * `s` - Target [`RSession`].
/// * `edge_cid` - Registered custom [`AltRepClassId`].
/// * `fixtures` - `(alt_raw, alt_cplx, alt_list, alt_fail_dbl, alt_chr_get_err)` tuple.
///
/// # Returns
/// `Ok(())` when all structural and bundle invariants hold and `.GlobalEnv` edge fixtures are bound.
///
/// # Errors
/// Propagates evaluation, serialization, or assertion failures.
fn verify_altrep_structural_oop_and_bundle_invariants(
    s: &mut RSession,
    edge_cid: AltRepClassId,
    fixtures: (RVal, RVal, RVal, RVal, RVal),
) -> RookResult<()> {
    let (alt_raw, alt_cplx, alt_list, alt_fail_dbl, alt_chr_get_err) = fixtures;
    let alt_lgl_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep(TRUE, 3L)")?
        .value;
    let alt_int_first = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 3L)")?
        .value;
    let alt_int_second = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 3L)")?
        .value;
    let alt_int_len4 = s
        .eval_source(FileId::MIN, ".rook_constant_rep(7L, 4L)")?
        .value;
    let alt_dbl_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep(2.5, 3L)")?
        .value;
    let alt_dbl_na = s
        .eval_source(FileId::MIN, ".rook_constant_rep(NA_real_, 3L)")?
        .value;
    let alt_chr_v = s
        .eval_source(FileId::MIN, ".rook_constant_rep('hi', 3L)")?
        .value;
    let ep_v = s
        .eval_source(FileId::MIN, ".Call('make_plain_extptr')")?
        .value;
    let wr_v = s
        .eval_source(FileId::MIN, ".rook_make_weakref(new.env())")?
        .value;

    for sample in [
        &alt_lgl_v,
        &alt_int_first,
        &alt_dbl_v,
        &alt_cplx,
        &alt_chr_v,
        &alt_raw,
        &alt_list,
        &ep_v,
        &wr_v,
    ] {
        ensure(
            ClassSignatureId::classify(sample).is_some()
                && implicit_unclassed_s3_class(sample).is_some()
                && !s.vm.class_of(sample).is_empty()
                && !sample.typeof_str().is_empty(),
            "ClassSignatureId::classify, implicit_unclassed_s3_class, class_of, typeof_str cover all variants",
        )?;
    }
    for ranked in [
        &alt_raw,
        &alt_lgl_v,
        &alt_int_first,
        &alt_dbl_v,
        &alt_cplx,
        &alt_chr_v,
        &alt_list,
    ] {
        ensure(
            rank_of(ranked).is_ok(),
            "rank_of covers all AltRep VecElemKind arms",
        )?;
    }
    ensure(
        alt_int_first == alt_int_second
            && alt_int_first != alt_int_len4
            && !alt_int_first.is_no_na_dbl()
            && !alt_dbl_na.is_no_na_dbl()
            && alt_dbl_v.is_no_na_dbl(),
        "AltRepBox PartialEq structural equality, length mismatch, and is_no_na_dbl",
    )?;
    if let RVal::AltRep(ref ab_f) = alt_fail_dbl {
        ensure(
            materialize_altrep_to_atomic(ab_f).is_err(),
            "materialize_altrep_to_atomic err",
        )?;
    }
    if let RVal::AltRep(ref ab_ce) = alt_chr_get_err {
        ensure(
            ab_ce.materialize_storage().is_err(),
            "Character AltRep get_str err",
        )?;
    }
    verify_altrep_guards_cow_attrs_and_bundles(s, edge_cid, alt_int_first, alt_fail_dbl)
}

/// Builds and initializes the exhaustive Phase 9 edge-coverage [`RSession`].
///
/// # Returns
/// Initialized [`RSession`] with custom `AltRep`, `legacy_ep`, `bad_env`, `bad_wr`, and `corrupt_altrep_rds`.
///
/// # Errors
/// Propagates registration, evaluation, or assertion failures.
pub(super) fn build_phase9_exhaustive_session() -> RookResult<RSession> {
    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "make_plain_extptr",
        None,
        make_plain_extptr_kernel,
    ));
    s.register_foreign_callable(ForeignCallable::new_handle(
        "phase9_ffi_edge",
        None,
        phase9_ffi_edge_kernel,
    ));
    let edge_cid = s.register_altrep_class("edge_cls", "edge_pkg", None)?;
    let fixtures = bind_edge_altrep_fixtures(&mut s, edge_cid)?;
    verify_altrep_structural_oop_and_bundle_invariants(&mut s, edge_cid, fixtures)?;

    let mut legacy_attrs = RAttrs::default();
    legacy_attrs
        .custom
        .insert(EXTPTR_ATTR_KEY.to_owned(), RVal::scalar_int(RInteger::ONE));
    let legacy_ep = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(Vec::new()),
        legacy_attrs,
    )));
    let corrupt_altrep_rds = encode_rds(
        &RdsDocument {
            root: RdsValue::AltRepState {
                package_name: "base".to_owned(),
                class_name: "constant_rep".to_owned(),
                state: Vec::new(),
                attrs: RdsAttrs::default(),
            },
            envs: Vec::new(),
        },
        RdsWireFormat::NativeBinary,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    s.vm.set_var(Vm::GLOBAL_ENV, "legacy_ep".to_owned(), legacy_ep);
    s.vm.set_var(Vm::GLOBAL_ENV, "bad_env".to_owned(), RVal::Env(999_999));
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "bad_wr".to_owned(),
        RVal::WeakRef(WeakRefId::from_raw(999_999).unwrap_or(WeakRefId::MIN)),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "corrupt_altrep_rds".to_owned(),
        RVal::raw_vec(corrupt_altrep_rds),
    );
    Ok(s)
}

/// Runs `AltRep` arithmetic, `rle`/`table`/`data.frame`, coercion, long `colon`/`rep`, and `deparse` checks.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all arithmetic, tabular, coercion, and formatting edge assertions pass.
///
/// # Errors
/// Propagates evaluation failures.
pub(super) fn verify_phase9_exhaustive_altrep_arith_and_coerce(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        cr_lgl_t <- .rook_constant_rep(TRUE, 4L)
        cr_lgl_f <- .rook_constant_rep(FALSE, 4L)
        cr_lgl_na <- .rook_constant_rep(NA, 4L)
        cr_int <- .rook_constant_rep(7L, 4L)
        cr_int_2 <- .rook_constant_rep(2L, 4L)
        cr_int_na <- .rook_constant_rep(NA_integer_, 4L)
        cr_dbl_2 <- .rook_constant_rep(2.0, 4L)
        cr_dbl_5 <- .rook_constant_rep(5.0, 4L)
        cr_dbl_1 <- .rook_constant_rep(1.0, 4L)
        cr_chr <- .rook_constant_rep("ab", 4L)

        stopifnot(
            identical(1L + cr_lgl_t, c(2L, 2L, 2L, 2L)), identical(1L + cr_int, c(8L, 8L, 8L, 8L)),
            length(1L + alt_cplx) == 2L, sum(cr_int) == 28L, is.na(sum(cr_int_na)),
            sum(alt_int_no_fast) == 2L, is.na(sum(alt_fast_na, na.rm = FALSE)),
            sum(alt_fast_na, na.rm = TRUE) == 0.0, sum(alt_ser_err) == 0.0,
            is.na(sum(alt_fail_dbl, na.rm = FALSE)), sum(alt_fail_dbl, na.rm = TRUE) == 2.0,
            min(cr_int, cr_int_2) == 2L, max(cr_int_2, cr_int) == 7L, min(alt_int_no_fast) == 1L,
            max(cr_dbl_2, cr_dbl_5, cr_dbl_1) == 5.0,
            min(cr_dbl_5, cr_dbl_2, .rook_constant_rep(9.0, 2L)) == 2.0
        )

        rle_res <- rle(cr_int); tbl_res <- table(cr_int); astbl_res <- as.table(cr_int)
        df_ok <- data.frame(a = 1:3); df_ok$b <- .rook_constant_rep(2.5, 3L)
        df_fail <- data.frame(a = 1:3); df_fail$b <- alt_fail_dbl
        print(df_ok); print(df_fail)
        stopifnot(
            rle_res$lengths == 4L, length(tbl_res) == 1L, length(astbl_res) == 4L,
            identical(duplicated(df_ok), c(FALSE, FALSE, FALSE)),
            identical(duplicated(df_fail), c(FALSE, FALSE, FALSE)),
            identical(as.raw(.rook_constant_rep(3L, 2L)), as.raw(c(3L, 3L))),
            identical(as.logical(cr_int), c(TRUE, TRUE, TRUE, TRUE)),
            identical(as.integer(cr_dbl_2), c(2L, 2L, 2L, 2L)),
            identical(as.character(cr_int), c("7", "7", "7", "7")),
            length(as.list(cr_int)) == 4L,
            identical(is.na(cr_int), c(FALSE, FALSE, FALSE, FALSE)),
            identical(is.na(cr_int_na), c(TRUE, TRUE, TRUE, TRUE)),
            identical(is.finite(cr_dbl_2), c(TRUE, TRUE, TRUE, TRUE))
        )

        eager_iv <- c(1:1050, 9L); dc_auto <- as.double(eager_iv)
        attr_iv <- eager_iv; attr(attr_iv, "tag") <- 1L; dc_non_auto <- as.double(attr_iv)
        as.character.my_s3_c <- function(x, ...) "custom_s3_chr"
        stopifnot(
            .rook_is_altrep(dc_auto), !.rook_is_altrep(dc_non_auto),
            as.character(structure(1L, class = "my_s3_c")) == "custom_s3_chr",
            identical(as.character(1:3), c("1", "2", "3")),
            identical(.rook_deferred_coerce(1:5)[2L], "2"),
            length((-2000000000L):(2000000000L)) == 4000000001.0,
            length((-2000000000.0):(2000000000.0)) == 4000000001.0,
            length((3000000000.0):(3000000002.0)) == 3L,
            length((3000000000.0):(3010000000.0)) == 10000001L,
            typeof(seq_len(10000000.0)) == "integer",
            length(seq_len(1000000000L)) == 1000000000L,
            identical(seq_len(TRUE), 1L), length(seq_len(5.0)) == 5L,
            length(seq_len(c(2.0, 9.0))) == 2L,
            length(rep(1L, length.out = 2000L)) == 2000L,
            length(rep(1L, length.out = 5L)) == 5L,
            .rook_is_altrep(rep(1L, each = 50L, times = 30L)),
            .rook_is_altrep(rep(1L, each = 2000L)),
            length(rep(1L, each = 2L, times = 3L)) == 6L,
            length(integer(c(3.0, 9.0))) == 3L
        )
        "#,
    )?;
    Ok(())
}

/// Runs `AltRep` `format`/`deparse`, COW `attrs_mut`, 1D/2D/3D subsetting, and `.Call("phase9_ffi_edge")`.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all formatting, COW, subsetting, and FFI edge checks pass.
///
/// # Errors
/// Propagates evaluation failures.
pub(super) fn verify_phase9_exhaustive_altrep_subset_and_ffi(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        big_cr <- .rook_constant_rep(1L, 300L)
        print(big_cr); print(alt_fail_dbl)
        ep_p <- .Call("make_plain_extptr"); print.externalptr(ep_p)
        wr_p <- .rook_make_weakref(new.env())
        stopifnot(
            nchar(do.call(deparse, list(cr_int))) > 0L,
            grepl("altrep:integer:300", do.call(deparse, list(big_cr))),
            grepl("altrep:double:3", do.call(deparse, list(alt_fail_dbl))),
            grepl("weakref", do.call(deparse, list(wr_p)))
        )

        uniq_alt <- .rook_constant_rep(1L, 3L); attr(uniq_alt, "u") <- 1L
        sh_alt1 <- .rook_constant_rep(2L, 3L); sh_alt2 <- sh_alt1; attr(sh_alt1, "s") <- 2L
        uniq_fn <- function(x) x; attr(uniq_fn, "u") <- 1L
        sh_fn1 <- function(x) x + 1L; sh_fn2 <- sh_fn1; attr(sh_fn1, "s") <- 2L
        m_chr <- cr_chr; m_chr[1L] <- "z"
        m_lgl <- cr_lgl_t; m_lgl[1L] <- FALSE
        m_int <- cr_int; m_int[1L] <- 99L
        stopifnot(
            is.null(attr(sh_alt2, "s")), is.null(attr(sh_fn2, "s")),
            m_chr[1L] == "z", !m_lgl[1L], m_int[1L] == 99L
        )

        base3 <- c(10L, 20L, 30L)
        stopifnot(
            identical(base3[.rook_constant_rep(2.0, 2L)], c(20L, 20L)),
            identical(base3[.rook_constant_rep(NA_real_, 2L)], c(NA_integer_, NA_integer_)),
            identical(base3[.rook_constant_rep(Inf, 1L)], NA_integer_),
            identical(base3[.rook_constant_rep(2L, 2L)], c(20L, 20L)),
            identical(cr_int[c(0L, NA_integer_, 1L, 99L)], c(NA_integer_, 7L, NA_integer_)),
            identical(cr_dbl_2[c(0L, NA_integer_, 1L, 99L)], c(NA_real_, 2.0, NA_real_)),
            identical(cr_lgl_t[c(0L, NA_integer_, 1L, 99L)], c(NA, TRUE, NA)),
            identical(cr_lgl_f[1L], FALSE), is.na(cr_lgl_na[1L]),
            identical(cr_chr[c(0L, NA_integer_, 1L, 99L)], c(NA_character_, "ab", NA_character_)),
            identical(alt_raw[1L], as.raw(3L)), identical(cr_int[-1L], c(7L, 7L, 7L)),
            cr_int[[1L]] == 7L, cr_lgl_t[[1L]], !cr_lgl_f[[1L]], is.na(cr_lgl_na[[1L]]),
            identical(alt_raw[[1L]], as.raw(3L)), c(99L)[[-5L]] == 99L,
            length(.rook_constant_rep(4.0, 70000L)[1:70000]) == 70000L
        )
        named_alt <- .rook_constant_rep(5L, 2L); names(named_alt) <- c("x", "y")
        mat_alt <- .rook_constant_rep(3.0, 6L); dim(mat_alt) <- c(2L, 3L)
        arr_alt <- .rook_constant_rep(4.0, 8L); dim(arr_alt) <- c(2L, 2L, 2L)
        stopifnot(
            named_alt["y"] == 5L, named_alt[1L] == 5L,
            mat_alt[1L, 2L] == 3.0, mat_alt[cbind(1L, 2L)] == 3.0,
            mat_alt[[1L, 2L]] == 3.0, arr_alt[1L, 1L, 1L] == 4.0
        )

        env_ffi <- new.env(parent = emptyenv())
        makeActiveBinding("act_ok", function() 123L, env_ffi)
        makeActiveBinding("act_boom", function() stop("ffi_act_err"), env_ffi)
        ep_res <- .Call("phase9_ffi_edge", cr_lgl_t, cr_int, cr_dbl_2, cr_chr, alt_raw, alt_fail_dbl, ep_p, wr_p, env_ffi)
        stopifnot(typeof(ep_res) == "externalptr")
        "#,
    )?;
    Ok(())
}
