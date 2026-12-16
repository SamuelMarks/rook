// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic session locale management and clean-room `UCA` string collation.
//!
//! Powers `Sys.getlocale`, `Sys.setlocale`, and `method = c("auto", "shell", "quick", "radix")`
//! character sorting and ordering kernels across Linux, macOS, Windows `MSVC`, and `WebAssembly`.

use crate::radix::{NaSortPolicy, SortDirection};
use core::cmp::Ordering;
use rook_core::RInteger;
use rook_error::{RookError, RookResult};

/// Default deterministic session locale active at `Vm` startup (`"C.UTF-8"`).
pub const DEFAULT_SESSION_LOCALE: &str = "C.UTF-8";

/// Standard R locale categories accepted by `Sys.getlocale` and `Sys.setlocale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocaleCategory {
    /// All categories combined (`"LC_ALL"`).
    LcAll,
    /// String collation / sorting rules (`"LC_COLLATE"`).
    LcCollate,
    /// Character classification and encoding (`"LC_CTYPE"`).
    LcCtype,
    /// Currency formatting (`"LC_MONETARY"`).
    LcMonetary,
    /// Decimal separator (`"LC_NUMERIC"`).
    LcNumeric,
    /// Date and time month/weekday names (`"LC_TIME"`).
    LcTime,
    /// Diagnostic message language (`"LC_MESSAGES"`).
    LcMessages,
}

impl LocaleCategory {
    /// Parses an R `category` string into a [`LocaleCategory`].
    ///
    /// # Arguments
    /// * `label` - R locale category name (`"LC_ALL"`, `"LC_COLLATE"`, etc.).
    ///
    /// # Returns
    /// Validated [`LocaleCategory`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized category names.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        match label {
            "LC_ALL" => Ok(Self::LcAll),
            "LC_COLLATE" => Ok(Self::LcCollate),
            "LC_CTYPE" => Ok(Self::LcCtype),
            "LC_MONETARY" => Ok(Self::LcMonetary),
            "LC_NUMERIC" => Ok(Self::LcNumeric),
            "LC_TIME" => Ok(Self::LcTime),
            "LC_MESSAGES" => Ok(Self::LcMessages),
            other => Err(RookError::Runtime {
                message: format!("invalid 'category' argument '{other}'"),
                span: None,
            }),
        }
    }

    /// Returns the canonical R category identifier string.
    ///
    /// # Returns
    /// Static `"LC_*"` name.
    #[must_use]
    pub const fn as_r_str(self) -> &'static str {
        match self {
            Self::LcAll => "LC_ALL",
            Self::LcCollate => "LC_COLLATE",
            Self::LcCtype => "LC_CTYPE",
            Self::LcMonetary => "LC_MONETARY",
            Self::LcNumeric => "LC_NUMERIC",
            Self::LcTime => "LC_TIME",
            Self::LcMessages => "LC_MESSAGES",
        }
    }
}

/// Linguistic tailoring profile for clean-room Unicode Collation Algorithm (`UCA`) weight keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UcaTailoringProfile {
    /// Root / Western European (`en_*`, `de_*`, `fr_*`, `es_*`, `uca`) multi-level ordering.
    ///
    /// Accents group with base letters at Level 1, diacritics break ties at Level 2, and
    /// lowercase precedes uppercase (`"a" < "A" < "á" < "ä" < "b"`) at Level 3.
    #[default]
    StandardRoot,
    /// Nordic tailoring (`sv_*`, `da_*`, `nb_*`, `nn_*`, `no_*`) where `å`, `ä`/`æ`, and `ö`/`ø`
    /// carry distinct Level-1 primary weights immediately after `z`.
    Nordic,
}

/// Active string collation strategy derived from `LC_COLLATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum CollationMode {
    /// Fast `C` / `UTF-8` codepoint/byte radix ordering (`LC_COLLATE` in `{"C", "POSIX", "C.UTF-8", "UTF-8"}`).
    #[default]
    CodepointFast,
    /// Multi-level Unicode Collation Algorithm (`UCA`) ordering with optional regional tailoring.
    UnicodeUca(
        /// Active [`UcaTailoringProfile`].
        UcaTailoringProfile,
    ),
}

impl CollationMode {
    /// Normalizes and validates a requested R `locale` string, returning `(canonical_locale_name, CollationMode)`
    /// or `None` if the locale identifier is syntactically invalid or unrecognized.
    ///
    /// # Arguments
    /// * `requested` - Raw `locale` string passed to `Sys.setlocale` (`""` resolves to `"en_US.UTF-8"`).
    ///
    /// # Returns
    /// `Some((canonical_name, CollationMode))` when valid, or `None` when rejected.
    #[must_use]
    pub fn resolve_locale(requested: &str) -> Option<(String, Self)> {
        let trimmed = requested.trim();
        if trimmed.is_empty() {
            return Some((
                "en_US.UTF-8".to_owned(),
                Self::UnicodeUca(UcaTailoringProfile::StandardRoot),
            ));
        }
        if matches!(trimmed, "C" | "POSIX") {
            return Some((trimmed.to_owned(), Self::CodepointFast));
        }
        if trimmed.eq_ignore_ascii_case("C.UTF-8")
            || trimmed.eq_ignore_ascii_case("C.UTF8")
            || trimmed.eq_ignore_ascii_case("UTF-8")
            || trimmed.eq_ignore_ascii_case("UTF8")
        {
            return Some(("C.UTF-8".to_owned(), Self::CodepointFast));
        }
        if trimmed.eq_ignore_ascii_case("UCA") || trimmed.eq_ignore_ascii_case("UNICODE") {
            return Some((
                "en_US.UTF-8".to_owned(),
                Self::UnicodeUca(UcaTailoringProfile::StandardRoot),
            ));
        }
        let base_lang = trimmed.split(['_', '-', '.']).next().unwrap_or("");
        if !(2..=3).contains(&base_lang.len())
            || !base_lang.chars().all(|c| c.is_ascii_alphabetic())
        {
            return None;
        }
        let lower_lang = base_lang.to_ascii_lowercase();
        let known_lang = matches!(
            lower_lang.as_str(),
            "en" | "fr"
                | "de"
                | "es"
                | "it"
                | "pt"
                | "nl"
                | "pl"
                | "cs"
                | "ja"
                | "zh"
                | "ko"
                | "ru"
                | "sv"
                | "da"
                | "nb"
                | "nn"
                | "no"
                | "fi"
        );
        if !known_lang {
            return None;
        }
        let profile = if matches!(lower_lang.as_str(), "sv" | "da" | "nb" | "nn" | "no") {
            UcaTailoringProfile::Nordic
        } else {
            UcaTailoringProfile::StandardRoot
        };
        Some((trimmed.to_owned(), Self::UnicodeUca(profile)))
    }
}

/// Per-session virtualized locale state powering `Sys.getlocale()` and `Sys.setlocale()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLocaleState {
    /// `"LC_COLLATE"` setting.
    pub lc_collate: String,
    /// `"LC_CTYPE"` setting.
    pub lc_ctype: String,
    /// `"LC_MONETARY"` setting.
    pub lc_monetary: String,
    /// `"LC_NUMERIC"` setting.
    pub lc_numeric: String,
    /// `"LC_TIME"` setting.
    pub lc_time: String,
    /// `"LC_MESSAGES"` setting.
    pub lc_messages: String,
    /// Cached [`CollationMode`] synchronized with `lc_collate`.
    pub collation_mode: CollationMode,
}

impl Default for SessionLocaleState {
    /// Constructs the default `"C.UTF-8"` session locale state (`CollationMode::CodepointFast`).
    ///
    /// # Returns
    /// Initialized [`SessionLocaleState`].
    fn default() -> Self {
        Self {
            lc_collate: DEFAULT_SESSION_LOCALE.to_owned(),
            lc_ctype: DEFAULT_SESSION_LOCALE.to_owned(),
            lc_monetary: DEFAULT_SESSION_LOCALE.to_owned(),
            lc_numeric: "C".to_owned(),
            lc_time: DEFAULT_SESSION_LOCALE.to_owned(),
            lc_messages: DEFAULT_SESSION_LOCALE.to_owned(),
            collation_mode: CollationMode::CodepointFast,
        }
    }
}

impl SessionLocaleState {
    /// Queries the current locale string for `category` (`Sys.getlocale(category)`).
    ///
    /// # Arguments
    /// * `category` - Target [`LocaleCategory`].
    ///
    /// # Returns
    /// Single locale name or `";"`-joined `LC_ALL` summary string.
    #[must_use]
    pub fn get(&self, category: LocaleCategory) -> String {
        match category {
            LocaleCategory::LcAll => format!(
                "LC_COLLATE={};LC_CTYPE={};LC_MONETARY={};LC_NUMERIC={};LC_TIME={};LC_MESSAGES={}",
                self.lc_collate,
                self.lc_ctype,
                self.lc_monetary,
                self.lc_numeric,
                self.lc_time,
                self.lc_messages
            ),
            LocaleCategory::LcCollate => self.lc_collate.clone(),
            LocaleCategory::LcCtype => self.lc_ctype.clone(),
            LocaleCategory::LcMonetary => self.lc_monetary.clone(),
            LocaleCategory::LcNumeric => self.lc_numeric.clone(),
            LocaleCategory::LcTime => self.lc_time.clone(),
            LocaleCategory::LcMessages => self.lc_messages.clone(),
        }
    }

    /// Updates `category` to `requested` (`Sys.setlocale(category, locale)`).
    ///
    /// Note: per R semantics, `LC_NUMERIC` stays `"C"` under `LC_ALL` updates unless explicitly
    /// targeted via `LocaleCategory::LcNumeric`.
    ///
    /// # Arguments
    /// * `category` - Target [`LocaleCategory`].
    /// * `requested` - Requested locale string (`""` selects `"en_US.UTF-8"`).
    ///
    /// # Returns
    /// `Some(applied_summary)` on valid locale, or `None` if `requested` could not be honored.
    pub fn set(&mut self, category: LocaleCategory, requested: &str) -> Option<String> {
        let (canon, mode) = CollationMode::resolve_locale(requested)?;
        match category {
            LocaleCategory::LcAll => {
                self.lc_collate.clone_from(&canon);
                self.lc_ctype.clone_from(&canon);
                self.lc_monetary.clone_from(&canon);
                self.lc_time.clone_from(&canon);
                self.lc_messages = canon;
                self.collation_mode = mode;
            }
            LocaleCategory::LcCollate => {
                self.lc_collate = canon;
                self.collation_mode = mode;
            }
            LocaleCategory::LcCtype => self.lc_ctype = canon,
            LocaleCategory::LcMonetary => self.lc_monetary = canon,
            LocaleCategory::LcNumeric => self.lc_numeric = canon,
            LocaleCategory::LcTime => self.lc_time = canon,
            LocaleCategory::LcMessages => self.lc_messages = canon,
        }
        Some(self.get(category))
    }
}

/// Sorting algorithm selector matching R's `method = c("auto", "shell", "quick", "radix")`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SortMethod {
    /// Automatic selection (`"auto"`): radix fast-path under `C`/`UTF-8`, pre-keyed sort under `UCA`.
    #[default]
    Auto,
    /// Ciura-gap Shellsort (`"shell"`).
    Shell,
    /// Median-of-three Quicksort / Introsort (`"quick"`).
    Quick,
    /// MSD/LSD Radix sort (`"radix"`; always uses `C`/`UTF-8` byte order for character vectors).
    Radix,
}

impl SortMethod {
    /// Parses R's `method` string supporting unambiguous prefix matching (`"a"`, `"sh"`, `"q"`, `"r"`).
    ///
    /// # Arguments
    /// * `label` - Candidate `method` string.
    ///
    /// # Returns
    /// Validated [`SortMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `label` is empty or does not match `"auto"`, `"shell"`, `"quick"`, or `"radix"`.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        if !label.is_empty() {
            if "auto".starts_with(label) {
                return Ok(Self::Auto);
            }
            if "shell".starts_with(label) {
                return Ok(Self::Shell);
            }
            if "quick".starts_with(label) {
                return Ok(Self::Quick);
            }
            if "radix".starts_with(label) {
                return Ok(Self::Radix);
            }
        }
        Err(RookError::Runtime {
            message: format!(
                "'arg' should be one of \"auto\", \"shell\", \"quick\", \"radix\" (got \"{label}\")"
            ),
            span: None,
        })
    }
}

/// Decomposed collation element `(primary_weight, secondary_accent_weight, tertiary_case_weight)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CollationElement {
    /// Level-1 primary character weight.
    primary: u32,
    /// Level-2 diacritic / accent weight (`>= 1`).
    secondary: u16,
    /// Level-3 case / ligature variant weight (`1` = lowercase, `2` = uppercase, `3` = ligature lower, `4` = ligature upper).
    tertiary: u16,
}

/// Computes a deterministic 4-level clean-room Unicode Collation Algorithm (`UCA`) sort key
/// `[L1..., 0, L2..., 0, L3..., 0, raw_codepoints...]` for `text` under `profile`.
///
/// # Arguments
/// * `text` - Input `UTF-8` string.
/// * `profile` - Regional [`UcaTailoringProfile`].
///
/// # Returns
/// Lexicographically comparable `Vec<u32>` sort key.
#[must_use]
pub fn uca_sort_key(text: &str, profile: UcaTailoringProfile) -> Vec<u32> {
    let mut elems: Vec<CollationElement> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(diacritic_w) = combining_diacritic_weight(ch) {
            if let Some(last) = elems.last_mut() {
                last.secondary = last.secondary.saturating_add(diacritic_w);
            }
            continue;
        }
        push_char_collation_elements(ch, profile, &mut elems);
    }

    let mut key = Vec::with_capacity(elems.len().saturating_mul(3).saturating_add(4));
    for el in &elems {
        key.push(el.primary);
    }
    key.push(0);
    for el in &elems {
        key.push(u32::from(el.secondary));
    }
    key.push(0);
    for el in &elems {
        key.push(u32::from(el.tertiary));
    }
    key.push(0);
    for ch in text.chars() {
        key.push(u32::from(ch));
    }
    key
}

/// Maps Unicode combining diacritical marks (`U+0300..=U+036F`) to Level-2 secondary accent increments.
///
/// # Arguments
/// * `ch` - Candidate Unicode scalar value.
///
/// # Returns
/// `Some(accent_weight_delta)` if `ch` is a combining diacritic, else `None`.
const fn combining_diacritic_weight(ch: char) -> Option<u16> {
    match ch {
        '\u{0301}' => Some(1),  // Combining acute
        '\u{0300}' => Some(2),  // Combining grave
        '\u{0302}' => Some(3),  // Combining circumflex
        '\u{0303}' => Some(4),  // Combining tilde
        '\u{0308}' => Some(5),  // Combining diaeresis
        '\u{030A}' => Some(6),  // Combining ring above
        '\u{0327}' => Some(7),  // Combining cedilla
        '\u{030C}' => Some(8),  // Combining caron
        '\u{0304}' => Some(9),  // Combining macron
        '\u{0306}' => Some(10), // Combining breve
        '\u{0300}'..='\u{036F}' => Some(11),
        _ => None,
    }
}

/// Computes the primary Level-1 weight of an ASCII lowercase letter `'a'..='z'`.
///
/// # Arguments
/// * `lower_ascii` - ASCII lowercase byte in `b'a'..=b'z'`.
///
/// # Returns
/// Primary weight in `0x0300..=0x0319`.
fn latin_letter_primary(lower_ascii: u8) -> u32 {
    0x0300_u32.saturating_add(u32::from(lower_ascii.saturating_sub(b'a')))
}

/// Appends one or two [`CollationElement`] records for `ch` under `profile`.
///
/// # Arguments
/// * `ch` - Input Unicode scalar value.
/// * `profile` - Active [`UcaTailoringProfile`].
/// * `out` - Destination [`CollationElement`] buffer.
#[allow(clippy::too_many_lines)]
fn push_char_collation_elements(
    ch: char,
    profile: UcaTailoringProfile,
    out: &mut Vec<CollationElement>,
) {
    if profile == UcaTailoringProfile::Nordic {
        match ch {
            'å' => {
                out.push(CollationElement {
                    primary: 0x031A,
                    secondary: 1,
                    tertiary: 1,
                });
                return;
            }
            'Å' => {
                out.push(CollationElement {
                    primary: 0x031A,
                    secondary: 1,
                    tertiary: 2,
                });
                return;
            }
            'ä' | 'æ' => {
                out.push(CollationElement {
                    primary: 0x031B,
                    secondary: if ch == 'ä' { 1 } else { 2 },
                    tertiary: 1,
                });
                return;
            }
            'Ä' | 'Æ' => {
                out.push(CollationElement {
                    primary: 0x031B,
                    secondary: if ch == 'Ä' { 1 } else { 2 },
                    tertiary: 2,
                });
                return;
            }
            'ö' | 'ø' => {
                out.push(CollationElement {
                    primary: 0x031C,
                    secondary: if ch == 'ö' { 1 } else { 2 },
                    tertiary: 1,
                });
                return;
            }
            'Ö' | 'Ø' => {
                out.push(CollationElement {
                    primary: 0x031C,
                    secondary: if ch == 'Ö' { 1 } else { 2 },
                    tertiary: 2,
                });
                return;
            }
            _ => {}
        }
    }

    // Multi-letter expansions (`ß`, `æ`/`Æ`, `œ`/`Œ`, `þ`/`Þ`)
    match ch {
        'ß' => {
            let p = latin_letter_primary(b's');
            out.push(CollationElement {
                primary: p,
                secondary: 1,
                tertiary: 3,
            });
            out.push(CollationElement {
                primary: p,
                secondary: 1,
                tertiary: 3,
            });
            return;
        }
        'æ' | 'Æ' => {
            let t = if ch == 'æ' { 3 } else { 4 };
            out.push(CollationElement {
                primary: latin_letter_primary(b'a'),
                secondary: 1,
                tertiary: t,
            });
            out.push(CollationElement {
                primary: latin_letter_primary(b'e'),
                secondary: 1,
                tertiary: t,
            });
            return;
        }
        'œ' | 'Œ' => {
            let t = if ch == 'œ' { 3 } else { 4 };
            out.push(CollationElement {
                primary: latin_letter_primary(b'o'),
                secondary: 1,
                tertiary: t,
            });
            out.push(CollationElement {
                primary: latin_letter_primary(b'e'),
                secondary: 1,
                tertiary: t,
            });
            return;
        }
        'þ' | 'Þ' => {
            let t = if ch == 'þ' { 3 } else { 4 };
            out.push(CollationElement {
                primary: latin_letter_primary(b't'),
                secondary: 1,
                tertiary: t,
            });
            out.push(CollationElement {
                primary: latin_letter_primary(b'h'),
                secondary: 1,
                tertiary: t,
            });
            return;
        }
        _ => {}
    }

    if let Some((base_lower, sec, is_upper)) = decompose_accented_latin(ch) {
        out.push(CollationElement {
            primary: latin_letter_primary(base_lower),
            secondary: sec,
            tertiary: if is_upper { 2 } else { 1 },
        });
        return;
    }

    if ch.is_ascii_lowercase() {
        out.push(CollationElement {
            primary: latin_letter_primary(u8::try_from(u32::from(ch)).unwrap_or(b'a')),
            secondary: 1,
            tertiary: 1,
        });
        return;
    }
    if ch.is_ascii_uppercase() {
        let lower = u8::try_from(u32::from(ch.to_ascii_lowercase())).unwrap_or(b'a');
        out.push(CollationElement {
            primary: latin_letter_primary(lower),
            secondary: 1,
            tertiary: 2,
        });
        return;
    }
    if ch.is_ascii_digit() {
        let d = u32::from(ch).saturating_sub(u32::from('0'));
        out.push(CollationElement {
            primary: 0x0200_u32.saturating_add(d),
            secondary: 1,
            tertiary: 1,
        });
        return;
    }
    if ch.is_ascii() {
        out.push(CollationElement {
            primary: 0x0100_u32.saturating_add(u32::from(ch)),
            secondary: 1,
            tertiary: 1,
        });
        return;
    }

    // General Unicode scripts (Greek, Cyrillic, CJK, etc.): case-fold primary + preserve tertiary case
    let lower_first = ch.to_lowercase().next().unwrap_or(ch);
    let is_upper = lower_first != ch;
    out.push(CollationElement {
        primary: 0x1000_u32.saturating_add(u32::from(lower_first)),
        secondary: 1,
        tertiary: if is_upper { 2 } else { 1 },
    });
}

/// Decomposes precomposed accented Latin characters (`U+00C0..=U+017F`) into
/// `(ascii_base_lowercase, secondary_accent_weight, is_uppercase)`.
///
/// # Arguments
/// * `ch` - Candidate Unicode character.
///
/// # Returns
/// `Some((base_byte, accent_weight, is_upper))` for accented Latin letters, else `None`.
#[allow(clippy::too_many_lines)]
const fn decompose_accented_latin(ch: char) -> Option<(u8, u16, bool)> {
    match ch {
        'á' => Some((b'a', 2, false)),
        'Á' => Some((b'a', 2, true)),
        'à' => Some((b'a', 3, false)),
        'À' => Some((b'a', 3, true)),
        'â' => Some((b'a', 4, false)),
        'Â' => Some((b'a', 4, true)),
        'ã' => Some((b'a', 5, false)),
        'Ã' => Some((b'a', 5, true)),
        'ä' => Some((b'a', 6, false)),
        'Ä' => Some((b'a', 6, true)),
        'å' => Some((b'a', 7, false)),
        'Å' => Some((b'a', 7, true)),
        'ā' => Some((b'a', 10, false)),
        'Ā' => Some((b'a', 10, true)),
        'ă' => Some((b'a', 11, false)),
        'Ă' => Some((b'a', 11, true)),
        'ą' => Some((b'a', 12, false)),
        'Ą' => Some((b'a', 12, true)),
        'ç' => Some((b'c', 8, false)),
        'Ç' => Some((b'c', 8, true)),
        'ć' => Some((b'c', 2, false)),
        'Ć' => Some((b'c', 2, true)),
        'č' => Some((b'c', 9, false)),
        'Č' => Some((b'c', 9, true)),
        'ď' => Some((b'd', 9, false)),
        'Ď' => Some((b'd', 9, true)),
        'đ' | 'ð' => Some((b'd', 13, false)),
        'Đ' | 'Ð' => Some((b'd', 13, true)),
        'é' => Some((b'e', 2, false)),
        'É' => Some((b'e', 2, true)),
        'è' => Some((b'e', 3, false)),
        'È' => Some((b'e', 3, true)),
        'ê' => Some((b'e', 4, false)),
        'Ê' => Some((b'e', 4, true)),
        'ë' => Some((b'e', 6, false)),
        'Ë' => Some((b'e', 6, true)),
        'ē' => Some((b'e', 10, false)),
        'Ē' => Some((b'e', 10, true)),
        'ě' => Some((b'e', 9, false)),
        'Ě' => Some((b'e', 9, true)),
        'ę' => Some((b'e', 12, false)),
        'Ę' => Some((b'e', 12, true)),
        'í' => Some((b'i', 2, false)),
        'Í' => Some((b'i', 2, true)),
        'ì' => Some((b'i', 3, false)),
        'Ì' => Some((b'i', 3, true)),
        'î' => Some((b'i', 4, false)),
        'Î' => Some((b'i', 4, true)),
        'ï' => Some((b'i', 6, false)),
        'Ï' => Some((b'i', 6, true)),
        'ī' => Some((b'i', 10, false)),
        'Ī' => Some((b'i', 10, true)),
        'ł' => Some((b'l', 13, false)),
        'Ł' => Some((b'l', 13, true)),
        'ñ' => Some((b'n', 5, false)),
        'Ñ' => Some((b'n', 5, true)),
        'ń' => Some((b'n', 2, false)),
        'Ń' => Some((b'n', 2, true)),
        'ň' => Some((b'n', 9, false)),
        'Ň' => Some((b'n', 9, true)),
        'ó' => Some((b'o', 2, false)),
        'Ó' => Some((b'o', 2, true)),
        'ò' => Some((b'o', 3, false)),
        'Ò' => Some((b'o', 3, true)),
        'ô' => Some((b'o', 4, false)),
        'Ô' => Some((b'o', 4, true)),
        'õ' => Some((b'o', 5, false)),
        'Õ' => Some((b'o', 5, true)),
        'ö' => Some((b'o', 6, false)),
        'Ö' => Some((b'o', 6, true)),
        'ø' => Some((b'o', 13, false)),
        'Ø' => Some((b'o', 13, true)),
        'ō' => Some((b'o', 10, false)),
        'Ō' => Some((b'o', 10, true)),
        'ő' => Some((b'o', 14, false)),
        'Ő' => Some((b'o', 14, true)),
        'ř' => Some((b'r', 9, false)),
        'Ř' => Some((b'r', 9, true)),
        'ś' => Some((b's', 2, false)),
        'Ś' => Some((b's', 2, true)),
        'š' => Some((b's', 9, false)),
        'Š' => Some((b's', 9, true)),
        'ş' => Some((b's', 8, false)),
        'Ş' => Some((b's', 8, true)),
        'ť' => Some((b't', 9, false)),
        'Ť' => Some((b't', 9, true)),
        'ú' => Some((b'u', 2, false)),
        'Ú' => Some((b'u', 2, true)),
        'ù' => Some((b'u', 3, false)),
        'Ù' => Some((b'u', 3, true)),
        'û' => Some((b'u', 4, false)),
        'Û' => Some((b'u', 4, true)),
        'ü' => Some((b'u', 6, false)),
        'Ü' => Some((b'u', 6, true)),
        'ū' => Some((b'u', 10, false)),
        'Ū' => Some((b'u', 10, true)),
        'ů' => Some((b'u', 7, false)),
        'Ů' => Some((b'u', 7, true)),
        'ű' => Some((b'u', 14, false)),
        'Ű' => Some((b'u', 14, true)),
        'ý' => Some((b'y', 2, false)),
        'Ý' => Some((b'y', 2, true)),
        'ÿ' => Some((b'y', 6, false)),
        'Ÿ' => Some((b'y', 6, true)),
        'ź' => Some((b'z', 2, false)),
        'Ź' => Some((b'z', 2, true)),
        'ż' => Some((b'z', 15, false)),
        'Ż' => Some((b'z', 15, true)),
        'ž' => Some((b'z', 9, false)),
        'Ž' => Some((b'z', 9, true)),
        _ => None,
    }
}

/// Compares two strings `lhs` and `rhs` according to `collation`.
///
/// # Arguments
/// * `lhs` - Left-hand string slice.
/// * `rhs` - Right-hand string slice.
/// * `collation` - Active [`CollationMode`].
///
/// # Returns
/// [`Ordering`] under `collation`.
#[must_use]
pub fn compare_strings_in_locale(lhs: &str, rhs: &str, collation: CollationMode) -> Ordering {
    match collation {
        CollationMode::CodepointFast => lhs.cmp(rhs),
        CollationMode::UnicodeUca(profile) => {
            uca_sort_key(lhs, profile).cmp(&uca_sort_key(rhs, profile))
        }
    }
}

/// Computes 1-based `order` permutation indices for `chrs` using `method`, `collation`, `dir`, and `na_policy`.
///
/// Note: matching R 4.6 semantics, `SortMethod::Radix` always orders character strings by `C`/`UTF-8`
/// byte radix regardless of `LC_COLLATE`, whereas `Auto`, `Shell`, and `Quick` honor `collation`.
///
/// # Arguments
/// * `chrs` - Input character vector elements (`None` represents `NA_character_`).
/// * `dir` - [`SortDirection`] (`Ascending` or `Descending`).
/// * `na_policy` - [`NaSortPolicy`] (`Omit`, `First`, or `Last`).
/// * `method` - Requested [`SortMethod`] (`Auto`, `Shell`, `Quick`, or `Radix`).
/// * `collation` - Session [`CollationMode`].
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
#[must_use]
pub fn order_character_slice(
    chrs: &[Option<String>],
    dir: SortDirection,
    na_policy: NaSortPolicy,
    method: SortMethod,
    collation: CollationMode,
) -> Vec<RInteger> {
    let eff_collation = if method == SortMethod::Radix {
        CollationMode::CodepointFast
    } else {
        collation
    };

    let mut non_na: Vec<(usize, &str)> = Vec::with_capacity(chrs.len());
    let mut na_idx: Vec<usize> = Vec::new();
    for (idx, opt) in chrs.iter().enumerate() {
        if let Some(s) = opt.as_deref() {
            non_na.push((idx, s));
        } else if na_policy != NaSortPolicy::Omit {
            na_idx.push(idx);
        }
    }

    match (method, eff_collation) {
        (SortMethod::Radix | SortMethod::Auto, CollationMode::CodepointFast) => {
            msd_radix_sort_pairs(&mut non_na, 0, dir);
        }
        (SortMethod::Shell, CollationMode::CodepointFast) => {
            let mut perm: Vec<usize> = (0..non_na.len()).collect();
            shell_sort_indices(&mut perm, &|a, b| {
                let (ia, sa) = non_na.get(a).copied().unwrap_or((0, ""));
                let (ib, sb) = non_na.get(b).copied().unwrap_or((0, ""));
                apply_dir(sa.cmp(sb), dir).then_with(|| ia.cmp(&ib))
            });
            non_na = perm
                .into_iter()
                .filter_map(|p| non_na.get(p).copied())
                .collect();
        }
        (SortMethod::Quick, CollationMode::CodepointFast) => {
            let mut perm: Vec<usize> = (0..non_na.len()).collect();
            quick_sort_indices(&mut perm, &|a, b| {
                let (ia, sa) = non_na.get(a).copied().unwrap_or((0, ""));
                let (ib, sb) = non_na.get(b).copied().unwrap_or((0, ""));
                apply_dir(sa.cmp(sb), dir).then_with(|| ia.cmp(&ib))
            });
            non_na = perm
                .into_iter()
                .filter_map(|p| non_na.get(p).copied())
                .collect();
        }
        (m, CollationMode::UnicodeUca(profile)) => {
            let keyed: Vec<(usize, Vec<u32>)> = non_na
                .iter()
                .map(|&(idx, s)| (idx, uca_sort_key(s, profile)))
                .collect();
            let mut perm: Vec<usize> = (0..keyed.len()).collect();
            let cmp_uca = |a: usize, b: usize| -> Ordering {
                let empty_key: &[u32] = &[];
                let (ia, ka) = keyed
                    .get(a)
                    .map_or((0, empty_key), |(idx, k)| (*idx, k.as_slice()));
                let (ib, kb) = keyed
                    .get(b)
                    .map_or((0, empty_key), |(idx, k)| (*idx, k.as_slice()));
                apply_dir(ka.cmp(kb), dir).then_with(|| ia.cmp(&ib))
            };
            match m {
                SortMethod::Shell => {
                    shell_sort_indices(&mut perm, &cmp_uca);
                }
                SortMethod::Quick => {
                    quick_sort_indices(&mut perm, &cmp_uca);
                }
                SortMethod::Auto | SortMethod::Radix => {
                    perm.sort_by(|&a, &b| cmp_uca(a, b));
                }
            }
            non_na = perm
                .into_iter()
                .filter_map(|p| keyed.get(p).map(|&(idx, _)| (idx, "")))
                .collect();
        }
    }

    let mut out = Vec::with_capacity(non_na.len().saturating_add(na_idx.len()));
    if na_policy == NaSortPolicy::First {
        for &z in &na_idx {
            out.push(zero_based_to_r_int(z));
        }
    }
    for (z, _) in non_na {
        out.push(zero_based_to_r_int(z));
    }
    if na_policy == NaSortPolicy::Last {
        for z in na_idx {
            out.push(zero_based_to_r_int(z));
        }
    }
    out
}

/// Converts a 0-based `usize` index into a 1-based [`RInteger`].
///
/// # Arguments
/// * `zero_idx` - 0-based slice index.
///
/// # Returns
/// 1-based [`RInteger`] (`NA` only if `> i32::MAX`).
fn zero_based_to_r_int(zero_idx: usize) -> RInteger {
    zero_idx
        .checked_add(1)
        .and_then(|one| i32::try_from(one).ok())
        .and_then(RInteger::from_finite_i32)
        .unwrap_or(RInteger::NA)
}

/// Applies `SortDirection` reversal to a base [`Ordering`].
///
/// # Arguments
/// * `ord` - Base ascending [`Ordering`].
/// * `dir` - Target [`SortDirection`].
///
/// # Returns
/// `ord` for `Ascending`, `ord.reverse()` for `Descending`.
const fn apply_dir(ord: Ordering, dir: SortDirection) -> Ordering {
    match dir {
        SortDirection::Ascending => ord,
        SortDirection::Descending => ord.reverse(),
    }
}

/// Clean-room Ciura-gap Shellsort (`[701, 301, 132, 57, 23, 10, 4, 1]`) over an index slice.
///
/// # Arguments
/// * `indices` - Mutable index slice to sort in place.
/// * `cmp` - Total ordering comparator over two index values.
pub fn shell_sort_indices(indices: &mut [usize], cmp: &dyn Fn(usize, usize) -> Ordering) {
    const CIURA_GAPS: &[usize] = &[701, 301, 132, 57, 23, 10, 4, 1];
    let n = indices.len();
    for &gap in CIURA_GAPS {
        if gap >= n {
            continue;
        }
        for i in gap..n {
            let mut j = i;
            while j >= gap {
                let prev_idx = j.saturating_sub(gap);
                let out_of_order = indices
                    .get(prev_idx)
                    .zip(indices.get(j))
                    .is_some_and(|(&prev, &cur)| cmp(prev, cur) == Ordering::Greater);
                if !out_of_order {
                    break;
                }
                indices.swap(prev_idx, j);
                j = prev_idx;
            }
        }
    }
}

/// Clean-room bounded median-of-three Quicksort over an index slice (falling back to Shellsort on small or deep partitions).
///
/// # Arguments
/// * `indices` - Mutable index slice to sort in place.
/// * `cmp` - Total ordering comparator over two index values.
pub fn quick_sort_indices(indices: &mut [usize], cmp: &dyn Fn(usize, usize) -> Ordering) {
    quick_sort_indices_bounded(indices, cmp, 48);
}

/// Recursive depth-bounded Quicksort helper switching to [`shell_sort_indices`] below length `12` or `depth_limit == 0`.
///
/// # Arguments
/// * `indices` - Index subslice to sort.
/// * `cmp` - Total ordering comparator over two index values.
/// * `depth_limit` - Remaining recursion budget before guaranteed fallback.
pub fn quick_sort_indices_bounded(
    indices: &mut [usize],
    cmp: &dyn Fn(usize, usize) -> Ordering,
    depth_limit: usize,
) {
    let n = indices.len();
    if n < 12 || depth_limit == 0 {
        shell_sort_indices(indices, cmp);
        return;
    }
    let mid = n >> 1_usize;
    let last = n.saturating_sub(1);
    if indices
        .get(mid)
        .zip(indices.first())
        .is_some_and(|(&m, &f)| cmp(m, f) == Ordering::Less)
    {
        indices.swap(0, mid);
    }
    if indices
        .get(last)
        .zip(indices.first())
        .is_some_and(|(&l, &f)| cmp(l, f) == Ordering::Less)
    {
        indices.swap(0, last);
    }
    if indices
        .get(last)
        .zip(indices.get(mid))
        .is_some_and(|(&l, &m)| cmp(l, m) == Ordering::Less)
    {
        indices.swap(mid, last);
    }
    indices.swap(mid, last);
    let mut store = 0_usize;
    for i in 0..last {
        if indices
            .get(i)
            .zip(indices.get(last))
            .is_some_and(|(&cur, &piv)| cmp(cur, piv) == Ordering::Less)
        {
            indices.swap(i, store);
            store = store.saturating_add(1);
        }
    }
    indices.swap(store, last);
    let next_depth = depth_limit.saturating_sub(1);
    let (left, pivot_and_right) = indices.split_at_mut(store);
    quick_sort_indices_bounded(left, cmp, next_depth);
    let (_, right) = pivot_and_right.split_at_mut(1);
    quick_sort_indices_bounded(right, cmp, next_depth);
}

/// Stable Most-Significant-Digit (`MSD`) 257-bucket (`EOF` + `0x00..=0xFF`) `UTF-8` byte radix sort
/// over `(original_index, str_slice)` pairs.
///
/// # Arguments
/// * `pairs` - Mutable `(zero_based_index, &str)` slice.
/// * `depth` - Current byte offset into each string.
/// * `dir` - [`SortDirection`].
pub fn msd_radix_sort_pairs(pairs: &mut [(usize, &str)], depth: usize, dir: SortDirection) {
    if pairs.len() <= 16 || depth >= 64 {
        let snap = pairs.to_vec();
        let mut perm: Vec<usize> = (0..snap.len()).collect();
        shell_sort_indices(&mut perm, &|a, b| {
            let (ia, sa) = snap.get(a).copied().unwrap_or((0, ""));
            let (ib, sb) = snap.get(b).copied().unwrap_or((0, ""));
            apply_dir(sa.cmp(sb), dir).then_with(|| ia.cmp(&ib))
        });
        for (dst_pos, src_pos) in perm.into_iter().enumerate() {
            let _ = pairs
                .get_mut(dst_pos)
                .zip(snap.get(src_pos))
                .map(|(dst, &val)| *dst = val);
        }
        return;
    }

    let mut buckets: Vec<Vec<(usize, &str)>> = vec![Vec::new(); 257];
    for &(idx, s) in pairs.iter() {
        let b_slot = s
            .as_bytes()
            .get(depth)
            .map_or(0_usize, |&b| usize::from(b).saturating_add(1));
        let _ = buckets.get_mut(b_slot).map(|bvec| bvec.push((idx, s)));
    }

    let mut indexed_buckets: Vec<(usize, Vec<(usize, &str)>)> =
        buckets.into_iter().enumerate().collect();
    if dir == SortDirection::Descending {
        indexed_buckets.reverse();
    }

    let mut write_pos = 0_usize;
    for (b_idx, mut bvec) in indexed_buckets {
        if bvec.is_empty() {
            continue;
        }
        if b_idx > 0 && bvec.len() > 1 {
            msd_radix_sort_pairs(&mut bvec, depth.saturating_add(1), dir);
        }
        for item in bvec {
            let _ = pairs.get_mut(write_pos).map(|dst| *dst = item);
            write_pos = write_pos.saturating_add(1);
        }
    }
}
