// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.6 Graphics Device Manager and Scene IR (`rook-rt::graphics_ir`).
//!
//! Provides color spaces, `GraphicalParams` (`par`), `ViewportTransform`, `plotmath` layout,
//! and the zero-GUI-dependency display-list intermediate representation shared across `svg()`,
//! `pdf()`, `png()`, `wasmCanvasDevice()`, `grDevices::`, `graphics::`, and `grid::`.
#![allow(clippy::suboptimal_flops)]

use core::fmt;
use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};

/// `PostScript` / PDF points per physical inch (`72.0`).
pub const PT_PER_INCH: f64 = 72.0;

/// Centimeters per physical inch (`2.54`).
pub const CM_PER_INCH: f64 = 2.54;

/// Millimeters per physical inch (`25.4`).
pub const MM_PER_INCH: f64 = 25.4;

/// Safe slice lookup returning a copy of the element at `idx` or `fallback`.
///
/// # Arguments
/// * `slice` - Source slice.
/// * `idx` - Zero-based index.
/// * `fallback` - Default value returned when `idx >= slice.len()`.
///
/// # Returns
/// Copied value at `idx` or `fallback`.
#[inline]
pub(crate) fn slice_copy<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice.get(idx).copied().unwrap_or(fallback)
}

/// Converts a `usize` to `f64` losslessly up to $2^{32} - 1$ without `as` casts.
///
/// # Arguments
/// * `n` - Unsigned count.
///
/// # Returns
/// Floating-point representation of `n`.
#[inline]
#[must_use]
pub fn usize_to_pt_f64(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Converts a clamped `[0.0, 255.0]` `f64` channel into a rounded `u8` without `as` casts.
///
/// # Arguments
/// * `channel` - Channel value in `[0.0, 255.0]`.
///
/// # Returns
/// Rounded `u8` in `0..=255`.
#[inline]
#[must_use]
pub fn f64_channel_to_u8(channel: f64) -> u8 {
    if !channel.is_finite() || channel <= 0.0 {
        return 0;
    }
    if channel >= 255.0 {
        return 255;
    }
    let rounded = channel.round();
    for b in 0_u8..255_u8 {
        if f64::from(b) >= rounded {
            return b;
        }
    }
    255
}

// =============================================================================
// 1. `GraphicsDeviceId` & Color Space Engine (`ColorRgba8` + 657 `colors()`)
// =============================================================================

/// 1-based graphics device identifier (`1` = R's `"null device"`, `>= 2` = active plotting devices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GraphicsDeviceId(
    /// Non-zero 1-based raw device number (`1` = `"null device"`).
    NonZeroU32,
);

impl GraphicsDeviceId {
    /// Sentinel device ID `1` representing R's `"null device"` when no device is open.
    pub const NULL_DEVICE: Self = Self(NonZeroU32::MIN);

    /// Wraps a non-zero `u32` into a [`GraphicsDeviceId`].
    ///
    /// # Arguments
    /// * `raw` - 1-based raw device number.
    ///
    /// # Returns
    /// `Some(GraphicsDeviceId)` when `raw >= 1`, otherwise `None`.
    #[inline]
    #[must_use]
    pub const fn new(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Returns the underlying 1-based `u32` device number.
    ///
    /// # Returns
    /// Raw 1-based device number.
    #[inline]
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }

    /// Returns `true` when `self` is [`Self::NULL_DEVICE`] (`1`).
    ///
    /// # Returns
    /// `true` iff `self.raw() == 1`.
    #[inline]
    #[must_use]
    pub const fn is_null_device(self) -> bool {
        self.0.get() == 1
    }
}

impl fmt::Display for GraphicsDeviceId {
    /// Formats the 1-based device integer.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.get())
    }
}

/// 8-bit-per-channel sRGB + alpha color (`#RRGGBB` / `#RRGGBBAA`).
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
            Self::rgb(0x00, 0x00, 0x00), // black
            Self::rgb(0xDF, 0x53, 0x6B), // #DF536B
            Self::rgb(0x61, 0xD0, 0x4F), // #61D04F
            Self::rgb(0x22, 0x97, 0xE6), // #2297E6
            Self::rgb(0x28, 0xE2, 0xE5), // #28E2E5
            Self::rgb(0xCD, 0x0B, 0xBC), // #CD0BBC
            Self::rgb(0xF5, 0xC7, 0x10), // #F5C710
            Self::rgb(0x9E, 0x9E, 0x9E), // gray62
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

    /// Parses a color specification (`"transparent"`, `#RRGGBB`, `#RRGGBBAA`, `#RGB`, numeric string, or R named color).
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
            let bytes = hex.as_bytes();
            let parsed_opt = match bytes.len() {
                3 => {
                    let r =
                        parse_hex_nibble(slice_copy(bytes, 0, b'?')).map(|n| n.saturating_mul(17));
                    let g =
                        parse_hex_nibble(slice_copy(bytes, 1, b'?')).map(|n| n.saturating_mul(17));
                    let b =
                        parse_hex_nibble(slice_copy(bytes, 2, b'?')).map(|n| n.saturating_mul(17));
                    r.zip(g).zip(b).map(|((rv, gv), bv)| Self::rgb(rv, gv, bv))
                }
                6 => {
                    let r = parse_hex_byte(slice_copy(bytes, 0, b'?'), slice_copy(bytes, 1, b'?'));
                    let g = parse_hex_byte(slice_copy(bytes, 2, b'?'), slice_copy(bytes, 3, b'?'));
                    let b = parse_hex_byte(slice_copy(bytes, 4, b'?'), slice_copy(bytes, 5, b'?'));
                    r.zip(g).zip(b).map(|((rv, gv), bv)| Self::rgb(rv, gv, bv))
                }
                8 => {
                    let r = parse_hex_byte(slice_copy(bytes, 0, b'?'), slice_copy(bytes, 1, b'?'));
                    let g = parse_hex_byte(slice_copy(bytes, 2, b'?'), slice_copy(bytes, 3, b'?'));
                    let b = parse_hex_byte(slice_copy(bytes, 4, b'?'), slice_copy(bytes, 5, b'?'));
                    let a = parse_hex_byte(slice_copy(bytes, 6, b'?'), slice_copy(bytes, 7, b'?'));
                    r.zip(g)
                        .zip(b.zip(a))
                        .map(|((rv, gv), (bv, av))| Self::new(rv, gv, bv, av))
                }
                _ => None,
            };
            return parsed_opt.ok_or_else(|| RookError::Runtime {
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
    /// Converted sRGB [`ColorRgba8`].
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

    /// Converts perceptual `CIE-LCh(uv)` (`hcl(h, c, l, alpha, fixup)`) under D65 whitepoint to sRGB.
    ///
    /// # Arguments
    /// * `h_deg` - Hue angle in degrees.
    /// * `c` - Chroma (`>= 0`).
    /// * `l` - Luminance in `[0, 100]`.
    /// * `alpha` - Optional alpha in `[0, 1]`.
    /// * `fixup` - When `false`, out-of-gamut sRGB colors return `Ok(None)` (`NA_character_`).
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
        // D65 reference white `(u_n', v_n')`
        let u_n = 0.197_830_006_642_83;
        let v_n = 0.468_319_994_938_79;
        let kappa = 903.296_296_296_3;
        let eps = 0.008_856_451_679_035_631;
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
        let _ = eps;
        // D65 XYZ -> linear sRGB (`IEC 61966-2-1`)
        let r_lin = 3.240_454_2 * x_xyz - 1.537_138_5 * y_xyz - 0.498_531_4 * z_xyz;
        let g_lin = -0.969_266_0 * x_xyz + 1.876_010_8 * y_xyz + 0.041_556_0 * z_xyz;
        let b_lin = 0.055_643_4 * x_xyz - 0.204_025_9 * y_xyz + 1.057_225_2 * z_xyz;

        let srgb_encode = |lin: f64| -> f64 {
            if lin <= 0.003_130_8 {
                12.92 * lin
            } else {
                1.055 * lin.powf(1.0 / 2.4) - 0.055
            }
        };
        let r_s = srgb_encode(r_lin);
        let g_s = srgb_encode(g_lin);
        let b_s = srgb_encode(b_lin);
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

    /// Applies R's `adjustcolor(col, alpha.f, red.f, green.f, blue.f, offset, transform)` affine RGBA transform.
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
#[allow(clippy::too_many_lines)]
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
    let key: String = palette
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let stops: &[[u8; 3]] = match key.as_str() {
        "viridis" => &[
            [0x44, 0x01, 0x54],
            [0x3B, 0x52, 0x8B],
            [0x21, 0x91, 0x8C],
            [0x5E, 0xC9, 0x62],
            [0xFD, 0xE7, 0x25],
        ],
        "plasma" => &[
            [0x0D, 0x08, 0x87],
            [0x7E, 0x03, 0xA8],
            [0xCC, 0x47, 0x78],
            [0xF8, 0x95, 0x40],
            [0xF0, 0xF9, 0x21],
        ],
        "inferno" => &[
            [0x00, 0x00, 0x04],
            [0x57, 0x10, 0x6E],
            [0xBC, 0x37, 0x54],
            [0xF9, 0x8E, 0x09],
            [0xFC, 0xFF, 0xA4],
        ],
        "cividis" => &[
            [0x00, 0x20, 0x4D],
            [0x41, 0x4D, 0x6B],
            [0x7C, 0x7B, 0x78],
            [0xBC, 0xAF, 0x6F],
            [0xFF, 0xEA, 0x46],
        ],
        "ylorrd" | "heat" => &[
            [0x80, 0x00, 0x26],
            [0xE3, 0x1A, 0x1C],
            [0xFD, 0x8D, 0x3C],
            [0xFE, 0xD9, 0x76],
            [0xFF, 0xFF, 0xCC],
        ],
        "blues" => &[
            [0x08, 0x30, 0x6B],
            [0x21, 0x71, 0xB5],
            [0x6B, 0xAE, 0xD6],
            [0xC6, 0xDB, 0xEF],
            [0xF7, 0xFB, 0xFF],
        ],
        "rdbu" | "spectral" => &[
            [0x67, 0x00, 0x1F],
            [0xD6, 0x60, 0x4D],
            [0xF7, 0xF7, 0xF7],
            [0x43, 0x93, 0xC3],
            [0x05, 0x30, 0x61],
        ],
        "terrain" => &[
            [0x00, 0xA6, 0x00],
            [0x63, 0xC6, 0x00],
            [0xE6, 0xE6, 0x00],
            [0xEE, 0xB9, 0x9F],
            [0xF2, 0xF2, 0xF2],
        ],
        _ => {
            return Err(RookError::Runtime {
                message: format!("unknown hcl.colors palette '{palette}'"),
                span: None,
            });
        }
    };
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
        let c0 = slice_copy(stops, seg, [0, 0, 0]);
        let c1 = slice_copy(stops, seg.saturating_add(1), c0);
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
#[allow(clippy::too_many_lines)]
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
    let key: String = palette
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let raw_stops: &[[u8; 3]] = match key.as_str() {
        "okabeito" => &[
            [0x00, 0x00, 0x00],
            [0xE6, 0x9F, 0x00],
            [0x56, 0xB4, 0xE9],
            [0x00, 0x9E, 0x73],
            [0xF0, 0xE4, 0x42],
            [0x00, 0x72, 0xB2],
            [0xD5, 0x5E, 0x00],
            [0xCC, 0x79, 0xA7],
            [0x99, 0x99, 0x99],
        ],
        "r4" | "default" => &[
            [0x00, 0x00, 0x00],
            [0xDF, 0x53, 0x6B],
            [0x61, 0xD0, 0x4F],
            [0x22, 0x97, 0xE6],
            [0x28, 0xE2, 0xE5],
            [0xCD, 0x0B, 0xBC],
            [0xF5, 0xC7, 0x10],
            [0x9E, 0x9E, 0x9E],
        ],
        "r3" => &[
            [0x00, 0x00, 0x00],
            [0xFF, 0x00, 0x00],
            [0x00, 0xCD, 0x00],
            [0x00, 0x00, 0xFF],
            [0x00, 0xFF, 0xFF],
            [0xFF, 0x00, 0xFF],
            [0xFF, 0xFF, 0x00],
            [0xBE, 0xBE, 0xBE],
        ],
        "ggplot2" => &[
            [0xF8, 0x76, 0x6D],
            [0xCD, 0x96, 0x00],
            [0x7C, 0xAE, 0x00],
            [0x00, 0xBE, 0x67],
            [0x00, 0xBF, 0xC4],
            [0x00, 0xA9, 0xFF],
            [0xC7, 0x7C, 0xFF],
            [0xFF, 0x61, 0xCC],
        ],
        "dark2" => &[
            [0x1B, 0x9E, 0x77],
            [0xD9, 0x5F, 0x02],
            [0x75, 0x70, 0xB3],
            [0xE7, 0x29, 0x8A],
            [0x66, 0xA6, 0x1E],
            [0xE6, 0xAB, 0x02],
            [0xA6, 0x76, 0x1D],
            [0x66, 0x66, 0x66],
        ],
        "set1" => &[
            [0xE4, 0x1A, 0x1C],
            [0x37, 0x7E, 0xB8],
            [0x4D, 0xAF, 0x4A],
            [0x98, 0x4E, 0xA3],
            [0xFF, 0x7F, 0x00],
            [0xFF, 0xFF, 0x33],
            [0xA6, 0x56, 0x28],
            [0xF7, 0x81, 0xBF],
            [0x99, 0x99, 0x99],
        ],
        _ => {
            return Err(RookError::Runtime {
                message: format!("unknown qualitative palette '{palette}'"),
                span: None,
            });
        }
    };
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
            let [r, g, b] = slice_copy(
                raw_stops,
                i.checked_rem(raw_stops.len()).unwrap_or(0),
                [0, 0, 0],
            );
            ColorRgba8::new(r, g, b, a_u8)
        })
        .collect())
}

// =============================================================================
// 2. Stroke Styles, Font Metrics, `GraphicalParams` (`par`), & `ViewportTransform`
// =============================================================================

/// R stroke line-type (`lty = 0..6` or `"blank"`..`"twodash"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineType {
    /// Invisible stroke (`0` / `"blank"`).
    Blank,
    /// Continuous stroke (`1` / `"solid"`).
    Solid,
    /// Even dashes (`2` / `"dashed"`).
    Dashed,
    /// Dots (`3` / `"dotted"`).
    Dotted,
    /// Alternating dot and dash (`4` / `"dotdash"`).
    DotDash,
    /// Long dashes (`5` / `"longdash"`).
    LongDash,
    /// Alternating short and long dashes (`6` / `"twodash"`).
    TwoDash,
}

impl LineType {
    /// Resolves an integer R `lty` code (`0..=6`, cycling `1..=6` for `> 6`).
    ///
    /// # Arguments
    /// * `code` - Integer `lty` code.
    ///
    /// # Returns
    /// [`LineType`].
    #[must_use]
    pub const fn from_code(code: i32) -> Self {
        if code <= 0 {
            return Self::Blank;
        }
        match (code.saturating_sub(1)).rem_euclid(6) {
            0 => Self::Solid,
            1 => Self::Dashed,
            2 => Self::Dotted,
            3 => Self::DotDash,
            4 => Self::LongDash,
            _ => Self::TwoDash,
        }
    }

    /// Parses a named R `lty` string (`"blank"`, `"solid"`, `"dashed"`, `"dotted"`, `"dotdash"`, `"longdash"`, `"twodash"`).
    ///
    /// # Arguments
    /// * `name` - Line-type string.
    ///
    /// # Returns
    /// [`LineType`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `name` is unrecognized.
    pub fn from_name(name: &str) -> RookResult<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "blank" | "0" => Ok(Self::Blank),
            "solid" | "1" => Ok(Self::Solid),
            "dashed" | "2" => Ok(Self::Dashed),
            "dotted" | "3" => Ok(Self::Dotted),
            "dotdash" | "4" => Ok(Self::DotDash),
            "longdash" | "5" => Ok(Self::LongDash),
            "twodash" | "6" => Ok(Self::TwoDash),
            _ => Err(RookError::Runtime {
                message: format!("invalid line type '{name}'"),
                span: None,
            }),
        }
    }

    /// Canonical integer `lty` code (`0..=6`).
    ///
    /// # Returns
    /// Integer `lty` code.
    #[inline]
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::Blank => 0,
            Self::Solid => 1,
            Self::Dashed => 2,
            Self::Dotted => 3,
            Self::DotDash => 4,
            Self::LongDash => 5,
            Self::TwoDash => 6,
        }
    }

    /// Returns the `[on_pt, off_pt, ...]` dash array scaled by `lwd.max(0.5)`.
    ///
    /// # Arguments
    /// * `lwd` - Stroke width in points.
    ///
    /// # Returns
    /// Dash array in points (`empty` for `Solid` or `Blank`).
    #[must_use]
    pub fn dash_pattern_pt(self, lwd: f64) -> Vec<f64> {
        let w = lwd.max(0.5);
        match self {
            Self::Blank | Self::Solid => Vec::new(),
            Self::Dashed => vec![4.0 * w, 4.0 * w],
            Self::Dotted => vec![1.0 * w, 3.0 * w],
            Self::DotDash => vec![1.0 * w, 3.0 * w, 4.0 * w, 3.0 * w],
            Self::LongDash => vec![7.0 * w, 3.0 * w],
            Self::TwoDash => vec![2.0 * w, 2.0 * w, 6.0 * w, 2.0 * w],
        }
    }
}

/// R line-cap style (`lend = 0..2` or `"round"` / `"butt"` / `"square"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineEnd {
    /// Rounded cap (`0` / `"round"`).
    Round,
    /// Butt cap (`1` / `"butt"`).
    Butt,
    /// Projecting square cap (`2` / `"square"`).
    Square,
}

impl LineEnd {
    /// Parses a `LineEnd` from an integer code (`0..=2`).
    ///
    /// # Arguments
    /// * `code` - Integer `lend` code.
    ///
    /// # Returns
    /// [`LineEnd`].
    #[inline]
    #[must_use]
    pub const fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Butt,
            2 => Self::Square,
            _ => Self::Round,
        }
    }

    /// Parses a `LineEnd` from `"round"`, `"butt"`, or `"square"`.
    ///
    /// # Arguments
    /// * `s` - Cap name.
    ///
    /// # Returns
    /// [`LineEnd`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid name.
    pub fn from_name(s: &str) -> RookResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "round" | "0" => Ok(Self::Round),
            "butt" | "1" => Ok(Self::Butt),
            "square" | "2" => Ok(Self::Square),
            _ => Err(RookError::Runtime {
                message: format!("invalid 'lend' specification '{s}'"),
                span: None,
            }),
        }
    }
}

/// R line-join style (`ljoin = 0..2` or `"round"` / `"mitre"` / `"bevel"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LineJoin {
    /// Rounded join (`0` / `"round"`).
    Round,
    /// Sharp mitre join (`1` / `"mitre"`).
    Mitre,
    /// Flat bevel join (`2` / `"bevel"`).
    Bevel,
}

impl LineJoin {
    /// Parses a `LineJoin` from an integer code (`0..=2`).
    ///
    /// # Arguments
    /// * `code` - Integer `ljoin` code.
    ///
    /// # Returns
    /// [`LineJoin`].
    #[inline]
    #[must_use]
    pub const fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Mitre,
            2 => Self::Bevel,
            _ => Self::Round,
        }
    }

    /// Parses a `LineJoin` from `"round"`, `"mitre"`, or `"bevel"`.
    ///
    /// # Arguments
    /// * `s` - Join name.
    ///
    /// # Returns
    /// [`LineJoin`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid name.
    pub fn from_name(s: &str) -> RookResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "round" | "0" => Ok(Self::Round),
            "mitre" | "miter" | "1" => Ok(Self::Mitre),
            "bevel" | "2" => Ok(Self::Bevel),
            _ => Err(RookError::Runtime {
                message: format!("invalid 'ljoin' specification '{s}'"),
                span: None,
            }),
        }
    }
}

/// R font face code (`font = 1..5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    /// Regular upright (`1`).
    Plain,
    /// Bold upright (`2`).
    Bold,
    /// Italic / oblique (`3`).
    Italic,
    /// Bold italic / oblique (`4`).
    BoldItalic,
    /// Mathematical Symbol face (`5`).
    Symbol,
}

impl FontFace {
    /// Converts an R integer `font` code (`1..=5`) into [`FontFace`].
    ///
    /// # Arguments
    /// * `code` - R integer font face (`1..=5`).
    ///
    /// # Returns
    /// [`FontFace`].
    #[inline]
    #[must_use]
    pub const fn from_code(code: i32) -> Self {
        match code {
            2 => Self::Bold,
            3 => Self::Italic,
            4 => Self::BoldItalic,
            5 => Self::Symbol,
            _ => Self::Plain,
        }
    }

    /// Returns the integer `font` code (`1..=5`).
    ///
    /// # Returns
    /// `1..=5`.
    #[inline]
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::Plain => 1,
            Self::Bold => 2,
            Self::Italic => 3,
            Self::BoldItalic => 4,
            Self::Symbol => 5,
        }
    }
}

/// Estimates clean-room proportional/monospace text width in points (`1/72` inch) using deterministic
/// Type1 Helvetica / Courier / Times per-character advance units (`1/1000` em).
///
/// # Arguments
/// * `text` - UTF-8 text span.
/// * `font_size_pt` - Effective font size in points (`ps * cex`).
/// * `face` - [`FontFace`].
/// * `family` - Font family (`"sans"`, `"serif"`, `"mono"`, or `""`).
///
/// # Returns
/// Width in `PostScript` points (`>= 0.0`).
#[must_use]
pub fn measure_text_width_pt(text: &str, font_size_pt: f64, face: FontFace, family: &str) -> f64 {
    let size = font_size_pt.max(0.0);
    let is_mono = family.eq_ignore_ascii_case("mono") || family.eq_ignore_ascii_case("courier");
    let bold_bonus = match face {
        FontFace::Bold | FontFace::BoldItalic => 1.05,
        FontFace::Plain | FontFace::Italic | FontFace::Symbol => 1.0,
    };
    let mut milli_em: u64 = 0;
    for ch in text.chars() {
        let w: u64 = if is_mono {
            600
        } else {
            match ch {
                ' ' | '!' | '\'' | ',' | '.' | ':' | ';' | 'I' | 'i' | 'j' | 'l' | '|' => 278,
                '(' | ')' | '[' | ']' | '{' | '}' | '-' | '`' | '"' | 'f' | 'r' | 't' => 333,
                's' | 'c' | 'k' | 'v' | 'x' | 'y' | 'z' | 'J' => 500,
                'm' | 'w' | 'M' => 833,
                'W' | '@' | '%' => 944,
                'A'..='Z' => 667,
                _ => 556,
            }
        };
        milli_em = milli_em.saturating_add(w);
    }
    let em_count = f64::from(u32::try_from(milli_em).unwrap_or(u32::MAX)) / 1000.0;
    em_count * size * bold_bonus
}

/// Complete base `graphics::par(...)` state attached to each open graphics device.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq)]
pub struct GraphicalParams {
    /// Background color (`bg`).
    pub bg: ColorRgba8,
    /// Foreground / box / tick color (`fg`).
    pub fg: ColorRgba8,
    /// Primary plotting color (`col`).
    pub col: ColorRgba8,
    /// Axis tick label color (`col.axis`).
    pub col_axis: ColorRgba8,
    /// Axis title color (`col.lab`).
    pub col_lab: ColorRgba8,
    /// Main title color (`col.main`).
    pub col_main: ColorRgba8,
    /// Subtitle color (`col.sub`).
    pub col_sub: ColorRgba8,
    /// Base character expansion (`cex`).
    pub cex: f64,
    /// Axis tick label expansion (`cex.axis`).
    pub cex_axis: f64,
    /// Axis title expansion (`cex.lab`).
    pub cex_lab: f64,
    /// Main title expansion (`cex.main`).
    pub cex_main: f64,
    /// Subtitle expansion (`cex.sub`).
    pub cex_sub: f64,
    /// Stroke line width (`lwd`).
    pub lwd: f64,
    /// Stroke line type (`lty`).
    pub lty: LineType,
    /// Stroke line cap (`lend`).
    pub lend: LineEnd,
    /// Stroke line join (`ljoin`).
    pub ljoin: LineJoin,
    /// Plotting symbol code (`pch`, `0..=25` or ASCII char code).
    pub pch: i32,
    /// Primary text font face (`font`).
    pub font: FontFace,
    /// Axis label font face (`font.axis`).
    pub font_axis: FontFace,
    /// Axis title font face (`font.lab`).
    pub font_lab: FontFace,
    /// Main title font face (`font.main`).
    pub font_main: FontFace,
    /// Subtitle font face (`font.sub`).
    pub font_sub: FontFace,
    /// Base pointsize (`ps`, default `12.0`).
    pub ps: f64,
    /// Font family (`family`, `""` / `"sans"` / `"serif"` / `"mono"`).
    pub family: String,
    /// Inner margins in margin lines `[bottom, left, top, right]` (`mar`).
    pub mar: [f64; 4],
    /// Outer margins in margin lines `[bottom, left, top, right]` (`oma`).
    pub oma: [f64; 4],
    /// Multi-figure grid dimensions `[nrow, ncol]` (`mfrow` / `mfcol`).
    pub mfgrid: [usize; 2],
    /// `true` when `mfrow` advances row-major, `false` when `mfcol` advances column-major.
    pub mf_by_row: bool,
    /// Next 0-based cell slot inside `mfgrid` (`0 .. nrow * ncol`).
    pub mf_next_cell: usize,
    /// Active figure box `[x0, x1, y0, y1]` in normalized device `[0, 1]` coordinates (`fig`).
    pub fig: [f64; 4],
    /// Active plot region `[x0, x1, y0, y1]` in normalized device `[0, 1]` coordinates (`plt`).
    pub plt: [f64; 4],
    /// User data window `[x0, x1, y0, y1]` (`usr`).
    pub usr: [f64; 4],
    /// Logarithmic x-axis flag (`xlog`).
    pub xlog: bool,
    /// Logarithmic y-axis flag (`ylog`).
    pub ylog: bool,
    /// Axis label orientation (`las`: `0` parallel, `1` horizontal, `2` perpendicular, `3` vertical).
    pub las: i32,
    /// Horizontal text justification (`adj`, default `0.5`).
    pub adj: f64,
    /// String rotation in degrees (`srt`, default `0.0`).
    pub srt: f64,
    /// Clipping mode (`xpd`: `None` = `NA` device clip, `Some(false)` = plot clip, `Some(true)` = figure clip).
    pub xpd: Option<bool>,
    /// Plot region shape (`pty`: `'m'` maximal, `'s'` square).
    pub pty: char,
    /// Box type around plot (`bty`: `'o'`, `'l'`, `'7'`, `'c'`, `'u'`, `']'`, `'n'`).
    pub bty: char,
    /// Tick length in margin-line fractions (`tcl`, default `-0.5`).
    pub tcl: f64,
    /// Margin line positions `[title, labels, axis_line]` (`mgp`, default `[3.0, 1.0, 0.0]`).
    pub mgp: [f64; 3],
    /// Draw default annotations (`ann`, default `true`).
    pub ann: bool,
    /// X-axis interval calculation style (`xaxs`: `'r'` 4% extended, `'i'` exact).
    pub xaxs: char,
    /// Y-axis interval calculation style (`yaxs`: `'r'` 4% extended, `'i'` exact).
    pub yaxs: char,
    /// Overlay next `plot.new()` without clearing current page (`new`, default `false`).
    pub new_overlay: bool,
}

impl GraphicalParams {
    /// Creates standard R 4.6 default `par()` values for `(pointsize, bg)`.
    ///
    /// # Arguments
    /// * `pointsize` - Base font size in points (`12.0` default).
    /// * `bg` - Device background color.
    ///
    /// # Returns
    /// Initialized [`GraphicalParams`].
    #[must_use]
    pub const fn with_defaults(pointsize: f64, bg: ColorRgba8) -> Self {
        Self {
            bg,
            fg: ColorRgba8::BLACK,
            col: ColorRgba8::BLACK,
            col_axis: ColorRgba8::BLACK,
            col_lab: ColorRgba8::BLACK,
            col_main: ColorRgba8::BLACK,
            col_sub: ColorRgba8::BLACK,
            cex: 1.0,
            cex_axis: 1.0,
            cex_lab: 1.0,
            cex_main: 1.2,
            cex_sub: 1.0,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
            pch: 1,
            font: FontFace::Plain,
            font_axis: FontFace::Plain,
            font_lab: FontFace::Plain,
            font_main: FontFace::Bold,
            font_sub: FontFace::Plain,
            ps: pointsize.max(1.0),
            family: String::new(),
            mar: [5.1, 4.1, 4.1, 2.1],
            oma: [0.0, 0.0, 0.0, 0.0],
            mfgrid: [1, 1],
            mf_by_row: true,
            mf_next_cell: 0,
            fig: [0.0, 1.0, 0.0, 1.0],
            plt: [0.12, 0.94, 0.14, 0.88],
            usr: [0.0, 1.0, 0.0, 1.0],
            xlog: false,
            ylog: false,
            las: 0,
            adj: 0.5,
            srt: 0.0,
            xpd: Some(false),
            pty: 'm',
            bty: 'o',
            tcl: -0.5,
            mgp: [3.0, 1.0, 0.0],
            ann: true,
            xaxs: 'r',
            yaxs: 'r',
            new_overlay: false,
        }
    }

    /// Margin line height in device points (`1.2 * ps * cex`, matching R's `cin[2]`).
    ///
    /// # Returns
    /// Line spacing in points.
    #[inline]
    #[must_use]
    pub fn line_height_pt(&self) -> f64 {
        (1.2 * self.ps * self.cex).max(1.0)
    }

    /// Recomputes `self.plt` inside `self.fig` for a device of `(page_width_pt, page_height_pt)` points.
    ///
    /// # Arguments
    /// * `page_width_pt` - Total device width in points.
    /// * `page_height_pt` - Total device height in points.
    pub fn recompute_plt_from_margins(&mut self, page_width_pt: f64, page_height_pt: f64) {
        let w = page_width_pt.max(1.0);
        let h = page_height_pt.max(1.0);
        let lh = self.line_height_pt();
        let oma_b = (self.oma[0] * lh) / h;
        let oma_l = (self.oma[1] * lh) / w;
        let oma_t = (self.oma[2] * lh) / h;
        let oma_r = (self.oma[3] * lh) / w;

        let fx0 = oma_l + self.fig[0] * (1.0 - oma_l - oma_r);
        let fx1 = oma_l + self.fig[1] * (1.0 - oma_l - oma_r);
        let fy0 = oma_b + self.fig[2] * (1.0 - oma_b - oma_t);
        let fy1 = oma_b + self.fig[3] * (1.0 - oma_b - oma_t);

        let scale_mf = if self.mfgrid[0].saturating_mul(self.mfgrid[1]) >= 3 {
            0.66
        } else if self.mfgrid[0].saturating_mul(self.mfgrid[1]) == 2 {
            0.83
        } else {
            1.0
        };
        let eff_lh = lh * scale_mf;
        let mut px0 = fx0 + (self.mar[1] * eff_lh) / w;
        let mut px1 = fx1 - (self.mar[3] * eff_lh) / w;
        let mut py0 = fy0 + (self.mar[0] * eff_lh) / h;
        let mut py1 = fy1 - (self.mar[2] * eff_lh) / h;

        if px1 <= px0 + 0.02 {
            let mid = f64::midpoint(fx0, fx1);
            px0 = (mid - 0.35 * (fx1 - fx0)).clamp(0.01, 0.98);
            px1 = (mid + 0.35 * (fx1 - fx0)).clamp(px0 + 0.01, 0.99);
        }
        if py1 <= py0 + 0.02 {
            let mid = f64::midpoint(fy0, fy1);
            py0 = (mid - 0.35 * (fy1 - fy0)).clamp(0.01, 0.98);
            py1 = (mid + 0.35 * (fy1 - fy0)).clamp(py0 + 0.01, 0.99);
        }
        if self.pty == 's' {
            let plot_width_pt = (px1 - px0) * w;
            let plot_height_pt = (py1 - py0) * h;
            let side = plot_width_pt.min(plot_height_pt);
            let cx = f64::midpoint(px0, px1);
            let cy = f64::midpoint(py0, py1);
            px0 = cx - 0.5 * (side / w);
            px1 = cx + 0.5 * (side / w);
            py0 = cy - 0.5 * (side / h);
            py1 = cy + 0.5 * (side / h);
        }
        self.plt = [px0, px1, py0, py1];
    }
}

/// Supported `grid::unit` and base coordinate unit systems.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoordUnit {
    /// Normalized parent coordinates (`[0, 1]`, `"npc"`).
    Npc,
    /// Viewport user / data scale (`"native"`).
    Native,
    /// Physical inches (`72 pt`, `"inches"` / `"in"`).
    Inches,
    /// Physical centimeters (`72 / 2.54 pt`, `"cm"`).
    Cm,
    /// Physical millimeters (`72 / 25.4 pt`, `"mm"`).
    Mm,
    /// `PostScript` points (`1/72` inch, `"pt"` / `"points"` / `"bigpts"`).
    Pt,
    /// Margin/text line multiples (`"lines"`).
    Lines,
    /// Square normalized parent coordinates (`min(vp_width, vp_height)`, `"snpc"`).
    Snpc,
    /// Nominal character `em` height (`"char"`).
    Char,
    /// Width of an associated string (`"strwidth"`).
    StrWidth,
    /// Height of an associated string (`"strheight"`).
    StrHeight,
}

impl CoordUnit {
    /// Parses an R `grid::unit` unit name string into a [`CoordUnit`].
    ///
    /// # Arguments
    /// * `unit_str` - Unit string (`"npc"`, `"native"`, `"inches"`, `"cm"`, `"mm"`, `"pt"`, `"lines"`, `"snpc"`, `"char"`, `"strwidth"`, `"strheight"`).
    ///
    /// # Returns
    /// Parsed [`CoordUnit`].
    ///
    /// # Errors
    /// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if `unit_str` is unknown.
    pub fn from_unit_str(unit_str: &str) -> RookResult<Self> {
        match unit_str.trim().to_ascii_lowercase().as_str() {
            "npc" => Ok(Self::Npc),
            "native" => Ok(Self::Native),
            "inches" | "in" | "inch" => Ok(Self::Inches),
            "cm" => Ok(Self::Cm),
            "mm" => Ok(Self::Mm),
            "pt" | "pts" | "points" | "bigpts" => Ok(Self::Pt),
            "lines" | "line" => Ok(Self::Lines),
            "snpc" => Ok(Self::Snpc),
            "char" => Ok(Self::Char),
            "strwidth" => Ok(Self::StrWidth),
            "strheight" => Ok(Self::StrHeight),
            other => Err(RookError::GraphicsViewportInvalid {
                detail: format!("unknown coordinate unit '{other}'"),
            }),
        }
    }

    /// Canonical unit string name.
    ///
    /// # Returns
    /// Static unit string.
    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Npc => "npc",
            Self::Native => "native",
            Self::Inches => "inches",
            Self::Cm => "cm",
            Self::Mm => "mm",
            Self::Pt => "pt",
            Self::Lines => "lines",
            Self::Snpc => "snpc",
            Self::Char => "char",
            Self::StrWidth => "strwidth",
            Self::StrHeight => "strheight",
        }
    }
}

/// Composable `grid::unit` coordinate value (supporting `unit.c`, `+`, `-`, `min`, `max`).
#[derive(Debug, Clone, PartialEq)]
pub enum UnitExpr {
    /// Single value in `unit` with optional string payload (for `strwidth` / `strheight`).
    Scalar {
        /// Numeric multiplier/coordinate.
        value: f64,
        /// Coordinate unit.
        unit: CoordUnit,
        /// Associated text payload when `unit` is `StrWidth` or `StrHeight`.
        data_str: Option<String>,
    },
    /// Sum of two unit expressions (`u1 + u2`).
    Add(
        /// Left summand.
        Box<Self>,
        /// Right summand.
        Box<Self>,
    ),
    /// Difference of two unit expressions (`u1 - u2`).
    Sub(
        /// Minuend.
        Box<Self>,
        /// Subtrahend.
        Box<Self>,
    ),
    /// Minimum across unit expressions (`unit.pmin` / `min`).
    Min(
        /// Candidate operands.
        Vec<Self>,
    ),
    /// Maximum across unit expressions (`unit.pmax` / `max`).
    Max(
        /// Candidate operands.
        Vec<Self>,
    ),
}

impl UnitExpr {
    /// Constructs a [`UnitExpr::Scalar`].
    ///
    /// # Arguments
    /// * `value` - Numeric coordinate.
    /// * `unit` - [`CoordUnit`].
    ///
    /// # Returns
    /// [`UnitExpr::Scalar`].
    #[inline]
    #[must_use]
    pub const fn scalar(value: f64, unit: CoordUnit) -> Self {
        Self::Scalar {
            value,
            unit,
            data_str: None,
        }
    }
}

/// Validated affine viewport transform mapping [`CoordUnit`] coordinates into device points.
///
/// Device coordinates place `(0, 0)` at top-left (`x` right, `y` down); inside the viewport,
/// `npc` `(0, 0)` is bottom-left and `(1, 1)` is top-right per R conventions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportTransform {
    /// Left edge of the viewport in device points.
    pub left_pt: f64,
    /// Top edge of the viewport in device points.
    pub top_pt: f64,
    /// Width of the viewport in device points (`> 0`).
    pub width_pt: f64,
    /// Height of the viewport in device points (`> 0`).
    pub height_pt: f64,
    /// Native X-axis range `[x0, x1]` (`x0 != x1`).
    pub xscale: [f64; 2],
    /// Native Y-axis range `[y0, y1]` (`y0 != y1`).
    pub yscale: [f64; 2],
    /// Whether native X coordinates are log10-transformed (`par("xlog")`).
    pub xlog: bool,
    /// Whether native Y coordinates are log10-transformed (`par("ylog")`).
    pub ylog: bool,
    /// Current font size in points (`ps * cex`) for `char` / `strwidth` / `strheight`.
    pub font_size_pt: f64,
    /// Current line spacing in points (`1.2 * font_size_pt`) for `lines`.
    pub line_height_pt: f64,
}

impl ViewportTransform {
    /// Constructs and validates a [`ViewportTransform`].
    ///
    /// # Arguments
    /// * `left_pt` - Left edge in device points.
    /// * `top_pt` - Top edge in device points.
    /// * `width_pt` - Viewport width in device points (`> 0`).
    /// * `height_pt` - Viewport height in device points (`> 0`).
    /// * `xscale` - Native X limits `[x0, x1]`.
    /// * `yscale` - Native Y limits `[y0, y1]`.
    /// * `font_size_pt` - Font size in points (`> 0`).
    /// * `line_height_pt` - Line height in points (`> 0`).
    ///
    /// # Returns
    /// Validated [`ViewportTransform`].
    ///
    /// # Errors
    /// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if dimensions or scales are non-finite or degenerate.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        left_pt: f64,
        top_pt: f64,
        width_pt: f64,
        height_pt: f64,
        xscale: [f64; 2],
        yscale: [f64; 2],
        font_size_pt: f64,
        line_height_pt: f64,
    ) -> RookResult<Self> {
        if ![left_pt, top_pt, width_pt, height_pt]
            .iter()
            .all(|v| v.is_finite())
            || width_pt <= 0.0
            || height_pt <= 0.0
        {
            return Err(RookError::GraphicsViewportInvalid {
                detail: format!(
                    "viewport dimensions must be finite and positive (got {width_pt} x {height_pt} at ({left_pt}, {top_pt}))"
                ),
            });
        }
        if ![xscale[0], xscale[1], yscale[0], yscale[1]]
            .iter()
            .all(|v| v.is_finite())
            || (xscale[1] - xscale[0]).abs() <= f64::EPSILON
            || (yscale[1] - yscale[0]).abs() <= f64::EPSILON
        {
            return Err(RookError::GraphicsViewportInvalid {
                detail: format!(
                    "viewport native scales must be finite and non-degenerate (xscale={xscale:?}, yscale={yscale:?})"
                ),
            });
        }
        Ok(Self {
            left_pt,
            top_pt,
            width_pt,
            height_pt,
            xscale,
            yscale,
            xlog: false,
            ylog: false,
            font_size_pt: font_size_pt.max(1.0),
            line_height_pt: line_height_pt.max(1.0),
        })
    }

    /// Builds the active base-plot [`ViewportTransform`] from device `(page_width_pt, page_height_pt)` and [`GraphicalParams`].
    ///
    /// # Arguments
    /// * `page_width_pt` - Total device width in points.
    /// * `page_height_pt` - Total device height in points.
    /// * `par` - Active [`GraphicalParams`].
    ///
    /// # Returns
    /// Validated [`ViewportTransform`] covering `par.plt` with `par.usr` native scales.
    ///
    /// # Errors
    /// Propagates [`RookError::GraphicsViewportInvalid`].
    pub fn from_base_par(
        page_width_pt: f64,
        page_height_pt: f64,
        par: &GraphicalParams,
    ) -> RookResult<Self> {
        let left_pt = par.plt[0] * page_width_pt;
        let right_pt = par.plt[1] * page_width_pt;
        let top_pt = (1.0 - par.plt[3]) * page_height_pt;
        let bottom_pt = (1.0 - par.plt[2]) * page_height_pt;
        let mut vp = Self::new(
            left_pt,
            top_pt,
            right_pt - left_pt,
            bottom_pt - top_pt,
            [par.usr[0], par.usr[1]],
            [par.usr[2], par.usr[3]],
            par.ps * par.cex,
            par.line_height_pt(),
        )?;
        vp.xlog = par.xlog;
        vp.ylog = par.ylog;
        Ok(vp)
    }

    /// Converts a length/extent [`UnitExpr`] along the horizontal (`is_x = true`) or vertical (`is_x = false`) axis into points.
    ///
    /// # Arguments
    /// * `expr` - Unit expression.
    /// * `is_x` - `true` for horizontal extent, `false` for vertical extent.
    ///
    /// # Returns
    /// Extent in `PostScript` points.
    #[must_use]
    pub fn resolve_extent_pt(&self, expr: &UnitExpr, is_x: bool) -> f64 {
        match expr {
            UnitExpr::Scalar {
                value,
                unit,
                data_str,
            } => {
                let axis_span = if is_x { self.width_pt } else { self.height_pt };
                let native_span = if is_x {
                    self.xscale[1] - self.xscale[0]
                } else {
                    self.yscale[1] - self.yscale[0]
                };
                match unit {
                    CoordUnit::Npc => *value * axis_span,
                    CoordUnit::Native => (*value / native_span) * axis_span,
                    CoordUnit::Inches => *value * PT_PER_INCH,
                    CoordUnit::Cm => (*value / CM_PER_INCH) * PT_PER_INCH,
                    CoordUnit::Mm => (*value / MM_PER_INCH) * PT_PER_INCH,
                    CoordUnit::Pt => *value,
                    CoordUnit::Lines => *value * self.line_height_pt,
                    CoordUnit::Snpc => *value * self.width_pt.min(self.height_pt),
                    CoordUnit::Char | CoordUnit::StrHeight => *value * self.font_size_pt,
                    CoordUnit::StrWidth => {
                        let s = data_str.as_deref().unwrap_or("M");
                        *value * measure_text_width_pt(s, self.font_size_pt, FontFace::Plain, "")
                    }
                }
            }
            UnitExpr::Add(a, b) => {
                self.resolve_extent_pt(a, is_x) + self.resolve_extent_pt(b, is_x)
            }
            UnitExpr::Sub(a, b) => {
                self.resolve_extent_pt(a, is_x) - self.resolve_extent_pt(b, is_x)
            }
            UnitExpr::Min(items) => items
                .iter()
                .map(|u| self.resolve_extent_pt(u, is_x))
                .fold(f64::INFINITY, f64::min),
            UnitExpr::Max(items) => items
                .iter()
                .map(|u| self.resolve_extent_pt(u, is_x))
                .fold(f64::NEG_INFINITY, f64::max),
        }
    }

    /// Maps a position [`UnitExpr`] along X into an absolute device X coordinate in points.
    ///
    /// # Arguments
    /// * `expr` - Horizontal position unit expression.
    ///
    /// # Returns
    /// Device X coordinate in points.
    #[must_use]
    pub fn resolve_pos_x_pt(&self, expr: &UnitExpr) -> f64 {
        if let UnitExpr::Scalar {
            value,
            unit: CoordUnit::Native,
            ..
        } = expr
        {
            return self.native_x_to_pt(*value);
        }
        self.left_pt + self.resolve_extent_pt(expr, true)
    }

    /// Maps a position [`UnitExpr`] along Y (growing upward from bottom-left of viewport!) into an absolute device Y coordinate in points.
    ///
    /// # Arguments
    /// * `expr` - Vertical position unit expression.
    ///
    /// # Returns
    /// Device Y coordinate in points (top-down device space).
    #[must_use]
    pub fn resolve_pos_y_pt(&self, expr: &UnitExpr) -> f64 {
        if let UnitExpr::Scalar {
            value,
            unit: CoordUnit::Native,
            ..
        } = expr
        {
            return self.native_y_to_pt(*value);
        }
        (self.top_pt + self.height_pt) - self.resolve_extent_pt(expr, false)
    }

    /// Maps a user/native `x` data value into device `x_pt` (applying `log10` when `self.xlog` is `true`).
    ///
    /// # Arguments
    /// * `x` - Data X coordinate.
    ///
    /// # Returns
    /// Device X coordinate in points (`NaN` if `xlog && x <= 0`).
    #[inline]
    #[must_use]
    pub fn native_x_to_pt(&self, x: f64) -> f64 {
        let xv = if self.xlog {
            if x <= 0.0 {
                return f64::NAN;
            }
            x.log10()
        } else {
            x
        };
        let t = (xv - self.xscale[0]) / (self.xscale[1] - self.xscale[0]);
        self.left_pt + t * self.width_pt
    }

    /// Maps a user/native `y` data value into device `y_pt` (applying `log10` when `self.ylog` is `true`).
    ///
    /// # Arguments
    /// * `y` - Data Y coordinate.
    ///
    /// # Returns
    /// Device Y coordinate in points (`NaN` if `ylog && y <= 0`).
    #[inline]
    #[must_use]
    pub fn native_y_to_pt(&self, y: f64) -> f64 {
        let yv = if self.ylog {
            if y <= 0.0 {
                return f64::NAN;
            }
            y.log10()
        } else {
            y
        };
        let t = (yv - self.yscale[0]) / (self.yscale[1] - self.yscale[0]);
        (self.top_pt + self.height_pt) - t * self.height_pt
    }
}

// =============================================================================
// 3. Clean-Room `plotmath` (`MathExpr`) AST & Deterministic Layout Engine
// =============================================================================

/// Clean-room mathematical annotation (`plotmath`) expression tree for R `expression(...)` labels.
#[derive(Debug, Clone, PartialEq)]
pub enum MathExpr {
    /// Upright text or numeric token.
    Plain(
        /// Token text.
        String,
    ),
    /// Italic mathematical variable (`x`, `theta`, `italic(...)`).
    Italic(
        /// Variable text.
        String,
    ),
    /// Bold mathematical token (`bold(...)`).
    Bold(
        /// Bold text.
        String,
    ),
    /// Mathematical/Greek symbol (`alpha` -> `\u{03B1}`, `sum` -> `\u{2211}`, `+-` -> `\u{00B1}`).
    Symbol(
        /// Unicode symbol glyph string.
        String,
    ),
    /// Horizontal concatenation (`a + b`, `paste(...)`).
    Row(
        /// Ordered child expressions.
        Vec<Self>,
    ),
    /// Superscript (`base ^ sup`).
    Sup(
        /// Base expression.
        Box<Self>,
        /// Superscript expression.
        Box<Self>,
    ),
    /// Subscript (`base [ sub ]`).
    Sub(
        /// Base expression.
        Box<Self>,
        /// Subscript expression.
        Box<Self>,
    ),
    /// Stacked fraction (`frac(num, den)`).
    Frac(
        /// Numerator expression.
        Box<Self>,
        /// Denominator expression.
        Box<Self>,
    ),
    /// Radical square-root (`sqrt(body)`).
    Sqrt(
        /// Radicand expression.
        Box<Self>,
    ),
    /// Over-accented expression (`hat(x)`, `bar(x)`, `tilde(x)`).
    Accent {
        /// Accent glyph (`"^"`, `"~"`, `"\u{00AF}"`).
        accent: String,
        /// Base expression.
        body: Box<Self>,
    },
}

/// Positioned glyph span emitted by [`layout_math_expr`].
#[derive(Debug, Clone, PartialEq)]
pub struct MathPositionedSpan {
    /// Relative X offset from expression origin in points.
    pub dx_pt: f64,
    /// Relative baseline Y offset from expression baseline in points (negative = up).
    pub dy_pt: f64,
    /// UTF-8 glyph text.
    pub text: String,
    /// Font size in points.
    pub font_size_pt: f64,
    /// Font face (`Plain`, `Italic`, `Bold`, `Symbol`).
    pub face: FontFace,
}

/// Positioned vector rule/segment (fraction bar, overbar, radical sign) emitted by [`layout_math_expr`].
#[derive(Debug, Clone, PartialEq)]
pub struct MathRuleSegment {
    /// Polyline points `[(dx_pt, dy_pt), ...]` relative to expression origin.
    pub points: Vec<(f64, f64)>,
    /// Stroke width in points.
    pub lwd_pt: f64,
}

/// Complete measured & positioned `plotmath` box ready for SVG, PDF, PNG, or `Canvas2D` emission.
#[derive(Debug, Clone, PartialEq)]
pub struct MathBoxLayout {
    /// Total advance width in points.
    pub width_pt: f64,
    /// Ascent above baseline in points (`>= 0`).
    pub ascent_pt: f64,
    /// Descent below baseline in points (`>= 0`).
    pub descent_pt: f64,
    /// Positioned text spans.
    pub spans: Vec<MathPositionedSpan>,
    /// Positioned fraction/radical vector strokes.
    pub rules: Vec<MathRuleSegment>,
}

/// Maps R `plotmath` Greek/operator identifier names (`"alpha"`, `"beta"`, `"pi"`, `"infty"`, `"pm"`, `"sum"`, `"int"`) to Unicode glyphs.
///
/// # Arguments
/// * `ident` - R symbol identifier.
///
/// # Returns
/// `Some(unicode_str)` when `ident` is a named `plotmath` symbol, otherwise `None`.
#[must_use]
pub fn lookup_plotmath_symbol(ident: &str) -> Option<&'static str> {
    match ident {
        "alpha" => Some("\u{03B1}"),
        "beta" => Some("\u{03B2}"),
        "gamma" => Some("\u{03B3}"),
        "delta" => Some("\u{03B4}"),
        "epsilon" => Some("\u{03B5}"),
        "theta" => Some("\u{03B8}"),
        "lambda" => Some("\u{03BB}"),
        "mu" => Some("\u{03BC}"),
        "pi" => Some("\u{03C0}"),
        "rho" => Some("\u{03C1}"),
        "sigma" => Some("\u{03C3}"),
        "tau" => Some("\u{03C4}"),
        "phi" => Some("\u{03C6}"),
        "chi" => Some("\u{03C7}"),
        "psi" => Some("\u{03C8}"),
        "omega" => Some("\u{03C9}"),
        "Gamma" => Some("\u{0393}"),
        "Delta" => Some("\u{0394}"),
        "Theta" => Some("\u{0398}"),
        "Lambda" => Some("\u{039B}"),
        "Pi" => Some("\u{03A0}"),
        "Sigma" => Some("\u{03A3}"),
        "Omega" => Some("\u{03A9}"),
        "infty" => Some("\u{221E}"),
        "sum" => Some("\u{2211}"),
        "prod" => Some("\u{220F}"),
        "integral" => Some("\u{222B}"),
        "partialdiff" => Some("\u{2202}"),
        "pm" | "+-" => Some("\u{00B1}"),
        "times" | "%*%" => Some("\u{00D7}"),
        "cdot" | "%.%" => Some("\u{00B7}"),
        "leq" | "<=" => Some("\u{2264}"),
        "geq" | ">=" => Some("\u{2265}"),
        "neq" | "!=" => Some("\u{2260}"),
        "approx" | "%~~%" => Some("\u{2248}"),
        "rightarrow" | "%->%" => Some("\u{2192}"),
        _ => None,
    }
}

/// Recursively lays out a [`MathExpr`] at `font_size_pt` into relative spans and vector rules.
///
/// # Arguments
/// * `expr` - Plotmath expression node.
/// * `font_size_pt` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn layout_math_expr(expr: &MathExpr, font_size_pt: f64) -> MathBoxLayout {
    let sz = font_size_pt.max(1.0);
    let shift_box = |b: MathBoxLayout,
                     dx: f64,
                     dy: f64,
                     spans: &mut Vec<MathPositionedSpan>,
                     rules: &mut Vec<MathRuleSegment>| {
        for mut sp in b.spans {
            sp.dx_pt += dx;
            sp.dy_pt += dy;
            spans.push(sp);
        }
        for mut rl in b.rules {
            for pt in &mut rl.points {
                pt.0 += dx;
                pt.1 += dy;
            }
            rules.push(rl);
        }
    };

    match expr {
        MathExpr::Plain(s) => leaf_math_span(s, sz, FontFace::Plain),
        MathExpr::Italic(s) => leaf_math_span(s, sz, FontFace::Italic),
        MathExpr::Bold(s) => leaf_math_span(s, sz, FontFace::Bold),
        MathExpr::Symbol(s) => leaf_math_span(s, sz, FontFace::Symbol),
        MathExpr::Row(items) => {
            let mut cursor_x = 0.0_f64;
            let mut asc = 0.75 * sz;
            let mut desc = 0.22 * sz;
            let mut spans = Vec::new();
            let mut rules = Vec::new();
            for item in items {
                let sub = layout_math_expr(item, sz);
                asc = asc.max(sub.ascent_pt);
                desc = desc.max(sub.descent_pt);
                let w = sub.width_pt;
                shift_box(sub, cursor_x, 0.0, &mut spans, &mut rules);
                cursor_x += w;
            }
            MathBoxLayout {
                width_pt: cursor_x,
                ascent_pt: asc,
                descent_pt: desc,
                spans,
                rules,
            }
        }
        MathExpr::Sup(base, sup) => {
            let b_box = layout_math_expr(base, sz);
            let s_box = layout_math_expr(sup, sz * 0.72);
            let sup_dy = -(b_box.ascent_pt * 0.55).max(sz * 0.38);
            let total_w = b_box.width_pt + s_box.width_pt + sz * 0.05;
            let asc = b_box.ascent_pt.max((-sup_dy) + s_box.ascent_pt);
            let desc = b_box.descent_pt;
            let bw = b_box.width_pt;
            let mut spans = Vec::new();
            let mut rules = Vec::new();
            shift_box(b_box, 0.0, 0.0, &mut spans, &mut rules);
            shift_box(s_box, bw + sz * 0.05, sup_dy, &mut spans, &mut rules);
            MathBoxLayout {
                width_pt: total_w,
                ascent_pt: asc,
                descent_pt: desc,
                spans,
                rules,
            }
        }
        MathExpr::Sub(base, sub_e) => {
            let b_box = layout_math_expr(base, sz);
            let s_box = layout_math_expr(sub_e, sz * 0.72);
            let sub_dy = sz * 0.26;
            let total_w = b_box.width_pt + s_box.width_pt + sz * 0.05;
            let asc = b_box.ascent_pt;
            let desc = b_box.descent_pt.max(sub_dy + s_box.descent_pt);
            let bw = b_box.width_pt;
            let mut spans = Vec::new();
            let mut rules = Vec::new();
            shift_box(b_box, 0.0, 0.0, &mut spans, &mut rules);
            shift_box(s_box, bw + sz * 0.05, sub_dy, &mut spans, &mut rules);
            MathBoxLayout {
                width_pt: total_w,
                ascent_pt: asc,
                descent_pt: desc,
                spans,
                rules,
            }
        }
        MathExpr::Frac(num, den) => {
            let n_box = layout_math_expr(num, sz * 0.85);
            let d_box = layout_math_expr(den, sz * 0.85);
            let bar_y = -0.30 * sz;
            let pad = 0.16 * sz;
            let w = n_box.width_pt.max(d_box.width_pt) + 2.0 * pad;
            let num_dy = bar_y - pad - n_box.descent_pt;
            let den_dy = bar_y + pad + d_box.ascent_pt;
            let asc = (-num_dy) + n_box.ascent_pt;
            let desc = (den_dy + d_box.descent_pt).max(0.2 * sz);
            let nx = 0.5 * (w - n_box.width_pt);
            let dx = 0.5 * (w - d_box.width_pt);
            let mut spans = Vec::new();
            let mut rules = vec![MathRuleSegment {
                points: vec![(0.0, bar_y), (w, bar_y)],
                lwd_pt: (sz * 0.07).max(0.6),
            }];
            shift_box(n_box, nx, num_dy, &mut spans, &mut rules);
            shift_box(d_box, dx, den_dy, &mut spans, &mut rules);
            MathBoxLayout {
                width_pt: w,
                ascent_pt: asc,
                descent_pt: desc,
                spans,
                rules,
            }
        }
        MathExpr::Sqrt(body) => {
            let b_box = layout_math_expr(body, sz);
            let body_desc = b_box.descent_pt;
            let hook_w = 0.55 * sz;
            let pad_top = 0.14 * sz;
            let top_y = -(b_box.ascent_pt + pad_top);
            let bot_y = body_desc * 0.5;
            let total_w = hook_w + b_box.width_pt + 0.12 * sz;
            let mut spans = Vec::new();
            let mut rules = vec![MathRuleSegment {
                points: vec![
                    (0.0, -0.35 * sz),
                    (0.18 * sz, -0.42 * sz),
                    (0.36 * sz, bot_y),
                    (hook_w, top_y),
                    (total_w, top_y),
                ],
                lwd_pt: (sz * 0.07).max(0.6),
            }];
            shift_box(b_box, hook_w + 0.06 * sz, 0.0, &mut spans, &mut rules);
            MathBoxLayout {
                width_pt: total_w,
                ascent_pt: (-top_y) + 0.06 * sz,
                descent_pt: body_desc.max(bot_y),
                spans,
                rules,
            }
        }
        MathExpr::Accent { accent, body } => {
            let b_box = layout_math_expr(body, sz);
            let a_box = leaf_math_span(accent, sz * 0.82, FontFace::Plain);
            let w = b_box.width_pt.max(a_box.width_pt);
            let acc_dy = -(b_box.ascent_pt + 0.18 * sz);
            let asc = (-acc_dy) + a_box.ascent_pt * 0.5;
            let desc = b_box.descent_pt;
            let bx = 0.5 * (w - b_box.width_pt);
            let ax = 0.5 * (w - a_box.width_pt);
            let mut spans = Vec::new();
            let mut rules = Vec::new();
            shift_box(b_box, bx, 0.0, &mut spans, &mut rules);
            shift_box(a_box, ax, acc_dy, &mut spans, &mut rules);
            MathBoxLayout {
                width_pt: w,
                ascent_pt: asc,
                descent_pt: desc,
                spans,
                rules,
            }
        }
    }
}

/// Builds a single-leaf [`MathBoxLayout`].
///
/// # Arguments
/// * `text` - Glyph text.
/// * `sz` - Font size in points.
/// * `face` - [`FontFace`].
///
/// # Returns
/// Single-span [`MathBoxLayout`].
fn leaf_math_span(text: &str, sz: f64, face: FontFace) -> MathBoxLayout {
    let w = measure_text_width_pt(text, sz, face, "");
    MathBoxLayout {
        width_pt: w,
        ascent_pt: 0.76 * sz,
        descent_pt: 0.22 * sz,
        spans: vec![MathPositionedSpan {
            dx_pt: 0.0,
            dy_pt: 0.0,
            text: text.to_owned(),
            font_size_pt: sz,
            face,
        }],
        rules: Vec::new(),
    }
}

// =============================================================================
// 4. Scene / Display-List IR (`ScenePrimitive`, `ScenePage`, `RecordedPlot`)
// =============================================================================

/// Pure-Rust device-independent 2D scene/display-list primitive in device points (`1/72` inch,
/// `(0, 0)` at top-left, `x` right, `y` down).
#[derive(Debug, Clone, PartialEq)]
pub enum ScenePrimitive {
    /// Sets the active rectangular clip region (`ClipRect`).
    ClipRect {
        /// Left X coordinate in points.
        x: f64,
        /// Top Y coordinate in points.
        y: f64,
        /// Clip width in points.
        width: f64,
        /// Clip height in points.
        height: f64,
    },
    /// Open multi-segment polyline (`lines`, `segments`, `axis` ticks, `contour` isolines).
    Polyline {
        /// Vertex coordinates `(x_pt, y_pt)`.
        points: Vec<(f64, f64)>,
        /// Stroke color.
        stroke: ColorRgba8,
        /// Stroke line width in points.
        lwd: f64,
        /// Stroke dash pattern type.
        lty: LineType,
        /// Line cap style.
        lend: LineEnd,
        /// Line join style.
        ljoin: LineJoin,
    },
    /// Closed filled and/or stroked polygon or multi-ring `polypath` (`even_odd` or `nonzero` winding).
    Polygon {
        /// One or more closed vertex rings `[(x_pt, y_pt), ...]`.
        rings: Vec<Vec<(f64, f64)>>,
        /// Optional interior fill color.
        fill: Option<ColorRgba8>,
        /// Optional boundary stroke color.
        stroke: Option<ColorRgba8>,
        /// Boundary stroke width in points.
        lwd: f64,
        /// Boundary line type.
        lty: LineType,
        /// `true` for even-odd rule (`polypath(..., rule = "evenodd")`), `false` for non-zero winding.
        even_odd: bool,
    },
    /// Axis-aligned rectangle (`rect`, `barplot`, `hist`, `boxplot`, `image` cells).
    Rect {
        /// Left X coordinate in points.
        x: f64,
        /// Top Y coordinate in points.
        y: f64,
        /// Width in points.
        width: f64,
        /// Height in points.
        height: f64,
        /// Optional interior fill color.
        fill: Option<ColorRgba8>,
        /// Optional border stroke color.
        stroke: Option<ColorRgba8>,
        /// Border stroke width in points.
        lwd: f64,
        /// Border line type.
        lty: LineType,
    },
    /// Circle (`points(pch = 1/16/19/21)`, `grid.circle`, `symbols`).
    Circle {
        /// Center X coordinate in points.
        cx: f64,
        /// Center Y coordinate in points.
        cy: f64,
        /// Radius in points.
        r: f64,
        /// Optional interior fill color.
        fill: Option<ColorRgba8>,
        /// Optional outline stroke color.
        stroke: Option<ColorRgba8>,
        /// Outline stroke width in points.
        lwd: f64,
        /// Outline line type.
        lty: LineType,
    },
    /// Embedded RGBA8 raster image (`rasterImage`, `grid.raster`, dense `image`).
    RasterRgba {
        /// Destination left X coordinate in points.
        x: f64,
        /// Destination top Y coordinate in points.
        y: f64,
        /// Destination width in points.
        width: f64,
        /// Destination height in points.
        height: f64,
        /// Source pixel column count.
        cols: usize,
        /// Source pixel row count.
        rows: usize,
        /// Row-major `RGBA8` pixel buffer (`rows * cols * 4` bytes).
        rgba: Vec<u8>,
        /// Bilinear interpolation flag (`interpolate = TRUE`).
        interpolate: bool,
    },
    /// Plain UTF-8 text label (`text`, `mtext`, `title`, `axis`, `legend`, `grid.text`).
    TextSpan {
        /// Anchor X coordinate in points.
        x: f64,
        /// Anchor Y coordinate in points.
        y: f64,
        /// UTF-8 label string.
        text: String,
        /// Text fill color.
        col: ColorRgba8,
        /// Font size in points.
        font_size_pt: f64,
        /// Font face.
        font_face: FontFace,
        /// Font family (`""`, `"sans"`, `"serif"`, `"mono"`).
        family: String,
        /// Horizontal justification in `[0.0, 1.0]` (`0` = left, `0.5` = center, `1` = right).
        hadj: f64,
        /// Vertical justification in `[0.0, 1.0]` (`0` = baseline/bottom, `0.5` = middle, `1` = top).
        vadj: f64,
        /// Counter-clockwise rotation angle in degrees (`srt`).
        rot_deg: f64,
    },
    /// Mathematical `plotmath` expression node (`expression(...)` in `title`, `text`, `mtext`, `axis`, `grid.text`).
    MathText {
        /// Anchor X coordinate in points.
        x: f64,
        /// Anchor Y coordinate in points.
        y: f64,
        /// Plotmath AST.
        expr: MathExpr,
        /// Text/rule color.
        col: ColorRgba8,
        /// Base font size in points.
        font_size_pt: f64,
        /// Horizontal justification in `[0.0, 1.0]`.
        hadj: f64,
        /// Vertical justification in `[0.0, 1.0]`.
        vadj: f64,
        /// Counter-clockwise rotation angle in degrees.
        rot_deg: f64,
    },
}

/// Complete single-page scene description.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePage {
    /// Page width in `PostScript` points (`1/72` inch).
    pub width_pt: f64,
    /// Page height in `PostScript` points (`1/72` inch).
    pub height_pt: f64,
    /// Page background color.
    pub bg: ColorRgba8,
    /// Ordered drawing primitives on this page.
    pub primitives: Vec<ScenePrimitive>,
}

impl ScenePage {
    /// Creates an empty [`ScenePage`] of `(width_pt, height_pt)` with background `bg`.
    ///
    /// # Arguments
    /// * `width_pt` - Page width in points.
    /// * `height_pt` - Page height in points.
    /// * `bg` - Background color.
    ///
    /// # Returns
    /// Fresh [`ScenePage`].
    #[must_use]
    pub const fn new(width_pt: f64, height_pt: f64, bg: ColorRgba8) -> Self {
        Self {
            width_pt,
            height_pt,
            bg,
            primitives: Vec::new(),
        }
    }
}

/// Snapshot produced by `recordPlot()` for later replay on any device via `replayPlot()`.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedPlot {
    /// Source page width in points.
    pub width_pt: f64,
    /// Source page height in points.
    pub height_pt: f64,
    /// Source background color.
    pub bg: ColorRgba8,
    /// Recorded display-list primitives.
    pub primitives: Vec<ScenePrimitive>,
    /// Snapshot of `par()` state at recording time.
    pub par_snapshot: GraphicalParams,
}

// =============================================================================
// 5. Multi-Panel `layout()` / `split.screen()`, `grid::` Viewport Tree, & Device Manager
// =============================================================================

/// Custom multi-panel `graphics::layout(mat, widths, heights, respect)` specification.
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutGridSpec {
    /// Number of grid rows.
    pub rows: usize,
    /// Number of grid columns.
    pub cols: usize,
    /// Row-major panel number assignments (`0` = empty space, `1..=max_panel` = figure slot).
    pub cells: Vec<usize>,
    /// Relative column width weights (`len == cols`).
    pub widths: Vec<f64>,
    /// Relative row height weights (`len == rows`).
    pub heights: Vec<f64>,
    /// Highest 1-based panel index present in `cells`.
    pub max_panel: usize,
    /// Next 1-based panel index to activate on `plot.new()`.
    pub next_panel: usize,
}

impl LayoutGridSpec {
    /// Computes the normalized `[x0, x1, y0, y1]` (`[0, 1]` bottom-up R `fig` box) for `panel_id` (`1..=max_panel`).
    ///
    /// # Arguments
    /// * `panel_id` - 1-based panel index.
    ///
    /// # Returns
    /// `[x0, x1, y0, y1]` figure box in `[0, 1]`.
    #[must_use]
    pub fn figure_box_for_panel(&self, panel_id: usize) -> [f64; 4] {
        let total_w: f64 = self.widths.iter().copied().sum::<f64>().max(1e-9);
        let total_h: f64 = self.heights.iter().copied().sum::<f64>().max(1e-9);
        let mut r_min = self.rows;
        let mut r_max = 0_usize;
        let mut c_min = self.cols;
        let mut c_max = 0_usize;
        let mut found = false;
        for r in 0..self.rows {
            for c in 0..self.cols {
                let cell = slice_copy(
                    &self.cells,
                    r.saturating_mul(self.cols).saturating_add(c),
                    0,
                );
                if cell == panel_id {
                    r_min = r_min.min(r);
                    r_max = r_max.max(r);
                    c_min = c_min.min(c);
                    c_max = c_max.max(c);
                    found = true;
                }
            }
        }
        if !found {
            return [0.0, 1.0, 0.0, 1.0];
        }
        let x0: f64 = self.widths.iter().take(c_min).copied().sum::<f64>() / total_w;
        let x1: f64 = self
            .widths
            .iter()
            .take(c_max.saturating_add(1))
            .copied()
            .sum::<f64>()
            / total_w;
        let top_frac: f64 = self.heights.iter().take(r_min).copied().sum::<f64>() / total_h;
        let bot_frac: f64 = self
            .heights
            .iter()
            .take(r_max.saturating_add(1))
            .copied()
            .sum::<f64>()
            / total_h;
        [x0, x1, (1.0 - bot_frac).max(0.0), (1.0 - top_frac).min(1.0)]
    }
}

/// Active node in a device's `grid::` viewport stack (`pushViewport` / `popViewport` / `upViewport` / `downViewport`).
#[derive(Debug, Clone, PartialEq)]
pub struct GridViewportEntry {
    /// Viewport name (`"ROOT"` for the root device viewport).
    pub name: String,
    /// Resolved [`ViewportTransform`] in device points.
    pub transform: ViewportTransform,
    /// Clipping flag (`true` when `clip = "on"` or `TRUE`).
    pub clip: bool,
    /// Child viewports previously popped via `upViewport()` and reachable via `downViewport(name)`.
    pub remembered_children: Vec<Self>,
}

/// Color model for `pdf(..., colormodel = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PdfColorModel {
    /// Standard RGB (`"srgb"` / `"rgb"`).
    Srgb,
    /// Grayscale (`"gray"` / `"grey"`).
    Gray,
    /// Cyan-Magenta-Yellow-Black (`"cmyk"`).
    Cmyk,
}

impl PdfColorModel {
    /// Parses a `pdf()` `colormodel` string.
    ///
    /// # Arguments
    /// * `s` - Color model string.
    ///
    /// # Returns
    /// [`PdfColorModel`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unknown `colormodel`.
    pub fn from_name(s: &str) -> RookResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "srgb" | "rgb" | "srgb-iec" => Ok(Self::Srgb),
            "gray" | "grey" => Ok(Self::Gray),
            "cmyk" => Ok(Self::Cmyk),
            other => Err(RookError::Runtime {
                message: format!("unknown PDF colormodel '{other}'"),
                span: None,
            }),
        }
    }
}

/// Device backend specification configured when opening a graphics device.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceBackendSpec {
    /// W3C SVG 1.1 vector device (`svg()`).
    Svg {
        /// Output virtual/OS filename (`"%03d"` supported when multi-page).
        filename: String,
    },
    /// Pure-Rust PDF 1.7 vector stream device (`pdf()`).
    Pdf {
        /// Output virtual/OS filename.
        filename: String,
        /// Combine all pages into a single multi-page PDF document (`onefile = TRUE`).
        onefile: bool,
        /// PDF `/Title` metadata string.
        title: String,
        /// Paper name (`"special"`, `"a4"`, `"letter"`, `"legal"`).
        paper: String,
        /// Color space (`"srgb"`, `"gray"`, `"cmyk"`).
        colormodel: PdfColorModel,
        /// Apply `FlateDecode` (`zlib`) stream compression (`compress = TRUE`).
        compress: bool,
    },
    /// Pure-Rust anti-aliased raster PNG device (`png()`).
    Png {
        /// Output virtual/OS filename.
        filename: String,
        /// Raster width in pixels.
        width_px: u32,
        /// Raster height in pixels.
        height_px: u32,
        /// Resolution in dots per inch (`res`).
        res_dpi: f64,
    },
    /// Browser HTML5 `<canvas>` / `OffscreenCanvas` streaming command device (`wasmCanvasDevice()`).
    WasmCanvas,
}

impl DeviceBackendSpec {
    /// Returns the R `names(dev.cur())` device label (`"svg"`, `"pdf"`, `"png"`, `"wasmCanvas"`).
    ///
    /// # Returns
    /// Static device type name.
    #[inline]
    #[must_use]
    pub const fn device_name(&self) -> &'static str {
        match self {
            Self::Svg { .. } => "svg",
            Self::Pdf { .. } => "pdf",
            Self::Png { .. } => "png",
            Self::WasmCanvas => "wasmCanvas",
        }
    }
}

/// Finalized pages and backend configuration emitted when a device is closed via `dev.off()` or `graphics.off()`.
#[derive(Debug, Clone, PartialEq)]
pub struct ClosedDeviceOutput {
    /// Closed device identifier.
    pub id: GraphicsDeviceId,
    /// Backend configuration (`Svg`, `Pdf`, `Png`, or `WasmCanvas`).
    pub backend: DeviceBackendSpec,
    /// Completed pages in chronological order (at least 1 blank page if opened and closed without `plot.new()`).
    pub pages: Vec<ScenePage>,
}

/// Mutable state for a single open graphics device.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphicsDeviceState {
    /// Unique `>= 2` device ID.
    pub id: GraphicsDeviceId,
    /// Target backend descriptor.
    pub backend: DeviceBackendSpec,
    /// Page width in `PostScript` points (`1/72` inch).
    pub width_pt: f64,
    /// Page height in `PostScript` points (`1/72` inch).
    pub height_pt: f64,
    /// Base `par()` state.
    pub par: GraphicalParams,
    /// Whether display-list recording (`recordPlot`) is enabled (`dev.control`).
    pub display_list_enabled: bool,
    /// Pages already finalized before the active page.
    pub completed_pages: Vec<ScenePage>,
    /// Currently open page (`None` before first `plot.new()` / `grid.newpage()`).
    pub current_page: Option<ScenePage>,
    /// Display-list primitives recorded on the active page when `display_list_enabled` is `true`.
    pub display_list: Vec<ScenePrimitive>,
    /// Optional `graphics::layout()` multi-panel matrix.
    pub layout_grid: Option<LayoutGridSpec>,
    /// Optional `graphics::split.screen()` `[x0, x1, y0, y1]` screen list and active 1-based screen index.
    pub screens: Vec<[f64; 4]>,
    /// Active 1-based `screen(n)` index when `split.screen` is active.
    pub active_screen: Option<usize>,
    /// Active `grid::` viewport stack (`index 0` is `"ROOT"`).
    pub grid_stack: Vec<GridViewportEntry>,
    /// Active `grid::` navigation depth inside `grid_stack` (supports `upViewport` / `downViewport`).
    pub grid_nav_idx: usize,
}

impl GraphicsDeviceState {
    /// Creates a new [`GraphicsDeviceState`] and initializes its `"ROOT"` `grid` viewport.
    ///
    /// # Arguments
    /// * `id` - Assigned device ID (`>= 2`).
    /// * `backend` - Backend configuration.
    /// * `width_pt` - Page width in points (`> 0`).
    /// * `height_pt` - Page height in points (`> 0`).
    /// * `pointsize` - Default font size in points (`> 0`).
    /// * `bg` - Initial background color.
    ///
    /// # Returns
    /// Validated [`GraphicsDeviceState`].
    ///
    /// # Errors
    /// Returns [`RookError::GraphicsViewportInvalid`] (`E1502`) if `width_pt` or `height_pt` is non-finite or `<= 0`.
    pub fn new(
        id: GraphicsDeviceId,
        backend: DeviceBackendSpec,
        width_pt: f64,
        height_pt: f64,
        pointsize: f64,
        bg: ColorRgba8,
    ) -> RookResult<Self> {
        let mut par = GraphicalParams::with_defaults(pointsize, bg);
        par.recompute_plt_from_margins(width_pt, height_pt);
        let root_vp = ViewportTransform::new(
            0.0,
            0.0,
            width_pt,
            height_pt,
            [0.0, 1.0],
            [0.0, 1.0],
            par.ps,
            par.line_height_pt(),
        )?;
        let display_list_enabled = matches!(backend, DeviceBackendSpec::WasmCanvas);
        Ok(Self {
            id,
            backend,
            width_pt,
            height_pt,
            par,
            display_list_enabled,
            completed_pages: Vec::new(),
            current_page: None,
            display_list: Vec::new(),
            layout_grid: None,
            screens: Vec::new(),
            active_screen: None,
            grid_stack: vec![GridViewportEntry {
                name: "ROOT".to_owned(),
                transform: root_vp,
                clip: false,
                remembered_children: Vec::new(),
            }],
            grid_nav_idx: 0,
        })
    }

    /// Advances to a new figure/page per `plot.new()`, handling `par(new = TRUE)`, `split.screen`,
    /// `layout()`, and `mfrow`/`mfcol` multi-panel grids.
    pub fn begin_base_plot_frame(&mut self) {
        if self.par.new_overlay && self.current_page.is_some() {
            self.par.new_overlay = false;
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }
        self.par.new_overlay = false;

        if let Some(scr_1b) = self.active_screen
            && let Some(&scr_box) = self.screens.get(scr_1b.saturating_sub(1))
        {
            if self.current_page.is_none() {
                self.start_fresh_page();
            }
            self.par.fig = scr_box;
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        if let Some(ref mut lgrid) = self.layout_grid {
            if lgrid.next_panel == 1
                || lgrid.next_panel > lgrid.max_panel
                || self.current_page.is_none()
            {
                lgrid.next_panel = 1;
                let fig_box = lgrid.figure_box_for_panel(1);
                lgrid.next_panel = 2;
                self.start_fresh_page();
                self.par.fig = fig_box;
            } else {
                let p = lgrid.next_panel;
                lgrid.next_panel = p.saturating_add(1);
                self.par.fig = lgrid.figure_box_for_panel(p);
            }
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        let nr = self.par.mfgrid[0].max(1);
        let nc = self.par.mfgrid[1].max(1);
        let total_cells = nr.saturating_mul(nc);
        if total_cells <= 1 {
            self.start_fresh_page();
            self.par.fig = [0.0, 1.0, 0.0, 1.0];
            self.par
                .recompute_plt_from_margins(self.width_pt, self.height_pt);
            return;
        }

        if self.par.mf_next_cell == 0
            || self.par.mf_next_cell >= total_cells
            || self.current_page.is_none()
        {
            self.par.mf_next_cell = 0;
            self.start_fresh_page();
        }
        let cell = self.par.mf_next_cell;
        self.par.mf_next_cell = cell.saturating_add(1);
        let (r_idx, c_idx) = if self.par.mf_by_row {
            (
                cell.checked_div(nc).unwrap_or(0),
                cell.checked_rem(nc).unwrap_or(0),
            )
        } else {
            (
                cell.checked_rem(nr).unwrap_or(0),
                cell.checked_div(nr).unwrap_or(0),
            )
        };
        let cw = 1.0 / usize_to_pt_f64(nc);
        let rh = 1.0 / usize_to_pt_f64(nr);
        let x0 = usize_to_pt_f64(c_idx) * cw;
        let x1 = x0 + cw;
        let y1 = 1.0 - usize_to_pt_f64(r_idx) * rh;
        let y0 = y1 - rh;
        self.par.fig = [x0, x1, y0, y1];
        self.par
            .recompute_plt_from_margins(self.width_pt, self.height_pt);
    }

    /// Commits any in-progress `current_page` into `completed_pages` and starts a blank [`ScenePage`],
    /// resetting the `grid` viewport stack to `"ROOT"`.
    pub fn start_fresh_page(&mut self) {
        if let Some(prev) = self.current_page.take() {
            self.completed_pages.push(prev);
        }
        self.current_page = Some(ScenePage::new(self.width_pt, self.height_pt, self.par.bg));
        self.display_list.clear();
        if let Some(root) = self.grid_stack.first().cloned() {
            self.grid_stack.clear();
            self.grid_stack.push(GridViewportEntry {
                remembered_children: Vec::new(),
                ..root
            });
            self.grid_nav_idx = 0;
        }
    }

    /// Appends a [`ScenePrimitive`] onto the active page (and display list if enabled).
    ///
    /// # Arguments
    /// * `prim` - Scene primitive to record.
    /// * `operation` - Calling operation name for `E1501` diagnostics if `plot.new()` was never called.
    ///
    /// # Returns
    /// `Ok(())` when recorded.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) if `plot.new()` / `grid.newpage()` has not yet started a page.
    pub fn push_primitive(
        &mut self,
        prim: ScenePrimitive,
        operation: &'static str,
    ) -> RookResult<()> {
        let Some(ref mut page) = self.current_page else {
            return Err(RookError::NoActiveGraphicsDevice { operation });
        };
        if self.display_list_enabled {
            self.display_list.push(prim.clone());
        }
        page.primitives.push(prim);
        Ok(())
    }

    /// Returns the currently active `grid` [`ViewportTransform`].
    ///
    /// # Returns
    /// Active [`ViewportTransform`].
    #[must_use]
    pub fn current_grid_transform(&self) -> ViewportTransform {
        self.grid_stack
            .get(self.grid_nav_idx)
            .or_else(|| self.grid_stack.first())
            .map_or_else(
                || ViewportTransform {
                    left_pt: 0.0,
                    top_pt: 0.0,
                    width_pt: self.width_pt,
                    height_pt: self.height_pt,
                    xscale: [0.0, 1.0],
                    yscale: [0.0, 1.0],
                    xlog: false,
                    ylog: false,
                    font_size_pt: self.par.ps,
                    line_height_pt: self.par.line_height_pt(),
                },
                |e| e.transform,
            )
    }
}

/// Session-scoped R graphics device manager (`dev.cur`, `dev.list`, `dev.set`, `dev.off`, `palette`, Canvas stream buffer).
#[derive(Debug, Clone)]
pub struct GraphicsDeviceManager {
    /// Ordered map of open devices (`id >= 2`).
    pub devices: BTreeMap<GraphicsDeviceId, GraphicsDeviceState>,
    /// Currently active device ID (`None` means `"null device"` `1`).
    pub active_id: Option<GraphicsDeviceId>,
    /// Monotonically increasing next device number (`starts at 2`).
    next_raw_id: u32,
    /// Session-wide `grDevices::palette()` color vector.
    pub palette: Vec<ColorRgba8>,
    /// Binary command frames accumulated by `wasmCanvasDevice` across page flushes / `dev.off()`.
    pub wasm_canvas_packets: Vec<Vec<u8>>,
}

impl Default for GraphicsDeviceManager {
    /// Creates an empty [`GraphicsDeviceManager`] at `"null device"` (`1`) with R4's default palette.
    ///
    /// # Returns
    /// Default [`GraphicsDeviceManager`].
    fn default() -> Self {
        Self::new()
    }
}

impl GraphicsDeviceManager {
    /// Constructs a fresh [`GraphicsDeviceManager`].
    ///
    /// # Returns
    /// Empty [`GraphicsDeviceManager`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            devices: BTreeMap::new(),
            active_id: None,
            next_raw_id: 2,
            palette: ColorRgba8::default_r4_palette(),
            wasm_canvas_packets: Vec::new(),
        }
    }

    /// Opens and activates a new graphics device.
    ///
    /// # Arguments
    /// * `backend` - Target backend configuration.
    /// * `width_pt` - Page width in points.
    /// * `height_pt` - Page height in points.
    /// * `pointsize` - Default font size in points.
    /// * `bg` - Background color.
    ///
    /// # Returns
    /// Newly assigned [`GraphicsDeviceId`] (`>= 2`).
    ///
    /// # Errors
    /// Propagates [`RookError::GraphicsViewportInvalid`] (`E1502`) on invalid dimensions.
    pub fn open_device(
        &mut self,
        backend: DeviceBackendSpec,
        width_pt: f64,
        height_pt: f64,
        pointsize: f64,
        bg: ColorRgba8,
    ) -> RookResult<GraphicsDeviceId> {
        let raw = self.next_raw_id;
        let id = GraphicsDeviceId::new(raw).unwrap_or(GraphicsDeviceId::NULL_DEVICE);
        let st = GraphicsDeviceState::new(id, backend, width_pt, height_pt, pointsize, bg)?;
        self.next_raw_id = raw.saturating_add(1).max(2);
        self.devices.insert(id, st);
        self.active_id = Some(id);
        Ok(id)
    }

    /// Returns `(id, device_name)` for `dev.cur()` (`(1, "null device")` when no devices are open).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_cur(&self) -> (GraphicsDeviceId, &'static str) {
        self.active_id
            .and_then(|id| self.devices.get(&id).map(|d| (id, d.backend.device_name())))
            .unwrap_or((GraphicsDeviceId::NULL_DEVICE, "null device"))
    }

    /// Lists all open non-null devices in ascending ID order (`dev.list()`).
    ///
    /// # Returns
    /// Ordered `Vec<(GraphicsDeviceId, &'static str)>`.
    #[must_use]
    pub fn dev_list(&self) -> Vec<(GraphicsDeviceId, &'static str)> {
        self.devices
            .iter()
            .map(|(&id, st)| (id, st.backend.device_name()))
            .collect()
    }

    /// Returns the next device after `which` (`dev.next(which)`), wrapping to `"null device"` when empty.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID (defaults to `dev.cur()`).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_next(&self, which: Option<u32>) -> (GraphicsDeviceId, &'static str) {
        if self.devices.is_empty() {
            return (GraphicsDeviceId::NULL_DEVICE, "null device");
        }
        let cur = which.unwrap_or_else(|| self.dev_cur().0.raw());
        for (&id, st) in &self.devices {
            if id.raw() > cur {
                return (id, st.backend.device_name());
            }
        }
        self.devices.iter().next().map_or(
            (GraphicsDeviceId::NULL_DEVICE, "null device"),
            |(&id, st)| (id, st.backend.device_name()),
        )
    }

    /// Returns the previous device before `which` (`dev.prev(which)`), wrapping around open devices.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID (defaults to `dev.cur()`).
    ///
    /// # Returns
    /// `(GraphicsDeviceId, &'static str)`.
    #[must_use]
    pub fn dev_prev(&self, which: Option<u32>) -> (GraphicsDeviceId, &'static str) {
        if self.devices.is_empty() {
            return (GraphicsDeviceId::NULL_DEVICE, "null device");
        }
        let cur = which.unwrap_or_else(|| self.dev_cur().0.raw());
        for (&id, st) in self.devices.iter().rev() {
            if id.raw() < cur {
                return (id, st.backend.device_name());
            }
        }
        self.devices.iter().next_back().map_or(
            (GraphicsDeviceId::NULL_DEVICE, "null device"),
            |(&id, st)| (id, st.backend.device_name()),
        )
    }

    /// Activates device `which` (or `dev.next` when `which` is not currently open, per R `dev.set`).
    ///
    /// # Arguments
    /// * `which` - Target raw device integer.
    ///
    /// # Returns
    /// Newly active `(GraphicsDeviceId, &'static str)`.
    pub fn dev_set(&mut self, which: u32) -> (GraphicsDeviceId, &'static str) {
        if let Some(id) = GraphicsDeviceId::new(which)
            && self.devices.contains_key(&id)
        {
            self.active_id = Some(id);
            return self.dev_cur();
        }
        let (next_id, next_nm) = self.dev_next(Some(which));
        if !next_id.is_null_device() {
            self.active_id = Some(next_id);
        }
        (next_id, next_nm)
    }

    /// Closes device `which` (defaulting to `dev.cur()`), returning its [`ClosedDeviceOutput`] and the newly active `dev.cur()`.
    ///
    /// # Arguments
    /// * `which` - Optional raw device ID to close.
    ///
    /// # Returns
    /// `(ClosedDeviceOutput, new_dev_cur)`.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) if attempting to shut down `"null device"` (`1`) or an unopened ID.
    pub fn dev_off(
        &mut self,
        which: Option<u32>,
    ) -> RookResult<(ClosedDeviceOutput, (GraphicsDeviceId, &'static str))> {
        let target_raw = which.unwrap_or_else(|| self.dev_cur().0.raw());
        let Some(id) = GraphicsDeviceId::new(target_raw).filter(|i| !i.is_null_device()) else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "dev.off",
            });
        };
        let next_candidate = self.dev_next(Some(target_raw)).0;
        let Some(removed) = self.devices.remove(&id) else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "dev.off",
            });
        };
        if self.active_id == Some(id) {
            self.active_id = if next_candidate == id {
                None
            } else {
                Some(next_candidate)
            };
        }
        Ok((Self::finalize_removed_device(id, removed), self.dev_cur()))
    }

    /// Finalizes a removed [`GraphicsDeviceState`] into a non-empty [`ClosedDeviceOutput`].
    ///
    /// # Arguments
    /// * `id` - Closed device identifier.
    /// * `removed` - Removed device state.
    ///
    /// # Returns
    /// Finalized [`ClosedDeviceOutput`].
    fn finalize_removed_device(
        id: GraphicsDeviceId,
        mut removed: GraphicsDeviceState,
    ) -> ClosedDeviceOutput {
        if let Some(cur_page) = removed.current_page.take() {
            removed.completed_pages.push(cur_page);
        }
        if removed.completed_pages.is_empty() {
            removed.completed_pages.push(ScenePage::new(
                removed.width_pt,
                removed.height_pt,
                removed.par.bg,
            ));
        }
        ClosedDeviceOutput {
            id,
            backend: removed.backend,
            pages: removed.completed_pages,
        }
    }

    /// Closes every open device (`graphics.off()`), returning all finalized [`ClosedDeviceOutput`]s in ID order.
    ///
    /// # Returns
    /// Vector of closed device artifacts.
    pub fn graphics_off(&mut self) -> Vec<ClosedDeviceOutput> {
        self.active_id = None;
        core::mem::take(&mut self.devices)
            .into_iter()
            .map(|(id, st)| Self::finalize_removed_device(id, st))
            .collect()
    }

    /// Returns `(width_pt, height_pt)` of the active device (or `(0.0, 0.0)` on `"null device"`).
    ///
    /// # Returns
    /// `(width_pt, height_pt)`.
    #[must_use]
    pub fn dev_size_pt(&self) -> (f64, f64) {
        self.active_id
            .and_then(|id| self.devices.get(&id))
            .map_or((0.0, 0.0), |d| (d.width_pt, d.height_pt))
    }

    /// Returns a mutable reference to the active [`GraphicsDeviceState`], raising `E1501` if none is open.
    ///
    /// # Arguments
    /// * `operation` - Operation name for `E1501` diagnostics.
    ///
    /// # Returns
    /// Mutable reference to the active [`GraphicsDeviceState`].
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) when on `"null device"`.
    pub fn active_device_mut(
        &mut self,
        operation: &'static str,
    ) -> RookResult<&mut GraphicsDeviceState> {
        let Some(id) = self.active_id else {
            return Err(RookError::NoActiveGraphicsDevice { operation });
        };
        self.devices
            .get_mut(&id)
            .ok_or(RookError::NoActiveGraphicsDevice { operation })
    }

    /// Enables or inhibits display-list recording on the active device (`dev.control(displaylist = ...)`).
    ///
    /// # Arguments
    /// * `enable` - `true` for `"enable"`, `false` for `"inhibit"`.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`RookError::NoActiveGraphicsDevice`] (`E1501`).
    pub fn dev_control(&mut self, enable: bool) -> RookResult<()> {
        let dev = self.active_device_mut("dev.control")?;
        dev.display_list_enabled = enable;
        if enable
            && dev.display_list.is_empty()
            && let Some(ref page) = dev.current_page
        {
            dev.display_list.clone_from(&page.primitives);
        }
        Ok(())
    }

    /// Snapshots the active device's current page into a [`RecordedPlot`] (`recordPlot()`).
    ///
    /// # Returns
    /// [`RecordedPlot`] snapshot.
    ///
    /// # Errors
    /// Returns [`RookError::NoActiveGraphicsDevice`] (`E1501`) if no device or active page is open,
    /// or [`RookError::Runtime`] if display-list recording is disabled and the page is empty.
    pub fn record_plot(&self) -> RookResult<RecordedPlot> {
        let dev = self.active_id.and_then(|id| self.devices.get(&id)).ok_or(
            RookError::NoActiveGraphicsDevice {
                operation: "recordPlot",
            },
        )?;
        let Some(ref page) = dev.current_page else {
            return Err(RookError::NoActiveGraphicsDevice {
                operation: "recordPlot",
            });
        };
        let prims = if dev.display_list_enabled {
            dev.display_list.clone()
        } else {
            page.primitives.clone()
        };
        Ok(RecordedPlot {
            width_pt: page.width_pt,
            height_pt: page.height_pt,
            bg: page.bg,
            primitives: prims,
            par_snapshot: dev.par.clone(),
        })
    }

    /// Replays a [`RecordedPlot`] onto the active graphics device (`replayPlot(x)`), starting a fresh page.
    ///
    /// # Arguments
    /// * `recorded` - Previously captured [`RecordedPlot`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`RookError::NoActiveGraphicsDevice`] (`E1501`) if no device is open.
    pub fn replay_plot(&mut self, recorded: &RecordedPlot) -> RookResult<()> {
        let dev = self.active_device_mut("replayPlot")?;
        dev.par = recorded.par_snapshot.clone();
        dev.par.bg = recorded.bg;
        dev.start_fresh_page();
        let sx = dev.width_pt / recorded.width_pt.max(1.0);
        let sy = dev.height_pt / recorded.height_pt.max(1.0);
        let s_uni = sx.min(sy);
        for prim in &recorded.primitives {
            let scaled = scale_primitive(prim, sx, sy, s_uni);
            let _ = dev.push_primitive(scaled, "replayPlot");
        }
        Ok(())
    }
}

/// Scales a [`ScenePrimitive`] proportionally when `replayPlot` renders onto a differently sized device.
///
/// # Arguments
/// * `prim` - Source primitive.
/// * `sx` - Horizontal scale factor.
/// * `sy` - Vertical scale factor.
/// * `su` - Uniform stroke/font scale factor (`sx.min(sy)`).
///
/// # Returns
/// Scaled [`ScenePrimitive`].
#[allow(clippy::too_many_lines)]
fn scale_primitive(prim: &ScenePrimitive, sx: f64, sy: f64, su: f64) -> ScenePrimitive {
    match prim {
        ScenePrimitive::ClipRect {
            x,
            y,
            width,
            height,
        } => ScenePrimitive::ClipRect {
            x: x * sx,
            y: y * sy,
            width: width * sx,
            height: height * sy,
        },
        ScenePrimitive::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ljoin,
        } => ScenePrimitive::Polyline {
            points: points.iter().map(|&(px, py)| (px * sx, py * sy)).collect(),
            stroke: *stroke,
            lwd: lwd * su,
            lty: *lty,
            lend: *lend,
            ljoin: *ljoin,
        },
        ScenePrimitive::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => ScenePrimitive::Polygon {
            rings: rings
                .iter()
                .map(|r| r.iter().map(|&(px, py)| (px * sx, py * sy)).collect())
                .collect(),
            fill: *fill,
            stroke: *stroke,
            lwd: lwd * su,
            lty: *lty,
            even_odd: *even_odd,
        },
        ScenePrimitive::Rect {
            x,
            y,
            width,
            height,
            fill,
            stroke,
            lwd,
            lty,
        } => ScenePrimitive::Rect {
            x: x * sx,
            y: y * sy,
            width: width * sx,
            height: height * sy,
            fill: *fill,
            stroke: *stroke,
            lwd: lwd * su,
            lty: *lty,
        },
        ScenePrimitive::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => ScenePrimitive::Circle {
            cx: cx * sx,
            cy: cy * sy,
            r: r * su,
            fill: *fill,
            stroke: *stroke,
            lwd: lwd * su,
            lty: *lty,
        },
        ScenePrimitive::RasterRgba {
            x,
            y,
            width,
            height,
            cols,
            rows,
            rgba,
            interpolate,
        } => ScenePrimitive::RasterRgba {
            x: x * sx,
            y: y * sy,
            width: width * sx,
            height: height * sy,
            cols: *cols,
            rows: *rows,
            rgba: rgba.clone(),
            interpolate: *interpolate,
        },
        ScenePrimitive::TextSpan {
            x,
            y,
            text,
            col,
            font_size_pt,
            font_face,
            family,
            hadj,
            vadj,
            rot_deg,
        } => ScenePrimitive::TextSpan {
            x: x * sx,
            y: y * sy,
            text: text.clone(),
            col: *col,
            font_size_pt: font_size_pt * su,
            font_face: *font_face,
            family: family.clone(),
            hadj: *hadj,
            vadj: *vadj,
            rot_deg: *rot_deg,
        },
        ScenePrimitive::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        } => ScenePrimitive::MathText {
            x: x * sx,
            y: y * sy,
            expr: expr.clone(),
            col: *col,
            font_size_pt: font_size_pt * su,
            hadj: *hadj,
            vadj: *vadj,
            rot_deg: *rot_deg,
        },
    }
}
