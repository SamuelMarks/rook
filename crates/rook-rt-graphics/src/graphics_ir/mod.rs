// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.6 graphics device manager and scene IR (`rook-rt-graphics::graphics_ir`).
//!
//! Provides color spaces, `GraphicalParams` (`par`), `ViewportTransform`, `plotmath` layout,
//! and the zero-GUI-dependency display-list intermediate representation shared across `svg()`,
//! `pdf()`, `png()`, `wasmCanvasDevice()`, `grDevices::`, `graphics::`, and `grid::`.

/// `ColorRgba8`, all 657 R named colors, `sRGB`/`HSV`/`CIE-LCh`, and palette generators.
///
mod color;
/// `DeviceBackendSpec`, `GraphicsDeviceState`, `ClosedDeviceOutput`, and `GraphicsDeviceManager`.
///
mod device_manager;
/// `GraphicalParams`, `CoordUnit`, `UnitExpr`, `ViewportTransform`, and layout grid specs.
///
mod params_units;
/// `FontFace`, text-width metrics, `MathExpr` AST, and deterministic `plotmath` layout engine.
///
mod plotmath;

pub use color::{ColorRgba8, generate_hcl_colors, generate_palette_colors, r_named_colors};
pub use device_manager::{
    ClosedDeviceOutput, DeviceBackendSpec, GraphicsDeviceManager, GraphicsDeviceState,
    PdfColorModel, RecordedPlot, ScenePage,
};
pub use params_units::{
    CoordUnit, GraphicalParams, GridViewportEntry, LayoutGridSpec, MultiFigureOrder, NextFrameMode,
    UnitExpr, ViewportTransform,
};
pub use plotmath::{
    FontFace, LineEnd, LineJoin, LineType, MathBoxLayout, MathExpr, MathPositionedSpan,
    MathRuleSegment, layout_math_expr, lookup_plotmath_symbol, measure_text_width_pt,
};

use core::fmt;
use core::num::NonZeroU32;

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

/// Pure-Rust device-independent 2D scene/display-list primitive in device points (`1/72` inch).
///
/// Device coordinates place `(0, 0)` at top-left with `x` increasing right and `y` increasing down.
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
    /// Embedded `RGBA8` raster image (`rasterImage`, `grid.raster`, dense `image`).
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
    /// Plain `UTF-8` text label (`text`, `mtext`, `title`, `axis`, `legend`, `grid.text`).
    TextSpan {
        /// Anchor X coordinate in points.
        x: f64,
        /// Anchor Y coordinate in points.
        y: f64,
        /// `UTF-8` label string.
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
    /// Mathematical `plotmath` expression node (`expression(...)` in `title`, `text`, `mtext`, `axis`).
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

/// Bundled stroke width, dash pattern, line cap, and line join parameters for device emitters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StrokeStyle {
    /// Stroke line width in points.
    pub(crate) lwd: f64,
    /// Stroke dash pattern type.
    pub(crate) lty: LineType,
    /// Line cap style.
    pub(crate) lend: LineEnd,
    /// Line join style.
    pub(crate) ljoin: LineJoin,
}

impl StrokeStyle {
    /// Constructs a [`StrokeStyle`].
    ///
    /// # Arguments
    /// * `lwd` - Line width in points.
    /// * `lty` - Dash pattern type.
    /// * `lend` - Line cap style.
    /// * `ljoin` - Line join style.
    ///
    /// # Returns
    /// [`StrokeStyle`].
    #[inline]
    pub(crate) const fn new(lwd: f64, lty: LineType, lend: LineEnd, ljoin: LineJoin) -> Self {
        Self {
            lwd,
            lty,
            lend,
            ljoin,
        }
    }
}

/// Bundled interior fill and boundary stroke paint parameters for closed 2D shapes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShapePaint {
    /// Optional interior fill color.
    pub(crate) fill: Option<ColorRgba8>,
    /// Optional boundary stroke color.
    pub(crate) stroke: Option<ColorRgba8>,
    /// Boundary stroke width in points.
    pub(crate) lwd: f64,
    /// Boundary line type.
    pub(crate) lty: LineType,
}

impl ShapePaint {
    /// Constructs a [`ShapePaint`].
    ///
    /// # Arguments
    /// * `fill` - Optional fill color.
    /// * `stroke` - Optional stroke color.
    /// * `lwd` - Stroke width in points.
    /// * `lty` - Stroke line type.
    ///
    /// # Returns
    /// [`ShapePaint`].
    #[inline]
    pub(crate) const fn new(
        fill: Option<ColorRgba8>,
        stroke: Option<ColorRgba8>,
        lwd: f64,
        lty: LineType,
    ) -> Self {
        Self {
            fill,
            stroke,
            lwd,
            lty,
        }
    }

    /// Builds a scaled [`ScenePrimitive::Rect`] using `(sx, sy, su)`.
    ///
    /// # Arguments
    /// * `r` - `[x, y, width, height]` in points.
    /// * `sc` - `(sx, sy, su)` scale multipliers.
    ///
    /// # Returns
    /// Scaled [`ScenePrimitive::Rect`].
    const fn scaled_rect(self, r: [f64; 4], sc: (f64, f64, f64)) -> ScenePrimitive {
        ScenePrimitive::Rect {
            x: r[0] * sc.0,
            y: r[1] * sc.1,
            width: r[2] * sc.0,
            height: r[3] * sc.1,
            fill: self.fill,
            stroke: self.stroke,
            lwd: self.lwd * sc.2,
            lty: self.lty,
        }
    }

    /// Builds a scaled [`ScenePrimitive::Circle`] using `(sx, sy, su)`.
    ///
    /// # Arguments
    /// * `c` - `[cx, cy, r]` in points.
    /// * `sc` - `(sx, sy, su)` scale multipliers.
    ///
    /// # Returns
    /// Scaled [`ScenePrimitive::Circle`].
    const fn scaled_circle(self, c: [f64; 3], sc: (f64, f64, f64)) -> ScenePrimitive {
        ScenePrimitive::Circle {
            cx: c[0] * sc.0,
            cy: c[1] * sc.1,
            r: c[2] * sc.2,
            fill: self.fill,
            stroke: self.stroke,
            lwd: self.lwd * sc.2,
            lty: self.lty,
        }
    }
}

/// Borrowed descriptor for a [`ScenePrimitive::RasterRgba`] image blit across backends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RasterRectSpec<'a> {
    /// Destination `[x, y, width, height]` box (in points or pixels).
    pub(crate) rect: [f64; 4],
    /// Source pixel column count.
    pub(crate) cols: usize,
    /// Source pixel row count.
    pub(crate) rows: usize,
    /// Row-major `RGBA8` pixel buffer.
    pub(crate) rgba: &'a [u8],
    /// Bilinear interpolation flag.
    pub(crate) interpolate: bool,
}

impl<'a> RasterRectSpec<'a> {
    /// Constructs a [`RasterRectSpec`].
    ///
    /// # Arguments
    /// * `rect` - `[x, y, width, height]` destination box.
    /// * `dims` - `(cols, rows)` pixel dimensions.
    /// * `rgba` - Row-major `RGBA8` slice.
    /// * `interpolate` - Bilinear interpolation flag.
    ///
    /// # Returns
    /// [`RasterRectSpec`].
    #[inline]
    pub(crate) const fn new(
        rect: [f64; 4],
        dims: (usize, usize),
        rgba: &'a [u8],
        interpolate: bool,
    ) -> Self {
        Self {
            rect,
            cols: dims.0,
            rows: dims.1,
            rgba,
            interpolate,
        }
    }

    /// Clones `self` into a scaled [`ScenePrimitive::RasterRgba`].
    ///
    /// # Arguments
    /// * `sx` - Horizontal scale factor.
    /// * `sy` - Vertical scale factor.
    ///
    /// # Returns
    /// Scaled [`ScenePrimitive::RasterRgba`].
    fn to_scaled_prim(self, sx: f64, sy: f64) -> ScenePrimitive {
        ScenePrimitive::RasterRgba {
            x: self.rect[0] * sx,
            y: self.rect[1] * sy,
            width: self.rect[2] * sx,
            height: self.rect[3] * sy,
            cols: self.cols,
            rows: self.rows,
            rgba: self.rgba.to_vec(),
            interpolate: self.interpolate,
        }
    }
}

/// Borrowed descriptor for a [`ScenePrimitive::TextSpan`] label across device backends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextSpanSpec<'a> {
    /// Anchor `(x, y)` coordinate (in points or pixels).
    pub(crate) anchor: (f64, f64),
    /// `UTF-8` label string.
    pub(crate) text: &'a str,
    /// Text fill/stroke color.
    pub(crate) col: ColorRgba8,
    /// Font size (in points or pixels).
    pub(crate) font_size: f64,
    /// Font face (`Plain`, `Bold`, `Italic`, `BoldItalic`, `Symbol`).
    pub(crate) font_face: FontFace,
    /// Font family (`""`, `"sans"`, `"serif"`, `"mono"`, `"symbol"`).
    pub(crate) family: &'a str,
    /// `(hadj, vadj)` justification in `[0.0, 1.0]`.
    pub(crate) adj: (f64, f64),
    /// Counter-clockwise rotation angle in degrees.
    pub(crate) rot_deg: f64,
}

impl<'a> TextSpanSpec<'a> {
    /// Constructs a [`TextSpanSpec`].
    ///
    /// # Arguments
    /// * `anchor` - `(x, y)` anchor coordinate.
    /// * `text` - Label string slice.
    /// * `col` - Text color.
    /// * `font` - `(font_size, font_face, family)` tuple.
    /// * `layout` - `(hadj, vadj, rot_deg)` tuple.
    ///
    /// # Returns
    /// [`TextSpanSpec`].
    #[inline]
    pub(crate) const fn new(
        anchor: (f64, f64),
        text: &'a str,
        col: ColorRgba8,
        font: (f64, FontFace, &'a str),
        layout: (f64, f64, f64),
    ) -> Self {
        Self {
            anchor,
            text,
            col,
            font_size: font.0,
            font_face: font.1,
            family: font.2,
            adj: (layout.0, layout.1),
            rot_deg: layout.2,
        }
    }

    /// Clones `self` into a scaled [`ScenePrimitive::TextSpan`].
    ///
    /// # Arguments
    /// * `sc` - `(sx, sy, su)` scale multipliers.
    ///
    /// # Returns
    /// Scaled [`ScenePrimitive::TextSpan`].
    fn to_scaled_prim(self, sc: (f64, f64, f64)) -> ScenePrimitive {
        ScenePrimitive::TextSpan {
            x: self.anchor.0 * sc.0,
            y: self.anchor.1 * sc.1,
            text: self.text.to_owned(),
            col: self.col,
            font_size_pt: self.font_size * sc.2,
            font_face: self.font_face,
            family: self.family.to_owned(),
            hadj: self.adj.0,
            vadj: self.adj.1,
            rot_deg: self.rot_deg,
        }
    }
}

/// Pre-bundled borrowed view of a [`ScenePrimitive`] shared by scaling and device emitters.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DevicePrimView<'a> {
    /// Rectangular clip region `[x, y, width, height]`.
    ClipRect(
        /// `[x, y, width, height]` in points.
        [f64; 4],
    ),
    /// Stroked polyline vertices, color, and stroke style.
    Polyline(
        /// Vertex slice in points.
        &'a [(f64, f64)],
        /// Stroke color.
        ColorRgba8,
        /// Stroke style.
        StrokeStyle,
    ),
    /// Multi-ring polygon vertices, paint, and winding rule.
    Polygon(
        /// Closed rings in points.
        &'a [Vec<(f64, f64)>],
        /// Shape fill and stroke paint.
        ShapePaint,
        /// Even-odd winding flag.
        bool,
    ),
    /// Axis-aligned rectangle `[x, y, width, height]` and paint.
    Rect(
        /// `[x, y, width, height]` in points.
        [f64; 4],
        /// Shape fill and stroke paint.
        ShapePaint,
    ),
    /// Circle `[cx, cy, r]` and paint.
    Circle(
        /// `[cx, cy, r]` in points.
        [f64; 3],
        /// Shape fill and stroke paint.
        ShapePaint,
    ),
    /// Borrowed `RGBA8` raster descriptor.
    Raster(
        /// Raster specification.
        RasterRectSpec<'a>,
    ),
    /// Borrowed `UTF-8` text span descriptor.
    Text(
        /// Text span specification.
        TextSpanSpec<'a>,
    ),
    /// Borrowed `plotmath` expression placement.
    Math(
        /// Anchor `(x, y)` in points.
        (f64, f64),
        /// Plotmath AST node.
        &'a MathExpr,
        /// Ink color.
        ColorRgba8,
        /// Base font size in points.
        f64,
        /// `(hadj, vadj)` justification.
        (f64, f64),
        /// Rotation angle in degrees.
        f64,
    ),
}

impl<'a> DevicePrimView<'a> {
    /// Projects a [`ScenePrimitive`] into a compact borrowed [`DevicePrimView`].
    ///
    /// # Arguments
    /// * `prim` - Source scene primitive.
    ///
    /// # Returns
    /// Borrowed [`DevicePrimView`].
    #[inline]
    pub(crate) fn from_prim(prim: &'a ScenePrimitive) -> Self {
        project_scene_prim(prim)
    }
}

/// Shorthand constructor for [`ShapePaint`].
///
/// # Arguments
/// * `fill` - Optional fill color.
/// * `stroke` - Optional stroke color.
/// * `lwd` - Stroke width in points.
/// * `lty` - Stroke line type.
///
/// # Returns
/// [`ShapePaint`].
#[inline]
const fn mk_paint(
    fill: Option<ColorRgba8>,
    stroke: Option<ColorRgba8>,
    lwd: f64,
    lty: LineType,
) -> ShapePaint {
    ShapePaint::new(fill, stroke, lwd, lty)
}

/// Shorthand constructor for [`DevicePrimView::Raster`].
///
/// # Arguments
/// * `rect` - `[x, y, width, height]` in points.
/// * `dims` - `(cols, rows)` pixel dimensions.
/// * `rgba` - `RGBA8` byte slice.
/// * `interp` - Bilinear interpolation flag.
///
/// # Returns
/// [`DevicePrimView::Raster`].
#[inline]
const fn mk_raster_v(
    rect: [f64; 4],
    dims: (usize, usize),
    rgba: &[u8],
    interp: bool,
) -> DevicePrimView<'_> {
    DevicePrimView::Raster(RasterRectSpec::new(rect, dims, rgba, interp))
}

/// Shorthand constructor for [`DevicePrimView::Text`].
///
/// # Arguments
/// * `pos` - `(x, y)` anchor in points.
/// * `text` - `UTF-8` label slice.
/// * `col` - Text color.
/// * `font` - `(size_pt, face, family)` tuple.
/// * `lay` - `(hadj, vadj, rot_deg)` tuple.
///
/// # Returns
/// [`DevicePrimView::Text`].
#[inline]
const fn mk_text_v<'a>(
    pos: (f64, f64),
    text: &'a str,
    col: ColorRgba8,
    font: (f64, FontFace, &'a str),
    lay: (f64, f64, f64),
) -> DevicePrimView<'a> {
    DevicePrimView::Text(TextSpanSpec::new(pos, text, col, font, lay))
}

/// Top-level [`ScenePrimitive`] projector keeping every arm RHS single-line.
///
/// # Arguments
/// * `prim` - Source scene primitive.
///
/// # Returns
/// Borrowed [`DevicePrimView`].
fn project_scene_prim(prim: &ScenePrimitive) -> DevicePrimView<'_> {
    use DevicePrimView as V;
    use ScenePrimitive as P;
    match prim {
        P::ClipRect {
            x,
            y,
            width: w,
            height: h,
        } => V::ClipRect([*x, *y, *w, *h]),
        P::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ljoin,
        } => V::Polyline(points, *stroke, StrokeStyle::new(*lwd, *lty, *lend, *ljoin)),
        P::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => V::Polygon(rings, mk_paint(*fill, *stroke, *lwd, *lty), *even_odd),
        P::Rect {
            x,
            y,
            width: w,
            height: h,
            fill,
            stroke,
            lwd,
            lty,
        } => V::Rect([*x, *y, *w, *h], mk_paint(*fill, *stroke, *lwd, *lty)),
        P::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => V::Circle([*cx, *cy, *r], mk_paint(*fill, *stroke, *lwd, *lty)),
        P::RasterRgba {
            x,
            y,
            width: w,
            height: h,
            cols,
            rows,
            rgba,
            interpolate,
        } => mk_raster_v([*x, *y, *w, *h], (*cols, *rows), rgba, *interpolate),
        P::TextSpan {
            x,
            y,
            text,
            col,
            font_size_pt: sz,
            font_face: fc,
            family: fam,
            hadj,
            vadj,
            rot_deg: rot,
        } => mk_text_v((*x, *y), text, *col, (*sz, *fc, fam), (*hadj, *vadj, *rot)),
        P::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt: sz,
            hadj,
            vadj,
            rot_deg: rot,
        } => V::Math((*x, *y), expr, *col, *sz, (*hadj, *vadj), *rot),
    }
}

/// Scales a [`ScenePrimitive`] proportionally when `replayPlot` targets a resized device.
///
/// # Arguments
/// * `prim` - Source primitive.
/// * `sx` - Horizontal scale factor.
/// * `sy` - Vertical scale factor.
/// * `su` - Uniform stroke/font scale factor (`sx.min(sy)`).
///
/// # Returns
/// Scaled [`ScenePrimitive`].
pub(crate) fn scale_primitive(prim: &ScenePrimitive, sx: f64, sy: f64, su: f64) -> ScenePrimitive {
    use DevicePrimView as V;
    use ScenePrimitive as P;
    let sc = (sx, sy, su);
    match project_scene_prim(prim) {
        V::ClipRect([x, y, w, h]) => P::ClipRect {
            x: x * sx,
            y: y * sy,
            width: w * sx,
            height: h * sy,
        },
        V::Polyline(pts, stroke, st) => P::Polyline {
            points: pts.iter().map(|&(px, py)| (px * sx, py * sy)).collect(),
            stroke,
            lwd: st.lwd * su,
            lty: st.lty,
            lend: st.lend,
            ljoin: st.ljoin,
        },
        V::Polygon(rings, pt, even_odd) => P::Polygon {
            rings: rings
                .iter()
                .map(|r| r.iter().map(|&(px, py)| (px * sx, py * sy)).collect())
                .collect(),
            fill: pt.fill,
            stroke: pt.stroke,
            lwd: pt.lwd * su,
            lty: pt.lty,
            even_odd,
        },
        V::Rect(r, pt) => pt.scaled_rect(r, sc),
        V::Circle(c, pt) => pt.scaled_circle(c, sc),
        V::Raster(r) => r.to_scaled_prim(sx, sy),
        V::Text(sp) => sp.to_scaled_prim(sc),
        V::Math((x, y), expr, col, sz, (hadj, vadj), rot_deg) => P::MathText {
            x: x * sx,
            y: y * sy,
            expr: expr.clone(),
            col,
            font_size_pt: sz * su,
            hadj,
            vadj,
            rot_deg,
        },
    }
}
