// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage tests for `ForeignCAltRepBacking`, `AltRepVector`, `AltRepRegistry`, `RDS`, and `C23` ABI.

use super::mock_ports_fixtures::{
    AltRepFfiMockPort, CustomKindBacking, FOREIGN_STATE_DROPS, c_extract_region_err,
    c_extract_region_ok, c_fast_sum_cond, c_get_f64_err, c_get_f64_ok, c_get_i32_err, c_get_i32_ok,
    c_get_utf8_err, c_get_utf8_modes, deser_custom_kind, record_foreign_state_drop,
};
use rook_core::{AltRepClassId, AltRepInstanceId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::VecElemKind;
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::CompactSeqDesc;
use rook_rt_ffi::{
    AltRepBacking, AltRepRegistry, AltRepVector, ArithSeqElemMode, ConstantRepScalar,
    DeferredCoerceAltRep, DeferredCoerceTarget, ForeignCAltRepBacking, ReadOnlySliceViewAltRep,
    RookAltRepClassDef, RookAltRepClassVtable, RookContext, RookFfiStatus, RookFfiTypeTag,
    RookHandle, Sortedness, ffi_tag_to_altrep_elem_kind, invoke_handle_kernel,
    rook_ffi_altrep_class_id, rook_ffi_clear_error, rook_ffi_is_altrep, rook_ffi_make_altrep,
    rook_ffi_register_altrep_class,
};
use rook_rt_io::compression::CompressionKind;
use rook_rt_io::rds::{
    RdsAttrs, RdsDocument, RdsFormatVersion, RdsValue, RdsWireFormat, decode_rds, encode_rds,
};
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// Exercises `ForeignCAltRepBacking` `Double` callbacks, region extraction, and deterministic `Drop`.
#[test]
fn foreign_c_altrep_double_callbacks_and_drop_cover_all_branches() -> RookResult<()> {
    FOREIGN_STATE_DROPS.store(0, Ordering::Relaxed);
    let mut region_three = [RDouble::ZERO; 3];
    let vtable_double = RookAltRepClassVtable {
        elem_kind: VecElemKind::Double,
        known_no_na: false,
        sortedness: Sortedness::Increasing.to_u8(),
        get_f64: Some(c_get_f64_ok),
        get_i32: None,
        get_utf8: None,
        fast_sum_f64: Some(c_fast_sum_cond),
        extract_region_f64: Some(c_extract_region_ok),
    };
    ensure(
        format!("{vtable_double:?}").contains("RookAltRepClassVtable"),
        "RookAltRepClassVtable Debug",
    )?;
    {
        let foreign_double = ForeignCAltRepBacking {
            len: 3,
            state_addr: 0x1234,
            vtable: vtable_double,
            state_finalizer: Some(record_foreign_state_drop),
        };
        ensure(
            format!("{foreign_double:?}").contains("ForeignCAltRepBacking")
                && foreign_double.len() == 3
                && !foreign_double.is_empty()
                && foreign_double.elem_kind() == VecElemKind::Double
                && !foreign_double.is_known_no_na()
                && foreign_double.is_sorted() == Sortedness::Increasing
                && foreign_double.get_f64(0)? == RDouble::from_f64(10.0)
                && foreign_double.get_f64(9).is_err()
                && foreign_double.get_i32(0)?.to_finite_i32() == Some(10)
                && foreign_double.get_i32(9).is_err()
                && foreign_double.get_str(0)? == Some("10".to_owned())
                && foreign_double.get_str(2)?.is_none()
                && foreign_double.get_str(9).is_err()
                && foreign_double.fast_sum_f64(false).is_none()
                && foreign_double.fast_sum_f64(true) == Some(RDouble::from_f64(77.5))
                && foreign_double.fast_min_max_f64().is_none()
                && foreign_double.extract_region_f64(9, &mut region_three)? == 0
                && foreign_double.extract_region_f64(0, &mut [])? == 0
                && foreign_double.extract_region_f64(0, &mut region_three)? == 3
                && region_three.first().copied().map(RDouble::to_f64) == Some(50.0)
                && matches!(foreign_double.materialize()?, VecData::Double(v) if v.len() == 3)
                && foreign_double.serialize_state()?.is_none(),
            "ForeignCAltRepBacking Double callbacks & fallbacks",
        )?;
    }
    ensure(
        FOREIGN_STATE_DROPS.load(Ordering::Relaxed) == 1,
        "ForeignCAltRepBacking state_finalizer ran on drop",
    )
}

/// Exercises `ForeignCAltRepBacking` `Int`, `Logical`, and `Character` callbacks and fallbacks.
#[test]
fn foreign_c_altrep_int_logical_and_char_cover_all_branches() -> RookResult<()> {
    let mut region_pair = [RDouble::ZERO; 2];
    let vtable_integer = RookAltRepClassVtable {
        elem_kind: VecElemKind::Int,
        known_no_na: false,
        sortedness: 0,
        get_f64: None,
        get_i32: Some(c_get_i32_ok),
        get_utf8: None,
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    let foreign_integer = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: vtable_integer,
        state_finalizer: None,
    };
    let foreign_logical = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Logical,
            ..vtable_integer
        },
        state_finalizer: None,
    };
    let foreign_char = ForeignCAltRepBacking {
        len: 4,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Character,
            known_no_na: false,
            sortedness: 0,
            get_f64: None,
            get_i32: None,
            get_utf8: Some(c_get_utf8_modes),
            fast_sum_f64: None,
            extract_region_f64: None,
        },
        state_finalizer: None,
    };
    ensure(
        foreign_integer.get_i32(0)?.to_finite_i32() == Some(100)
            && foreign_integer.get_f64(0)? == RDouble::from_f64(100.0)
            && foreign_integer.get_str(0)? == Some("100".to_owned())
            && foreign_integer.get_str(1)?.is_none()
            && foreign_integer.fast_sum_f64(true).is_none()
            && foreign_integer.extract_region_f64(0, &mut region_pair)? == 2
            && matches!(foreign_integer.materialize()?, VecData::Int(v) if v.len() == 2)
            && matches!(foreign_logical.materialize()?, VecData::Logical(v) if v.len() == 2)
            && foreign_char.get_i32(0).is_err()
            && foreign_char.get_f64(0).is_err()
            && foreign_char.materialize_strings()?
                == vec![
                    Some("alpha".to_owned()),
                    None,
                    Some(String::new()),
                    Some(String::new()),
                ]
            && matches!(foreign_char.materialize()?, VecData::Character(v) if v.len() == 4),
        "ForeignCAltRepBacking Int, Logical, and Character modes",
    )
}

/// Exercises `ForeignCAltRepBacking` numeric (`Double`/`Int`/`Logical`) callback failure propagation.
#[test]
fn foreign_c_altrep_numeric_error_propagation_covers_all_branches() -> RookResult<()> {
    let mut region_single = [RDouble::ZERO; 1];
    let failing_double = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Double,
            known_no_na: false,
            sortedness: 0,
            get_f64: Some(c_get_f64_err),
            get_i32: None,
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: Some(c_extract_region_err),
        },
        state_finalizer: None,
    };
    let failing_double_unbuffered = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            extract_region_f64: None,
            ..failing_double.vtable
        },
        state_finalizer: None,
    };
    let failing_integer = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Int,
            known_no_na: false,
            sortedness: 0,
            get_f64: None,
            get_i32: Some(c_get_i32_err),
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: None,
        },
        state_finalizer: None,
    };
    let failing_logical = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            elem_kind: VecElemKind::Logical,
            ..failing_integer.vtable
        },
        state_finalizer: None,
    };
    ensure(
        failing_double.get_f64(0).is_err()
            && failing_double.get_i32(0).is_err()
            && failing_double.get_str(0).is_err()
            && failing_double
                .extract_region_f64(0, &mut region_single)
                .is_err()
            && failing_double.materialize().is_err()
            && failing_double_unbuffered
                .extract_region_f64(0, &mut region_single)
                .is_err()
            && failing_integer.get_i32(0).is_err()
            && failing_integer.get_f64(0).is_err()
            && failing_integer.get_str(0).is_err()
            && failing_integer.materialize().is_err()
            && failing_logical.materialize().is_err(),
        "ForeignCAltRepBacking numeric error propagation",
    )
}

/// Exercises `ForeignCAltRepBacking` character callback failure and oversized materialization guards.
#[test]
fn foreign_c_altrep_char_and_oversized_errors_cover_all_branches() -> RookResult<()> {
    let vtable_char = RookAltRepClassVtable {
        elem_kind: VecElemKind::Character,
        known_no_na: false,
        sortedness: 0,
        get_f64: None,
        get_i32: None,
        get_utf8: Some(c_get_utf8_err),
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    let failing_char = ForeignCAltRepBacking {
        len: 2,
        state_addr: 0,
        vtable: vtable_char,
        state_finalizer: None,
    };
    let oversized_foreign = ForeignCAltRepBacking {
        len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
        state_addr: 0,
        vtable: RookAltRepClassVtable {
            get_utf8: Some(c_get_utf8_modes),
            ..vtable_char
        },
        state_finalizer: None,
    };
    ensure(
        failing_char.get_str(0).is_err()
            && failing_char.materialize_strings().is_err()
            && failing_char.materialize().is_err()
            && oversized_foreign.materialize().is_err()
            && oversized_foreign.materialize_strings().is_err(),
        "ForeignCAltRepBacking character and oversized error branches",
    )
}

/// Exercises `AltRepVector` (`typeof_str`, `materialize_strings`) and `AltRepBacking::is_empty`.
#[test]
fn altrep_vector_and_default_is_empty_cover_all_branches() -> RookResult<()> {
    for (kind, expected_typeof) in [
        (VecElemKind::Logical, "logical"),
        (VecElemKind::Int, "integer"),
        (VecElemKind::Double, "double"),
        (VecElemKind::Complex, "complex"),
        (VecElemKind::Raw, "raw"),
        (VecElemKind::Character, "character"),
        (VecElemKind::List, "list"),
    ] {
        let backing = Rc::new(CustomKindBacking {
            kind,
            len: 0,
            fail_str: false,
        });
        ensure(backing.is_empty(), "AltRepBacking::is_empty true branch")?;
        let av = AltRepVector::new(
            AltRepInstanceId::MIN,
            AltRepClassId::MIN,
            "custom",
            "pkg",
            backing,
        );
        ensure(
            av.is_empty()
                && av.elem_kind() == kind
                && av.typeof_str() == expected_typeof
                && av.as_direct_f64_slice().is_none()
                && av.as_direct_i32_slice().is_none(),
            "AltRepVector::typeof_str and None direct-slice views across all 7 VecElemKinds",
        )?;
    }

    let nonempty_backing = Rc::new(CustomKindBacking {
        kind: VecElemKind::Character,
        len: 2,
        fail_str: false,
    });
    ensure(
        !nonempty_backing.is_empty(),
        "AltRepBacking::is_empty false branch",
    )?;
    let av_ok_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        nonempty_backing,
    );
    let av_fail_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Character,
            len: 2,
            fail_str: true,
        }),
    );
    let av_huge_str = AltRepVector::new(
        AltRepInstanceId::MIN,
        AltRepClassId::MIN,
        "custom",
        "pkg",
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Character,
            len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
            fail_str: false,
        }),
    );
    ensure(
        !av_ok_str.is_empty()
            && av_ok_str.materialize_strings()?.len() == 2
            && av_fail_str.materialize_strings().is_err()
            && av_huge_str.materialize_strings().is_err(),
        "AltRepVector::materialize_strings success, error, and oversized branches",
    )
}

/// Exercises `AltRepRegistry` Rust and foreign C23 class registration and instantiation.
#[test]
fn altrep_registry_registration_and_instantiation_cover_all_branches() -> RookResult<()> {
    let vtable_integer = RookAltRepClassVtable {
        elem_kind: VecElemKind::Int,
        known_no_na: false,
        sortedness: 0,
        get_f64: None,
        get_i32: Some(c_get_i32_ok),
        get_utf8: None,
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    let vtable_double = RookAltRepClassVtable {
        elem_kind: VecElemKind::Double,
        get_f64: Some(c_get_f64_ok),
        get_i32: None,
        ..vtable_integer
    };

    let mut reg = AltRepRegistry::default();
    ensure(
        reg.register_rust_class("", "pkg", None).is_err()
            && reg.register_rust_class("cls", "", None).is_err(),
        "empty class/package name rejected",
    )?;
    let cid_no_deser = reg.register_rust_class("no_deser", "mypkg", None)?;
    let cid_custom = reg.register_rust_class("with_deser", "mypkg", None)?;
    let cid_custom_dup = reg.register_rust_class("with_deser", "mypkg", Some(deser_custom_kind))?;
    let cid_custom_keep = reg.register_rust_class("with_deser", "mypkg", None)?;
    ensure(
        cid_custom == cid_custom_dup
            && cid_custom == cid_custom_keep
            && reg
                .class_by_id(cid_custom)
                .is_some_and(|d| d.deserializer.is_some())
            && reg.lookup_class_id("mypkg", "with_deser") == Some(cid_custom)
            && reg.lookup_class_id("mypkg", "missing").is_none(),
        "AltRepRegistry duplicate registration updates deserializer",
    )?;
    let cid_foreign = reg.register_foreign_c_class("c_vec", "cpkg", vtable_integer)?;
    let cid_foreign_dup = reg.register_foreign_c_class("c_vec", "cpkg", vtable_double)?;
    ensure(cid_foreign == cid_foreign_dup, "foreign class idempotent")?;

    let bad_cid = AltRepClassId::from_raw(999).unwrap_or(AltRepClassId::MIN);
    let sample_backing = || {
        Rc::new(CustomKindBacking {
            kind: VecElemKind::Double,
            len: 1,
            fail_str: false,
        })
    };
    ensure(
        reg.class_by_id(bad_cid).is_none()
            && reg.instantiate(bad_cid, sample_backing()).is_err()
            && reg.instantiate_foreign_c(bad_cid, 2, 0, None).is_err()
            && reg.instantiate_foreign_c(cid_no_deser, 2, 0, None).is_err()
            && reg.instantiate(cid_custom, sample_backing()).is_ok()
            && reg.instantiate_foreign_c(cid_foreign, 2, 0, None).is_ok(),
        "AltRepRegistry instantiate & instantiate_foreign_c",
    )
}

/// Exercises `AltRepRegistry` built-in constructors, fast slice pointers, and `try_deserialize`.
#[test]
fn altrep_registry_builtin_constructors_and_deserialize_cover_all_branches() -> RookResult<()> {
    let mut reg = AltRepRegistry::new();
    let _ = reg.register_rust_class("no_deser", "mypkg", None)?;
    let _ = reg.register_rust_class("with_deser", "mypkg", Some(deser_custom_kind))?;

    let vec_arith =
        reg.make_compact_arith_seq(CompactSeqDesc::colon(1, 4)?, ArithSeqElemMode::Int32);
    let vec_const = reg.make_constant_rep(ConstantRepScalar::Int(RInteger::ONE), 5);
    let vec_coerce = reg.make_deferred_coerce(DeferredCoerceAltRep::from_seq(
        CompactSeqDesc::colon(1, 3)?,
        DeferredCoerceTarget::ToCharacter,
    ));
    let vec_slice_dbl =
        reg.make_readonly_slice_view(ReadOnlySliceViewAltRep::from_f64_slice(Rc::from(vec![
            RDouble::ONE,
        ])));
    let vec_slice_int =
        reg.make_readonly_slice_view(ReadOnlySliceViewAltRep::from_i32_slice(Rc::from(vec![
            RInteger::ONE,
        ])));
    ensure(
        vec_slice_dbl.as_direct_f64_slice().is_some()
            && vec_slice_dbl.as_direct_i32_slice().is_none()
            && vec_slice_int.as_direct_i32_slice().is_some(),
        "make_readonly_slice_view wires fast pointers",
    )?;
    for bv in [
        &vec_arith,
        &vec_const,
        &vec_coerce,
        &vec_slice_dbl,
        &vec_slice_int,
    ] {
        let st = bv.backing.serialize_state()?.unwrap_or_default();
        let recon = reg.try_deserialize(&bv.package_name, &bv.class_name, &st)?;
        ensure(
            recon.is_some_and(|r| r.len() == bv.len()),
            "AltRepRegistry::try_deserialize built-in classes",
        )?;
    }
    ensure(
        reg.try_deserialize("unknown", "cls", &[1])?.is_none()
            && reg.try_deserialize("mypkg", "no_deser", &[1])?.is_none()
            && reg.try_deserialize("mypkg", "with_deser", &[1])?.is_some()
            && reg.try_deserialize("mypkg", "with_deser", &[2]).is_err()
            && reg
                .try_deserialize("base", "readonly_slice_view", &[])
                .is_err()
            && reg
                .try_deserialize("base", "compact_arith_seq", &[])
                .is_err()
            && reg.try_deserialize("base", "constant_rep", &[]).is_err()
            && reg.try_deserialize("base", "deferred_coerce", &[]).is_err(),
        "AltRepRegistry::try_deserialize custom, none, and corrupt branches",
    )
}

/// Exercises `RDS` Format Version 3 `AltRepState` wire formats and `C23` `rook_ffi_*altrep*` ABI.
#[test]
fn altrep_rds_v3_wire_and_c23_ffi_entrypoints_cover_all_branches() -> RookResult<()> {
    let mut reg = AltRepRegistry::new();
    let vec_const = reg.make_constant_rep(ConstantRepScalar::Int(RInteger::ONE), 5);
    let rds_attrs = RdsAttrs {
        class: Some(vec!["my_alt".to_owned()]),
        ..RdsAttrs::default()
    };
    let doc = RdsDocument {
        root: RdsValue::AltRepState {
            package_name: "base".to_owned(),
            class_name: "constant_rep".to_owned(),
            state: vec_const.backing.serialize_state()?.unwrap_or_default(),
            attrs: rds_attrs,
        },
        envs: Vec::new(),
    };
    for fmt in [
        RdsWireFormat::Xdr,
        RdsWireFormat::NativeBinary,
        RdsWireFormat::Ascii,
    ] {
        let wire = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::None);
        let decoded = decode_rds(&wire)?;
        ensure(decoded == doc, "RdsValue::AltRepState wire round-trip")?;
        if fmt == RdsWireFormat::NativeBinary {
            for cut in 1..wire.len() {
                ensure(
                    decode_rds(wire.get(..cut).unwrap_or(&[])).is_err(),
                    "truncated AltRepState RDS rejected",
                )?;
            }
        }
    }

    for (tag, expected_kind) in [
        (RookFfiTypeTag::Logical, Some(VecElemKind::Logical)),
        (RookFfiTypeTag::Integer, Some(VecElemKind::Int)),
        (RookFfiTypeTag::Double, Some(VecElemKind::Double)),
        (RookFfiTypeTag::Character, Some(VecElemKind::Character)),
        (RookFfiTypeTag::Null, None),
        (RookFfiTypeTag::Complex, None),
        (RookFfiTypeTag::Raw, None),
        (RookFfiTypeTag::List, None),
        (RookFfiTypeTag::Other, None),
        (RookFfiTypeTag::Environment, None),
        (RookFfiTypeTag::Closure, None),
        (RookFfiTypeTag::S4, None),
        (RookFfiTypeTag::ExternalPtr, None),
        (RookFfiTypeTag::Symbol, None),
        (RookFfiTypeTag::Language, None),
    ] {
        ensure(
            ffi_tag_to_altrep_elem_kind(tag) == expected_kind,
            "ffi_tag_to_altrep_elem_kind exhaustive mapping",
        )?;
    }

    let mut port = AltRepFfiMockPort::new();
    let non_alt_h = port.arena.insert(None);
    let out_h = invoke_handle_kernel(&mut port, ffi_altrep_test_kernel, &[non_alt_h])?;
    ensure(!out_h.is_null(), "ffi_altrep_test_kernel succeeded")
}

/// Validates null-pointer, invalid-UTF-8, type-mismatch, and valid `rook_ffi_register_altrep_class` calls.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
///
/// # Returns
/// `Some(class_id)` when all guard and registration assertions succeed, else `None`.
///
/// # Safety
/// `ctx` must reference an active [`RookContext`].
unsafe fn verify_altrep_class_registration(ctx: *mut RookContext) -> Option<u32> {
    let cls_bytes = b"ffi_seq";
    let pkg_bytes = b"ffipkg";
    let bad_utf8 = [0xff_u8];
    let valid_def = RookAltRepClassDef {
        class_name_ptr: cls_bytes.as_ptr(),
        class_name_len: cls_bytes.len(),
        package_name_ptr: pkg_bytes.as_ptr(),
        package_name_len: pkg_bytes.len(),
        elem_type: RookFfiTypeTag::Double,
        known_no_na: true,
        sortedness: Sortedness::Increasing.to_u8(),
        get_f64: Some(c_get_f64_ok),
        get_i32: None,
        get_utf8: None,
        fast_sum_f64: None,
        extract_region_f64: None,
    };
    if !format!("{valid_def:?}").contains("RookAltRepClassDef") {
        return None;
    }
    let mut out_cid: u32 = 0;

    // SAFETY: All stack pointers and `ctx` are valid for this synchronous kernel.
    unsafe {
        let null_guards_ok = rook_ffi_register_altrep_class(
            core::ptr::null_mut(),
            &raw const valid_def,
            &raw mut out_cid,
        ) == RookFfiStatus::NullContext
            && rook_ffi_register_altrep_class(ctx, core::ptr::null(), &raw mut out_cid)
                == RookFfiStatus::NullContext
            && rook_ffi_register_altrep_class(ctx, &raw const valid_def, core::ptr::null_mut())
                == RookFfiStatus::NullContext;
        if !null_guards_ok {
            return None;
        }

        let bad_type_def = RookAltRepClassDef {
            elem_type: RookFfiTypeTag::Complex,
            ..valid_def
        };
        let invalid_cls_def = RookAltRepClassDef {
            class_name_ptr: bad_utf8.as_ptr(),
            class_name_len: 1,
            ..valid_def
        };
        let invalid_pkg_def = RookAltRepClassDef {
            package_name_ptr: bad_utf8.as_ptr(),
            package_name_len: 1,
            ..valid_def
        };
        let empty_name_def = RookAltRepClassDef {
            class_name_len: 0,
            ..valid_def
        };
        let reg_checks_ok =
            rook_ffi_register_altrep_class(ctx, &raw const bad_type_def, &raw mut out_cid)
                == RookFfiStatus::TypeMismatch
                && rook_ffi_register_altrep_class(
                    ctx,
                    &raw const invalid_cls_def,
                    &raw mut out_cid,
                ) == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(
                    ctx,
                    &raw const invalid_pkg_def,
                    &raw mut out_cid,
                ) == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(ctx, &raw const empty_name_def, &raw mut out_cid)
                    == RookFfiStatus::EvalError
                && rook_ffi_register_altrep_class(ctx, &raw const valid_def, &raw mut out_cid)
                    == RookFfiStatus::Ok
                && out_cid >= 5;
        reg_checks_ok.then_some(out_cid)
    }
}

/// C23 kernel exercising all `rook_ffi_*altrep*` entrypoints against [`AltRepFfiMockPort`].
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `arg_count` - Argument count (`1`).
/// * `arg_handles` - Handle array (`[non_alt_h]`).
///
/// # Returns
/// Allocated `AltRep` [`RookHandle`] (`RookHandle::NULL` on any failure).
///
/// # Safety
/// Invoked via [`invoke_handle_kernel`] with valid `ctx` and `arg_handles`.
unsafe extern "C" fn ffi_altrep_test_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_handles: *const RookHandle,
) -> RookHandle {
    if arg_count < 1 || arg_handles.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: `arg_count >= 1`, `!arg_handles.is_null()`, and `ctx` is active.
    unsafe {
        let non_alt_h = *arg_handles;
        let Some(out_cid) = verify_altrep_class_registration(ctx) else {
            return RookHandle::NULL;
        };
        let make_guards_ok = rook_ffi_make_altrep(
            core::ptr::null_mut(),
            out_cid,
            4,
            core::ptr::null_mut(),
            None,
        )
        .is_null()
            && rook_ffi_make_altrep(ctx, 0, 4, core::ptr::null_mut(), None).is_null()
            && rook_ffi_make_altrep(ctx, 999, 4, core::ptr::null_mut(), None).is_null();
        if !make_guards_ok {
            return RookHandle::NULL;
        }
        rook_ffi_clear_error(ctx);
        let alt_h = rook_ffi_make_altrep(ctx, out_cid, 4, core::ptr::null_mut(), None);
        if alt_h.is_null() {
            return RookHandle::NULL;
        }
        let query_ok = !rook_ffi_is_altrep(core::ptr::null(), alt_h)
            && !rook_ffi_is_altrep(ctx.cast_const(), RookHandle::NULL)
            && !rook_ffi_is_altrep(ctx.cast_const(), non_alt_h)
            && rook_ffi_is_altrep(ctx.cast_const(), alt_h)
            && rook_ffi_altrep_class_id(core::ptr::null(), alt_h) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), RookHandle::NULL) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), non_alt_h) == 0
            && rook_ffi_altrep_class_id(ctx.cast_const(), alt_h) == out_cid;
        if query_ok { alt_h } else { RookHandle::NULL }
    }
}
