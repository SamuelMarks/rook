// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook_rt_text::encoding` and `rook_rt_text::collation`.

use rook_core::EncodingTag;
use rook_error::{RookResult, ensure};
use rook_rt_text::{
    CanonicalCharset, EncodedStringElem, ICONV_SUPPORTED_LIST, IconvSubPolicy, IconvTargetSpec,
    codepoints_to_utf8_strings, decode_charset_stream, decode_latin1_to_utf8, encode_cp1252_char,
    escape_invalid_utf8_bytes, escape_non_ascii_bytes, iconv_transcode_elem,
    transliterate_to_ascii, try_encode_char_in_charset, utf8_elem_to_codepoints,
};

/// Verifies `CanonicalCharset`, `IconvTargetSpec`, `IconvSubPolicy`, and `EncodedStringElem` tags.
///
/// # Returns
/// `Ok(())` when all charset parsing and `EncodedStringElem` assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected encoding errors.
#[test]
fn canonical_charsets_target_specs_and_encoded_string_elems() -> RookResult<()> {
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

    verify_encoded_string_elem_lifecycle()
}

/// Verifies `EncodedStringElem` tag normalization, `validUTF8`, `validEnc`, and `enc2utf8`.
///
/// # Returns
/// `Ok(())` when all element tag and byte-escape assertions pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_encoded_string_elem_lifecycle() -> RookResult<()> {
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
            && bytes_el.display_utf8() == "\\x01A\\xff"
            && escape_non_ascii_bytes(&[0x7F, b'~']) == "\\x7f~",
        "Bytes EncodedStringElem mismatch",
    )?;

    let invalid_utf8_el =
        EncodedStringElem::from_bytes_and_tag(vec![b'a', 0xFE, b'b', 0x80], EncodingTag::Utf8);
    ensure(
        !invalid_utf8_el.is_valid_utf8()
            && !invalid_utf8_el.is_valid_enc()
            && invalid_utf8_el.display_utf8() == "a<fe>b<80>"
            && invalid_utf8_el.enc_to_utf8().display_utf8() == "a<fe>b<80>"
            && escape_invalid_utf8_bytes(b"ok") == "ok"
            && decode_latin1_to_utf8(&[0xE9]) == "é",
        "invalid UTF-8 escape mismatch",
    )
}

/// Verifies `CP1252`, `ASCII`, `UTF-16`, and `UTF-32` stream codecs and ASCII transliteration.
///
/// # Returns
/// `Ok(())` when all stream decoding and transliteration assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn charset_stream_decoders_utf16_utf32_boms_and_transliteration() -> RookResult<()> {
    ensure(
        encode_cp1252_char('A') == Some(b'A')
            && encode_cp1252_char('é') == Some(0xE9)
            && encode_cp1252_char('€') == Some(0x80)
            && encode_cp1252_char('™') == Some(0x99)
            && encode_cp1252_char('漢').is_none(),
        "encode_cp1252_char mismatch",
    )?;
    ensure(
        decode_charset_stream(&[b'A', 0x80, 0x81, 0xE9], CanonicalCharset::Windows1252)
            == vec![Ok('A'), Ok('€'), Err(0x81), Ok('é')]
            && decode_charset_stream(&[b'A', 0x80], CanonicalCharset::Ascii)
                == vec![Ok('A'), Err(0x80)],
        "Windows-1252 / ASCII decode stream mismatch",
    )?;

    let mut utf16_big = Vec::new();
    let mut utf16_little = Vec::new();
    ensure(
        try_encode_char_in_charset('𝄞', CanonicalCharset::Utf16Be, &mut utf16_big)
            && try_encode_char_in_charset('𝄞', CanonicalCharset::Utf16Le, &mut utf16_little),
        "UTF-16 surrogate encode failed",
    )?;
    ensure(
        decode_charset_stream(&utf16_big, CanonicalCharset::Utf16Be) == vec![Ok('𝄞')]
            && decode_charset_stream(&utf16_little, CanonicalCharset::Utf16Le) == vec![Ok('𝄞')]
            && decode_charset_stream(&[0xFE, 0xFF, 0x00, b'Z'], CanonicalCharset::Utf16)
                == vec![Ok('Z')]
            && decode_charset_stream(&[0xFF, 0xFE, b'Z', 0x00], CanonicalCharset::Utf16)
                == vec![Ok('Z')]
            && decode_charset_stream(&[0x00, b'Z'], CanonicalCharset::Utf16) == vec![Ok('Z')],
        "UTF-16 surrogate and BOM auto-detect mismatch",
    )?;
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

    verify_utf32_and_translit()
}

/// Verifies `UTF-32` LE/BE/BOM decoding, malformed trailing bytes, and `transliterate_to_ascii`.
///
/// # Returns
/// `Ok(())` when all `UTF-32` and transliteration checks pass.
///
/// # Errors
/// Propagates assertion errors.
fn verify_utf32_and_translit() -> RookResult<()> {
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
    )
}

/// Verifies `iconv_transcode_elem` substitution policies, BOM framing, and `utf8ToInt`/`intToUtf8`.
///
/// # Returns
/// `Ok(())` when all transcoding and codepoint assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected transcoding errors.
#[test]
fn iconv_transcoding_policies_and_codepoint_conversions() -> RookResult<()> {
    let utf8_el = EncodedStringElem::from_utf8_str("café");
    let euro_utf8 = EncodedStringElem::from_utf8_str("café € 𝄞");
    let invalid_utf8_el =
        EncodedStringElem::from_bytes_and_tag(vec![b'a', 0xFE, b'b', 0x80], EncodingTag::Utf8);

    let to_ascii_translit = iconv_transcode_elem(
        &euro_utf8,
        None,
        IconvTargetSpec::parse("ASCII//TRANSLIT")?,
        &IconvSubPolicy::UnicodeHex,
        true,
    );
    let to_ascii_c99 = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str("é𝄞"),
        Some(CanonicalCharset::Utf8),
        IconvTargetSpec::parse("ASCII")?,
        &IconvSubPolicy::C99Hex,
        false,
    );
    let to_ascii_byte = iconv_transcode_elem(
        &EncodedStringElem::from_utf8_str("é"),
        None,
        IconvTargetSpec::parse("ASCII")?,
        &IconvSubPolicy::ByteHex,
        true,
    );
    ensure(
        to_ascii_translit
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
            == Some("cafe EUR <U+01D11E>")
            && to_ascii_c99
                .as_ref()
                .map(EncodedStringElem::display_utf8)
                .as_deref()
                == Some("\\u00e9\\U0001d11e")
            && to_ascii_byte
                .as_ref()
                .map(EncodedStringElem::display_utf8)
                .as_deref()
                == Some("<c3><a9>"),
        "iconv translit / C99Hex / ByteHex mismatch",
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

    verify_iconv_substitution_errors(&euro_utf8, &invalid_utf8_el)?;
    verify_iconv_boms_and_codepoints(&invalid_utf8_el)
}

/// Exercises `iconv_transcode_elem` failure and literal-replacement branches.
///
/// # Arguments
/// * `euro_utf8` - Multi-byte UTF-8 element containing Euro and musical symbol.
/// * `invalid_utf8_el` - Malformed UTF-8 element with `0xFE` and `0x80` bytes.
///
/// # Returns
/// `Ok(())` when all `ReturnNa`, `ByteHex`, and `Literal` substitution checks pass.
///
/// # Errors
/// Propagates assertion or unexpected encoding errors.
fn verify_iconv_substitution_errors(
    euro_utf8: &EncodedStringElem,
    invalid_utf8_el: &EncodedStringElem,
) -> RookResult<()> {
    let ascii_spec = IconvTargetSpec::parse("ASCII")?;
    ensure(
        iconv_transcode_elem(
            invalid_utf8_el,
            None,
            IconvTargetSpec::parse("UTF-8")?,
            &IconvSubPolicy::ReturnNa,
            true,
        )
        .is_none()
            && iconv_transcode_elem(
                invalid_utf8_el,
                None,
                ascii_spec,
                &IconvSubPolicy::ByteHex,
                true,
            )
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
                == Some("a<fe>b<80>")
            && iconv_transcode_elem(
                invalid_utf8_el,
                None,
                ascii_spec,
                &IconvSubPolicy::Literal("?".to_owned()),
                true,
            )
            .as_ref()
            .map(EncodedStringElem::display_utf8)
            .as_deref()
                == Some("a?b?")
            && iconv_transcode_elem(
                invalid_utf8_el,
                None,
                ascii_spec,
                &IconvSubPolicy::Literal("é".to_owned()),
                true,
            )
            .is_none()
            && iconv_transcode_elem(euro_utf8, None, ascii_spec, &IconvSubPolicy::ReturnNa, true)
                .is_none()
            && iconv_transcode_elem(
                euro_utf8,
                None,
                ascii_spec,
                &IconvSubPolicy::Literal("é".to_owned()),
                true,
            )
            .is_none()
            && iconv_transcode_elem(
                euro_utf8,
                None,
                ascii_spec,
                &IconvSubPolicy::Literal("_".to_owned()),
                true,
            )
            .is_some(),
        "iconv substitution edge cases mismatch",
    )
}

/// Exercises `iconv_transcode_elem` BOM emission and `utf8ToInt` / `intToUtf8` codecs.
///
/// # Arguments
/// * `invalid_utf8_el` - Malformed UTF-8 element with `0xFE` and `0x80` bytes.
///
/// # Returns
/// `Ok(())` when all BOM framing and codepoint checks pass.
///
/// # Errors
/// Propagates assertion or unexpected encoding errors.
fn verify_iconv_boms_and_codepoints(invalid_utf8_el: &EncodedStringElem) -> RookResult<()> {
    let ascii_el = EncodedStringElem::from_utf8_str("abc");
    let lat1_el =
        EncodedStringElem::from_bytes_and_tag(vec![b'c', b'a', b'f', 0xE9], EncodingTag::Latin1);
    let bytes_el =
        EncodedStringElem::from_bytes_and_tag(vec![0x01, b'A', 0xFF], EncodingTag::Bytes);
    let from_lat1 = iconv_transcode_elem(
        &lat1_el,
        None,
        IconvTargetSpec::parse("Windows-1252")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let u16_m = iconv_transcode_elem(
        &ascii_el,
        None,
        IconvTargetSpec::parse("UTF-16")?,
        &IconvSubPolicy::ReturnNa,
        true,
    );
    let u32_m = iconv_transcode_elem(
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
    let mut lat1_buf = Vec::new();
    let lat1_spec = IconvTargetSpec::parse("LATIN1////TRANSLIT")?;
    ensure(
        IconvTargetSpec::parse("BOGUS-CHARSET//TRANSLIT").is_err()
            && lat1_spec.charset == CanonicalCharset::Latin1
            && lat1_spec.translit
            && try_encode_char_in_charset('é', CanonicalCharset::Latin1, &mut lat1_buf)
            && !try_encode_char_in_charset('€', CanonicalCharset::Latin1, &mut lat1_buf)
            && lat1_buf == vec![0xE9],
        "IconvTargetSpec unknown/empty-option checks and CanonicalCharset::Latin1 encode",
    )?;
    ensure(
        from_lat1.as_ref().map(EncodedStringElem::effective_tag) == Some(EncodingTag::Latin1)
            && u16_m.as_ref().map(|e| e.bytes.len()) == Some(8)
            && u32_m.as_ref().map(|e| e.bytes.len()) == Some(16)
            && empty_u16.as_ref().is_some_and(|e| e.bytes.is_empty()),
        "BOM framing mismatch",
    )?;
    ensure(
        utf8_elem_to_codepoints(&lat1_el)? == vec![99, 97, 102, 233]
            && utf8_elem_to_codepoints(&bytes_el).is_err()
            && utf8_elem_to_codepoints(invalid_utf8_el).is_err()
            && codepoints_to_utf8_strings(&[Some(65), Some(0), Some(66)], false, false)?
                == vec![Some("AB".to_owned())]
            && codepoints_to_utf8_strings(&[Some(65), None], false, false)? == vec![None]
            && codepoints_to_utf8_strings(&[Some(65), Some(0xD834), Some(0xDD1E)], false, true)?
                == vec![Some("A𝄞".to_owned())]
            && codepoints_to_utf8_strings(&[Some(0xD834), Some(65)], false, true).is_err()
            && codepoints_to_utf8_strings(&[Some(0xD834)], false, true).is_err()
            && codepoints_to_utf8_strings(&[Some(65), Some(0), None], true, false)?
                == vec![Some("A".to_owned()), Some(String::new()), None]
            && codepoints_to_utf8_strings(&[Some(-1)], true, false).is_err(),
        "utf8ToInt / intToUtf8 mismatch",
    )
}
