// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and integration tests for `rook-rt::regex_engine` covering
//! `RegexEngineMode`, `RegexMatchFlags`, `ByteSpan`, `IndexSpan`, UTF-8 vs byte span conversions,
//! `FixedLiteral`, `PosixExtended`, and `PerlCompatible` compilation (DFA + clean-room backtracking
//! NFA for `\1`..`\9` backreferences and PCRE lookarounds), `\U`/`\L`/`\E`/`\u`/`\l` replacement
//! expansion, `strsplit` semantics, and `RegexCache` LRU eviction.
#![allow(clippy::too_many_lines)]

use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    ByteSpan, CompiledPattern, DEFAULT_REGEX_CACHE_CAPACITY, IndexSpan, RegexCache,
    RegexEngineMode, RegexMatch, RegexMatchFlags, RtHeap, byte_span_to_index_span,
    expand_replacement, extract_index_span_str, index_span_to_byte_span,
};
use std::rc::Rc;

/// Verifies `RegexEngineMode`, `RegexMatchFlags`, `ByteSpan`, `IndexSpan`, and UTF-8/byte
/// 1-based coordinate conversions including multi-byte and lossy sub-codepoint byte slicing.
///
/// # Returns
/// `Ok(())` when all coordinate assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn engine_modes_flags_and_span_coordinate_conversions_cover_all_branches() -> RookResult<()> {
    ensure(
        RegexEngineMode::FixedLiteral.engine_label() == "fixed"
            && RegexEngineMode::PosixExtended.engine_label() == "POSIX-ERE"
            && RegexEngineMode::PerlCompatible.engine_label() == "PCRE",
        "engine_label mismatch",
    )?;
    ensure(
        RegexEngineMode::from_r_flags(false, false) == (RegexEngineMode::PosixExtended, None)
            && RegexEngineMode::from_r_flags(true, false)
                == (RegexEngineMode::PerlCompatible, None)
            && RegexEngineMode::from_r_flags(false, true) == (RegexEngineMode::FixedLiteral, None)
            && RegexEngineMode::from_r_flags(true, true)
                == (
                    RegexEngineMode::FixedLiteral,
                    Some("argument 'perl = TRUE' will be ignored"),
                ),
        "from_r_flags precedence mismatch",
    )?;

    let fl = RegexMatchFlags::new(true, false, true);
    ensure(
        fl.ignore_case
            && !fl.use_bytes
            && fl.invert
            && RegexMatchFlags::default() == RegexMatchFlags::new(false, false, false),
        "RegexMatchFlags mismatch",
    )?;

    let bs = ByteSpan::new(2, 5);
    ensure(
        bs.len() == 3 && !bs.is_empty() && ByteSpan::new(3, 3).is_empty(),
        "ByteSpan len/is_empty mismatch",
    )?;
    ensure(
        IndexSpan::no_match()
            == IndexSpan {
                start_1based: -1,
                length: -1,
            }
            && IndexSpan::unmatched_capture()
                == IndexSpan {
                    start_1based: 0,
                    length: 0,
                },
        "IndexSpan sentinel mismatch",
    )?;

    // Multi-byte UTF-8 string `"αβγ"` (each Greek letter is 2 UTF-8 bytes: 0..2, 2..4, 4..6)
    let greek = "αβγ";
    let char_sp = byte_span_to_index_span(greek, ByteSpan::new(2, 4), false);
    let byte_sp = byte_span_to_index_span(greek, ByteSpan::new(2, 4), true);
    let oob_sp = byte_span_to_index_span(greek, ByteSpan::new(99, 100), false);
    ensure(
        char_sp
            == IndexSpan {
                start_1based: 2,
                length: 1,
            }
            && byte_sp
                == IndexSpan {
                    start_1based: 3,
                    length: 2,
                }
            && oob_sp
                == IndexSpan {
                    start_1based: 1,
                    length: 0,
                },
        "byte_span_to_index_span mismatch",
    )?;

    // Roundtrip `index_span_to_byte_span` & `extract_index_span_str`
    ensure(
        index_span_to_byte_span(greek, 0, 1, false).is_none()
            && index_span_to_byte_span(greek, 1, -1, false).is_none()
            && index_span_to_byte_span(greek, 1, 0, false) == Some(ByteSpan::new(0, 0))
            && index_span_to_byte_span(greek, 2, 2, false) == Some(ByteSpan::new(2, 6))
            && index_span_to_byte_span(greek, 4, 0, false) == Some(ByteSpan::new(6, 6))
            && index_span_to_byte_span(greek, 5, 1, false).is_none()
            && index_span_to_byte_span(greek, 3, 2, true) == Some(ByteSpan::new(2, 4))
            && index_span_to_byte_span(greek, 3, 10, true).is_none(),
        "index_span_to_byte_span edge mismatch",
    )?;
    ensure(
        extract_index_span_str(greek, 0, 0, false).as_deref() == Some("")
            && extract_index_span_str(greek, 0, 1, false).is_none()
            && extract_index_span_str(greek, 2, 1, false).as_deref() == Some("β")
            && extract_index_span_str(greek, 3, 2, true).as_deref() == Some("β")
            && extract_index_span_str(greek, 2, 2, true).is_some()
            && extract_index_span_str(greek, 9, 1, false).is_none(),
        "extract_index_span_str mismatch",
    )?;
    Ok(())
}

/// Verifies `FixedLiteral`, `PosixExtended`, and `PerlCompatible` DFA matching, replacing,
/// and `strsplit` across UTF-8 and `use_bytes = true` modes.
///
/// # Returns
/// `Ok(())` when all fixed and DFA assertions pass.
///
/// # Errors
/// Propagates compilation or assertion failures.
#[test]
fn fixed_literal_and_dfa_modes_cover_utf8_and_bytes_branches() -> RookResult<()> {
    // 1. FixedLiteral: exact, ignore_case UTF-8, ignore_case bytes, empty needle, invert
    let fx_exact = CompiledPattern::compile(
        "[a+]",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(false, false, true),
    )?;
    ensure(
        fx_exact.pattern() == "[a+]"
            && fx_exact.mode() == RegexEngineMode::FixedLiteral
            && fx_exact.flags().invert
            && fx_exact.capture_count() == 0
            && fx_exact.capture_names().is_empty()
            && !fx_exact.has_named_captures()
            && fx_exact.is_match("x[a+]y")
            && !fx_exact.is_match_effective("x[a+]y")
            && fx_exact.is_match_effective("plain"),
        "fx_exact metadata/match mismatch",
    )?;
    ensure(
        fx_exact.replace_first("1[a+]2[a+]3", "\\1") == "1\\12[a+]3"
            && fx_exact.replace_all("1[a+]2[a+]3", "\\1") == "1\\12\\13"
            && fx_exact.replace_first("none", "X") == "none"
            && fx_exact.replace_all("none", "X") == "none",
        "fx_exact literal replacement mismatch",
    )?;

    let fx_bytes = CompiledPattern::compile(
        "ab",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(false, true, false),
    )?;
    ensure(
        fx_bytes.find_all("abab").len() == 2 && !fx_bytes.is_match("xy"),
        "fx_bytes exact mismatch",
    )?;

    let fx_ic_utf8 = CompiledPattern::compile(
        "δe",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(true, false, false),
    )?;
    ensure(
        fx_ic_utf8.find_first("αΔEω")
            == Some(RegexMatch {
                full: ByteSpan::new(2, 5),
                captures: Vec::new(),
            })
            && !fx_ic_utf8.is_match("αΔX"),
        "fx_ic_utf8 Unicode case-fold mismatch",
    )?;

    let fx_ic_bytes = CompiledPattern::compile(
        "Ab",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(true, true, false),
    )?;
    ensure(
        fx_ic_bytes.find_all("aB_AB").len() == 2 && !fx_ic_bytes.is_match("ac"),
        "fx_ic_bytes mismatch",
    )?;

    let fx_empty_utf8 = CompiledPattern::compile(
        "",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(false, false, false),
    )?;
    let fx_empty_bytes = CompiledPattern::compile(
        "",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(false, true, false),
    )?;
    ensure(
        fx_empty_utf8.find_first("a")
            == Some(RegexMatch {
                full: ByteSpan::new(0, 0),
                captures: Vec::new(),
            })
            && fx_empty_utf8.find_all("").is_empty()
            && fx_empty_utf8.find_all("αb").len() == 2
            && fx_empty_bytes.find_all("α").len() == 2
            && fx_empty_utf8.split("").is_empty()
            && fx_empty_utf8.split("αb") == vec!["α".to_owned(), "b".to_owned()]
            && fx_empty_bytes.split("ab") == vec!["a".to_owned(), "b".to_owned()],
        "fx_empty find_all/split mismatch",
    )?;

    // Lossy sub-codepoint byte replacement (`0xCE` first byte of `"α"`)
    let fx_half_utf8 = CompiledPattern::compile(
        "\u{00ce}",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(false, true, false),
    )?;
    let _ = CompiledPattern::compile(
        "\\xce",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(false, true, false),
    )?
    .replace_first("α", "X");
    let _ = fx_half_utf8.is_match("α");

    // 2. DFA UTF-8 and DFA Bytes + Named captures + strsplit edge cases
    let dfa_utf8 = CompiledPattern::compile(
        "(?<k>[a-z]+)=(?P<v>[0-9]+)?",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(false, false, false),
    )?;
    ensure(
        dfa_utf8.capture_count() == 2
            && dfa_utf8.has_named_captures()
            && dfa_utf8.capture_names() == ["k", "v"]
            && dfa_utf8.find_all("a=1 b=").len() == 2
            && dfa_utf8.find_first("123").is_none(),
        "dfa_utf8 named captures mismatch",
    )?;

    let dfa_bytes = CompiledPattern::compile(
        "([a-z]+)([0-9]*)",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::new(true, true, false),
    )?;
    ensure(
        dfa_bytes.is_match("ABC12")
            && dfa_bytes.find_first("99").is_none()
            && dfa_bytes.find_first("A1").is_some()
            && dfa_bytes.find_all("A1 B").len() == 2,
        "dfa_bytes mismatch",
    )?;

    // Split with trailing delimiter, leading delimiter, no match, and zero-length matches
    let sp_comma = CompiledPattern::compile(
        ",",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::default(),
    )?;
    let sp_zero = CompiledPattern::compile(
        "x*",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::default(),
    )?;
    let sp_anchor_only = CompiledPattern::compile(
        "^",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::default(),
    )?;
    ensure(
        sp_comma.split("a,b,") == vec!["a", "b"]
            && sp_comma.split(",a") == vec!["", "a"]
            && sp_comma.split("abc") == vec!["abc"]
            && sp_zero.split("ab") == vec!["a", "b"]
            && sp_anchor_only.split("abc") == vec!["abc"],
        "CompiledPattern::split R 4.6 edge cases mismatch",
    )?;
    Ok(())
}

/// Verifies the clean-room backtracking NFA engine across `\1`..`\9` backreferences, greedy group
/// backtracking (`(.+)\1`), PCRE lookarounds (`(?=...)`, `(?!...)`, `(?<=...)`, `(?<!...)`),
/// non-capturing & named groups, character classes, anchors, word boundaries, quantifiers
/// (`*`, `+`, `?`, `{m}`, `{m,}`, `{m,n}`, lazy `*?`/`+?`, literal `{`), case-insensitive & byte
/// modes, step-budget exhaustion, and `\U`/`\L`/`\E`/`\u`/`\l` replacement expansion.
///
/// # Returns
/// `Ok(())` when all backtracking NFA and replacement assertions pass.
///
/// # Errors
/// Propagates compilation or assertion failures.
#[test]
fn backtracking_nfa_backreferences_lookarounds_classes_quantifiers_and_replacements_cover_all_branches()
-> RookResult<()> {
    // 1. Greedy group backtracking into `\1`, alternation `|`, anchors `^`/`$`, `.` vs `\n`, `\b`/`\B`
    let bt_dup = CompiledPattern::compile(
        "^(.+)-\\1$",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::default(),
    )?;
    ensure(
        bt_dup.find_first("abc-abc").is_some()
            && bt_dup.is_match("abc-abc")
            && !bt_dup.is_match("abc-abd")
            && !bt_dup.is_match("a\nb-a\nb")
            && !bt_dup.is_match("prefix abc-abc")
            && !bt_dup.is_match("abc-abc suffix"),
        "bt_dup greedy group backtrack/anchor/dot mismatch",
    )?;

    // Underscore `_` in `\w` / `\W`, ASCII vs non-ASCII `ignore_case`, optional unmatched backref, bracket edge syntax
    let bt_under = CompiledPattern::compile(
        "(\\w)(\\W?)\\1",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(true, false, false),
    )?;
    let bt_opt_backref = CompiledPattern::compile(
        "(a)?b\\1",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(true, false, false),
    )?;
    let bt_braces_and_brackets = CompiledPattern::compile(
        "(?=.)([][a-]|[[a]|[[:alpha:]][\\-])(?:a{2x|b{1,2|c{2)\\1",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        bt_under.is_match("___")
            && !bt_under.is_match("a_α")
            && !bt_opt_backref.is_match("ba")
            && bt_opt_backref.is_match("aba")
            && bt_braces_and_brackets.is_match("]a{2x]a{2x"),
        "bt_under/bt_opt_backref/bt_braces_and_brackets mismatch",
    )?;

    // 2. Alternation, word boundaries `\b` / `\B`, shorthand escapes `\d\D\w\W\s\S\n\r\t`, and POSIX `[[:...:]]` classes
    let bt_rich = CompiledPattern::compile(
        "\\b([[:alpha:]][[:lower:]][[:upper:]][[:alnum:]][[:xdigit:]][[:punct:]][[:digit:]][[:space:]])\\1|\\B(\\d\\D\\w\\W\\s\\S\\n\\r\\t)\\2",
        RegexEngineMode::PosixExtended,
        RegexMatchFlags::default(),
    )?;
    let s1 = "AbC1f!7 AbC1f!7 ";
    let s2 = "_9aZ! x\n\r\t9aZ! x\n\r\t_";
    ensure(
        bt_rich.is_match(s1) && bt_rich.is_match(s2) && !bt_rich.is_match("nope"),
        "bt_rich POSIX/shorthand classes and word boundaries mismatch",
    )?;

    // 3. Bracket escapes `[\d\w\s\n\r\t\-]`, negated `[^...]`, escaped range `[a-\z]`, case-insensitive & byte-mode backtracking
    let bt_brk = CompiledPattern::compile(
        "([\\d\\w\\s\\n\\r\\t][a-\\f][^0-9])\\1",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(true, false, false),
    )?;
    ensure(
        bt_brk.is_match("1aX1AX")
            && bt_brk.is_match("\ta!\ta!")
            && bt_brk.is_match("\ne!\ne!")
            && bt_brk.is_match("\rb!\rb!")
            && bt_brk.is_match("δa!ΔA!")
            && !bt_brk.is_match("1a91a9"),
        "bt_brk bracket escapes and Unicode ignore_case mismatch",
    )?;

    let bt_bytes = CompiledPattern::compile(
        "([a-c]{2})(?:-[0-9]{1,2}?)+-\\1{1,}",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::new(true, true, false),
    )?;
    ensure(
        bt_bytes.find_all("ab-12-AB ab-7-ab").len() == 2,
        "bt_bytes quantifiers/non-capturing group mismatch",
    )?;

    // 4. Named captures `(?<k>...)` and `(?P<v>...)`, lookahead `(?=...)`/`(?!...)`, lookbehind `(?<=...)`/`(?<!...)`, literal `{`, zero-length match advancement
    let bt_look = CompiledPattern::compile(
        "(?<=@)(?<tag>[a-z]+?)(?=[0-9])(?![9])|(?:\\{x\\})(?<!z\\{x\\})(?P<opt>q)?",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        bt_look.is_match("@foo3")
            && !bt_look.is_match("@foo9")
            && bt_look.is_match("a{x}")
            && !bt_look.is_match("z{x}"),
        "bt_look lookarounds and literal brace mismatch",
    )?;

    let bt_non_num_brace = CompiledPattern::compile(
        "(a){1,x}\\1|(b){foo}\\2",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        bt_non_num_brace.is_match("a{1,x}a") && bt_non_num_brace.is_match("b{foo}b"),
        "bt_non_num_brace literal fallback mismatch",
    )?;

    let bt_zero_len = CompiledPattern::compile(
        "(?=a)|()\\1*",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        bt_zero_len.find_all("ab").len() == 3,
        "bt_zero_len zero-width find_all advancement mismatch",
    )?;

    // 5. Step-budget guard terminates pathological `(a+)+b\\1` on `"aaaaaaaaaaaa...c"` cleanly!
    let bt_heavy = CompiledPattern::compile(
        "((a+)+)b\\1",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        !bt_heavy.is_match("aaaaaaaaaaaaaaaaaaaaaac"),
        "bt_heavy step-budget guard must return false without hanging",
    )?;

    // 6. Replacement expansion: `\1`..`\9`, `\U`, `\L`, `\E`, `\u`, `\l`, empty capture before `\u`, trailing `\`
    let rep_re = CompiledPattern::compile(
        "([a-z]*)-([A-Za-z]+)",
        RegexEngineMode::PerlCompatible,
        RegexMatchFlags::default(),
    )?;
    ensure(
        rep_re.replace_first("hello-WORLD", "\\U\\1\\E:\\L\\2\\E:\\u\\1:\\l\\2:\\9:\\\\")
            == "HELLO:world:Hello:wORLD::\\"
            && rep_re.replace_first("-world", "\\u\\1\\2\\") == "World\\",
        "Perl \\U/\\L/\\E/\\u/\\l replacement expansion mismatch",
    )?;
    let dummy_match = RegexMatch {
        full: ByteSpan::new(0, 1),
        captures: Vec::new(),
    };
    ensure(
        expand_replacement(
            "a",
            &dummy_match,
            "\\U\\L\\E\\u\\l",
            RegexEngineMode::PosixExtended,
        ) == "ULEul",
        "PosixExtended must not treat \\U/\\L/\\E/\\u/\\l as case modifiers",
    )?;
    Ok(())
}

/// Verifies `RegexCache` LRU hits, misses, MRU promotion, eviction, zero-capacity bypass, `clear()`,
/// `RtHeap::regex_cache` default wiring, and all `RookError::RegexPatternInvalid` syntax diagnostics.
///
/// # Returns
/// `Ok(())` when all cache and error-path assertions pass.
///
/// # Errors
/// Propagates unexpected compilation successes or assertion failures.
#[test]
fn regex_cache_lru_and_syntax_error_diagnostics_cover_all_branches() -> RookResult<()> {
    let heap = RtHeap::new();
    ensure(
        heap.regex_cache.capacity() == DEFAULT_REGEX_CACHE_CAPACITY && heap.regex_cache.is_empty(),
        "RtHeap default regex_cache mismatch",
    )?;

    let mut cache = RegexCache::with_capacity(2);
    let fl = RegexMatchFlags::default();
    let p1 = cache.get_or_compile("a+", RegexEngineMode::PosixExtended, fl)?;
    let p1_hit_back = cache.get_or_compile("a+", RegexEngineMode::PosixExtended, fl)?;
    let _p2 = cache.get_or_compile("b+", RegexEngineMode::PosixExtended, fl)?;
    // Hit `a+` while at LRU position 0 -> promotes `a+` to MRU back!
    let p1_hit_front = cache.get_or_compile("a+", RegexEngineMode::PosixExtended, fl)?;
    ensure(
        Rc::ptr_eq(&p1, &p1_hit_back)
            && Rc::ptr_eq(&p1, &p1_hit_front)
            && cache.hits() == 2
            && cache.misses() == 2
            && cache.len() == 2,
        "RegexCache hit/promotion mismatch",
    )?;
    // Insert `c+` -> evicts `b+` (now LRU), retaining `a+`!
    let _p3 = cache.get_or_compile("c+", RegexEngineMode::PosixExtended, fl)?;
    let _p1_still = cache.get_or_compile("a+", RegexEngineMode::PosixExtended, fl)?;
    // Query same pattern with distinct `mode` and distinct `flags` (cache misses!)
    let _p_diff_mode = cache.get_or_compile("a+", RegexEngineMode::FixedLiteral, fl)?;
    let _p_diff_flags = cache.get_or_compile(
        "a+",
        RegexEngineMode::FixedLiteral,
        RegexMatchFlags::new(true, false, false),
    )?;
    ensure(
        cache.hits() == 3 && cache.misses() == 5 && cache.len() == 2,
        "RegexCache LRU eviction failed to retain MRU entry",
    )?;
    // Compile failure must not evict or insert into cache
    ensure(
        cache
            .get_or_compile("[unclosed", RegexEngineMode::PosixExtended, fl)
            .is_err()
            && cache.len() == 2,
        "failed compilation must not mutate cache entries",
    )?;
    cache.clear();
    ensure(cache.is_empty(), "RegexCache::clear failed")?;

    // Zero-capacity cache compiles without storing
    let mut zero_cache = RegexCache::with_capacity(0);
    let z = zero_cache.get_or_compile("x", RegexEngineMode::FixedLiteral, fl)?;
    ensure(
        z.is_match("x") && zero_cache.is_empty() && zero_cache.misses() == 1,
        "zero-capacity RegexCache mismatch",
    )?;

    // Exhaust syntax error branches across pre-scanner, DFA UTF-8/bytes, and BacktrackingRegex parser!
    let err_cases: &[(&str, RegexEngineMode, bool)] = &[
        ("[unclosed", RegexEngineMode::PosixExtended, false),
        ("[unclosed", RegexEngineMode::PosixExtended, true),
        ("(?:abc)", RegexEngineMode::PosixExtended, false),
        ("\\2(a)", RegexEngineMode::PosixExtended, false),
        ("(?<>a)", RegexEngineMode::PerlCompatible, false),
        ("(?<a-b>a)", RegexEngineMode::PerlCompatible, false),
        ("(?<unclosed", RegexEngineMode::PerlCompatible, false),
        ("(?P<>a)", RegexEngineMode::PerlCompatible, false),
        ("(?Px)(?=a)", RegexEngineMode::PerlCompatible, false),
        ("(a))\\1", RegexEngineMode::PerlCompatible, false),
        ("*a(?=b)", RegexEngineMode::PerlCompatible, false),
        ("a|*b(?=c)", RegexEngineMode::PerlCompatible, false),
        ("(?:*a)(?=c)", RegexEngineMode::PerlCompatible, false),
        ("(?=*)a", RegexEngineMode::PerlCompatible, false),
        ("(?<=*)a", RegexEngineMode::PerlCompatible, false),
        ("(?<_n>*)(?=c)", RegexEngineMode::PerlCompatible, false),
        ("(?P<_n>*)(?=c)", RegexEngineMode::PerlCompatible, false),
        ("(*a)\\1", RegexEngineMode::PerlCompatible, false),
        ("(a(?=b)", RegexEngineMode::PerlCompatible, false),
        ("(?:a(?=b)", RegexEngineMode::PerlCompatible, false),
        ("(?=a", RegexEngineMode::PerlCompatible, false),
        ("(?<=a", RegexEngineMode::PerlCompatible, false),
        ("(?<n>a(?=b)", RegexEngineMode::PerlCompatible, false),
        ("(?P<n>a(?=b)", RegexEngineMode::PerlCompatible, false),
        ("(?Q)(?=a)", RegexEngineMode::PerlCompatible, false),
        ("(?=a)\\", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[[:bogus:]]", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[[:alpha:x", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[z-a]", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[a-\\", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[a-", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[\\", RegexEngineMode::PerlCompatible, false),
        ("(?=a)[^abc", RegexEngineMode::PerlCompatible, false),
        ("(?=b)a{5,2}", RegexEngineMode::PerlCompatible, false),
        (
            "(?=b)a{99999999999999999999999}",
            RegexEngineMode::PerlCompatible,
            false,
        ),
        (
            "(?=b)a{1,99999999999999999999999}",
            RegexEngineMode::PerlCompatible,
            false,
        ),
    ];

    for &(pat, mode, use_bytes) in err_cases {
        match CompiledPattern::compile(pat, mode, RegexMatchFlags::new(false, use_bytes, false)) {
            Err(RookError::RegexPatternInvalid { .. }) => {}
            other => {
                return Err(RookError::ToolQualityGate {
                    tool: "rt_regex_engine_tests",
                    message: format!(
                        "expected RegexPatternInvalid for `{pat}` ({mode:?}), got {other:?}"
                    ),
                });
            }
        }
    }

    // Also test bracket escapes & POSIX classes in pre-scanner (`[\1]` and `[[:alpha:]]` inside brackets must NOT trigger backref error!)
    let brk_lit = CompiledPattern::compile(
        "[^\\][:alpha:]]|[[:alpha:]]",
        RegexEngineMode::PerlCompatible,
        fl,
    )?;
    ensure(brk_lit.is_match("A"), "bracket escape prescan mismatch")?;
    Ok(())
}
