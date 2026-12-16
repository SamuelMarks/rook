// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit tests for `rook_rt::{encoding, collation, string_ops}` covering
//! `CanonicalCharset`, `IconvTargetSpec`, `IconvSubPolicy`, `EncodedStringElem`, `iconv_transcode_elem`,
//! `utf8_elem_to_codepoints`, `codepoints_to_utf8_strings`, `LocaleCategory`, `CollationMode`,
//! `SessionLocaleState`, `SortMethod`, `uca_sort_key`, `order_character_slice`, `shell_sort_slice`,
//! `quick_sort_bounded`, `msd_radix_sort_pairs`, `NcharCountKind`, Unicode East Asian widths,
//! `chartr`, `strwrap`, `abbreviate`, Myers (1999) single-word & multi-word bit-parallel edit distance,
//! weighted DP edit distance, `strtoi`, `decorate_numeric_marks`, IEEE-754 `%a`/`%A` hex floats,
//! and C99/R `sprintf` template parsing and formatting.
#![allow(clippy::too_many_lines)]

use core::cmp::Ordering;
use rook_core::{EncodingTag, RInteger};
use rook_error::{RookResult, ensure};
use rook_rt::{
    CanonicalCharset, CollationMode, DEFAULT_SESSION_LOCALE, EditCosts, EncodedStringElem,
    ICONV_SUPPORTED_LIST, IconvSubPolicy, IconvTargetSpec, LocaleCategory, NaSortPolicy,
    NcharCountKind, SessionLocaleState, SortDirection, SortMethod, SprintfAlign,
    SprintfParamSource, SprintfSignStyle, SprintfToken, UcaTailoringProfile, abbreviate_strings,
    apply_chartr, apply_sprintf_padding, build_chartr_map, char_display_width,
    codepoints_to_utf8_strings, compare_strings_in_locale, decode_charset_stream,
    decode_latin1_to_utf8, decorate_numeric_marks, encode_cp1252_char, escape_invalid_utf8_bytes,
    escape_non_ascii_bytes, expand_chartr_spec, extract_comparison_units,
    format_c99_general_unsigned, format_c99_scientific_unsigned, format_ieee_hex_float_unsigned,
    iconv_transcode_elem, msd_radix_sort_pairs, myers_bit_parallel_distance, order_character_slice,
    parse_sprintf_template, parse_strtoi_scalar, quick_sort_indices, quick_sort_indices_bounded,
    shell_sort_indices, str_display_width, strtrim_to_width, strwrap_element,
    transliterate_to_ascii, try_encode_char_in_charset, uca_sort_key, utf8_elem_to_codepoints,
    weighted_edit_distance_with_counts,
};

/// Verifies `CanonicalCharset`, `IconvTargetSpec`, `IconvSubPolicy`, `EncodedStringElem`,
/// `UTF-8`/`ASCII`/`Latin-1`/`Windows-1252`/`UTF-16`/`UTF-32` transcoding, and `utf8ToInt`/`intToUtf8`.
///
/// # Returns
/// `Ok(())` when all encoding assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected encoding errors.
#[test]
fn encoding_and_iconv_codecs_cover_all_charsets_and_policies() -> RookResult<()> {
    ensure(
        ICONV_SUPPORTED_LIST.contains(&"UTF-8") && ICONV_SUPPORTED_LIST.contains(&"Windows-1252"),
        "ICONV_SUPPORTED_LIST missing expected entries",
    )?;
    for (alias, expected, canon_name) in [
        ("", CanonicalCharset::Utf8, "UTF-8"),
        ("utf-8", CanonicalCharset::Utf8, "UTF-8"),
        ("native.enc", CanonicalCharset::Utf8, "UTF-8"),
        ("US-ASCII", CanonicalCharset::Ascii, "ASCII"),
        ("ANSI_X3.4-1968", CanonicalCharset::Ascii, "ASCII"),
        ("ISO-8859-1", CanonicalCharset::Latin1, "latin1"),
        ("latin1", CanonicalCharset::Latin1, "latin1"),
        (
            "Windows-1252",
            CanonicalCharset::Windows1252,
            "Windows-1252",
        ),
        ("cp_1252", CanonicalCharset::Windows1252, "Windows-1252"),
        ("UTF-16LE", CanonicalCharset::Utf16Le, "UTF-16LE"),
        ("UTF-16BE", CanonicalCharset::Utf16Be, "UTF-16BE"),
        ("UTF-16", CanonicalCharset::Utf16, "UTF-16"),
        ("UTF-32LE", CanonicalCharset::Utf32Le, "UTF-32LE"),
        ("UTF-32BE", CanonicalCharset::Utf32Be, "UTF-32BE"),
        ("UTF-32", CanonicalCharset::Utf32, "UTF-32"),
    ] {
        let parsed = CanonicalCharset::parse(alias)?;
        ensure(
            parsed == expected && parsed.as_str() == canon_name,
            "charset parse mismatch",
        )?;
    }
    ensure(
        CanonicalCharset::parse("EBCDIC-UNKNOWN").is_err(),
        "expected unknown charset error",
    )?;

    let t_spec = IconvTargetSpec::parse("ASCII//TRANSLIT//IGNORE//")?;
    ensure(
        t_spec.charset == CanonicalCharset::Ascii && t_spec.translit && t_spec.ignore,
        "IconvTargetSpec parse mismatch",
    )?;
    ensure(
        IconvTargetSpec::parse("UTF-8//BOGUS").is_err(),
        "expected invalid //option error",
    )?;

    ensure(
        IconvSubPolicy::from_r_arg(None) == IconvSubPolicy::ReturnNa
            && IconvSubPolicy::from_r_arg(Some("byte")) == IconvSubPolicy::ByteHex
            && IconvSubPolicy::from_r_arg(Some("Unicode")) == IconvSubPolicy::UnicodeHex
            && IconvSubPolicy::from_r_arg(Some("c99")) == IconvSubPolicy::C99Hex
            && IconvSubPolicy::from_r_arg(Some("?")) == IconvSubPolicy::Literal("?".to_owned()),
        "IconvSubPolicy mismatch",
    )?;

    // `EncodedStringElem` lifecycle & `validUTF8` / `validEnc` / `enc_to_utf8`
    let ascii_el = EncodedStringElem::from_utf8_str("abc");
    ensure(
        ascii_el.effective_tag() == EncodingTag::NativeUtf8
            && ascii_el
                .with_relabelled_tag(EncodingTag::Utf8)
                .effective_tag()
                == EncodingTag::NativeUtf8
            && ascii_el.is_valid_utf8()
            && ascii_el.is_valid_enc()
            && ascii_el.enc_to_utf8() == ascii_el
            && ascii_el.display_utf8() == "abc",
        "ASCII EncodedStringElem mismatch",
    )?;

    let utf8_el = EncodedStringElem::from_utf8_str("café");
    ensure(
        utf8_el.effective_tag() == EncodingTag::Utf8
            && utf8_el.is_valid_utf8()
            && utf8_el.is_valid_enc()
            && utf8_el.display_utf8() == "café",
        "UTF-8 EncodedStringElem mismatch",
    )?;

    let lat1_el =
        EncodedStringElem::from_bytes_and_tag(vec![b'c', b'a', b'f', 0xE9], EncodingTag::Latin1);
    ensure(
        lat1_el.effective_tag() == EncodingTag::Latin1
            && !lat1_el.is_valid_utf8()
            && lat1_el.is_valid_enc()
            && lat1_el.display_utf8() == "café"
            && lat1_el.enc_to_utf8() == utf8_el,
        "Latin1 EncodedStringElem mismatch",
    )?;

    let bytes_el =
        EncodedStringElem::from_bytes_and_tag(vec![0x01, b'A', 0xFF], EncodingTag::Bytes);
    ensure(
        bytes_el.effective_tag() == EncodingTag::Bytes
            && !bytes_el.is_valid_utf8()
            && bytes_el.is_valid_enc()
            && bytes_el.enc_to_utf8() == bytes_el
            && bytes_el.display_utf8() == "\\x01A\\xff",
        "Bytes EncodedStringElem mismatch",
    )?;
    ensure(
        escape_non_ascii_bytes(&[0x7F, b'~']) == "\\x7f~",
        "escape_non_ascii_bytes 0x7F mismatch",
    )?;

    let invalid_utf8_el =
        EncodedStringElem::from_bytes_and_tag(vec![b'a', 0xFE, b'b', 0x80], EncodingTag::Utf8);
    ensure(
        !invalid_utf8_el.is_valid_utf8()
            && !invalid_utf8_el.is_valid_enc()
            && invalid_utf8_el.display_utf8() == "a<fe>b<80>"
            && invalid_utf8_el.enc_to_utf8().display_utf8() == "a<fe>b<80>"
            && escape_invalid_utf8_bytes(b"ok") == "ok",
        "invalid UTF-8 escape mismatch",
    )?;
    ensure(
        decode_latin1_to_utf8(&[0xE9]) == "é",
        "decode_latin1_to_utf8 mismatch",
    )?;

    // CP1252 round-trip & undefined bytes (`0x81`)
    ensure(
        encode_cp1252_char('A') == Some(b'A')
            && encode_cp1252_char('é') == Some(0xE9)
            && encode_cp1252_char('€') == Some(0x80)
            && encode_cp1252_char('™') == Some(0x99)
            && encode_cp1252_char('漢').is_none(),
        "encode_cp1252_char mismatch",
    )?;
    let cp_stream = decode_charset_stream(&[b'A', 0x80, 0x81, 0xE9], CanonicalCharset::Windows1252);
    ensure(
        cp_stream == vec![Ok('A'), Ok('€'), Err(0x81), Ok('é')],
        "Windows-1252 decode stream mismatch",
    )?;
    let asc_stream = decode_charset_stream(&[b'A', 0x80], CanonicalCharset::Ascii);
    ensure(
        asc_stream == vec![Ok('A'), Err(0x80)],
        "ASCII decode stream mismatch",
    )?;

    // UTF-16LE / BE / BOM / surrogate pairs / odd trailing byte / unpaired surrogates
    let mut utf16_big = Vec::new();
    ensure(
        try_encode_char_in_charset('𝄞', CanonicalCharset::Utf16Be, &mut utf16_big),
        "UTF-16BE surrogate encode failed",
    )?;
    let mut utf16_little = Vec::new();
    ensure(
        try_encode_char_in_charset('𝄞', CanonicalCharset::Utf16Le, &mut utf16_little),
        "UTF-16LE surrogate encode failed",
    )?;
    ensure(
        decode_charset_stream(&utf16_big, CanonicalCharset::Utf16Be) == vec![Ok('𝄞')]
            && decode_charset_stream(&utf16_little, CanonicalCharset::Utf16Le) == vec![Ok('𝄞')],
        "UTF-16 surrogate decode mismatch",
    )?;
    let mut big_bom16 = vec![0xFE, 0xFF];
    big_bom16.extend_from_slice(&[0x00, b'Z']);
    let mut little_bom16 = vec![0xFF, 0xFE];
    little_bom16.extend_from_slice(&[b'Z', 0x00]);
    ensure(
        decode_charset_stream(&big_bom16, CanonicalCharset::Utf16) == vec![Ok('Z')]
            && decode_charset_stream(&little_bom16, CanonicalCharset::Utf16) == vec![Ok('Z')]
            && decode_charset_stream(&[0x00, b'Z'], CanonicalCharset::Utf16) == vec![Ok('Z')],
        "UTF-16 BOM auto-detect mismatch",
    )?;
    // Unpaired high surrogate (followed by non-low surrogate & at EOF), unpaired low surrogate, odd byte
    ensure(
        decode_charset_stream(&[0xD8, 0x00, 0x00, b'A'], CanonicalCharset::Utf16Be)
            == vec![Err(0xD8), Err(0x00), Ok('A')]
            && decode_charset_stream(&[0x00, 0xD8, b'A', 0x00], CanonicalCharset::Utf16Le)
                == vec![Err(0x00), Err(0xD8), Ok('A')]
            && decode_charset_stream(&[0xD8, 0x00], CanonicalCharset::Utf16Be)
                == vec![Err(0xD8), Err(0x00)]
            && decode_charset_stream(&[0xDC, 0x00], CanonicalCharset::Utf16Be)
                == vec![Err(0xDC), Err(0x00)]
            && decode_charset_stream(&[0x41], CanonicalCharset::Utf16Be) == vec![Err(0x41)],
        "UTF-16 malformed sequences mismatch",
    )?;

    // UTF-32LE / BE / BOM / partial trailing bytes / out-of-range scalar
    let mut wide_little = Vec::new();
    let mut wide_big = Vec::new();
    let _ = try_encode_char_in_charset('λ', CanonicalCharset::Utf32Le, &mut wide_little);
    let _ = try_encode_char_in_charset('λ', CanonicalCharset::Utf32Be, &mut wide_big);
    let mut header_big32 = vec![0x00, 0x00, 0xFE, 0xFF];
    header_big32.extend_from_slice(&wide_big);
    let mut header_little32 = vec![0xFF, 0xFE, 0x00, 0x00];
    header_little32.extend_from_slice(&wide_little);
    ensure(
        decode_charset_stream(&wide_little, CanonicalCharset::Utf32Le) == vec![Ok('λ')]
            && decode_charset_stream(&wide_big, CanonicalCharset::Utf32Be) == vec![Ok('λ')]
            && decode_charset_stream(&header_big32, CanonicalCharset::Utf32) == vec![Ok('λ')]
            && decode_charset_stream(&header_little32, CanonicalCharset::Utf32) == vec![Ok('λ')]
            && decode_charset_stream(&wide_big, CanonicalCharset::Utf32) == vec![Ok('λ')]
            && decode_charset_stream(&[0x00, 0x11, 0x00, 0x00, 0x7F], CanonicalCharset::Utf32Be)
                == vec![Err(0x00), Err(0x11), Err(0x00), Err(0x00), Err(0x7F)],
        "UTF-32 decode mismatch",
    )?;

    // Transliteration coverage across all table arms
    let sample_translit = "ÀÆÇÈÌÐÑÒŒÙÝÞßàæçèìðñòœùýþŁłŚśŹź€£¥©®™—‘“”…\u{00A0}";
    for ch in sample_translit.chars() {
        ensure(
            transliterate_to_ascii(ch).is_some(),
            "missing transliteration arm",
        )?;
    }
    ensure(
        transliterate_to_ascii('漢').is_none(),
        "unexpected CJK transliteration",
    )?;

    // `iconv_transcode_elem` across policies, BOMs, translit, ignore, mark=true/false, unencodable sub
    let euro_utf8 = EncodedStringElem::from_utf8_str("café € 𝄞");
    let to_ascii_translit = iconv_transcode_elem(
        &euro_utf8,
        None,
        IconvTargetSpec::parse("ASCII//TRANSLIT")?,
        &IconvSubPolicy::UnicodeHex,
        true,
    );
    ensure(
        to_ascii_translit
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
            == Some("cafe EUR <U+01D11E>"),
        "ASCII//TRANSLIT + UnicodeHex mismatch",
    )?;
    let to_ascii_c99 = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str("é𝄞"),
        Some(CanonicalCharset::Utf8),
        IconvTargetSpec::parse("ASCII")?,
        &IconvSubPolicy::C99Hex,
        false,
    );
    ensure(
        to_ascii_c99
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
            == Some("\\u00e9\\U0001d11e"),
        "C99Hex substitution mismatch",
    )?;
    let to_ascii_byte = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str("é"),
        None,
        IconvTargetSpec::parse("ASCII")?,
        &IconvSubPolicy::ByteHex,
        true,
    );
    ensure(
        to_ascii_byte
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
            == Some("<c3><a9>"),
        "ByteHex substitution mismatch",
    )?;
    let to_ascii_ignore = iconv_transcode_elem(
        &invalid_utf8_el,
        None,
        IconvTargetSpec::parse("ASCII//IGNORE")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let to_ascii_ignore_valid = iconv_transcode_elem(
        &utf8_el,
        None,
        IconvTargetSpec::parse("ASCII//IGNORE")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let to_ascii_uhex_bmp = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str("漢𝄞"),
        None,
        IconvTargetSpec::parse("ASCII")?,
        &IconvSubPolicy::UnicodeHex,
        true,
    );
    ensure(
        to_ascii_ignore
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
            == Some("ab")
            && to_ascii_ignore_valid
                .as_ref()
                .map(EncodedStringElem::display_utf8)
                .as_deref()
                == Some("caf")
            && to_ascii_uhex_bmp
                .as_ref()
                .map(EncodedStringElem::display_utf8)
                .as_deref()
                == Some("<U+6F22><U+01D11E>"),
        "ASCII//IGNORE & BMP UnicodeHex mismatch",
    )?;
    ensure(
        iconv_transcode_elem(
            &invalid_utf8_el,
            None,
            IconvTargetSpec::parse("UTF-8")?,
            &IconvSubPolicy::ReturnNa,
            true,
        )
        .is_none()
            && iconv_transcode_elem(
                &invalid_utf8_el,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::ByteHex,
                true,
            )
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
                == Some("a<fe>b<80>")
            && iconv_transcode_elem(
                &invalid_utf8_el,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::Literal("?".to_owned()),
                true,
            )
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
                == Some("a?b?")
            && iconv_transcode_elem(
                &invalid_utf8_el,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::Literal("é".to_owned()),
                true,
            )
            .is_none()
            && iconv_transcode_elem(
                &euro_utf8,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::ReturnNa,
                true,
            )
            .is_none()
            && iconv_transcode_elem(
                &euro_utf8,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::Literal("é".to_owned()),
                true,
            )
            .is_none()
            && iconv_transcode_elem(
                &euro_utf8,
                None,
                IconvTargetSpec::parse("ASCII")?,
                &IconvSubPolicy::Literal("_".to_owned()),
                true,
            )
            .is_some(),
        "iconv substitution edge cases mismatch",
    )?;

    // Implicit `from = ""` on `Latin1`, plus `Utf16` & `Utf32` BOM emission on non-empty vs empty
    let from_lat1_auto = iconv_transcode_elem(
        &lat1_el,
        None,
        IconvTargetSpec::parse("Windows-1252")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    ensure(
        from_lat1_auto
            .as_ref()
            .map(EncodedStringElem::effective_tag)
            == Some(EncodingTag::Latin1),
        "Latin1 -> Windows-1252 mark mismatch",
    )?;
    let u16_marked = iconv_transcode_elem(
        &ascii_el,
        None,
        IconvTargetSpec::parse("UTF-16")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let u32_marked = iconv_transcode_elem(
        &ascii_el,
        None,
        IconvTargetSpec::parse("UTF-32")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let empty_u16 = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str(""),
        None,
        IconvTargetSpec::parse("UTF-16")?,
        &IconvSubPolicy::ReturnNa,
        false,
    );
    ensure(
        u16_marked.as_ref().map(|e| e.bytes.len()) == Some(8)
            && u32_marked.as_ref().map(|e| e.bytes.len()) == Some(16)
            && empty_u16.as_ref().is_some_and(|e| e.bytes.is_empty()),
        "UTF-16 / UTF-32 BOM framing mismatch",
    )?;

    // `utf8_elem_to_codepoints` & `codepoints_to_utf8_strings`
    ensure(
        utf8_elem_to_codepoints(&lat1_el)? == vec![99, 97, 102, 233]
            && utf8_elem_to_codepoints(&bytes_el).is_err()
            && utf8_elem_to_codepoints(&invalid_utf8_el).is_err(),
        "utf8_elem_to_codepoints mismatch",
    )?;
    ensure(
        codepoints_to_utf8_strings(&[Some(65), Some(0), Some(66)], false, false)?
            == vec![Some("AB".to_owned())]
            && codepoints_to_utf8_strings(&[Some(65), None], false, false)? == vec![None]
            && codepoints_to_utf8_strings(&[Some(65), Some(0xD834), Some(0xDD1E)], false, true)?
                == vec![Some("A𝄞".to_owned())]
            && codepoints_to_utf8_strings(&[Some(0xD834), Some(65)], false, true).is_err()
            && codepoints_to_utf8_strings(&[Some(0xD834)], false, true).is_err()
            && codepoints_to_utf8_strings(&[Some(65), Some(0), None], true, false)?
                == vec![Some("A".to_owned()), Some(String::new()), None]
            && codepoints_to_utf8_strings(&[Some(-1)], true, false).is_err(),
        "codepoints_to_utf8_strings mismatch",
    )?;

    Ok(())
}

/// Verifies `LocaleCategory`, `SessionLocaleState`, `UcaTailoringProfile`, `uca_sort_key`,
/// and `order_character_slice` across `Auto`, `Shell`, `Quick`, and `Radix` methods.
///
/// # Returns
/// `Ok(())` when all collation and sort-method assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn locale_uca_collation_and_sort_methods_cover_all_branches() -> RookResult<()> {
    for (name, expected) in [
        ("LC_ALL", LocaleCategory::LcAll),
        ("LC_COLLATE", LocaleCategory::LcCollate),
        ("LC_CTYPE", LocaleCategory::LcCtype),
        ("LC_MONETARY", LocaleCategory::LcMonetary),
        ("LC_NUMERIC", LocaleCategory::LcNumeric),
        ("LC_TIME", LocaleCategory::LcTime),
        ("LC_MESSAGES", LocaleCategory::LcMessages),
    ] {
        let cat = LocaleCategory::from_r_str(name)?;
        ensure(
            cat == expected && cat.as_r_str() == name,
            "LocaleCategory mismatch",
        )?;
    }
    ensure(
        LocaleCategory::from_r_str("LC_PAPER").is_err(),
        "expected invalid category error",
    )?;

    let mut state = SessionLocaleState::default();
    ensure(
        state.get(LocaleCategory::LcCollate) == DEFAULT_SESSION_LOCALE
            && state.get(LocaleCategory::LcAll).contains("LC_NUMERIC=C"),
        "default SessionLocaleState mismatch",
    )?;
    for cat in [
        LocaleCategory::LcCtype,
        LocaleCategory::LcMonetary,
        LocaleCategory::LcNumeric,
        LocaleCategory::LcTime,
        LocaleCategory::LcMessages,
        LocaleCategory::LcCollate,
        LocaleCategory::LcAll,
    ] {
        ensure(
            state.set(cat, "C").is_some() && !state.get(cat).is_empty(),
            "set C failed",
        )?;
    }
    ensure(
        state.set(LocaleCategory::LcCollate, "").as_deref() == Some("en_US.UTF-8")
            && state.collation_mode == CollationMode::UnicodeUca(UcaTailoringProfile::StandardRoot)
            && state.set(LocaleCategory::LcCollate, "UCA").as_deref() == Some("en_US.UTF-8")
            && state.set(LocaleCategory::LcCollate, "UNICODE").as_deref() == Some("en_US.UTF-8")
            && state.set(LocaleCategory::LcCollate, "C.UTF8").as_deref() == Some("C.UTF-8")
            && state.set(LocaleCategory::LcCollate, "UTF-8").as_deref() == Some("C.UTF-8")
            && state.set(LocaleCategory::LcCollate, "UTF8").as_deref() == Some("C.UTF-8")
            && state
                .set(LocaleCategory::LcCollate, "sv_SE.UTF-8")
                .as_deref()
                == Some("sv_SE.UTF-8")
            && state.collation_mode == CollationMode::UnicodeUca(UcaTailoringProfile::Nordic)
            && state.set(LocaleCategory::LcCollate, "x").is_none()
            && state.set(LocaleCategory::LcCollate, "12_US").is_none()
            && state
                .set(LocaleCategory::LcCollate, "zz_ZZ.UTF-8")
                .is_none(),
        "CollationMode::resolve_locale mismatch",
    )?;

    ensure(
        SortMethod::from_r_str("a")? == SortMethod::Auto
            && SortMethod::from_r_str("sh")? == SortMethod::Shell
            && SortMethod::from_r_str("q")? == SortMethod::Quick
            && SortMethod::from_r_str("r")? == SortMethod::Radix
            && SortMethod::from_r_str("").is_err()
            && SortMethod::from_r_str("insertion").is_err(),
        "SortMethod::from_r_str mismatch",
    )?;

    // UCA decomposition coverage (combining marks at start & after base, ligatures, Nordic, accented, digits, punct, Greek/CJK)
    let rich = "\u{0301}a\u{0301}a\u{0300}a\u{0302}a\u{0303}a\u{0308}a\u{030A}c\u{0327}s\u{030C}a\u{0304}a\u{0306}a\u{0323}\
                ßæÆœŒþÞåÅäÄöÖøØ09!~Αα漢\
                áÁàÀâÂãÃāĀăĂąĄçÇćĆčČďĎđĐéÉèÈêÊëËēĒěĚęĘíÍìÌîÎïÏīĪłŁñÑńŃňŇóÓòÒôÔõÕōŌőŐřŘśŚšŠşŞťŤúÚùÙûÛüÜūŪůŮűŰýÝÿŸźŹżŻžŽ";
    let k_root = uca_sort_key(rich, UcaTailoringProfile::StandardRoot);
    let k_nord = uca_sort_key(rich, UcaTailoringProfile::Nordic);
    ensure(!k_root.is_empty() && !k_nord.is_empty(), "UCA keys empty")?;

    // Verify Root UCA vs Nordic UCA vs Codepoint ordering!
    let root_mode = CollationMode::UnicodeUca(UcaTailoringProfile::StandardRoot);
    let nord_mode = CollationMode::UnicodeUca(UcaTailoringProfile::Nordic);
    ensure(
        compare_strings_in_locale("ä", "b", CollationMode::CodepointFast) == Ordering::Greater
            && compare_strings_in_locale("ä", "b", root_mode) == Ordering::Less
            && compare_strings_in_locale("ä", "z", nord_mode) == Ordering::Greater
            && compare_strings_in_locale("a", "A", root_mode) == Ordering::Less,
        "Codepoint vs Root UCA vs Nordic UCA ordering mismatch",
    )?;

    // Exercise `order_character_slice` across > 24 elements (triggering MSD Radix recursion + Quicksort >12 + Shellsort + NAs)
    let mut words: Vec<Option<String>> = vec![
        None,
        Some(String::new()),
        Some(String::new()),
        Some("zebra".to_owned()),
        Some("äpfel".to_owned()),
        Some("Apple".to_owned()),
        Some("apple".to_owned()),
        Some("apricot".to_owned()),
        Some("apricot".to_owned()),
        Some("banana".to_owned()),
        None,
    ];
    for k in 0..20_u32 {
        words.push(Some(format!("item_{k:02}_suffix")));
    }

    for mode in [CollationMode::CodepointFast, root_mode] {
        for method in [
            SortMethod::Auto,
            SortMethod::Shell,
            SortMethod::Quick,
            SortMethod::Radix,
        ] {
            for dir in [SortDirection::Ascending, SortDirection::Descending] {
                for na_p in [NaSortPolicy::Omit, NaSortPolicy::First, NaSortPolicy::Last] {
                    let ord = order_character_slice(&words, dir, na_p, method, mode);
                    let expected_len = if na_p == NaSortPolicy::Omit {
                        words.len().saturating_sub(2)
                    } else {
                        words.len()
                    };
                    ensure(
                        ord.len() == expected_len,
                        "order_character_slice length mismatch",
                    )?;
                }
            }
        }
    }

    // Exercise depth-limit fallbacks in `quick_sort_indices_bounded(..., 0)` and `msd_radix_sort_pairs(..., 64, ...)`
    let q_vals = [9, 1, 8, 2, 7, 3, 6, 4, 5, 0, 11, 10, 13, 12];
    let mut q_idx: Vec<usize> = (0..q_vals.len()).collect();
    quick_sort_indices_bounded(&mut q_idx, &|a, b| q_vals.get(a).cmp(&q_vals.get(b)), 0);
    ensure(
        q_idx.first().and_then(|&i| q_vals.get(i)).copied() == Some(0),
        "quick_sort_indices_bounded depth=0 mismatch",
    )?;

    let mut q_desc: Vec<usize> = (0..14).collect();
    quick_sort_indices(&mut q_desc, &|a, b| b.cmp(&a));
    ensure(
        q_desc.first().copied() == Some(13),
        "quick_sort_indices reverse mismatch",
    )?;

    let s_vals = [30, 10, 20];
    let mut s_small = vec![0, 1, 2];
    shell_sort_indices(&mut s_small, &|a, b| s_vals.get(a).cmp(&s_vals.get(b)));
    ensure(s_small == vec![1, 2, 0], "shell_sort_indices mismatch")?;

    let mut r_pairs: Vec<(usize, &str)> = (0..20).map(|i| (i, "same_prefix")).collect();
    msd_radix_sort_pairs(&mut r_pairs, 64, SortDirection::Ascending);
    ensure(
        r_pairs.first().copied() == Some((0, "same_prefix")),
        "msd_radix_sort_pairs depth>=64 fallback mismatch",
    )?;
    ensure(
        RInteger::from_finite_i32(1).is_some(),
        "RInteger sanity check",
    )?;

    Ok(())
}

/// Verifies `NcharCountKind`, East Asian widths, `chartr`, `strwrap`, `abbreviate`, Myers single- &
/// multi-word bit-parallel edit distance, weighted DP edit distance, `strtoi`, `decorate_numeric_marks`,
/// IEEE-754 `%a`/`%A` hex floats, and C99 `sprintf` parsing & formatting.
///
/// # Returns
/// `Ok(())` when all string manipulation kernel assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn string_ops_myers_hex_float_and_sprintf_kernels_cover_all_branches() -> RookResult<()> {
    ensure(
        NcharCountKind::from_r_str("c")? == NcharCountKind::Chars
            && NcharCountKind::from_r_str("b")? == NcharCountKind::Bytes
            && NcharCountKind::from_r_str("w")? == NcharCountKind::Width
            && NcharCountKind::from_r_str("").is_err()
            && NcharCountKind::from_r_str("graphemes").is_err(),
        "NcharCountKind mismatch",
    )?;

    // Display widths: control (0), combining (0), ASCII (1), CJK/Emoji (2)
    ensure(
        char_display_width('\n') == 0
            && char_display_width('\u{0085}') == 0
            && char_display_width('\u{0301}') == 0
            && char_display_width('A') == 1
            && char_display_width('漢') == 2
            && char_display_width('🚀') == 2
            && str_display_width("A漢\u{0301}") == 3
            && strtrim_to_width("A漢B", 0).is_empty()
            && strtrim_to_width("A漢B", 2) == "A"
            && strtrim_to_width("A漢B", 3) == "A漢",
        "Unicode East Asian display width / strtrim mismatch",
    )?;

    // `chartr`
    ensure(
        expand_chartr_spec("-a-c-")? == vec!['-', 'a', 'b', 'c', '-']
            && expand_chartr_spec("z-a").is_err()
            && build_chartr_map("z-a", "a-c").is_err()
            && build_chartr_map("a-c", "z-a").is_err()
            && build_chartr_map("abcd", "AB").is_err(),
        "chartr error branches mismatch",
    )?;
    let cmap = build_chartr_map("a-c", "A-C")?;
    ensure(
        apply_chartr("abcz", &cmap) == "ABCz",
        "apply_chartr mismatch",
    )?;

    // `strwrap` (empty text, same-line word joining, multi-paragraph with blank line, word wrapping)
    let empty_wrapped = strwrap_element("   ", 10, 2, 0, "> ", "* ");
    ensure(empty_wrapped == vec!["*"], "empty strwrap mismatch")?;
    ensure(
        strwrap_element("a b c", 10, 0, 0, "", "") == vec!["a b c"],
        "same-line strwrap mismatch",
    )?;
    let multi_para = strwrap_element("one two three\n\nfour five", 8, 1, 2, "|", ">");
    ensure(
        multi_para == vec!["> one", "|  two", "|  three", "", "| four", "|  five"],
        "multi-paragraph strwrap mismatch",
    )?;

    // `abbreviate` (`minlength = 0`, `strict = false` collision avoidance up to full length, Tier 4, `strict = true`, `both_sides`, `dot`)
    let abbr_zero = abbreviate_strings(&[Some("hello".to_owned()), None], 0, false, false, false);
    ensure(
        abbr_zero == vec![Some(String::new()), None],
        "abbreviate minlength=0 mismatch",
    )?;
    let abbr_in = vec![
        Some("California".to_owned()),
        Some("Colorado".to_owned()),
        Some("Connecticut".to_owned()),
        Some("Cat".to_owned()),
        Some("California".to_owned()),
        None,
    ];
    let abbr_left = abbreviate_strings(&abbr_in, 3, true, false, false);
    let abbr_both = abbreviate_strings(&abbr_in, 2, false, true, true);
    ensure(
        abbr_left.len() == 6
            && abbr_left.first() != abbr_left.get(1)
            && abbr_both
                .first()
                .and_then(Option::as_ref)
                .map(|s| s.chars().count())
                == Some(2),
        "abbreviate collision/both_sides mismatch",
    )?;
    let hard_collide = vec![
        Some("Abc".to_owned()),
        Some("Abd".to_owned()),
        Some("Ab".to_owned()),
        Some("AEIOU bcdfg".to_owned()),
        Some("Alpha Beta Gamma".to_owned()),
    ];
    let hc_out = abbreviate_strings(&hard_collide, 1, false, false, false);
    let tier4_out = abbreviate_strings(
        &[Some("Alpha Beta Gamma".to_owned())],
        2,
        false,
        true,
        false,
    );
    ensure(
        hc_out.first() != hc_out.get(1) && tier4_out == vec![Some("AB".to_owned())],
        "abbreviate hard collision / Tier 4 mismatch",
    )?;

    // `EditCosts::is_unit` across all 3 fields
    ensure(
        EditCosts::default().is_unit()
            && !(EditCosts {
                insertion: 2,
                deletion: 1,
                substitution: 1,
            })
            .is_unit()
            && !(EditCosts {
                insertion: 1,
                deletion: 2,
                substitution: 1,
            })
            .is_unit()
            && !(EditCosts {
                insertion: 1,
                deletion: 1,
                substitution: 2,
            })
            .is_unit(),
        "EditCosts::is_unit mismatch",
    )?;

    // Myers single-word (`<= 64`) & multi-word (`> 64`) & empty edge cases
    let u_empty = extract_comparison_units(b"", false, false);
    let u_abc = extract_comparison_units(b"AbC", false, true);
    let u_bytes = extract_comparison_units(b"AbC", true, true);
    let u_bytes_cs = extract_comparison_units(b"AbC", true, false);
    ensure(
        u_abc == u_bytes && u_bytes != u_bytes_cs,
        "extract_comparison_units mismatch",
    )?;
    ensure(
        myers_bit_parallel_distance(&u_empty, &u_abc, false) == 3
            && myers_bit_parallel_distance(&u_empty, &u_abc, true) == 0
            && myers_bit_parallel_distance(&u_abc, &u_empty, false) == 3
            && myers_bit_parallel_distance(
                &extract_comparison_units(b"kitten", false, false),
                &extract_comparison_units(b"sitting", false, false),
                false,
            ) == 3
            && myers_bit_parallel_distance(
                &extract_comparison_units(b"lazy", false, false),
                &extract_comparison_units(b"the lzy dog", false, false),
                true,
            ) == 1,
        "Myers single-word distance mismatch",
    )?;

    // Multi-word (`m = 75 > 64`) verifying exact agreement between `myers_bit_parallel_distance` and `weighted_edit_distance_with_counts`!
    let long_pat = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklm";
    let long_txt_exact =
        "xx_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklm_yy";
    let long_txt_mut = "abcdefghijklmnopqrstuvwxyz_BCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijk";
    let pat_units_long = extract_comparison_units(long_pat.as_bytes(), false, false);
    let exact_units_long = extract_comparison_units(long_txt_exact.as_bytes(), false, false);
    let mutated_units_long = extract_comparison_units(long_txt_mut.as_bytes(), false, false);
    let d_myers_full = myers_bit_parallel_distance(&pat_units_long, &mutated_units_long, false);
    let d_dp_full = weighted_edit_distance_with_counts(
        &pat_units_long,
        &mutated_units_long,
        EditCosts::default(),
        false,
    )
    .distance;
    let d_myers_part = myers_bit_parallel_distance(&pat_units_long, &exact_units_long, true);
    let d_dp_part = weighted_edit_distance_with_counts(
        &pat_units_long,
        &exact_units_long,
        EditCosts::default(),
        true,
    );
    ensure(
        d_myers_full == d_dp_full
            && d_myers_part == 0
            && d_dp_part.distance == 0
            && d_dp_part.first_1based == 4,
        "Myers multi-word (>64) vs DP parity mismatch",
    )?;

    // `parse_strtoi_scalar`
    ensure(
        parse_strtoi_scalar("   ", 0).is_none()
            && parse_strtoi_scalar("-", 10).is_none()
            && parse_strtoi_scalar("0x", 0).is_none()
            && parse_strtoi_scalar("0x1f", 0) == Some(31)
            && parse_strtoi_scalar("0X10", 16) == Some(16)
            && parse_strtoi_scalar("+077", 0) == Some(63)
            && parse_strtoi_scalar("-42", 0) == Some(-42)
            && parse_strtoi_scalar("1011", 2) == Some(11)
            && parse_strtoi_scalar("9999999999999", 10).is_none()
            && parse_strtoi_scalar("-2147483648", 10).is_none()
            && parse_strtoi_scalar("12g", 10).is_none(),
        "parse_strtoi_scalar mismatch",
    )?;

    // `decorate_numeric_marks`
    ensure(
        decorate_numeric_marks("NA", ",", 3, " ", 5, ".", ".", false) == "NA"
            && decorate_numeric_marks("abc", ",", 3, "", 5, ".", ".", false) == "abc"
            && decorate_numeric_marks("1234", ",", 3, "", 5, ".", "", false) == "1,234"
            && decorate_numeric_marks("1200", ",", 3, "", 5, ".", ".", true) == "1,200"
            && decorate_numeric_marks("12.34", "", 3, "_", 5, ".", ".", false) == "12.34"
            && decorate_numeric_marks(" -1234567.89012300 ", ",", 3, "_", 2, ",", ".", true)
                == " -1,234,567,89_01_23 "
            && decorate_numeric_marks("+1000.00e+03", ",", 3, "", 5, ".", ".", true)
                == "+1,000e+03",
        "decorate_numeric_marks mismatch",
    )?;

    // `format_ieee_hex_float_unsigned` (zero, normal, subnormal, precision rounding & carry into exponent, `#` flag, hex a-f/A-F)
    let subnormal = f64::from_bits(0x0000_0000_0000_0001_u64);
    let max_subnormal = f64::from_bits(0x000F_FFFF_FFFF_FFFF_u64);
    ensure(
        format_ieee_hex_float_unsigned(0.0, None, false, false) == "0x0p+0"
            && format_ieee_hex_float_unsigned(0.0, None, true, true) == "0X0.P+0"
            && format_ieee_hex_float_unsigned(0.0, Some(2), false, false) == "0x0.00p+0"
            && format_ieee_hex_float_unsigned(0.0, Some(0), false, false) == "0x0p+0"
            && format_ieee_hex_float_unsigned(0.0, Some(0), false, true) == "0x0.p+0"
            && format_ieee_hex_float_unsigned(1.0, None, false, true) == "0x1.p+0"
            && format_ieee_hex_float_unsigned(1.25, Some(0), false, false) == "0x1p+0"
            && format_ieee_hex_float_unsigned(1.75, Some(0), false, false) == "0x1p+1"
            && format_ieee_hex_float_unsigned(1.53125, Some(0), false, false) == "0x1p+1"
            && format_ieee_hex_float_unsigned(1.28125, Some(1), false, false) == "0x1.4p+0"
            && format_ieee_hex_float_unsigned(1.34375, Some(1), false, false) == "0x1.6p+0"
            && format_ieee_hex_float_unsigned(1.5, None, false, false) == "0x1.8p+0"
            && format_ieee_hex_float_unsigned(1.5, Some(0), false, false) == "0x1p+1"
            && format_ieee_hex_float_unsigned(1.999_999_999_999_999_8, Some(2), false, false)
                == "0x1.00p+1"
            && format_ieee_hex_float_unsigned(1.5, Some(15), false, false)
                .starts_with("0x1.800000000000000")
            && format_ieee_hex_float_unsigned(subnormal, None, false, false).ends_with("p-1022")
            && format_ieee_hex_float_unsigned(max_subnormal, None, false, false)
                .starts_with("0x0.fff")
            && format_ieee_hex_float_unsigned(max_subnormal, None, true, false)
                .starts_with("0X0.FFF"),
        "format_ieee_hex_float_unsigned mismatch",
    )?;

    // `format_c99_scientific_unsigned`, `format_c99_general_unsigned`, `apply_sprintf_padding`, `parse_sprintf_template`
    ensure(
        format_c99_scientific_unsigned(123.4, 2, false, false, false) == "1.23e+02"
            && format_c99_scientific_unsigned(0.05, 0, true, true, false) == "5.E-02"
            && format_c99_scientific_unsigned(100.0, 3, false, false, true) == "1e+02"
            && format_c99_scientific_unsigned(100.0, 0, false, false, true) == "1e+02"
            && format_c99_scientific_unsigned(125.0, 3, false, false, true) == "1.25e+02"
            && format_c99_scientific_unsigned(100.0, 2, false, true, true) == "1.e+02"
            && format_c99_general_unsigned(0.000_01, 3, false, false) == "1e-05"
            && format_c99_general_unsigned(1_000_000.0, 4, false, false) == "1e+06"
            && format_c99_general_unsigned(123.0, 3, false, false) == "123"
            && format_c99_general_unsigned(12.0, 4, false, false) == "12"
            && format_c99_general_unsigned(12.3400, 6, false, false) == "12.34"
            && format_c99_general_unsigned(12.34, 4, false, true) == "12.34"
            && format_c99_general_unsigned(12.0, 2, false, true) == "12."
            && apply_sprintf_padding("-", "0x", "1a", 8, false, true, false) == "-0x0001a"
            && apply_sprintf_padding("", "", "hi", 5, true, false, true) == "hi   "
            && apply_sprintf_padding("", "", "NA", 4, false, true, true) == "  NA"
            && apply_sprintf_padding("+", "", "1234", 2, false, false, false) == "+1234",
        "C99 float / padding helpers mismatch",
    )?;

    let toks = parse_sprintf_template("%% %2$-+ #0*1$.*3$lld %.f!")?;
    ensure(
        toks.len() == 5
            && matches!(
                toks.get(1),
                Some(SprintfToken::Conversion(c))
                    if c.value_arg_1based == Some(2)
                        && c.align == SprintfAlign::Left
                        && c.sign_style == SprintfSignStyle::AlwaysPlus
                        && c.alt_hash
                        && c.width == SprintfParamSource::DynamicArg(Some(1))
                        && c.precision == SprintfParamSource::DynamicArg(Some(3))
                        && c.spec == 'd'
            ),
        "parse_sprintf_template complex flags mismatch",
    )?;
    ensure(
        parse_sprintf_template("%").is_err()
            && parse_sprintf_template("%0$d").is_err()
            && parse_sprintf_template("%*0$d").is_err()
            && parse_sprintf_template("%.*0$f").is_err()
            && parse_sprintf_template("%q").is_err(),
        "parse_sprintf_template error branches mismatch",
    )?;

    Ok(())
}
