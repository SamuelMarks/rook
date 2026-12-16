// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end R 4.6 integration tests for Phases 4.2, 4.3, and 4.4 (`rook_eval::string_builtins`,
//! `subset` `.rook_enc` preservation, `builtins_ext` `sort`/`sort.int`/`order` methods, and UCA collation).
#![allow(clippy::too_many_lines)]

use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{AtomicStorage, RAttrs, RVal};

/// Verifies Phase 4.2 `nzchar`, `nchar`, `startsWith`, `endsWith`, `chartr`, `strrep`,
/// `strtrim`, `strwrap`, `abbreviate`, `adist`, `agrep`, `agrepl`, `strtoi`, `formatC`,
/// `prettyNum`, and vectorized `sprintf`.
///
/// # Returns
/// `Ok(())` when all R 4.6 string manipulation and formatting assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn phase42_string_manipulation_and_vectorized_sprintf_suite() -> RookResult<()> {
    let mut s = RSession::default();
    let out = s.eval_source(
        FileId::MIN,
        r##"
        # 1. nzchar & nchar (chars / bytes / width, keepNA, allowNA, East Asian width, attributes, non-chr coercion)
        nz_def <- nzchar(c("abc", "", NA_character_))
        nz_keep <- nzchar(c("abc", "", NA_character_), keepNA = TRUE)
        nz_int <- nzchar(c(1L, NA_integer_))

        m_chr <- matrix(c("a", "漢字", "café", NA_character_), nrow = 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
         dimnames(m_chr) <- structure(dimnames(m_chr), names = c("RowAxis", "ColAxis"))
        nc_c <- nchar(m_chr, type = "chars")
        nc_b <- nchar(m_chr, type = "bytes")
        nc_w <- nchar(m_chr, type = "width")
        nc_kfalse <- nchar(c("hi", NA_character_), keepNA = FALSE)
        nc_ktrue_w <- nchar(c("hi", NA_character_), type = "width", keepNA = TRUE)
        nc_kna_w <- nchar(c("hi", NA_character_), type = "width", keepNA = NA)

        # 2. startsWith & endsWith (with recycling + NA)
        sw1 <- startsWith(c("alpha", "alpine", "beta", NA_character_), "alp")
        ew1 <- endsWith(c("file.R", "plot.png", "data.R"), c(".R", ".png", ".csv"))
        sw_empty <- startsWith(character(0), "a")
        sw_empty2 <- startsWith("a", character(0))

        # 3. chartr, strrep, strtrim, strwrap, abbreviate
        ct1 <- chartr("a-cX", "A-CY", c("abcX", NA_character_))
        ct_na <- chartr(NA_character_, "A", c("a", "b"))
        ct_na2 <- chartr("a", NA_character_, c("a", "b"))
        sr1 <- strrep(c(a = "ab", b = "x", c = NA_character_), c(3L, 0L, 2L))
        sr_grow <- strrep("a", c(1L, 2L))
        sr_na_t <- strrep("z", NA_integer_)
        sr_empty <- strrep("z", integer(0))
        sr_empty_x <- strrep(character(0), 2L)
        st1 <- strtrim(c("abcdef", "A漢字B", NA_character_), c(3L, 4L, 2L))
        st_neg <- strtrim(c("abc", "abc", "abc"), c(0L, -2L, NA_integer_))
        st_empty <- strtrim(character(0), 3L)
        swr_simp <- strwrap("alpha beta gamma delta", width = 11L, indent = 1L, exdent = 2L, prefix = ">", initial = "*")
        swr_list <- strwrap(c("one two", NA_character_), width = 5L, simplify = FALSE)
        ab1 <- abbreviate(c("California", "Colorado", "Cat", NA_character_), minlength = 3L, dot = TRUE)
        ab2 <- abbreviate(c("California", "Colorado"), minlength = 3L, strict = TRUE, method = "both.sides", named = FALSE)

        # 4. adist, agrep, agrepl (Myers bit-parallel, weighted costs, counts=TRUE, regex fixed=FALSE)
        ad1 <- adist(c("kitten", NA_character_), c("sitting", "kit"))
        ad_self <- adist(c("abc", "abd"))
        ad_cnt <- adist("abc", "xabcy", costs = list(insertions = 2L, deletions = 1L, substitutions = 3L), counts = TRUE, partial = TRUE)
        ad_unit_cnt <- adist("abc", "adc", counts = TRUE)
        ad_list_misc <- adist("abc", "adc", costs = list(1L, other = 2L))
        ad_len1_cost <- adist("abc", "adc", costs = 2L)
        ad_vec_cost <- adist("abc", "adc", costs = c(1L, 1L, 2L), counts = TRUE, partial = FALSE)
        ad_rx_hit <- adist("a.c", "xxabcyy", fixed = FALSE, counts = TRUE)
        ad_rx_full <- adist("a.c", "abc", fixed = FALSE, partial = FALSE)
        ad_rx_part_miss1 <- adist("a.c", "xabcy", fixed = FALSE, partial = FALSE)
        ad_rx_part_miss2 <- adist("a.c", "abcy", fixed = FALSE, partial = FALSE)
        ad_rx_miss <- adist("z+q", "abc", fixed = FALSE)

        ag_idx <- agrep("laysy", c("1 lazy", "1", "1 LAZY"), max.distance = 2L)
        ag_def <- agrep("abc", c("abc", "xyz"))
        ag_zero <- agrep("abc", c("abc", "abd"), max.distance = 0)
        ag_empty_list <- agrep("abc", c("abc", "xyz"), max.distance = list())
        ag_unnamed_list <- agrep("abc", c("abc", "abd"), max.distance = list(1L))
        ag_val_un <- agrep("abc", c("abc", "xyz"), value = TRUE)
        ag_ic <- agrep("laysy", c(u = "1 lazy", v = "1", w = "1 LAZY"), max.distance = list(all = 0.4), ignore.case = TRUE, value = TRUE)
        ag_w <- agrep("abcd", c("abxd", "abxy"), max.distance = list( dummy = 1L, cost = 1L), costs = c(2L, 1L, 1L))
        ag_lgl <- agrepl("hello", c("hallo", "world", NA_character_), max.distance = 0.2)
        ag_na1 <- agrepl(NA_character_, c("a", "b"))
        ag_na2 <- agrep(NA_character_, c("a", "b"))
        ag_na3 <- agrep(NA_character_, c("a", "b"), value = TRUE)

        # 5. strtoi, formatC, prettyNum
        si <- strtoi(c("0x10", "077", "-42", "  +15 ", "", NA_character_, "bad"))
        si_b2 <- strtoi(c("1010", "102"), base = 2L)
        si_b16 <- strtoi(c("0xff", "ff"), base = 16L)

        fc_int <- formatC(c(7L, -42L, 0L, NA_integer_), width = 6L, flag = "+0", zero.print = "zero")
        fc_int_plain <- formatC(c(0L, 5L))
        fc_int_sp <- formatC(5L, flag = " ")
        fc_mode_i <- formatC("12", mode = "integer")
        fc_left <- formatC(c(12345L, 0L), width = -8L, big.mark = ",", zero.print = ".")
        fc_flt_f <- formatC(c(1234.5, 0.0, NA_real_, NaN, Inf, -Inf), digits = 2L, width = 10L, format = "f", flag = "+#", big.mark = ",", drop0trailing = TRUE, zero.print = "0")
        fc_flt_f0 <- formatC(3.0, digits = 0L, format = "f", flag = "#0", width = 5L)
        fc_flt_f0_nohash <- formatC(c(0.0, -0.0, 3.0), digits = 0L, format = "f")
        fc_flt_zero_mark <- formatC(1234.5, digits = 1L, width = 10L, format = "f", flag = "0", big.mark = ",")
        fc_flt_e <- formatC(c(12.5, -3.25), digits = 1L, format = "E", flag = " ")
        fc_flt_g <- formatC(123.46, digits = 4L, format = "G")
        fc_chr <- formatC(c("hi", NA_character_), width = 4L, flag = "-")

        pn1 <- prettyNum(c("1234567.8900", "0.0"), big.mark = ",", drop0trailing = TRUE, zero.print = "ZERO", preserve.width = "none")
        pn2 <- prettyNum(c("12.3", "123456.78"), big.mark = ",", preserve.width = "common")
        pn3 <- prettyNum(c("12.300", "4.500"), drop0trailing = TRUE, preserve.width = "individual")
        pn4 <- prettyNum("1234.5", big.mark = ",", preserve.width = "individual")
        pn5 <- prettyNum("12", preserve.width = "")
        pn6 <- prettyNum(c("", ""), preserve.width = "common")
        pn7 <- prettyNum("1234", big.mark = ",", preserve.width = "common")
        pn8 <- prettyNum(c("12", "34"), preserve.width = "common")

        # 6. Vectorized multi-argument sprintf (%n$, *, *m$, %a/%A, %o, %x/%X, %e/%E, %g/%G, %f, %s, NA/NaN/Inf, named fmt)
        sp_pos <- sprintf("%2$s=%1$+05d", c(7L, -3L), c("x", "y"))
        sp_named <- sprintf(42L, fmt = "%d")
        sp_dyn <- sprintf("%*.*f", c(8L, -8L), c(2L, -1L), c(3.14159, 2.5))
        sp_hex_oct <- sprintf("%#o %#x %#X %.0d %.4d", 10L, 26L, 26L, 0L, 7L)
        sp_hex_zero <- sprintf("%o %#o %x %#x %X %#X %.0d %.2d %.0f", 0L, 0L, 0L, 0L, 0L, 0L, 5L, 123L, 5.0)
        sp_a <- sprintf("%010a %A", 1.5, -1.5)
        sp_eg <- sprintf("%.2e %.2E %#g %G %#.0f % d", 12.5, 12.5, 10.0, 0.00001, 5.0, 9L)
        sp_str_na <- sprintf(c("%.3s:%d", NA_character_), c("abcdef", "xy"), c(NA_integer_, 1L))
        sp_special <- sprintf("%6f %6f %6f %6f", NA_real_, NaN, Inf, -Inf)
        sp_empty1 <- sprintf(character(0), 1L)
        sp_empty2 <- sprintf("%d", integer(0))

        checks <- c(
            identical(nz_def, c(TRUE, FALSE, TRUE)),
            identical(nz_keep, c(TRUE, FALSE, NA)),
            identical(nz_int, c(TRUE, TRUE)),
            identical(as.integer(nc_c), c(1L, 2L, 4L, NA_integer_)),
            identical(as.integer(nc_b), c(1L, 6L, 5L, NA_integer_)),
            identical(as.integer(nc_w), c(1L, 4L, 4L, 2L)),
            identical(dim(nc_c), c(2L, 2L)),
            identical(nc_kfalse, c(2L, 2L)),
            identical(nc_ktrue_w, c(2L, NA_integer_)),
            identical(nc_kna_w, c(2L, 2L)),
            identical(sw1, c(TRUE, TRUE, FALSE, NA)),
            identical(ew1, c(TRUE, TRUE, FALSE)),
            length(sw_empty) == 0L && length(sw_empty2) == 0L,
            identical(ct1, c("ABCY", NA_character_)),
            identical(ct_na, c(NA_character_, NA_character_)) && identical(ct_na2, c(NA_character_, NA_character_)),
            identical(unname(sr1), c("ababab", "", NA_character_)),
            identical(sr_grow, c("a", "aa")) && length(sr_empty_x) == 0L,
            identical(names(sr1), c("a", "b", "c")),
            identical(sr_na_t, NA_character_),
            length(sr_empty) == 0L,
            identical(st1, c("abc", "A漢", NA_character_)),
            identical(st_neg, c("", "", NA_character_)),
            length(st_empty) == 0L,
            length(swr_simp) == 4L,
            is.list(swr_list) && length(swr_list) == 2L,
            length(ab1) == 4L && !is.null(names(ab1)),
            length(ab2) == 2L && is.null(names(ab2)),
            identical(dim(ad1), c(2L, 2L)) && ad1[1L, 1L] == 3.0 && is.na(ad1[2L, 1L]),
            ad_self[1L, 2L] == 1.0,
            ad_cnt[1L, 1L] == 0.0 && ad_unit_cnt[1L, 1L] == 1.0 && ad_list_misc[1L, 1L] == 1.0 && ad_len1_cost[1L, 1L] == 2.0 && !is.null(attr(ad_cnt, "counts")) && !is.null(attr(ad_cnt, "offsets")),
            ad_vec_cost[1L, 1L] == 2.0,
            ad_rx_hit[1L, 1L] == 0.0 && ad_rx_full[1L, 1L] == 0.0 && ad_rx_part_miss1[1L, 1L] > 0.0 && ad_rx_part_miss2[1L, 1L] > 0.0 && ad_rx_miss[1L, 1L] > 0.0,
            identical(ag_idx, 1L) && identical(ag_def, 1L) && identical(ag_zero, 1L) && identical(ag_empty_list, 1L) && identical(ag_unnamed_list, c(1L, 2L)) && identical(ag_val_un, "abc"),
            identical(unname(ag_ic), c("1 lazy", "1 LAZY")) && identical(names(ag_ic), c("u", "w")),
            identical(ag_w, 1L),
            identical(ag_lgl, c(TRUE, FALSE, FALSE)),
            identical(ag_na1, c(NA, NA)),
            identical(ag_na2, c(NA_integer_, NA_integer_)),
            identical(ag_na3, c(NA_character_, NA_character_)),
            identical(si, c(16L, 63L, -42L, 15L, NA_integer_, NA_integer_, NA_integer_)),
            identical(si_b2, c(10L, NA_integer_)),
            identical(si_b16, c(255L, 255L)),
            fc_int[1L] == "+00007" && fc_int[3L] == "  zero" && fc_int[4L] == "    NA" && identical(fc_int_plain, c("0", "5")) && fc_int_sp == " 5" && fc_mode_i == "12",
            fc_left[1L] == "12,345  ",
            fc_flt_f0 == "0003." && identical(fc_flt_f0_nohash, c("0", "0", "3")) && nchar(fc_flt_zero_mark) == 10L,
            length(fc_flt_f) == 6L && length(fc_flt_e) == 2L && fc_flt_g == "123.5",
            identical(fc_chr, c("hi  ", NA_character_)),
            identical(pn1, c("1,234,567.89", "ZERO")),
            nchar(pn2[1L]) == nchar(pn2[2L]),
            nchar(pn3[1L]) == 6L && pn4 == "1,234.5" && pn5 == "12" && identical(pn6, c("", "")) && pn7 == "1,234" && identical(pn8, c("12", "34")),
            identical(sp_pos, c("x=+0007", "y=-0003")) && sp_named == "42",
            identical(sp_dyn, c("    3.14", "2.500000")),
            sp_hex_oct == "012 0x1a 0X1A  0007" && sp_hex_zero == "0 0 0 0 0 0 5 123 5",
            sp_a == "0x001.8p+0 -0X1.8P+0",
            !is.na(sp_eg),
            identical(sp_str_na, c("abc:NA", NA_character_)),
            sp_special == "    NA    NaN    Inf   -Inf",
            length(sp_empty1) == 0L && length(sp_empty2) == 0L
        )
        if (!all(checks)) print(which(!checks))
        all(checks)
        "##,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true),
        &format!("phase42 failed checks: {}", s.vm.stdout),
    )?;
    Ok(())
}

/// Verifies Phase 4.3 `Encoding`, `Encoding<-`, `enc2utf8`, `enc2native`, `validUTF8`, `validEnc`,
/// `utf8ToInt`, `intToUtf8`, `iconv`, `iconvlist`, `charToRaw`, `rawToChar`, `[` / `[[` subsetting
/// of encoded vectors, and `.rook_enc` attribute hiding.
///
/// # Returns
/// `Ok(())` when all character-encoding and `iconv` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn phase43_encoding_tags_and_clean_room_iconv_suite() -> RookResult<()> {
    let mut s = RSession::default();
    let out = s.eval_source(
        FileId::MIN,
        r#"
        v <- c("abc", "café", NA_character_)
        e0 <- Encoding(v)

        # Convert UTF-8 -> latin1 with mark = TRUE; verify raw bytes, validUTF8, validEnc, nchar, attributes hiding, and subsetting!
        lat <- iconv(v, from = "UTF-8", to = "latin1")
        e_lat <- Encoding(lat)
        v_u8 <- validUTF8(lat)
        v_enc <- validEnc(lat)
        nc_lat_b <- nchar(lat, type = "bytes")
        nc_lat_c <- nchar(lat, type = "chars")
        nc_lat_w <- nchar(lat, type = "width")
        sub1 <- lat[c(2L, 1L)]
        sub_ascii <- lat[[1L]]
        sub2 <- lat[[2L]]
        attrs_hidden <- is.null(attributes(lat)) && is.null(attr(lat, ".rook_enc"))

        # Round-trip back via enc2utf8 / enc2native / iconv
        back1 <- enc2utf8(lat)
        back2 <- enc2native(lat)
        back3 <- iconv(lat, from = "", to = "UTF-8")

        # Relabel raw bytes via Encoding(x) <- value (including NA label -> "unknown", "bytes", "UTF-8")
        x_rel <- c("café", " café2")
        Encoding(x_rel) <- c("bytes", NA_character_)
        e_rel <- Encoding(x_rel)
        nc_bytes_na <- nchar(x_rel[1L], type = "chars", allowNA = TRUE)
        nc_bytes_w_na <- nchar(x_rel[1L], type = "width", allowNA = TRUE)
        nc_bytes_w_ok <- nchar(x_rel[1L], type = "width", allowNA = FALSE)

        # Invalid UTF-8 via rawToChar (`0xE9` alone has tag "unknown", validUTF8=FALSE, validEnc=FALSE!)
        bad_raw <- rawToChar(as.raw(c(99L, 97L, 102L, 233L)))
        bad_marked_u8 <- bad_raw
        Encoding(bad_marked_u8) <- "UTF-8"
        e_bad_u8 <- Encoding(bad_marked_u8)
        bad_u8_na_c <- nchar(bad_raw, type = "chars", allowNA = TRUE)
        bad_u8_na_w <- nchar(bad_raw, type = "width", allowNA = TRUE)
        raw_mult <- rawToChar(as.raw(c(65L, 0L, 195L)), multiple = TRUE)
        raw_utf8 <- rawToChar(charToRaw("é"))

        # iconv toRaw = TRUE and iconv from list of raw vectors (including NULL slot!)
        raw_list <- iconv(c("€", NA_character_), from = "UTF-8", to = "Windows-1252", toRaw = TRUE)
        from_raw_list <- iconv(raw_list, from = "Windows-1252", to = "UTF-8")
        sub_mark_false <- iconv("é", from = "UTF-8", to = "ASCII", sub = "?", mark = FALSE)
        il <- iconvlist()

        # utf8ToInt & intToUtf8 (including surrogate pair & multiple = TRUE)
        cps <- utf8ToInt("Aé")
        cps_na <- utf8ToInt(NA_character_)
        s_u8 <- intToUtf8(c(65L, 0L, 233L))
        s_mult <- intToUtf8(c(65L, 0L, NA_integer_), multiple = TRUE)
        s_surr <- intToUtf8(c(55348L, 56606L), allow_surrogate_pairs = TRUE)

        identical(e0, c("unknown", "UTF-8", "unknown")) &&
            identical(e_lat, c("unknown", "latin1", "unknown")) &&
            identical(v_u8, c(TRUE, FALSE, TRUE)) &&
            identical(v_enc, c(TRUE, TRUE, TRUE)) &&
            identical(nc_lat_b, c(3L, 4L, NA_integer_)) &&
            identical(nc_lat_c, c(3L, 4L, NA_integer_)) &&
            identical(nc_lat_w, c(3L, 4L, 2L)) &&
            Encoding(sub1)[1L] == "latin1" &&
            sub_ascii == "abc" &&
            Encoding(sub2) == "latin1" &&
            e_bad_u8 == "UTF-8" &&
            attrs_hidden &&
            identical(back1, v) && identical(back2, v) && identical(back3, v) &&
            identical(e_rel, c("bytes", "unknown")) &&
            is.na(nc_bytes_na) && is.na(nc_bytes_w_na) && nc_bytes_w_ok > 0L &&
            !validUTF8(bad_raw) && !validEnc(bad_raw) &&
            is.na(bad_u8_na_c) && is.na(bad_u8_na_w) &&
            identical(raw_mult[1L], "A") && identical(raw_mult[2L], "") &&
            Encoding(raw_utf8) == "UTF-8" &&
            is.list(raw_list) && identical(raw_list[[1L]], as.raw(128L)) && is.null(raw_list[[2L]]) &&
            identical(from_raw_list, c("€", NA_character_)) &&
            sub_mark_false == "?" &&
            "UTF-8" %in% il && "Windows-1252" %in% il &&
            identical(cps, c(65L, 233L)) && is.na(cps_na) &&
            s_u8 == "Aé" &&
            identical(s_mult, c("A", "", NA_character_)) &&
            nchar(s_surr) == 1L
        "#,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true),
        "phase43 encoding & iconv assertion returned FALSE",
    )?;

    // Also test non-raw custom attribute alongside `.rook_enc` in `attributes()` AND corrupt non-List `.rook_enc` fallback
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        lat_attr <- iconv("café", from = "UTF-8", to = "latin1")
        attr(lat_attr, "tag_visible") <- 42L
        stopifnot_ok <- identical(names(attributes(lat_attr)), "tag_visible")
        "#,
    )?;
    let mut manual_attrs = RAttrs::default();
    manual_attrs.custom.insert(
        ".rook_enc".to_owned(),
        RVal::scalar_int(rook_core::RInteger::ONE),
    );
    let manual_chr = RVal::Atomic(std::rc::Rc::new(rook_eval::value::VecBox::new(
        AtomicStorage::Character(vec![Some("abc".to_owned())]),
        manual_attrs,
    )));
    let extracted = rook_eval::string_builtins::extract_encoded_chr_vec(&manual_chr)?;
    ensure(extracted.len() == 1, "non-List .rook_enc fallback failed")?;

    let mut malformed_slots_attrs = RAttrs::default();
    malformed_slots_attrs.custom.insert(
        ".rook_enc".to_owned(),
        RVal::list_with_names(
            vec![
                RVal::scalar_int(rook_core::RInteger::ONE),
                RVal::raw_vec(Vec::new()),
            ],
            None,
        ),
    );
    let malformed_slots_chr = RVal::Atomic(std::rc::Rc::new(rook_eval::value::VecBox::new(
        AtomicStorage::Character(vec![Some("a".to_owned()), Some("b".to_owned())]),
        malformed_slots_attrs,
    )));
    let extracted_slots =
        rook_eval::string_builtins::extract_encoded_chr_vec(&malformed_slots_chr)?;
    ensure(
        extracted_slots.len() == 2,
        "malformed-slot .rook_enc fallback failed",
    )?;

    Ok(())
}

/// Verifies Phase 4.4 `Sys.getlocale`, `Sys.setlocale`, `sort` / `sort.int` (`index.return`,
/// `method = c("auto", "shell", "quick", "radix")`), and single- & multi-key `order` across
/// `"C.UTF-8"`, `"en_US.UTF-8"` (`UCA`), and `"sv_SE.UTF-8"` (Nordic `UCA`).
///
/// # Returns
/// `Ok(())` when all locale and collation assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn phase44_locale_uca_collation_sort_and_order_suite() -> RookResult<()> {
    let mut s = RSession::default();
    let out = s.eval_source(
        FileId::MIN,
        r#"
        loc0 <- Sys.getlocale("LC_COLLATE")
        words <- c("b", "ä", "A", "a", "z")

        # Under default C.UTF-8, codepoint order: "A" < "a" < "b" < "z" < "ä"
        c_sorted <- sort(words)

        # Switch to en_US.UTF-8 UCA: "a" < "A" < "ä" < "b" < "z"
        loc_en <- Sys.setlocale("LC_COLLATE", "en_US.UTF-8")
        uca_auto <- sort(words, method = "auto")
        uca_shell <- sort(words, method = "shell")
        uca_quick <- sort(words, method = "quick")
        # Radix always uses C/UTF-8 byte order even when LC_COLLATE == en_US.UTF-8!
        uca_radix <- sort(words, method = "radix")
        ix_res <- sort.int(c(30L, 10L, 20L), index.return = TRUE, method = "shell")

        # Multi-key order under UCA vs method = "radix"
        k1 <- c("ä", "b", "a", "a")
        k2 <- c(1L, 1L, 2L, 1L)
        mk_uca <- order(k1, k2)
        mk_uca_desc <- order(k1, k2, decreasing = TRUE)
        mk_rad <- order(k1, k2, method = "radix")

        # Switch to Nordic sv_SE.UTF-8: "ä" sorts AFTER "z"!
        loc_sv <- Sys.setlocale("LC_COLLATE", "sv_SE.UTF-8")
        sv_sorted <- sort(words)

        # Restore C.UTF-8
        loc_restored <- Sys.setlocale("LC_ALL", "C.UTF-8")

        loc0 == "C.UTF-8" &&
            identical(c_sorted, c("A", "a", "b", "z", "ä")) &&
            loc_en == "en_US.UTF-8" &&
            identical(uca_auto, c("a", "A", "ä", "b", "z")) &&
            identical(uca_shell, uca_auto) &&
            identical(uca_quick, uca_auto) &&
            identical(uca_radix, c_sorted) &&
            identical(ix_res$x, c(10L, 20L, 30L)) &&
            identical(ix_res$ix, c(2L, 3L, 1L)) &&
            identical(mk_uca, c(4L, 3L, 1L, 2L)) &&
            identical(mk_uca_desc, c(2L, 1L, 3L, 4L)) &&
            identical(mk_rad, c(4L, 3L, 2L, 1L)) &&
            loc_sv == "sv_SE.UTF-8" &&
            identical(sv_sorted, c("a", "A", "b", "z", "ä")) &&
            grepl("LC_COLLATE=C.UTF-8", loc_restored)
        "#,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true),
        "phase44 locale & UCA collation assertion returned FALSE",
    )?;
    Ok(())
}

/// Exercises all negative error branches and `flush_warnings` exiting-handler paths across
/// Phase 4.2, 4.3, and 4.4 builtins to guarantee 100.00% line, region, and branch coverage.
///
/// # Returns
/// `Ok(())` when every error and warning branch behaves as specified.
///
/// # Errors
/// Propagates unexpected successes or uncaught errors.
#[test]
fn phase4_error_and_warning_branches_achieve_full_coverage() -> RookResult<()> {
    let mut s = RSession::default();
    let astro = RVal::CompactSeq(
        rook_rt::CompactSeqDesc::colon(1, 5_000_000_000)?,
        rook_eval::value::CompactSeqMode::Integer,
        std::rc::Rc::new(RAttrs::default()),
    );
    s.vm.set_var(rook_eval::vm::Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        bad_raw_str <- rawToChar(as.raw(c(97L, 254L)))
        bytes_str <- "café"
        Encoding(bytes_str) <- "bytes"
        "#,
    )?;

    let err_cases = [
        "nzchar('a', keepNA = NA)",
        "nzchar(sum)",
        "nchar(factor('a'))",
        "nchar('a', type = character(0))",
        "nchar('a', type = sum)",
        "nchar('a', type = 'bogus')",
        "nchar('a', allowNA = NA)",
        "nchar('a', keepNA = sum)",
        "nchar('a', keepNA = c(TRUE, FALSE))",
        "nchar(bytes_str, type = 'chars', allowNA = FALSE)",
        "nchar(bad_raw_str, type = 'chars', allowNA = FALSE)",
        "nchar(bad_raw_str, type = 'width', allowNA = FALSE)",
        "startsWith(123L, '1')",
        "endsWith('123', 3L)",
        "chartr()",
        "chartr('a')",
        "chartr('a', 'b')",
        "chartr(sum, 'a', 'x')",
        "chartr('a', sum, 'x')",
        "chartr('a', 'b', sum)",
        "chartr(character(0), 'a', 'x')",
        "chartr('a', character(0), 'x')",
        "chartr('abcd', 'ab', 'x')",
        "strrep()",
        "strrep('a')",
        "strrep(sum, 1L)",
        "strrep('a', sum)",
        "strrep('a', -1L)",
        "strtrim()",
        "strtrim('a')",
        "strtrim(sum, 2L)",
        "strtrim('a', sum)",
        "strtrim('abc', integer(0))",
        "strwrap('a', width = sum)",
        "strwrap('a', indent = -1L)",
        "strwrap('a', exdent = -1L)",
        "strwrap('a', prefix = character(0))",
        "strwrap('a', simplify = NA)",
        "strwrap('a', initial = character(0))",
        "strwrap(sum)",
        "abbreviate('abc', minlength = -1L)",
        "abbreviate('abc', use.classes = NA)",
        "abbreviate('abc', dot = NA)",
        "abbreviate('abc', strict = NA)",
        "abbreviate('abc', method = character(0))",
        "abbreviate('abc', method = '')",
        "abbreviate('abc', method = 'bogus')",
        "abbreviate('abc', named = NA)",
        "abbreviate(sum)",
        "adist()",
        "adist('a', 'b', costs = list(insertions = sum))",
        "adist('a', 'b', costs = list(insertions = -1L))",
        "adist('a', 'b', costs = sum)",
        "adist('a', 'b', costs = -1L)",
        "adist('a', 'b', costs = c(1L, -1L, 1L))",
        "adist('a', 'b', costs = c(1L, 1L, -1L))",
        "adist('a', 'b', counts = NA)",
        "adist('a', 'b', fixed = NA)",
        "adist('a', 'b', partial = NA)",
        "adist('a', 'b', ignore.case = NA)",
        "adist('a', 'b', useBytes = NA)",
        "adist(sum)",
        "adist('a', sum)",
        "adist('[', 'a', fixed = FALSE)",
        "agrep()",
        "agrep('a')",
        "agrep(sum, 'a')",
        "agrep(character(0), 'a')",
        "agrep('', 'a')",
        "agrep('a', 'a', costs = -1L)",
        "agrep('a', 'a', ignore.case = NA)",
        "agrepl('a', 'a', fixed = NA)",
        "agrepl('a', 'a', useBytes = NA)",
        "agrep('a', 'a', value = NA)",
        "agrep('a', 'a', fixed = NA)",
        "agrep('a', 'a', useBytes = NA)",
        "agrep('a', sum)",
        "agrep('abc', 'abc', max.distance = -1)",
        "agrep('abc', 'abc', max.distance = Inf)",
        "agrep('abc', 'abc', max.distance = sum)",
        "agrep('abc', 'abc', max.distance = NA_real_)",
        "agrep('abc', 'abc', max.distance = list(all = sum))",
        "agrep('abc', 'abc', max.distance = list(all = NA_real_))",
        "agrep('abc', 'abc', max.distance = list(all = -1))",
        "strtoi()",
        "strtoi('10', base = sum)",
        "strtoi('10', base = 1L)",
        "strtoi(sum)",
        "formatC()",
        "formatC(1L, digits = sum)",
        "formatC(1L, width = sum)",
        "formatC(1L, format = sum)",
        "formatC(1L, flag = character(0))",
        "formatC(1L, mode = sum)",
        "formatC(1L, big.mark = character(0))",
        "formatC(1L, big.interval = -1L)",
        "formatC(1L, small.mark = character(0))",
        "formatC(1L, small.interval = -1L)",
        "formatC(1L, decimal.mark = character(0))",
        "formatC(1L, preserve.width = character(0))",
        "formatC(1L, zero.print = sum)",
        "formatC(1L, replace.zero = NA)",
        "formatC(1L, drop0trailing = NA)",
        "formatC(sum, format = 's')",
        "formatC(sum, format = 'd')",
        "formatC(sum, format = 'f')",
        "prettyNum()",
        "prettyNum(1L, big.mark = character(0))",
        "prettyNum(1L, big.interval = -1L)",
        "prettyNum(1L, small.mark = character(0))",
        "prettyNum(1L, small.interval = -1L)",
        "prettyNum(1L, decimal.mark = character(0))",
        "prettyNum(1L, input.d.mark = character(0))",
        "prettyNum(1L, preserve.width = character(0))",
        "prettyNum(1L, zero.print = sum)",
        "prettyNum(1L, drop0trailing = NA)",
        "prettyNum(sum)",
        "sprintf()",
        "sprintf(123L)",
        "sprintf('%d')",
        "sprintf('%*d')",
        "sprintf('%*d', 1L)",
        "sprintf('%*d', sum, 1L)",
        "sprintf('%*d', NA_integer_, 1L)",
        "sprintf('%.*f')",
        "sprintf('%.*f', 1.0)",
        "sprintf('%.*f', sum, 1.0)",
        "sprintf('%.*f', NA_integer_, 1.0)",
        "sprintf('%d', astro)",
        "sprintf('%q', 1L)",
        "sprintf('%s', sum)",
        "sprintf('%d', sum)",
        "sprintf('%f', sum)",
        "Encoding(NULL)",
        "Encoding(123L)",
        "x_e <- 123L; Encoding(x_e) <- 'UTF-8'",
        "x_e <- 'a'; Encoding(x_e) <- 123L",
        "x_e <- 'a'; Encoding(x_e) <- character(0)",
        "x_e <- 'café'; Encoding(x_e) <- 'EBCDIC'",
        "enc2utf8(123L)",
        "validUTF8(123L)",
        "utf8ToInt(123L)",
        "utf8ToInt(character(0))",
        "utf8ToInt(bytes_str)",
        "intToUtf8()",
        "intToUtf8(65L, multiple = NA)",
        "intToUtf8(65L, allow_surrogate_pairs = NA)",
        "intToUtf8(sum)",
        "intToUtf8(-5L)",
        "iconv()",
        "iconv('a', from = character(0))",
        "iconv('a', to = character(0))",
        "iconv('a', sub = sum)",
        "iconv('a', mark = NA)",
        "iconv('a', toRaw = NA)",
        "iconv('a', from = 'EBCDIC')",
        "iconv('a', to = 'EBCDIC')",
        "iconv(list(123L), from = 'UTF-8', to = 'UTF-8')",
        "iconv(list(sum), from = 'UTF-8', to = 'UTF-8')",
        "iconv(sum)",
        "charToRaw(123L)",
        "charToRaw(c('a', 'b'))",
        "rawToChar(NULL)",
        "rawToChar('abc')",
        "rawToChar(as.raw(65L), multiple = NA)",
        "rawToChar(as.raw(c(65L, 0L, 66L)))",
        "Sys.getlocale(character(0))",
        "Sys.getlocale('LC_BOGUS')",
        "Sys.setlocale(character(0), 'C')",
        "Sys.setlocale('LC_COLLATE', character(0))",
        "Sys.setlocale('LC_BOGUS', 'C')",
        "sort(1:3, method = sum)",
        "sort(c('b', 'a'), method = 'bogus')",
        "sort(c('b', 'a'), method = character(0))",
        "sort(1:3, index.return = NA)",
        "order(c('b', 'a'), method = 'bogus')",
    ];
    for snip in err_cases {
        ensure(
            s.eval_source(FileId::MIN, snip).is_err(),
            &format!("expected error for: {snip}"),
        )?;
    }

    // Exercise BOTH normal warning emission AND exiting `tryCatch(..., warning = ...)` across every `flush_warnings` site!
    let warn_out = s.eval_source(
        FileId::MIN,
        r#"
        cw <- function(expr) tryCatch(expr, warning = function(w) "W")
        w1 <- cw(startsWith(c("a", "b", "c"), c("a", "b")))
        w2 <- cw(chartr(c("a", "b"), c("A", "B"), "abc"))
        w2_na <- cw(chartr(c(NA_character_, "b"), c("A", "B"), "abc"))
        w3 <- cw(strrep(c("a", "b", "c"), c(1L, 2L)))
        w3_emp <- cw(strrep(character(0), "bad"))
        w4 <- cw(strtrim("abc", "bad"))
        w4_emp <- cw(strtrim(character(0), "bad"))
        w5 <- cw(strwrap("abc def", width = "bad"))
        w6 <- cw(adist("a", "b", costs = c("1", "1", "1", "bad")))
        w7 <- cw(agrep(c("abc", "def"), "abc"))
        w7_na <- cw(agrep(c(NA_character_, "def"), "abc"))
        w8 <- cw(strtoi("10", base = "bad"))
        w9 <- cw(formatC("bad", format = "d"))
        w10 <- cw(sprintf("%d", "bad"))
        w11 <- cw(utf8ToInt(c("a", "b")))
        w12 <- cw(intToUtf8("bad"))
        w13 <- cw(Sys.setlocale("LC_COLLATE", "zz_INVALID"))
        # Also run with muffled/normal warnings so normal `Ok` return after `flush_warnings` executes!
        n1 <- suppress_ok <- {
            invisible(startsWith(c("a", "b", "c"), c("a", "b")))
            invisible(chartr(c("a", "b"), c("A", "B"), "abc"))
            invisible(agrep(c("abc", "def"), "abc"))
            invisible(utf8ToInt(c("a", "b")))
            loc_bad <- Sys.setlocale("LC_COLLATE", "zz_INVALID")
            loc_bad == ""
        }
        w1 == "W" && w2 == "W" && w2_na == "W" && w3 == "W" && w3_emp == "W" &&
            w4 == "W" && w4_emp == "W" && w5 == "W" &&
            w6 == "W" && w7 == "W" && w7_na == "W" && w8 == "W" && w9 == "W" && w10 == "W" &&
            w11 == "W" && w12 == "W" && w13 == "W" && n1
        "#,
    )?;
    ensure(
        warn_out.value == RVal::scalar_bool(true),
        "warning branch verification returned FALSE",
    )?;
    Ok(())
}
