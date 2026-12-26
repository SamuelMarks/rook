// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 text, collation, radix/hash indexing, regular-expression, and base primitive kernels.
//!
//! Provides:
//! - [`encoding`]: Character encoding tags, `utf8ToInt`/`intToUtf8`, and cross-platform `iconv`.
//! - [`collation`]: Session locale state, `UCA` collation keys, and multi-method string ordering.
//! - [`string_ops`]: Display-width, Myers edit-distance, and number/printf formatting kernels.
//! - [`radix`]: `NA`/`NaN`-partitioned IEEE-754 LSD radix `sort` and `order` kernels.
//! - [`hash_index`]: Dense integer LUTs and open-addressed primitive hash tables.
//! - [`regex_engine`]: Multi-engine (`fixed`, `POSIX-ERE`, `PCRE`) regex engine and LRU pattern cache.
//! - [`primitives`]: Clean-room base R primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `dput`).

/// Session locale state, `UCA` collation keys, and multi-method string ordering.
///
pub mod collation;
/// Character encoding tags, `utf8ToInt`/`intToUtf8`, and cross-platform `iconv`.
///
pub mod encoding;
/// Dense integer LUTs and open-addressed primitive hash tables (`match`, `%in%`, `duplicated`).
///
pub mod hash_index;
/// Clean-room base R primitives (`c`, `list`, `unlist`, `match`, `sort`, `paste`, `sprintf`, `dput`).
///
pub mod primitives;
/// `NA`/`NaN`-partitioned IEEE-754 LSD radix `sort` and `order` kernels.
///
pub mod radix;
/// Multi-engine (`fixed`, `POSIX-ERE`, `PCRE`) compiled regular-expression engine and LRU cache.
///
pub mod regex_engine;
/// Display-width, Myers edit-distance, and number/printf formatting kernels.
///
pub mod string_ops;

pub use collation::{
    CollationMode, DEFAULT_SESSION_LOCALE, LocaleCategory, SessionLocaleState, SortMethod,
    UcaTailoringProfile, compare_strings_in_locale, msd_radix_sort_pairs, order_character_slice,
    quick_sort_indices, quick_sort_indices_bounded, shell_sort_indices, uca_sort_key,
};
pub use encoding::{
    CanonicalCharset, EncodedStringElem, ICONV_SUPPORTED_LIST, IconvSubPolicy, IconvTargetSpec,
    codepoints_to_utf8_strings, decode_charset_stream, decode_latin1_to_utf8, encode_cp1252_char,
    escape_invalid_utf8_bytes, escape_non_ascii_bytes, iconv_transcode_elem,
    transliterate_to_ascii, try_encode_char_in_charset, utf8_elem_to_codepoints,
};
pub use radix::{
    NaPlacement, NaSortPolicy, SortDirection, SortOrder, encode_f64_radix_key,
    encode_i32_radix_key, radix_order_f64, radix_order_i32, radix_sort_f64, radix_sort_i32,
};
pub use regex_engine::{
    ByteSpan, CompiledPattern, DEFAULT_REGEX_CACHE_CAPACITY, IndexSpan, RegexCache,
    RegexEngineMode, RegexMatch, RegexMatchFlags, byte_span_to_index_span, expand_replacement,
    extract_index_span_str, index_span_to_byte_span,
};
pub use string_ops::{
    DetailedEditResult, EditCosts, NcharCountKind, NumericMarkSpec, SprintfAlign,
    SprintfConversion, SprintfPadMode, SprintfParamSource, SprintfSignStyle, SprintfToken,
    abbreviate_strings, apply_chartr, apply_sprintf_padding, build_chartr_map, char_display_width,
    decorate_numeric_marks, expand_chartr_spec, extract_comparison_units,
    format_c99_general_unsigned, format_c99_scientific_unsigned, format_ieee_hex_float_unsigned,
    myers_bit_parallel_distance, parse_sprintf_template, parse_strtoi_scalar, str_display_width,
    strtrim_to_width, strwrap_element, weighted_edit_distance_with_counts,
};
