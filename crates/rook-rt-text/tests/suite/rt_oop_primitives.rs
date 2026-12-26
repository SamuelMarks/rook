// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration tests for `rook_rt_text::primitives` type queries, coercions, attributes, and formatting.

use rook_core::{InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::{RookResult, ensure};
use rook_rt_core::abi::{S4ObjId, SeqId, Sexp, SexpTag, VecFlags, VecId};
use rook_rt_core::heap::{RtHeap, VecData};
use rook_rt_core::seq::CompactSeqDesc;
use rook_rt_text::primitives::{
    SprintfArg, format_r_double, prim_as_double_scalar, prim_as_int_scalar, prim_as_logical_scalar,
    prim_as_raw_scalar, prim_attr, prim_attributes, prim_c, prim_dim, prim_dimnames, prim_dput,
    prim_duplicated, prim_grep, prim_gsub, prim_length, prim_list, prim_match_keys, prim_mode,
    prim_names, prim_order_doubles, prim_paste, prim_print, prim_set_attr, prim_set_dim,
    prim_set_dimnames, prim_set_names, prim_sort_doubles, prim_sprintf, prim_storage_mode,
    prim_str, prim_sub, prim_typeof, prim_unique, prim_unlist,
};
use rook_source::SymbolInterner;

/// Verifies all base R primitives in `rook_rt_text::primitives`.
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
    verify_primitive_typeof_mode_and_length(&mut heap)?;
    verify_primitive_c_and_list_hierarchy(&mut heap, &mut interner)?;
    verify_primitive_names_and_dims(&mut heap, &mut interner)?;
    verify_primitive_dimnames_and_custom_attrs(&mut heap, &mut interner)?;
    verify_primitive_match_unique_and_sort()?;
    verify_primitive_paste_sprintf_and_regex()?;
    verify_primitive_deparsing(&mut heap, &mut interner)
}

/// Tests `typeof`, `mode`, `storage.mode`, and `length` across scalars, vectors, sequences, and envs.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when all type and length queries match R 4.x.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_typeof_mode_and_length(heap: &mut RtHeap) -> RookResult<()> {
    let bad_s = Sexp {
        tag: SexpTag::Vector,
        flags: VecFlags::default(),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    let dead_v = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    ensure(
        prim_typeof(heap, bad_s) == "NULL"
            && prim_length(heap, bad_s) == 0
            && prim_typeof(heap, dead_v) == "NULL",
        "bad / dead vec typeof and length",
    )?;
    ensure(
        prim_mode(heap, Sexp::int(RInteger::ONE)) == "numeric"
            && prim_storage_mode(heap, Sexp::int(RInteger::ONE)) == "integer",
        "int mode / storage.mode",
    )?;
    let (_, clos) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    ensure(
        prim_mode(heap, clos) == "function"
            && prim_storage_mode(heap, clos) == "function"
            && prim_mode(heap, Sexp::NULL) == "NULL"
            && prim_storage_mode(heap, Sexp::NULL) == "NULL"
            && prim_length(heap, Sexp::NULL) == 0
            && prim_length(heap, clos) == 1
            && prim_length(heap, Sexp::environment(heap.envs.global_env)) == 0,
        "closure / NULL / env mode and length",
    )?;

    let (_, s_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let (_, s_i64) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?);
    ensure(
        prim_typeof(heap, s_i32) == "integer"
            && prim_length(heap, s_i32) == 3
            && prim_typeof(heap, s_i64) == "double",
        "CompactSeq i32 vs f64 typeof",
    )
}

/// Tests `c(...)` coercion hierarchy (`NULL < raw < logical < integer < double < complex < chr < list`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all `c`, `list`, and `unlist` hierarchy tests pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_c_and_list_hierarchy(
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
    let dead_v = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    let (_, clos) = heap.alloc_closure(vec![], 1, heap.envs.global_env, vec![]);
    let (_, s_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let (_, s_i64) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?);

    ensure(
        prim_c(heap, &[Sexp::NULL, bad_s], interner)?.is_null(),
        "c(NULL) == NULL",
    )?;
    let c_raw = prim_c(
        heap,
        &[Sexp::raw_byte(RRaw::new(1)), Sexp::raw_byte(RRaw::new(2))],
        interner,
    )?;
    let c_log = prim_c(heap, &[c_raw, Sexp::logical(RLogical::True)], interner)?;
    let c_int = prim_c(
        heap,
        &[c_log, s_i32, Sexp::raw_byte(RRaw::new(3))],
        interner,
    )?;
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
    ensure(
        prim_typeof(heap, c_raw) == "raw"
            && prim_typeof(heap, c_log) == "logical"
            && prim_typeof(heap, c_int) == "integer"
            && prim_typeof(heap, c_dbl2) == "double",
        "c raw / logical / integer / double",
    )?;

    verify_primitive_c_complex_chr_and_list(heap, interner, c_int, clos, dead_v)
}

/// Exercises `c(...)` complex, character, and list coercions before testing scalar/error helpers.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
/// * `c_int` - Sample integer vector [`Sexp`].
/// * `clos` - Sample closure [`Sexp`].
/// * `dead_v` - Invalid [`VecId`] [`Sexp`].
///
/// # Returns
/// `Ok(())` when complex, character, and list coercions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_c_complex_chr_and_list(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
    c_int: Sexp,
    clos: Sexp,
    dead_v: Sexp,
) -> RookResult<()> {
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
    ensure(
        prim_typeof(heap, c_cplx) == "complex" && prim_typeof(heap, c_chr) == "character",
        "c complex / character",
    )?;
    let (_, chr_vec) = heap.alloc_vec(VecData::Character(vec![InternedStr::Na]));
    let lst = prim_list(heap, vec![c_int, chr_vec, clos], None)?;
    let lst_bad = prim_list(heap, vec![dead_v], None)?;
    ensure(
        prim_unlist(heap, lst_bad, interner).is_err(),
        "unlist nested dead vec err",
    )?;

    verify_scalar_coercion_helpers()?;
    verify_c_and_unlist_error_paths(heap, interner, cplx_v, lst, clos, dead_v)
}

/// Exercises `prim_as_*_scalar` helpers across `Raw`, `Logical`, `Int`, `Double`, and `NULL`.
///
/// # Returns
/// `Ok(())` when all scalar coercion helpers match R 4.x semantics.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_scalar_coercion_helpers() -> RookResult<()> {
    ensure(
        prim_as_raw_scalar(Sexp::logical(RLogical::True)) == RRaw::new(1)
            && prim_as_raw_scalar(Sexp::int(RInteger::ONE)) == RRaw::new(1)
            && prim_as_raw_scalar(Sexp::NULL) == RRaw::ZERO
            && prim_as_logical_scalar(Sexp::int(RInteger::ONE)) == RLogical::True
            && prim_as_logical_scalar(Sexp::double(RDouble::NA)) == RLogical::Na
            && prim_as_logical_scalar(Sexp::double(RDouble::ONE)) == RLogical::True
            && prim_as_logical_scalar(Sexp::NULL) == RLogical::Na
            && prim_as_int_scalar(Sexp::NULL) == RInteger::NA
            && prim_as_double_scalar(Sexp::NULL) == RDouble::NA,
        "prim_as_*_scalar coercions",
    )
}

/// Exercises `c(list, ...)` promotion and `prim_c` / `prim_unlist` error and capacity branches.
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
/// `Ok(())` when all list promotion and error branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_c_and_unlist_error_paths(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
    cplx_v: Sexp,
    lst: Sexp,
    clos: Sexp,
    dead_v: Sexp,
) -> RookResult<()> {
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
    let dead_seq_s = Sexp::compact_seq(SeqId::from_zero_index(999).unwrap_or(SeqId::MIN));
    let (_, huge_seq_s) = heap.alloc_seq(CompactSeqDesc::colon(3_000_000_000, 4_000_000_000)?);
    ensure(
        prim_typeof(heap, c_lst) == "list"
            && prim_c(heap, &[dead_v], interner).is_err()
            && prim_c(heap, &[dead_seq_s], interner).is_err()
            && prim_c(heap, &[huge_seq_s], interner).is_err()
            && prim_unlist(heap, Sexp::NULL, interner)?.is_null()
            && prim_unlist(heap, dead_v, interner).is_err(),
        "c list promotion and invalid handle errors",
    )?;

    let mut zero_int = SymbolInterner::with_buckets_and_limit(2, 0);
    for bad_atom in [
        Sexp::int(RInteger::ONE),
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

/// Tests `names` and `dim` readers and `COW` mutators across scalars, sequences, and vectors.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all `names` and `dim` invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_names_and_dims(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let a_sym = interner.intern("hi")?;
    let (_, s_i32) = heap.alloc_seq(CompactSeqDesc::colon(1, 3)?);
    let dead_v = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::default(),
    );
    ensure(
        prim_names(heap, Sexp::NULL).is_null()
            && prim_names(heap, dead_v).is_null()
            && prim_set_names(heap, Sexp::NULL, None).is_err(),
        "names(NULL / dead) and names(NULL)<- err",
    )?;
    let named = prim_set_names(heap, s_i32, Some(vec![InternedStr::Present(a_sym)]))?;
    ensure(
        !prim_names(heap, named).is_null()
            && prim_set_names(heap, named, Some(vec![InternedStr::Na; 10])).is_err(),
        "names set and oversized names err",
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
            && prim_dim(heap, cleared_n).is_null()
            && prim_set_dim(heap, Sexp::NULL, None).is_err()
            && prim_set_dim(heap, cleared_n, Some(vec![])).is_err()
            && prim_set_dim(heap, cleared_n, Some(vec![u64::MAX, 2])).is_err()
            && prim_set_dim(heap, cleared_n, Some(vec![2, 2])).is_err(),
        "dim validation errors",
    )
}

/// Tests `dimnames`, `attr`, and `attributes` readers and `COW` mutators.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// `Ok(())` when all `dimnames`, `attr`, and `attributes` invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_dimnames_and_custom_attrs(
    heap: &mut RtHeap,
    interner: &mut SymbolInterner,
) -> RookResult<()> {
    let a_sym = interner.intern("hi")?;
    let (_, plain_v) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE; 3]));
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
    let (_, v4) = heap.alloc_vec(VecData::Double(vec![RDouble::ONE; 4]));
    let m22 = prim_set_dim(heap, v4, Some(vec![2, 2]))?;
    ensure(
        !prim_dim(heap, m22).is_null()
            && prim_dimnames(heap, Sexp::NULL).is_none()
            && prim_dimnames(heap, dead_v).is_none()
            && prim_dimnames(heap, bad_s).is_none()
            && prim_set_dimnames(heap, Sexp::NULL, None).is_err()
            && prim_set_dimnames(heap, plain_v, None).is_err()
            && prim_set_dimnames(heap, m22, Some(vec![None])).is_err()
            && prim_set_dimnames(heap, m22, Some(vec![Some(vec![InternedStr::Na]), None])).is_err(),
        "dim [2,2] and dimnames errors",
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
        prim_attributes(heap, stripped_d).is_none()
            && prim_attributes(heap, dead_v).is_none()
            && prim_attributes(heap, bad_s).is_none(),
        "attributes empty / dead / bad",
    )?;

    let k_sym = interner.intern("tag_k")?;
    ensure(
        prim_attr(heap, stripped_d, k_sym).is_null()
            && prim_attr(heap, Sexp::NULL, k_sym).is_null()
            && prim_attr(heap, dead_v, k_sym).is_null()
            && prim_set_attr(heap, Sexp::NULL, k_sym, Sexp::NULL).is_err(),
        "missing/NULL/dead attr",
    )?;
    let with_a = prim_set_attr(heap, stripped_d, k_sym, Sexp::int(RInteger::ONE))?;
    let with_a2 = prim_set_attr(heap, with_a, k_sym, Sexp::int(RInteger::ZERO))?;
    ensure(
        prim_attr(heap, with_a2, k_sym) == Sexp::int(RInteger::ZERO)
            && prim_attributes(heap, with_a2).is_some(),
        "attr read and attributes non-empty",
    )?;
    let no_a = prim_set_attr(heap, with_a2, k_sym, Sexp::NULL)?;
    ensure(
        prim_attr(heap, no_a, k_sym).is_null() && prim_attributes(heap, Sexp::NULL).is_none(),
        "attr removed",
    )
}

/// Tests `prim_match_keys`, `prim_unique`, `prim_duplicated`, `prim_sort_doubles`, and `prim_order_doubles`.
///
/// # Returns
/// `Ok(())` when all search, deduplication, and sorting primitives pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_match_unique_and_sort() -> RookResult<()> {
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
        ] && prim_unique(&tbl).len() == 3
            && prim_duplicated(&tbl)
                == vec![
                    RLogical::False,
                    RLogical::False,
                    RLogical::False,
                    RLogical::True,
                ],
        "match / unique / duplicated distinguish NA_real_ from NaN",
    )?;

    let uns = [
        RDouble::from_f64(3.0),
        RDouble::NA,
        RDouble::from_f64(1.0),
        RDouble::from_f64(1.0),
    ];
    ensure(
        prim_sort_doubles(&uns, false, None).len() == 3
            && prim_sort_doubles(&uns, true, Some(true)).last() == Some(&RDouble::NA)
            && prim_sort_doubles(&uns, false, Some(false)).first() == Some(&RDouble::NA)
            && prim_order_doubles(&uns, false, Some(true)).len() == 4,
        "prim_sort_doubles / prim_order_doubles NA handling",
    )
}

/// Tests `prim_paste`, `prim_sprintf`, `prim_sub`, `prim_gsub`, and `prim_grep`.
///
/// # Returns
/// `Ok(())` when all string concatenation, printf, and regex primitives pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_primitive_paste_sprintf_and_regex() -> RookResult<()> {
    ensure(
        prim_paste(&[], " ", None).is_empty()
            && prim_paste(&[vec![]], " ", Some(",")) == vec![String::new()]
            && prim_paste(
                &[vec!["a".to_owned(), "b".to_owned()], vec!["1".to_owned()]],
                "-",
                None,
            ) == vec!["a-1".to_owned(), "b-1".to_owned()]
            && prim_paste(&[vec!["x".to_owned(), "y".to_owned()]], "", Some("|"))
                == vec!["x|y".to_owned()],
        "prim_paste recycling and collapse",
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
        sp.contains("val=7 pct=100% pi=3.14")
            && sp.ends_with("name=rook")
            && prim_sprintf("%", &[]).is_err()
            && prim_sprintf("%d", &[]).is_err()
            && prim_sprintf("%q", &[SprintfArg::Int(1)]).is_err(),
        "prim_sprintf formatting and errors",
    )?;

    let rx_in = [Some("aba".to_owned()), None, Some("xyz".to_owned())];
    ensure(
        prim_sub("a", "Z", &rx_in)? == vec![Some("Zba".to_owned()), None, Some("xyz".to_owned())]
            && prim_gsub("a", "Z", &rx_in)?
                == vec![Some("ZbZ".to_owned()), None, Some("xyz".to_owned())]
            && prim_grep("a", &rx_in)? == vec![RInteger::ONE]
            && prim_sub("[", "", &rx_in).is_err()
            && prim_gsub("[", "", &rx_in).is_err()
            && prim_grep("[", &rx_in).is_err(),
        "prim_sub / prim_gsub / prim_grep",
    )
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
    ensure(
        format_r_double(RDouble::NA) == "NA"
            && format_r_double(RDouble::NAN) == "NaN"
            && format_r_double(RDouble::POS_INF) == "Inf"
            && format_r_double(RDouble::NEG_INF) == "-Inf"
            && format_r_double(RDouble::from_f64(-0.0)) == "-0"
            && format_r_double(RDouble::ZERO) == "0",
        "format_r_double special values",
    )?;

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
