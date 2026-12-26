// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stroke styles, font metrics, `plotmath` (`MathExpr`) AST, and mathematical box layout.
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic plotmath glyph box layout avoids target-dependent FMA rounding"
)]

use rook_error::{RookError, RookResult};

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

    /// Parses a named R `lty` string (`"blank"`, `"solid"`, `"dashed"`, `"dotted"`, etc.).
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

/// Estimates proportional or monospace text width in `PostScript` points (`1/72` inch).
///
/// Uses deterministic Type1 Helvetica / Courier / Times per-character advance units (`1/1000` em).
///
/// # Arguments
/// * `text` - `UTF-8` text span.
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
    /// `UTF-8` glyph text.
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

/// Complete measured & positioned `plotmath` box ready for `SVG`, `PDF`, `PNG`, or `Canvas2D` emission.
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

/// Maps R `plotmath` Greek and operator identifier names to Unicode glyphs.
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
#[must_use]
pub fn layout_math_expr(expr: &MathExpr, font_size_pt: f64) -> MathBoxLayout {
    let sz = font_size_pt.max(1.0);
    match expr {
        MathExpr::Plain(s) => leaf_math_span(s, sz, FontFace::Plain),
        MathExpr::Italic(s) => leaf_math_span(s, sz, FontFace::Italic),
        MathExpr::Bold(s) => leaf_math_span(s, sz, FontFace::Bold),
        MathExpr::Symbol(s) => leaf_math_span(s, sz, FontFace::Symbol),
        MathExpr::Row(items) => layout_math_row(items, sz),
        MathExpr::Sup(base, sup) => layout_math_sup(base, sup, sz),
        MathExpr::Sub(base, sub_e) => layout_math_sub(base, sub_e, sz),
        MathExpr::Frac(num, den) => layout_math_frac(num, den, sz),
        MathExpr::Sqrt(body) => layout_math_sqrt(body, sz),
        MathExpr::Accent { accent, body } => layout_math_accent(accent, body, sz),
    }
}

/// Translates all spans and rules of `child` by `(dx, dy)` and appends them to `spans` and `rules`.
///
/// # Arguments
/// * `child` - Measured child [`MathBoxLayout`].
/// * `dx` - Horizontal offset in points.
/// * `dy` - Vertical offset in points.
/// * `spans` - Destination span accumulator.
/// * `rules` - Destination rule accumulator.
fn shift_math_box(
    child: MathBoxLayout,
    dx: f64,
    dy: f64,
    spans: &mut Vec<MathPositionedSpan>,
    rules: &mut Vec<MathRuleSegment>,
) {
    for mut sp in child.spans {
        sp.dx_pt += dx;
        sp.dy_pt += dy;
        spans.push(sp);
    }
    for mut rl in child.rules {
        for pt in &mut rl.points {
            pt.0 += dx;
            pt.1 += dy;
        }
        rules.push(rl);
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

/// Lays out a horizontal [`MathExpr::Row`] sequence at `sz` points.
///
/// # Arguments
/// * `items` - Ordered child expressions.
/// * `sz` - Font size in points.
///
/// # Returns
/// Concatenated [`MathBoxLayout`].
fn layout_math_row(items: &[MathExpr], sz: f64) -> MathBoxLayout {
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
        shift_math_box(sub, cursor_x, 0.0, &mut spans, &mut rules);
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

/// Lays out a [`MathExpr::Sup`] superscript node at `sz` points.
///
/// # Arguments
/// * `base` - Base expression.
/// * `sup` - Superscript expression.
/// * `sz` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
fn layout_math_sup(base: &MathExpr, sup: &MathExpr, sz: f64) -> MathBoxLayout {
    let b_box = layout_math_expr(base, sz);
    let s_box = layout_math_expr(sup, sz * 0.72);
    let sup_dy = -(b_box.ascent_pt * 0.55).max(sz * 0.38);
    let total_w = b_box.width_pt + s_box.width_pt + sz * 0.05;
    let asc = b_box.ascent_pt.max((-sup_dy) + s_box.ascent_pt);
    let desc = b_box.descent_pt;
    let bw = b_box.width_pt;
    let mut spans = Vec::new();
    let mut rules = Vec::new();
    shift_math_box(b_box, 0.0, 0.0, &mut spans, &mut rules);
    shift_math_box(s_box, bw + sz * 0.05, sup_dy, &mut spans, &mut rules);
    MathBoxLayout {
        width_pt: total_w,
        ascent_pt: asc,
        descent_pt: desc,
        spans,
        rules,
    }
}

/// Lays out a [`MathExpr::Sub`] subscript node at `sz` points.
///
/// # Arguments
/// * `base` - Base expression.
/// * `sub_e` - Subscript expression.
/// * `sz` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
fn layout_math_sub(base: &MathExpr, sub_e: &MathExpr, sz: f64) -> MathBoxLayout {
    let b_box = layout_math_expr(base, sz);
    let s_box = layout_math_expr(sub_e, sz * 0.72);
    let sub_dy = sz * 0.26;
    let total_w = b_box.width_pt + s_box.width_pt + sz * 0.05;
    let asc = b_box.ascent_pt;
    let desc = b_box.descent_pt.max(sub_dy + s_box.descent_pt);
    let bw = b_box.width_pt;
    let mut spans = Vec::new();
    let mut rules = Vec::new();
    shift_math_box(b_box, 0.0, 0.0, &mut spans, &mut rules);
    shift_math_box(s_box, bw + sz * 0.05, sub_dy, &mut spans, &mut rules);
    MathBoxLayout {
        width_pt: total_w,
        ascent_pt: asc,
        descent_pt: desc,
        spans,
        rules,
    }
}

/// Lays out a stacked [`MathExpr::Frac`] fraction node with horizontal rule at `sz` points.
///
/// # Arguments
/// * `num` - Numerator expression.
/// * `den` - Denominator expression.
/// * `sz` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
fn layout_math_frac(num: &MathExpr, den: &MathExpr, sz: f64) -> MathBoxLayout {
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
    shift_math_box(n_box, nx, num_dy, &mut spans, &mut rules);
    shift_math_box(d_box, dx, den_dy, &mut spans, &mut rules);
    MathBoxLayout {
        width_pt: w,
        ascent_pt: asc,
        descent_pt: desc,
        spans,
        rules,
    }
}

/// Lays out a [`MathExpr::Sqrt`] radical sign and vinculum overbar at `sz` points.
///
/// # Arguments
/// * `body` - Radicand expression.
/// * `sz` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
fn layout_math_sqrt(body: &MathExpr, sz: f64) -> MathBoxLayout {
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
    shift_math_box(b_box, hook_w + 0.06 * sz, 0.0, &mut spans, &mut rules);
    MathBoxLayout {
        width_pt: total_w,
        ascent_pt: (-top_y) + 0.06 * sz,
        descent_pt: body_desc.max(bot_y),
        spans,
        rules,
    }
}

/// Lays out an over-accented [`MathExpr::Accent`] node at `sz` points.
///
/// # Arguments
/// * `accent` - Accent glyph string.
/// * `body` - Base expression.
/// * `sz` - Base font size in points.
///
/// # Returns
/// Measured [`MathBoxLayout`].
fn layout_math_accent(accent: &str, body: &MathExpr, sz: f64) -> MathBoxLayout {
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
    shift_math_box(b_box, bx, 0.0, &mut spans, &mut rules);
    shift_math_box(a_box, ax, acc_dy, &mut spans, &mut rules);
    MathBoxLayout {
        width_pt: w,
        ascent_pt: asc,
        descent_pt: desc,
        spans,
        rules,
    }
}
