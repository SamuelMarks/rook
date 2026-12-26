// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and branch-coverage tests for `rook_rt_io::rds` (`RDS` v2/v3 and `RData`).

use rook_core::{EncodingTag, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_rt_core::{RefCountWord, seq::CompactSeqDesc};
use rook_rt_io::{
    CompressionKind, RDS_WIRE_NA_REAL_BITS, RdsAttrs, RdsDocument, RdsEnvDef, RdsEnvRef, RdsFormal,
    RdsFormatVersion, RdsValue, RdsWireFormat, decode_rdata, decode_rds, encode_rdata, encode_rds,
};

/// Builds the atomic, environment, and list sample elements for [`sample_cyclic_rds_document`].
///
/// # Arguments
/// * `rich_attrs` - Populated [`RdsAttrs`] fixture carrying names, dim, dimnames, class, and custom.
///
/// # Returns
/// Vector of sample [`RdsValue`] nodes.
fn build_atomic_and_list_sample_elems(rich_attrs: RdsAttrs) -> Vec<RdsValue> {
    vec![
        RdsValue::Null,
        RdsValue::MissingArg,
        RdsValue::Symbol("repeated_sym".to_owned()),
        RdsValue::Symbol("repeated_sym".to_owned()),
        RdsValue::Builtin("sum".to_owned()),
        RdsValue::Env(RdsEnvRef::EmptyEnv),
        RdsValue::Env(RdsEnvRef::BaseEnv),
        RdsValue::Env(RdsEnvRef::GlobalEnv),
        RdsValue::Env(RdsEnvRef::UserEnv(0)),
        RdsValue::Env(RdsEnvRef::PersistentHook {
            hook_id: 0,
            key: "ext_pkg".to_owned(),
        }),
        RdsValue::Env(RdsEnvRef::PersistentHook {
            hook_id: 0,
            key: "ext_pkg".to_owned(),
        }),
        RdsValue::Raw(vec![0x00, 0xAB, 0xFF], RdsAttrs::default()),
        RdsValue::Logical(
            vec![RLogical::True, RLogical::False, RLogical::Na],
            RdsAttrs::default(),
        ),
        RdsValue::Integer(vec![RInteger::ZERO, RInteger::NA], rich_attrs),
        RdsValue::Double(
            vec![
                RDouble::from_f64(3.25),
                RDouble::from_f64(f64::INFINITY),
                RDouble::from_f64(f64::NEG_INFINITY),
                RDouble::NA,
                RDouble::NAN,
            ],
            RdsAttrs::default(),
        ),
        RdsValue::Complex(
            vec![
                RComplex::new(RDouble::from_f64(1.5), RDouble::NA),
                RComplex::new(RDouble::NAN, RDouble::from_f64(-2.0)),
            ],
            RdsAttrs::default(),
        ),
        RdsValue::Character(
            vec![
                None,
                Some(("utf8 text\n\"quoted\"\\slash".to_owned(), EncodingTag::Utf8)),
                Some(("café".to_owned(), EncodingTag::Latin1)),
                Some(("raw\x07bytes".to_owned(), EncodingTag::Bytes)),
                Some(("native".to_owned(), EncodingTag::NativeUtf8)),
            ],
            RdsAttrs::default(),
        ),
        RdsValue::List {
            elems: vec![RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default())],
            is_pairlist: true,
            is_expr_vec: false,
            attrs: RdsAttrs {
                names: Some(vec![Some("a".to_owned())]),
                ..RdsAttrs::default()
            },
        },
        RdsValue::List {
            elems: vec![RdsValue::Symbol("x".to_owned())],
            is_pairlist: false,
            is_expr_vec: true,
            attrs: RdsAttrs::default(),
        },
    ]
}

/// Builds the call, closure, S4, `CompactSeq`, and `AltRepState` sample elements.
///
/// # Arguments
/// * `seq_desc` - Sample [`CompactSeqDesc`] descriptor.
///
/// # Returns
/// Vector of compound [`RdsValue`] nodes.
fn build_callable_s4_and_altrep_elems(seq_desc: &CompactSeqDesc) -> Vec<RdsValue> {
    vec![
        RdsValue::Call {
            head: Box::new(RdsValue::Symbol("+".to_owned())),
            args: vec![
                (None, RdsValue::Symbol("x".to_owned())),
                (
                    Some("y".to_owned()),
                    RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default()),
                ),
            ],
            attrs: RdsAttrs {
                class: Some(vec!["custom_call".to_owned()]),
                ..RdsAttrs::default()
            },
        },
        RdsValue::Closure {
            formals: vec![
                RdsFormal {
                    name: "a".to_owned(),
                    default_expr: None,
                    is_dots: false,
                },
                RdsFormal {
                    name: "b".to_owned(),
                    default_expr: Some(RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default())),
                    is_dots: false,
                },
                RdsFormal {
                    name: "...".to_owned(),
                    default_expr: None,
                    is_dots: true,
                },
            ],
            body: Box::new(RdsValue::Symbol("a".to_owned())),
            env: RdsEnvRef::UserEnv(0),
            attrs: RdsAttrs {
                custom: vec![("srcref".to_owned(), RdsValue::Null)],
                ..RdsAttrs::default()
            },
        },
        RdsValue::S4 {
            class_name: "Person".to_owned(),
            package_name: Some("pkgA".to_owned()),
            slots: vec![(
                "age".to_owned(),
                RdsValue::Integer(vec![RInteger::ONE], RdsAttrs::default()),
            )],
        },
        RdsValue::S4 {
            class_name: "AnonS4".to_owned(),
            package_name: None,
            slots: Vec::new(),
        },
        RdsValue::Closure {
            formals: Vec::new(),
            body: Box::new(RdsValue::Null),
            env: RdsEnvRef::PersistentHook {
                hook_id: 0,
                key: "ext_pkg".to_owned(),
            },
            attrs: RdsAttrs::default(),
        },
        RdsValue::CompactSeq {
            desc: *seq_desc,
            is_double: false,
            attrs: RdsAttrs::default(),
        },
        RdsValue::CompactSeq {
            desc: *seq_desc,
            is_double: true,
            attrs: RdsAttrs::default(),
        },
        RdsValue::AltRepState {
            package_name: "base".to_owned(),
            class_name: "compact_intseq".to_owned(),
            state: vec![1, 2, 3, 4],
            attrs: RdsAttrs::default(),
        },
    ]
}

/// Constructs a comprehensive [`RdsDocument`] with cyclic environments and every [`RdsValue`] kind.
///
/// # Returns
/// Sample [`RdsDocument`].
fn sample_cyclic_rds_document() -> RdsDocument {
    let env0 = RdsEnvDef {
        locked: true,
        parent: RdsEnvRef::GlobalEnv,
        bindings: vec![
            ("self_ref".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0))),
            ("peer_ref".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(1))),
            (
                "x".to_owned(),
                RdsValue::Integer(vec![RInteger::ONE, RInteger::NA], RdsAttrs::default()),
            ),
        ],
        attrs: RdsAttrs {
            class: Some(vec!["custom_env".to_owned()]),
            ..RdsAttrs::default()
        },
    };
    let env1 = RdsEnvDef {
        locked: false,
        parent: RdsEnvRef::UserEnv(0),
        bindings: vec![("back".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0)))],
        attrs: RdsAttrs::default(),
    };
    let rich_attrs = RdsAttrs {
        names: Some(vec![Some("n1".to_owned()), None]),
        dim: Some(vec![1, 2]),
        dimnames: Some(vec![None, Some(vec![Some("c1".to_owned()), None])]),
        class: Some(vec!["my_mat".to_owned()]),
        custom: vec![(
            "tag".to_owned(),
            RdsValue::Symbol("repeated_sym".to_owned()),
        )],
    };
    let seq_desc = CompactSeqDesc {
        start: 10,
        step: 2,
        len: 5,
        refcount: RefCountWord::UNIQUE,
    };
    let mut elems = build_atomic_and_list_sample_elems(rich_attrs);
    elems.extend(build_callable_s4_and_altrep_elems(&seq_desc));
    RdsDocument {
        root: RdsValue::List {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RdsAttrs::default(),
        },
        envs: vec![env0, env1],
    }
}

/// Tests `RDS` v2/v3 and `RData` round-trips across `Xdr`, `NativeBinary`, and `Ascii` wire formats.
#[test]
fn rds_v2_v3_and_rdata_roundtrip_across_xdr_binary_and_ascii() -> RookResult<()> {
    ensure(
        RdsFormatVersion::try_from_u32(2)?.code() == 2
            && RdsFormatVersion::try_from_u32(3)?.code() == 3
            && matches!(
                RdsFormatVersion::try_from_u32(4),
                Err(RookError::RdsUnsupportedVersion { version: 4 })
            ),
        "RdsFormatVersion validation",
    )?;

    let doc = sample_cyclic_rds_document();
    for fmt in [
        RdsWireFormat::Xdr,
        RdsWireFormat::NativeBinary,
        RdsWireFormat::Ascii,
    ] {
        let bytes_v3 = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::None);
        if fmt == RdsWireFormat::Xdr {
            let needle = RDS_WIRE_NA_REAL_BITS.to_be_bytes();
            ensure(
                bytes_v3.windows(8).any(|w| w == needle),
                "XDR stream must contain exact 0x7ff0_0000_0000_07a2 wire NA_real_",
            )?;
        }
        let decoded_v3 = decode_rds(&bytes_v3)?;
        ensure(
            decoded_v3 == doc,
            "RDS v3 exact structural + NA/NaN round-trip failed",
        )?;
        for cut in 0..bytes_v3.len() {
            let sub = bytes_v3.get(..cut).unwrap_or(&[]);
            if cut.saturating_add(1) < bytes_v3.len() {
                ensure(
                    decode_rds(sub).is_err(),
                    "truncated RDS v3 prefix must return E1304",
                )?;
            }
        }

        let gz_v3 = encode_rds(&doc, fmt, RdsFormatVersion::V3, CompressionKind::Gzip);
        let bytes_v2 = encode_rds(&doc, fmt, RdsFormatVersion::V2, CompressionKind::None);
        ensure(
            decode_rds(&gz_v3)? == doc && decode_rds(&bytes_v2)?.envs.len() == 2,
            "compressed RDS v3 & RDS v2 round-trip failed",
        )?;

        let rdata = encode_rdata(
            &[
                ("obj1".to_owned(), RdsValue::Env(RdsEnvRef::UserEnv(0))),
                (
                    "obj2".to_owned(),
                    RdsValue::Double(vec![RDouble::NA, RDouble::NAN], RdsAttrs::default()),
                ),
            ],
            doc.envs.clone(),
            fmt,
            RdsFormatVersion::V3,
            CompressionKind::Gzip,
        );
        let (pairs, r_envs) = decode_rdata(&rdata)?;
        let rdata_v2 = encode_rdata(
            &[("v2_obj".to_owned(), RdsValue::Null)],
            Vec::new(),
            fmt,
            RdsFormatVersion::V2,
            CompressionKind::None,
        );
        ensure(
            pairs.len() == 2 && r_envs == doc.envs && decode_rdata(&rdata_v2)?.0.len() == 1,
            "RData v3 & v2 round-trip failed",
        )?;
    }
    Ok(())
}

/// Tests `RdsAttrs::is_empty`, `CRLF` headers, and `E1304`/`E1305` wire corruption diagnostics.
#[test]
fn rds_attrs_crlf_headers_and_corrupt_wire_diagnostics_cover_branches() -> RookResult<()> {
    let dim_only = RdsAttrs {
        dim: Some(vec![1]),
        ..RdsAttrs::default()
    };
    let dn_only = RdsAttrs {
        dimnames: Some(vec![None]),
        ..RdsAttrs::default()
    };
    ensure(
        !dim_only.is_empty()
            && !dn_only.is_empty()
            && decode_rds(b"A\r\n2\r\n263680\r\n131840\r\n254\r\n")?.root == RdsValue::Null,
        "RdsAttrs::is_empty & CRLF ASCII RDS header",
    )?;

    let oob_env_doc = RdsDocument {
        root: RdsValue::Env(RdsEnvRef::UserEnv(9)),
        envs: Vec::new(),
    };
    let oob_bytes = encode_rds(
        &oob_env_doc,
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    ensure(
        decode_rds(&oob_bytes)?.envs.len() == 1
            && matches!(
                decode_rds(b"A\n4\n263680\n197888\n254\n"),
                Err(RookError::RdsUnsupportedVersion { version: 4 })
            ),
        "fallback empty RdsEnvDef encoding & unsupported version 4",
    )?;

    for bad in [
        b"".as_slice(),
        b"Z\n1234".as_slice(),
        b"A\r2".as_slice(),
        b"X\r\n\x00".as_slice(),
        b"B\r\n\x00".as_slice(),
        b"A\n".as_slice(),
        b"A\n\xff\n".as_slice(),
        b"A\nnot_u32\n".as_slice(),
        &[0x1f, 0x8b, 0x08, 0xFF],
        b"A\n2\n263680\n131840\nnot_u8\n".as_slice(),
        b"A\n2\n263680\n131840\n99\n".as_slice(),
        b"A\n2\n263680\n131840\n255\n0\n".as_slice(),
        b"A\n2\n263680\n131840\n255\n9\n".as_slice(),
        b"A\n2\n263680\n131840\n13\n999999999\n".as_slice(),
        b"A\n2\n263680\n131840\n13\n1\nnot_i32\n".as_slice(),
        b"A\n2\n263680\n131840\n14\n1\nnot_dbl\n".as_slice(),
    ] {
        ensure(
            matches!(decode_rds(bad), Err(RookError::RdsFormatCorrupt { .. })),
            "RDS primitive wire error branch failed",
        )?;
    }
    Ok(())
}

/// Tests `ALTREP` sequence bounds, `REFSXP` type-mismatch diagnostics, and `RData` header errors.
#[test]
fn rds_env_refs_and_rdata_corrupt_headers_cover_branches() -> RookResult<()> {
    ensure(
        matches!(
            decode_rds(b"A\n2\n263680\n131840\n238\nnot_i64\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n238\n1\n1\n-5\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n238\n1\n0\n5\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n1\n1\nzz\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n1\n1\nff\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n1\n5\nab\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n99\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n255\n99\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n255\n1\n254\n0\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n253\n1\n99\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n19\n2\n1\n1\n61\n4\n0\n255\n1\n0\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n4\n0\n99\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n16\n1\n1\n9\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rds(b"A\n2\n263680\n131840\n1026\n255\n99\n1\n1\n0\n254\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ),
        "RDS REFSXP & encoding error branches failed",
    )?;

    ensure(
        matches!(
            decode_rdata(b"RDA2\nA\n2\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(&[0x1f, 0x8b, 0x08, 0xFF]),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"RDX"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"BAD3\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"RDZ3\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"RDX3X"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"RDA9\nA\n3\n"),
            Err(RookError::RdsUnsupportedVersion { version: 9 })
        ) && matches!(
            decode_rdata(b"RDA2\nA\n2\n263680\n131840\n254\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ) && matches!(
            decode_rdata(b"RDA2\nA\n2\n263680\n131840\n2\n1\n254\n0\n"),
            Err(RookError::RdsFormatCorrupt { .. })
        ),
        "RData E1304 / E1305 error branches failed",
    )?;
    Ok(())
}

/// Verifies `read_symbol` `REFSXP` resolution when two custom attributes share a deduplicated symbol tag.
///
/// # Returns
/// `Ok(())` when `encode_rds` + `decode_rds` round-trips the deduplicated attribute symbol cleanly.
///
/// # Errors
/// Returns [`RookError`] on unexpected failure.
#[test]
fn rds_deduplicated_attr_symbol_ref_roundtrips() -> RookResult<()> {
    let shared_custom = RdsAttrs {
        custom: vec![("shared_sym_tag".to_owned(), RdsValue::Null)],
        ..RdsAttrs::default()
    };
    let dup_sym_doc = RdsDocument {
        root: RdsValue::List {
            elems: vec![
                RdsValue::Raw(vec![1], shared_custom.clone()),
                RdsValue::Raw(vec![2], shared_custom),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RdsAttrs::default(),
        },
        envs: Vec::new(),
    };
    let dup_sym_bytes = encode_rds(
        &dup_sym_doc,
        RdsWireFormat::Xdr,
        RdsFormatVersion::V3,
        CompressionKind::None,
    );
    ensure(
        decode_rds(&dup_sym_bytes)? == dup_sym_doc,
        "RDS REFSXP deduplicated TAG_SYM round-trip",
    )
}
