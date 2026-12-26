// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook_rt_text::string_ops` display-width, edit-distance, and `sprintf`.

use core::cmp::Ordering;
use rook_core::RInteger;
use rook_error::{RookResult, ensure};
use rook_rt_text::{
    CollationMode, DEFAULT_SESSION_LOCALE, EditCosts, LocaleCategory, NaSortPolicy, NcharCountKind,
    NumericMarkSpec, SessionLocaleState, SortDirection, SortMethod, SprintfAlign, SprintfPadMode,
    SprintfParamSource, SprintfSignStyle, SprintfToken, UcaTailoringProfile, abbreviate_strings,
    apply_chartr, apply_sprintf_padding, build_chartr_map, char_display_width,
    compare_strings_in_locale, decorate_numeric_marks, expand_chartr_spec,
    extract_comparison_units, format_c99_general_unsigned, format_c99_scientific_unsigned,
    format_ieee_hex_float_unsigned, msd_radix_sort_pairs, myers_bit_parallel_distance,
    order_character_slice, parse_sprintf_template, parse_strtoi_scalar, quick_sort_indices,
    quick_sort_indices_bounded, shell_sort_indices, str_display_width, strtrim_to_width,
    strwrap_element, uca_sort_key, weighted_edit_distance_with_counts,
};

/// Verifies `NcharCountKind`, East Asian display widths, `chartr`, `strwrap`, and `abbreviate`.
///
/// # Returns
/// `Ok(())` when all width, wrapping, translation, and abbreviation assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn display_width_chartr_strwrap_and_abbreviate_cover_all_branches() -> RookResult<()> {
    ensure(
        NcharCountKind::from_r_str("c")? == NcharCountKind::Chars
            && NcharCountKind::from_r_str("b")? == NcharCountKind::Bytes
            && NcharCountKind::from_r_str("w")? == NcharCountKind::Width
            && NcharCountKind::from_r_str("").is_err()
            && NcharCountKind::from_r_str("graphemes").is_err(),
        "NcharCountKind mismatch",
    )?;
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

    verify_strwrap_and_abbreviate()
}

/// Verifies `strwrap_element` and `abbreviate_strings` across collision and truncation tiers.
///
/// # Returns
/// `Ok(())` when all wrapping and abbreviation edge cases pass.
///
/// # Errors
/// Propagates assertion errors.
fn verify_strwrap_and_abbreviate() -> RookResult<()> {
    ensure(
        strwrap_element("   ", 10, 2, 0, "> ", "* ") == vec!["*"]
            && strwrap_element("a b c", 10, 0, 0, "", "") == vec!["a b c"]
            && strwrap_element("one two three\n\nfour five", 8, 1, 2, "|", ">")
                == vec!["> one", "|  two", "|  three", "", "| four", "|  five"],
        "strwrap_element mismatch",
    )?;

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
    )
}

/// Verifies Myers single-word (`<= 64`) and multi-word (`> 64`) bit-parallel and weighted DP distances.
///
/// # Returns
/// `Ok(())` when all edit-distance parity and operation-count assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn myers_bit_parallel_and_weighted_dp_edit_distances_match() -> RookResult<()> {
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

    let long_pat = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklm";
    let long_txt_exact =
        "xx_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijklm_yy";
    let long_txt_mut = "abcdefghijklmnopqrstuvwxyz_BCDEFGHIJKLMNOPQRSTUVWXYZ0123456789abcdefghijk";
    let pat_u = extract_comparison_units(long_pat.as_bytes(), false, false);
    let exact_u = extract_comparison_units(long_txt_exact.as_bytes(), false, false);
    let mut_u = extract_comparison_units(long_txt_mut.as_bytes(), false, false);
    let d_myers_full = myers_bit_parallel_distance(&pat_u, &mut_u, false);
    let d_dp_full =
        weighted_edit_distance_with_counts(&pat_u, &mut_u, EditCosts::default(), false).distance;
    let d_myers_part = myers_bit_parallel_distance(&pat_u, &exact_u, true);
    let d_dp_part =
        weighted_edit_distance_with_counts(&pat_u, &exact_u, EditCosts::default(), true);
    ensure(
        d_myers_full == d_dp_full
            && d_myers_part == 0
            && d_dp_part.distance == 0
            && d_dp_part.first_1based == 4,
        "Myers multi-word (>64) vs DP parity mismatch",
    )
}

/// Verifies `parse_strtoi_scalar`, `decorate_numeric_marks`, and IEEE-754 `%a`/`%A` hex floats.
///
/// # Returns
/// `Ok(())` when all integer parsing, mark decoration, and hex-float assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn strtoi_numeric_marks_and_ieee_hex_float_formatting() -> RookResult<()> {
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
    let mk =
        |big: &'static str, small: &'static str, dec: &'static str, drop0: bool| NumericMarkSpec {
            big_mark: big,
            big_interval: 3,
            small_mark: small,
            small_interval: if small == "_" && dec == "," { 2 } else { 5 },
            decimal_mark: dec,
            input_decimal_mark: ".",
            drop0trailing: drop0,
        };
    ensure(
        decorate_numeric_marks("NA", &mk(",", " ", ".", false)) == "NA"
            && decorate_numeric_marks("abc", &mk(",", "", ".", false)) == "abc"
            && decorate_numeric_marks("1234", &mk(",", "", ".", false)) == "1,234"
            && decorate_numeric_marks("1200", &mk(",", "", ".", true)) == "1,200"
            && decorate_numeric_marks("12.34", &mk("", "_", ".", false)) == "12.34"
            && decorate_numeric_marks("12.34", &mk(",", "", ".", false)) == "12.34"
            && decorate_numeric_marks(" -1234567.89012300 ", &mk(",", "_", ",", true))
                == " -1,234,567,89_01_23 "
            && decorate_numeric_marks("+1000.00e+03", &mk(",", "", ".", true)) == "+1,000e+03"
            && decorate_numeric_marks(
                "1234",
                &NumericMarkSpec {
                    big_mark: ",",
                    big_interval: 3,
                    small_mark: "",
                    small_interval: 5,
                    decimal_mark: ".",
                    input_decimal_mark: "",
                    drop0trailing: false,
                },
            ) == "1,234",
        "decorate_numeric_marks mismatch",
    )?;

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
    )
}

/// Verifies C99 `%e`/`%g` float formatters, `apply_sprintf_padding`, and `parse_sprintf_template`.
///
/// # Returns
/// `Ok(())` when all C99 formatting, padding, and template-parsing assertions pass.
///
/// # Errors
/// Propagates assertion or template parsing errors.
#[test]
fn c99_scientific_general_padding_and_sprintf_template_parser() -> RookResult<()> {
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
            && apply_sprintf_padding(
                "-",
                "0x",
                "1a",
                8,
                SprintfPadMode::from_numeric_flags(false, true),
            ) == "-0x0001a"
            && apply_sprintf_padding(
                "",
                "",
                "hi",
                5,
                SprintfPadMode::from_numeric_flags(true, true),
            ) == "hi   "
            && apply_sprintf_padding("", "", "hi", 5, SprintfPadMode::from_align(true)) == "hi   "
            && apply_sprintf_padding("", "", "NA", 4, SprintfPadMode::from_align(false)) == "  NA"
            && apply_sprintf_padding(
                "",
                "",
                "42",
                5,
                SprintfPadMode::from_numeric_flags(false, false),
            ) == "   42"
            && apply_sprintf_padding("+", "", "1234", 2, SprintfPadMode::RightSpace) == "+1234",
        "C99 float / padding helpers mismatch",
    )?;

    let toks = parse_sprintf_template("%% %2$-+ #0*1$.*3$lld %.f %08.2f % *.*f!")?;
    ensure(
        toks.len() == 9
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
            )
            && matches!(
                toks.get(5),
                Some(SprintfToken::Conversion(c))
                    if c.align == SprintfAlign::RightZero
                        && c.width == SprintfParamSource::Fixed(8)
                        && c.precision == SprintfParamSource::Fixed(2)
            )
            && matches!(
                toks.get(7),
                Some(SprintfToken::Conversion(c))
                    if c.sign_style == SprintfSignStyle::SpacePositive
                        && c.width == SprintfParamSource::DynamicArg(None)
                        && c.precision == SprintfParamSource::DynamicArg(None)
            ),
        "parse_sprintf_template complex flags mismatch",
    )?;
    ensure(
        parse_sprintf_template("%d")?.len() == 1
            && parse_sprintf_template("%").is_err()
            && parse_sprintf_template("%0$d").is_err()
            && parse_sprintf_template("%*0$d").is_err()
            && parse_sprintf_template("%.*0$f").is_err()
            && parse_sprintf_template("%q").is_err(),
        "parse_sprintf_template error branches mismatch",
    )
}

/// Verifies `uca_sort_key`, `compare_strings_in_locale`, and `order_character_slice` across modes.
///
/// # Returns
/// `Ok(())` when all `UCA` and character-ordering assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn uca_collation_keys_and_character_sort_methods_cover_all_branches() -> RookResult<()> {
    let rich = "\u{0301}a\u{0301}a\u{0300}a\u{0302}a\u{0303}a\u{0308}a\u{030A}c\u{0327}s\u{030C}a\u{0304}a\u{0306}a\u{0323}\
                ßæÆœŒþÞåÅäÄöÖøØ09!~Αα漢\
                áÁàÀâÂãÃāĀăĂąĄçÇćĆčČďĎđĐéÉèÈêÊëËēĒěĚęĘíÍìÌîÎïÏīĪłŁñÑńŃňŇóÓòÒôÔõÕōŌőŐřŘśŚšŠşŞťŤúÚùÙûÛüÜūŪůŮűŰýÝÿŸźŹżŻžŽ";
    let k_root = uca_sort_key(rich, UcaTailoringProfile::StandardRoot);
    let k_nord = uca_sort_key(rich, UcaTailoringProfile::Nordic);
    ensure(!k_root.is_empty() && !k_nord.is_empty(), "UCA keys empty")?;

    let root_mode = CollationMode::UnicodeUca(UcaTailoringProfile::StandardRoot);
    let nord_mode = CollationMode::UnicodeUca(UcaTailoringProfile::Nordic);
    ensure(
        compare_strings_in_locale("ä", "b", CollationMode::CodepointFast) == Ordering::Greater
            && compare_strings_in_locale("ä", "b", root_mode) == Ordering::Less
            && compare_strings_in_locale("ä", "z", nord_mode) == Ordering::Greater
            && compare_strings_in_locale("a", "A", root_mode) == Ordering::Less,
        "Codepoint vs Root UCA vs Nordic UCA ordering mismatch",
    )?;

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

    verify_sort_index_fallbacks()
}

/// Verifies `quick_sort_indices_bounded`, `shell_sort_indices`, and `msd_radix_sort_pairs` fallbacks.
///
/// # Returns
/// `Ok(())` when all bounded recursion and Shellsort fallbacks hold.
///
/// # Errors
/// Propagates assertion errors.
fn verify_sort_index_fallbacks() -> RookResult<()> {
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
        r_pairs.first().copied() == Some((0, "same_prefix"))
            && RInteger::from_finite_i32(1).is_some(),
        "msd_radix_sort_pairs depth>=64 fallback mismatch",
    )
}

/// Verifies `LocaleCategory`, `SessionLocaleState`, `CollationMode`, and `SortMethod` parsing.
///
/// # Returns
/// `Ok(())` when all locale state and sort method assertions pass.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn locale_categories_session_state_and_sort_method_parsing() -> RookResult<()> {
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
            && state.set(LocaleCategory::LcCollate, "C.UTF-8").as_deref() == Some("C.UTF-8")
            && state.set(LocaleCategory::LcCollate, "C.UTF8").as_deref() == Some("C.UTF-8")
            && state
                .set(LocaleCategory::LcCollate, "en_US.UTF-8")
                .as_deref()
                == Some("en_US.UTF-8")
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
    )
}
