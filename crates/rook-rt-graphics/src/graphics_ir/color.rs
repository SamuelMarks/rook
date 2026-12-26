// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Color spaces (`sRGB`, `HSV`, `CIE-LCh`), R's 657 named `colors()`, and palette generators.
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic sRGB/HSV/CIE-LCh color conversions avoid target-dependent FMA rounding"
)]

use super::{f64_channel_to_u8, slice_copy, usize_to_pt_f64};
use rook_error::{RookError, RookResult};
use std::collections::BTreeSet;

/// 8-bit-per-channel `sRGB` + alpha color (`#RRGGBB` / `#RRGGBBAA`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ColorRgba8 {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
    /// Alpha opacity channel (`0` = transparent, `255` = opaque).
    pub a: u8,
}

/// 78 X11 color families with `base` and `1..=4` tonal shading (`78 * 5 = 390` entries).
const X11_TONED_78: [(&str, [u8; 3]); 78] = [
    ("antiquewhite", [250, 235, 215]),
    ("aquamarine", [127, 255, 212]),
    ("azure", [240, 255, 255]),
    ("bisque", [255, 228, 196]),
    ("blue", [0, 0, 255]),
    ("brown", [165, 42, 42]),
    ("burlywood", [222, 184, 135]),
    ("cadetblue", [95, 158, 160]),
    ("chartreuse", [127, 255, 0]),
    ("chocolate", [210, 105, 30]),
    ("coral", [255, 127, 80]),
    ("cornsilk", [255, 248, 220]),
    ("cyan", [0, 255, 255]),
    ("darkgoldenrod", [184, 134, 11]),
    ("darkolivegreen", [85, 107, 47]),
    ("darkorange", [255, 140, 0]),
    ("darkorchid", [153, 50, 204]),
    ("darkseagreen", [143, 188, 143]),
    ("darkslategray", [47, 79, 79]),
    ("deeppink", [255, 20, 147]),
    ("deepskyblue", [0, 191, 255]),
    ("dodgerblue", [30, 144, 255]),
    ("firebrick", [178, 34, 34]),
    ("gold", [255, 215, 0]),
    ("goldenrod", [218, 165, 32]),
    ("green", [0, 255, 0]),
    ("honeydew", [240, 255, 240]),
    ("hotpink", [255, 105, 180]),
    ("indianred", [205, 92, 92]),
    ("ivory", [255, 255, 240]),
    ("khaki", [240, 230, 140]),
    ("lavenderblush", [255, 240, 245]),
    ("lemonchiffon", [255, 250, 205]),
    ("lightblue", [173, 216, 230]),
    ("lightcyan", [224, 255, 255]),
    ("lightgoldenrod", [238, 221, 130]),
    ("lightpink", [255, 182, 193]),
    ("lightsalmon", [255, 160, 122]),
    ("lightskyblue", [135, 206, 250]),
    ("lightsteelblue", [176, 196, 222]),
    ("lightyellow", [255, 255, 224]),
    ("magenta", [255, 0, 255]),
    ("maroon", [176, 48, 96]),
    ("mediumorchid", [186, 85, 211]),
    ("mediumpurple", [147, 112, 219]),
    ("mistyrose", [255, 228, 225]),
    ("navajowhite", [255, 222, 173]),
    ("olivedrab", [107, 142, 35]),
    ("orange", [255, 165, 0]),
    ("orangered", [255, 69, 0]),
    ("orchid", [218, 112, 214]),
    ("palegreen", [152, 251, 152]),
    ("paleturquoise", [175, 238, 238]),
    ("palevioletred", [219, 112, 147]),
    ("peachpuff", [255, 218, 185]),
    ("pink", [255, 192, 203]),
    ("plum", [221, 160, 221]),
    ("purple", [160, 32, 240]),
    ("red", [255, 0, 0]),
    ("rosybrown", [188, 143, 143]),
    ("royalblue", [65, 105, 225]),
    ("salmon", [250, 128, 114]),
    ("seagreen", [46, 139, 87]),
    ("seashell", [255, 245, 238]),
    ("sienna", [160, 82, 45]),
    ("skyblue", [135, 206, 235]),
    ("slateblue", [106, 90, 205]),
    ("slategray", [112, 128, 144]),
    ("snow", [255, 250, 250]),
    ("springgreen", [0, 255, 127]),
    ("steelblue", [70, 130, 180]),
    ("tan", [210, 180, 140]),
    ("thistle", [216, 191, 216]),
    ("tomato", [255, 99, 71]),
    ("turquoise", [64, 224, 208]),
    ("violetred", [208, 32, 144]),
    ("wheat", [245, 222, 179]),
    ("yellow", [255, 255, 0]),
];

/// 65 standalone X11/R color names (`202 gray/grey + 390 toned + 65 standalone = 657` exact colors).
const X11_STANDALONE_65: [(&str, [u8; 3]); 65] = [
    ("aliceblue", [240, 248, 255]),
    ("beige", [245, 245, 220]),
    ("black", [0, 0, 0]),
    ("blanchedalmond", [255, 235, 205]),
    ("blueviolet", [138, 43, 226]),
    ("cornflowerblue", [100, 149, 237]),
    ("darkblue", [0, 0, 139]),
    ("darkcyan", [0, 139, 139]),
    ("darkgray", [169, 169, 169]),
    ("darkgreen", [0, 100, 0]),
    ("darkgrey", [169, 169, 169]),
    ("darkkhaki", [189, 183, 107]),
    ("darkmagenta", [139, 0, 139]),
    ("darkred", [139, 0, 0]),
    ("darksalmon", [233, 150, 122]),
    ("darkslateblue", [72, 61, 139]),
    ("darkslategrey", [47, 79, 79]),
    ("darkturquoise", [0, 206, 209]),
    ("darkviolet", [148, 0, 211]),
    ("dimgray", [105, 105, 105]),
    ("dimgrey", [105, 105, 105]),
    ("floralwhite", [255, 250, 240]),
    ("forestgreen", [34, 139, 34]),
    ("gainsboro", [220, 220, 220]),
    ("ghostwhite", [248, 248, 255]),
    ("gray", [190, 190, 190]),
    ("greenyellow", [173, 255, 47]),
    ("grey", [190, 190, 190]),
    ("lavender", [230, 230, 250]),
    ("lawngreen", [124, 252, 0]),
    ("lightcoral", [240, 128, 128]),
    ("lightgoldenrodyellow", [250, 250, 210]),
    ("lightgray", [211, 211, 211]),
    ("lightgreen", [144, 238, 144]),
    ("lightgrey", [211, 211, 211]),
    ("lightseagreen", [32, 178, 170]),
    ("lightslateblue", [132, 112, 255]),
    ("lightslategray", [119, 136, 153]),
    ("lightslategrey", [119, 136, 153]),
    ("limegreen", [50, 205, 50]),
    ("linen", [250, 240, 230]),
    ("mediumaquamarine", [102, 205, 170]),
    ("mediumblue", [0, 0, 205]),
    ("mediumseagreen", [60, 179, 113]),
    ("mediumslateblue", [123, 104, 238]),
    ("mediumspringgreen", [0, 250, 154]),
    ("mediumturquoise", [72, 209, 204]),
    ("mediumvioletred", [199, 21, 133]),
    ("midnightblue", [25, 25, 112]),
    ("mintcream", [245, 255, 250]),
    ("moccasin", [255, 228, 181]),
    ("navy", [0, 0, 128]),
    ("navyblue", [0, 0, 128]),
    ("oldlace", [253, 245, 230]),
    ("palegoldenrod", [238, 232, 170]),
    ("papayawhip", [255, 239, 213]),
    ("peru", [205, 133, 63]),
    ("powderblue", [176, 224, 230]),
    ("saddlebrown", [139, 69, 19]),
    ("sandybrown", [244, 164, 96]),
    ("slategrey", [112, 128, 144]),
    ("violet", [238, 130, 238]),
    ("white", [255, 255, 255]),
    ("whitesmoke", [245, 245, 245]),
    ("yellowgreen", [154, 205, 50]),
];

/// Returns R's 657 named `colors()` / `colours()` in canonical alphabetical order.
///
/// # Arguments
/// * `distinct` - When `true`, filters out duplicate `(r, g, b)` entries (`colors(distinct = TRUE)`).
///
/// # Returns
/// Alphabetically sorted `(name, ColorRgba8)` pairs (`657` entries when `distinct == false`).
#[must_use]
pub fn r_named_colors(distinct: bool) -> Vec<(String, ColorRgba8)> {
    let mut table: Vec<(String, ColorRgba8)> = Vec::with_capacity(657);
    for pct in 0_u32..=100_u32 {
        let lvl = f64_channel_to_u8(f64::from(pct) * 2.55);
        let c = ColorRgba8::rgb(lvl, lvl, lvl);
        table.push((format!("gray{pct}"), c));
        table.push((format!("grey{pct}"), c));
    }
    let tone_scales: [(u8, f64); 4] = [(1, 1.0), (2, 0.932), (3, 0.804), (4, 0.548)];
    for (base_name, [r, g, b]) in X11_TONED_78 {
        table.push((base_name.to_owned(), ColorRgba8::rgb(r, g, b)));
        for (suffix, mult) in tone_scales {
            let tr = f64_channel_to_u8(f64::from(r) * mult);
            let tg = f64_channel_to_u8(f64::from(g) * mult);
            let tb = f64_channel_to_u8(f64::from(b) * mult);
            table.push((format!("{base_name}{suffix}"), ColorRgba8::rgb(tr, tg, tb)));
        }
    }
    for (name, [r, g, b]) in X11_STANDALONE_65 {
        table.push((name.to_owned(), ColorRgba8::rgb(r, g, b)));
    }
    table.sort_by(|a, b| a.0.cmp(&b.0));
    if !distinct {
        return table;
    }
    let mut seen: BTreeSet<[u8; 3]> = BTreeSet::new();
    table
        .into_iter()
        .filter(|(_, c)| seen.insert([c.r, c.g, c.b]))
        .collect()
}

/// Parses a single ASCII hex nibble into `0..=15`.
///
/// # Arguments
/// * `b` - ASCII byte.
///
/// # Returns
/// `Some(0..=15)` if valid hex digit, else `None`.
#[inline]
const fn parse_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b.saturating_sub(b'0')),
        b'a'..=b'f' => Some(b.saturating_sub(b'a').saturating_add(10)),
        b'A'..=b'F' => Some(b.saturating_sub(b'A').saturating_add(10)),
        _ => None,
    }
}

/// Parses a 2-byte ASCII hex pair into `0..=255`.
///
/// # Arguments
/// * `hi` - High nibble ASCII byte.
/// * `lo` - Low nibble ASCII byte.
///
/// # Returns
/// `Some(u8)` when both bytes are valid hex digits.
#[inline]
fn parse_hex_byte(hi: u8, lo: u8) -> Option<u8> {
    parse_hex_nibble(hi)
        .zip(parse_hex_nibble(lo))
        .map(|(h, l)| h.saturating_mul(16).saturating_add(l))
}

/// Parses the hexadecimal digits following `#` in `#RGB`, `#RRGGBB`, or `#RRGGBBAA`.
///
/// # Arguments
/// * `hex` - Hex digits substring without leading `#`.
///
/// # Returns
/// `Some(ColorRgba8)` when `hex` has length 3, 6, or 8 of valid hex digits, else `None`.
fn parse_hex_color_digits(hex: &str) -> Option<ColorRgba8> {
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = parse_hex_nibble(slice_copy(bytes, 0, b'?')).map(|n| n.saturating_mul(17));
            let g = parse_hex_nibble(slice_copy(bytes, 1, b'?')).map(|n| n.saturating_mul(17));
            let b = parse_hex_nibble(slice_copy(bytes, 2, b'?')).map(|n| n.saturating_mul(17));
            r.zip(g)
                .zip(b)
                .map(|((rv, gv), bv)| ColorRgba8::rgb(rv, gv, bv))
        }
        6 => {
            let r = parse_hex_byte(slice_copy(bytes, 0, b'?'), slice_copy(bytes, 1, b'?'));
            let g = parse_hex_byte(slice_copy(bytes, 2, b'?'), slice_copy(bytes, 3, b'?'));
            let b = parse_hex_byte(slice_copy(bytes, 4, b'?'), slice_copy(bytes, 5, b'?'));
            r.zip(g)
                .zip(b)
                .map(|((rv, gv), bv)| ColorRgba8::rgb(rv, gv, bv))
        }
        8 => {
            let r = parse_hex_byte(slice_copy(bytes, 0, b'?'), slice_copy(bytes, 1, b'?'));
            let g = parse_hex_byte(slice_copy(bytes, 2, b'?'), slice_copy(bytes, 3, b'?'));
            let b = parse_hex_byte(slice_copy(bytes, 4, b'?'), slice_copy(bytes, 5, b'?'));
            let a = parse_hex_byte(slice_copy(bytes, 6, b'?'), slice_copy(bytes, 7, b'?'));
            r.zip(g)
                .zip(b.zip(a))
                .map(|((rv, gv), (bv, av))| ColorRgba8::new(rv, gv, bv, av))
        }
        _ => None,
    }
}

impl ColorRgba8 {
    /// Fully transparent black (`#00000000`, `"transparent"`).
    pub const TRANSPARENT: Self = Self::new(0, 0, 0, 0);
    /// Opaque black (`#000000`).
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Opaque white (`#FFFFFF`).
    pub const WHITE: Self = Self::rgb(255, 255, 255);

    /// Constructs a [`ColorRgba8`] with explicit `r, g, b, a` channels.
    ///
    /// # Arguments
    /// * `r` - Red (`0..=255`).
    /// * `g` - Green (`0..=255`).
    /// * `b` - Blue (`0..=255`).
    /// * `a` - Alpha (`0..=255`).
    ///
    /// # Returns
    /// [`ColorRgba8`].
    #[inline]
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Constructs an opaque (`a = 255`) [`ColorRgba8`].
    ///
    /// # Arguments
    /// * `r` - Red (`0..=255`).
    /// * `g` - Green (`0..=255`).
    /// * `b` - Blue (`0..=255`).
    ///
    /// # Returns
    /// Opaque [`ColorRgba8`].
    #[inline]
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Returns `true` when `self.a == 0`.
    ///
    /// # Returns
    /// `true` if completely transparent.
    #[inline]
    #[must_use]
    pub const fn is_transparent(self) -> bool {
        self.a == 0
    }

    /// Formats `self` in R's canonical uppercase `#RRGGBB` (when `a == 255`) or `#RRGGBBAA` (when `a < 255`).
    ///
    /// # Returns
    /// Canonical hex color string.
    #[must_use]
    pub fn to_hex_string(self) -> String {
        if self.a == 255 {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        } else {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        }
    }

    /// Returns the R 4.0+ default 8-color `"R4"` qualitative palette.
    ///
    /// # Returns
    /// 8-color default palette vector.
    #[must_use]
    pub fn default_r4_palette() -> Vec<Self> {
        vec![
            Self::rgb(0x00, 0x00, 0x00),
            Self::rgb(0xDF, 0x53, 0x6B),
            Self::rgb(0x61, 0xD0, 0x4F),
            Self::rgb(0x22, 0x97, 0xE6),
            Self::rgb(0x28, 0xE2, 0xE5),
            Self::rgb(0xCD, 0x0B, 0xBC),
            Self::rgb(0xF5, 0xC7, 0x10),
            Self::rgb(0x9E, 0x9E, 0x9E),
        ]
    }

    /// Resolves an integer R palette index (`<= 0` -> `TRANSPARENT`, `>= 1` -> 1-based cyclic lookup).
    ///
    /// # Arguments
    /// * `idx` - 1-based R color index (`0` selects transparent).
    /// * `palette` - Active session palette.
    ///
    /// # Returns
    /// Resolved [`ColorRgba8`].
    #[must_use]
    pub fn from_palette_index(idx: i32, palette: &[Self]) -> Self {
        if idx <= 0 || palette.is_empty() {
            return Self::TRANSPARENT;
        }
        let zero_based = usize::try_from(idx.saturating_sub(1)).unwrap_or(0);
        let slot = zero_based.checked_rem(palette.len()).unwrap_or(0);
        slice_copy(palette, slot, Self::BLACK)
    }

    /// Parses a color specification (`"transparent"`, `#RRGGBB`, `#RRGGBBAA`, `#RGB`, index, or R color name).
    ///
    /// # Arguments
    /// * `spec` - Color string specification.
    /// * `palette` - Active session palette for numeric color strings (`"1"`, `"2"`, ...).
    ///
    /// # Returns
    /// Parsed [`ColorRgba8`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `spec` is not a valid hex string, palette index, or R color name.
    pub fn parse_color_spec(spec: &str, palette: &[Self]) -> RookResult<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("transparent")
            || trimmed.eq_ignore_ascii_case("na")
        {
            return Ok(Self::TRANSPARENT);
        }
        if let Some(hex) = trimmed.strip_prefix('#') {
            return parse_hex_color_digits(hex).ok_or_else(|| RookError::Runtime {
                message: format!("invalid RGB hex color specification '{spec}'"),
                span: None,
            });
        }
        if let Ok(idx) = trimmed.parse::<i32>() {
            return Ok(Self::from_palette_index(idx, palette));
        }
        let normalized: String = trimmed
            .chars()
            .filter(|ch| !ch.is_ascii_whitespace())
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        let named = r_named_colors(false);
        if let Ok(pos) = named.binary_search_by(|(nm, _)| nm.as_str().cmp(normalized.as_str())) {
            return Ok(named.get(pos).map_or(Self::BLACK, |(_, col)| *col));
        }
        Err(RookError::Runtime {
            message: format!("invalid color name '{spec}'"),
            span: None,
        })
    }

    /// Constructs a [`ColorRgba8`] from `rgb(red, green, blue, alpha, maxColorValue)` inputs.
    ///
    /// # Arguments
    /// * `red` - Red intensity in `[0, max_val]`.
    /// * `green` - Green intensity in `[0, max_val]`.
    /// * `blue` - Blue intensity in `[0, max_val]`.
    /// * `alpha` - Optional alpha intensity in `[0, max_val]`.
    /// * `max_val` - Maximum channel scale (`> 0`).
    ///
    /// # Returns
    /// Validated [`ColorRgba8`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `max_val <= 0` or any channel lies outside `[0, max_val]`.
    pub fn from_rgb_scaled(
        red: f64,
        green: f64,
        blue: f64,
        alpha: Option<f64>,
        max_val: f64,
    ) -> RookResult<Self> {
        if !max_val.is_finite() || max_val <= 0.0 {
            return Err(RookError::Runtime {
                message: "'maxColorValue' must be positive and finite".to_owned(),
                span: None,
            });
        }
        let a_val = alpha.unwrap_or(max_val);
        let range = -1e-12..=(max_val + 1e-12);
        for (label, ch) in [
            ("red", red),
            ("green", green),
            ("blue", blue),
            ("alpha", a_val),
        ] {
            if !range.contains(&ch) {
                return Err(RookError::Runtime {
                    message: format!("color intensity '{label}' ({ch}) not in [0, {max_val}]"),
                    span: None,
                });
            }
        }
        let scale = 255.0 / max_val;
        Ok(Self::new(
            f64_channel_to_u8(red * scale),
            f64_channel_to_u8(green * scale),
            f64_channel_to_u8(blue * scale),
            f64_channel_to_u8(a_val * scale),
        ))
    }

    /// Constructs a grayscale [`ColorRgba8`] from `gray(level, alpha)` / `grey(level, alpha)`.
    ///
    /// # Arguments
    /// * `level` - Gray level in `[0.0, 1.0]`.
    /// * `alpha` - Optional opacity in `[0.0, 1.0]`.
    ///
    /// # Returns
    /// Grayscale [`ColorRgba8`].
    ///
    /// # Errors
    /// Propagates out-of-range intensity errors.
    pub fn from_gray_unit(level: f64, alpha: Option<f64>) -> RookResult<Self> {
        Self::from_rgb_scaled(level, level, level, alpha, 1.0)
    }

    /// Constructs a [`ColorRgba8`] from `hsv(h, s, v, alpha)` with inputs in `[0.0, 1.0]`.
    ///
    /// # Arguments
    /// * `hue` - Hue in `[0.0, 1.0]`.
    /// * `sat` - Saturation in `[0.0, 1.0]`.
    /// * `val` - Value in `[0.0, 1.0]`.
    /// * `alpha` - Optional alpha in `[0.0, 1.0]`.
    ///
    /// # Returns
    /// Converted `sRGB` [`ColorRgba8`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if any parameter lies outside `[0, 1]`.
    pub fn from_hsv(hue: f64, sat: f64, val: f64, alpha: Option<f64>) -> RookResult<Self> {
        let a_in = alpha.unwrap_or(1.0);
        for (nm, x) in [("h", hue), ("s", sat), ("v", val), ("alpha", a_in)] {
            if !(0.0..=1.0).contains(&x) {
                return Err(RookError::Runtime {
                    message: format!("hsv '{nm}' ({x}) must be in [0, 1]"),
                    span: None,
                });
            }
        }
        let h6 = (hue.rem_euclid(1.0)) * 6.0;
        let sector = h6.floor();
        let frac = h6 - sector;
        let p_ch = val * (1.0 - sat);
        let q_ch = val * (1.0 - sat * frac);
        let t_ch = val * (1.0 - sat * (1.0 - frac));
        let (red_f, grn_f, blu_f) = if sector < 1.0 {
            (val, t_ch, p_ch)
        } else if sector < 2.0 {
            (q_ch, val, p_ch)
        } else if sector < 3.0 {
            (p_ch, val, t_ch)
        } else if sector < 4.0 {
            (p_ch, q_ch, val)
        } else if sector < 5.0 {
            (t_ch, p_ch, val)
        } else {
            (val, p_ch, q_ch)
        };
        Ok(Self::new(
            f64_channel_to_u8(red_f * 255.0),
            f64_channel_to_u8(grn_f * 255.0),
            f64_channel_to_u8(blu_f * 255.0),
            f64_channel_to_u8(a_in * 255.0),
        ))
    }

    /// Converts perceptual `CIE-LCh(uv)` (`hcl(h, c, l, alpha, fixup)`) under D65 whitepoint to `sRGB`.
    ///
    /// # Arguments
    /// * `h_deg` - Hue angle in degrees.
    /// * `c` - Chroma (`>= 0`).
    /// * `l` - Luminance in `[0, 100]`.
    /// * `alpha` - Optional alpha in `[0, 1]`.
    /// * `fixup` - When `false`, out-of-gamut `sRGB` colors return `Ok(None)` (`NA_character_`).
    ///
    /// # Returns
    /// `Ok(Some(ColorRgba8))` when in gamut or `fixup == true`, `Ok(None)` when out-of-gamut and `!fixup`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on non-finite inputs or `alpha` outside `[0, 1]`.
    pub fn from_hcl(
        h_deg: f64,
        c: f64,
        l: f64,
        alpha: Option<f64>,
        fixup: bool,
    ) -> RookResult<Option<Self>> {
        let a_in = alpha.unwrap_or(1.0);
        if ![h_deg, c, l].iter().all(|v| v.is_finite()) || !(0.0..=1.0).contains(&a_in) {
            return Err(RookError::Runtime {
                message: "invalid non-finite or out-of-range hcl() arguments".to_owned(),
                span: None,
            });
        }
        let a_u8 = f64_channel_to_u8(a_in * 255.0);
        if l <= 0.0 {
            return Ok(Some(Self::new(0, 0, 0, a_u8)));
        }
        if l >= 100.0 && c <= 1e-9 {
            return Ok(Some(Self::new(255, 255, 255, a_u8)));
        }
        let rad = h_deg.to_radians();
        let u_val = c * rad.cos();
        let v_val = c * rad.sin();
        let u_n = 0.197_830_006_642_83;
        let v_n = 0.468_319_994_938_79;
        let kappa = 903.296_296_296_3;
        let y_xyz = if l > 8.0 {
            let t = (l + 16.0) / 116.0;
            t * t * t
        } else {
            l / kappa
        };
        let u_prime = u_val / (13.0 * l) + u_n;
        let v_prime = v_val / (13.0 * l) + v_n;
        let x_xyz = y_xyz * (9.0 * u_prime) / (4.0 * v_prime);
        let z_xyz = y_xyz * (12.0 - 3.0 * u_prime - 20.0 * v_prime) / (4.0 * v_prime);
        let r_s =
            srgb_gamma_encode(3.240_454_2 * x_xyz - 1.537_138_5 * y_xyz - 0.498_531_4 * z_xyz);
        let g_s =
            srgb_gamma_encode(-0.969_266_0 * x_xyz + 1.876_010_8 * y_xyz + 0.041_556_0 * z_xyz);
        let b_s =
            srgb_gamma_encode(0.055_643_4 * x_xyz - 0.204_025_9 * y_xyz + 1.057_225_2 * z_xyz);
        let in_gamut = [r_s, g_s, b_s]
            .iter()
            .all(|ch| (-1e-5..=1.000_01).contains(ch));
        if !fixup && !in_gamut {
            return Ok(None);
        }
        Ok(Some(Self::new(
            f64_channel_to_u8(r_s.clamp(0.0, 1.0) * 255.0),
            f64_channel_to_u8(g_s.clamp(0.0, 1.0) * 255.0),
            f64_channel_to_u8(b_s.clamp(0.0, 1.0) * 255.0),
            a_u8,
        )))
    }

    /// Applies R's `adjustcolor(col, alpha.f, red.f, green.f, blue.f, offset, transform)` affine transform.
    ///
    /// # Arguments
    /// * `factors` - Multiplicative `[red.f, green.f, blue.f, alpha.f]` scaling vector.
    /// * `offset` - Additive `[r_off, g_off, b_off, a_off]` offset in `[0, 1]` channel units.
    /// * `transform` - Column-major `4 x 4` linear transformation matrix (`diag(factors)` by default).
    ///
    /// # Returns
    /// Transformed [`ColorRgba8`].
    #[must_use]
    pub fn adjust(self, factors: [f64; 4], offset: [f64; 4], transform: [[f64; 4]; 4]) -> Self {
        let src = [
            (f64::from(self.r) / 255.0) * factors[0],
            (f64::from(self.g) / 255.0) * factors[1],
            (f64::from(self.b) / 255.0) * factors[2],
            (f64::from(self.a) / 255.0) * factors[3],
        ];
        let mut out = [0.0_f64; 4];
        for (row, dst) in out.iter_mut().enumerate() {
            let mut sum = slice_copy(&offset, row, 0.0);
            for col in 0..4 {
                let m_rc = transform
                    .get(col)
                    .and_then(|c| c.get(row))
                    .copied()
                    .unwrap_or(0.0);
                sum += m_rc * slice_copy(&src, col, 0.0);
            }
            *dst = sum.clamp(0.0, 1.0);
        }
        Self::new(
            f64_channel_to_u8(out[0] * 255.0),
            f64_channel_to_u8(out[1] * 255.0),
            f64_channel_to_u8(out[2] * 255.0),
            f64_channel_to_u8(out[3] * 255.0),
        )
    }
}

/// Applies `IEC 61966-2-1` `sRGB` electro-optical transfer encoding to a linear light intensity.
///
/// # Arguments
/// * `lin` - Linear `sRGB` channel intensity.
///
/// # Returns
/// Gamma-encoded `sRGB` channel value.
#[inline]
fn srgb_gamma_encode(lin: f64) -> f64 {
    if lin <= 0.003_130_8 {
        12.92 * lin
    } else {
        1.055 * lin.powf(1.0 / 2.4) - 0.055
    }
}

/// Unpacks a `0x00RR_GGBB` 24-bit hex color integer into `[r, g, b]`.
///
/// # Arguments
/// * `hex` - Packed `0x00RR_GGBB` color literal.
///
/// # Returns
/// `[r, g, b]` channel array.
#[inline]
const fn unpack_rgb24(hex: u32) -> [u8; 3] {
    let bytes = hex.to_be_bytes();
    [bytes[1], bytes[2], bytes[3]]
}

/// Resolves a case/punctuation-insensitive `hcl.colors()` palette name to its 5-stop `0xRRGGBB` table.
///
/// # Arguments
/// * `palette` - Requested palette name.
///
/// # Returns
/// Static 5-stop `0x00RR_GGBB` anchor slice.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `palette` is unknown.
fn lookup_hcl_palette_stops(palette: &str) -> RookResult<&'static [u32; 5]> {
    let key: String = palette
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match key.as_str() {
        "viridis" => Ok(&[0x44_01_54, 0x3B_52_8B, 0x21_91_8C, 0x5E_C9_62, 0xFD_E7_25]),
        "plasma" => Ok(&[0x0D_08_87, 0x7E_03_A8, 0xCC_47_78, 0xF8_95_40, 0xF0_F9_21]),
        "inferno" => Ok(&[0x00_00_04, 0x57_10_6E, 0xBC_37_54, 0xF9_8E_09, 0xFC_FF_A4]),
        "cividis" => Ok(&[0x00_20_4D, 0x41_4D_6B, 0x7C_7B_78, 0xBC_AF_6F, 0xFF_EA_46]),
        "ylorrd" | "heat" => Ok(&[0x80_00_26, 0xE3_1A_1C, 0xFD_8D_3C, 0xFE_D9_76, 0xFF_FF_CC]),
        "blues" => Ok(&[0x08_30_6B, 0x21_71_B5, 0x6B_AE_D6, 0xC6_DB_EF, 0xF7_FB_FF]),
        "rdbu" | "spectral" => Ok(&[0x67_00_1F, 0xD6_60_4D, 0xF7_F7_F7, 0x43_93_C3, 0x05_30_61]),
        "terrain" => Ok(&[0x00_A6_00, 0x63_C6_00, 0xE6_E6_00, 0xEE_B9_9F, 0xF2_F2_F2]),
        _ => Err(RookError::Runtime {
            message: format!("unknown hcl.colors palette '{palette}'"),
            span: None,
        }),
    }
}

/// Generates `n` perceptually uniform colors from a named `hcl.colors` sequential/diverging palette.
///
/// Supported palettes (case/punctuation-insensitive): `"viridis"`, `"plasma"`, `"inferno"`,
/// `"cividis"`, `"ylorrd"`, `"blues"`, `"rdbu"`, `"terrain"`, `"heat"`, `"spectral"`.
///
/// # Arguments
/// * `n` - Number of colors to generate.
/// * `palette` - Palette name.
/// * `alpha` - Optional opacity in `[0, 1]`.
/// * `rev` - Reverse palette order when `true`.
///
/// # Returns
/// Vector of `n` [`ColorRgba8`] stops.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unrecognized `palette` or out-of-range `alpha`.
pub fn generate_hcl_colors(
    n: usize,
    palette: &str,
    alpha: Option<f64>,
    rev: bool,
) -> RookResult<Vec<ColorRgba8>> {
    let a_in = alpha.unwrap_or(1.0);
    if !(0.0..=1.0).contains(&a_in) {
        return Err(RookError::Runtime {
            message: "'alpha' must be in [0, 1] in hcl.colors()".to_owned(),
            span: None,
        });
    }
    let stops = lookup_hcl_palette_stops(palette)?;
    if n == 0 {
        return Ok(Vec::new());
    }
    let a_u8 = f64_channel_to_u8(a_in * 255.0);
    let max_seg = usize_to_pt_f64(stops.len().saturating_sub(1));
    let mut out = Vec::with_capacity(n);
    for idx in 0..n {
        let t = if n == 1 {
            0.5
        } else {
            usize_to_pt_f64(idx) / usize_to_pt_f64(n.saturating_sub(1))
        };
        let pos = (t * max_seg).clamp(0.0, max_seg);
        let seg_f = pos.floor();
        let frac = pos - seg_f;
        let seg = (0..stops.len().saturating_sub(1))
            .rfind(|&k| usize_to_pt_f64(k) <= seg_f)
            .unwrap_or(0);
        let c0 = unpack_rgb24(slice_copy(stops, seg, 0));
        let c1 = unpack_rgb24(slice_copy(stops, seg.saturating_add(1), 0));
        let lerp = |a: u8, b: u8| -> u8 {
            f64_channel_to_u8(f64::from(a) * (1.0 - frac) + f64::from(b) * frac)
        };
        out.push(ColorRgba8::new(
            lerp(c0[0], c1[0]),
            lerp(c0[1], c1[1]),
            lerp(c0[2], c1[2]),
            a_u8,
        ));
    }
    if rev {
        out.reverse();
    }
    Ok(out)
}

/// Resolves a qualitative `palette.colors()` name to its discrete `0x00RR_GGBB` swatch slice.
///
/// # Arguments
/// * `palette` - Qualitative palette name.
///
/// # Returns
/// Static `0x00RR_GGBB` swatch slice.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `palette` is unknown.
fn lookup_qualitative_palette_stops(palette: &str) -> RookResult<&'static [u32]> {
    let key: String = palette
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match key.as_str() {
        "okabeito" => Ok(&[
            0x00_00_00, 0xE6_9F_00, 0x56_B4_E9, 0x00_9E_73, 0xF0_E4_42, 0x00_72_B2, 0xD5_5E_00,
            0xCC_79_A7, 0x99_99_99,
        ]),
        "r4" | "default" => Ok(&[
            0x00_00_00, 0xDF_53_6B, 0x61_D0_4F, 0x22_97_E6, 0x28_E2_E5, 0xCD_0B_BC, 0xF5_C7_10,
            0x9E_9E_9E,
        ]),
        "r3" => Ok(&[
            0x00_00_00, 0xFF_00_00, 0x00_CD_00, 0x00_00_FF, 0x00_FF_FF, 0xFF_00_FF, 0xFF_FF_00,
            0xBE_BE_BE,
        ]),
        "ggplot2" => Ok(&[
            0xF8_76_6D, 0xCD_96_00, 0x7C_AE_00, 0x00_BE_67, 0x00_BF_C4, 0x00_A9_FF, 0xC7_7C_FF,
            0xFF_61_CC,
        ]),
        "dark2" => Ok(&[
            0x1B_9E_77, 0xD9_5F_02, 0x75_70_B3, 0xE7_29_8A, 0x66_A6_1E, 0xE6_AB_02, 0xA6_76_1D,
            0x66_66_66,
        ]),
        "set1" => Ok(&[
            0xE4_1A_1C, 0x37_7E_B8, 0x4D_AF_4A, 0x98_4E_A3, 0xFF_7F_00, 0xFF_FF_33, 0xA6_56_28,
            0xF7_81_BF, 0x99_99_99,
        ]),
        _ => Err(RookError::Runtime {
            message: format!("unknown qualitative palette '{palette}'"),
            span: None,
        }),
    }
}

/// Generates qualitative palette colors for `palette.colors(n, palette, alpha, recycle)`.
///
/// Supported palettes: `"Okabe-Ito"`, `"R4"`, `"R3"`, `"ggplot2"`, `"Dark 2"`, `"Set 1"`.
///
/// # Arguments
/// * `n_opt` - Optional color count (`None` returns the full discrete palette).
/// * `palette` - Qualitative palette name.
/// * `alpha` - Optional opacity in `[0, 1]`.
/// * `recycle` - When `true`, cycles colors if `n > base_palette.len()`.
///
/// # Returns
/// Discrete [`ColorRgba8`] vector.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unknown `palette`, invalid `alpha`, or `n > len` when `!recycle`.
pub fn generate_palette_colors(
    n_opt: Option<usize>,
    palette: &str,
    alpha: Option<f64>,
    recycle: bool,
) -> RookResult<Vec<ColorRgba8>> {
    let a_in = alpha.unwrap_or(1.0);
    if !(0.0..=1.0).contains(&a_in) {
        return Err(RookError::Runtime {
            message: "'alpha' must be in [0, 1] in palette.colors()".to_owned(),
            span: None,
        });
    }
    let raw_stops = lookup_qualitative_palette_stops(palette)?;
    let n = n_opt.unwrap_or(raw_stops.len());
    if n > raw_stops.len() && !recycle {
        return Err(RookError::Runtime {
            message: format!(
                "requested {n} colors from palette '{palette}' of size {} with recycle = FALSE",
                raw_stops.len()
            ),
            span: None,
        });
    }
    let a_u8 = f64_channel_to_u8(a_in * 255.0);
    Ok((0..n)
        .map(|i| {
            let hex = slice_copy(raw_stops, i.checked_rem(raw_stops.len()).unwrap_or(0), 0);
            let [r, g, b] = unpack_rgb24(hex);
            ColorRgba8::new(r, g, b, a_u8)
        })
        .collect())
}
