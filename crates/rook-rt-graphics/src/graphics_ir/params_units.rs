// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `GraphicalParams` (`par`), `CoordUnit`, `UnitExpr`, `ViewportTransform`, and layout grid specs.
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic par() and unit resolution geometry avoids target-dependent FMA rounding"
)]

use super::{
    CM_PER_INCH, ColorRgba8, FontFace, LineEnd, LineJoin, LineType, MM_PER_INCH, PT_PER_INCH,
    measure_text_width_pt, slice_copy,
};
use rook_error::{RookError, RookResult};

/// Traversal order across `par("mfrow")` (`RowMajor`) versus `par("mfcol")` (`ColMajor`) panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MultiFigureOrder {
    /// Row-major cell traversal (`par(mfrow = c(nr, nc))`).
    RowMajor,
    /// Column-major cell traversal (`par(mfcol = c(nr, nc))`).
    ColMajor,
}

impl MultiFigureOrder {
    /// Returns `true` when panels advance in row-major (`mfrow`) order.
    ///
    /// # Returns
    /// `true` for [`Self::RowMajor`], `false` for [`Self::ColMajor`].
    #[must_use]
    pub const fn is_by_row(self) -> bool {
        matches!(self, Self::RowMajor)
    }
}

/// Page-clearing policy for the next `plot.new()` frame (`par("new")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NextFrameMode {
    /// Start a new figure cell or fresh page (`par(new = FALSE)`).
    NewPage,
    /// Overlay the next high-level plot onto the current page (`par(new = TRUE)`).
    OverlayCurrent,
}

impl NextFrameMode {
    /// Converts a boolean `par(new = ...)` flag into [`NextFrameMode`].
    ///
    /// # Arguments
    /// * `overlay` - `true` for [`Self::OverlayCurrent`], `false` for [`Self::NewPage`].
    ///
    /// # Returns
    /// Corresponding [`NextFrameMode`].
    #[must_use]
    pub const fn from_overlay_flag(overlay: bool) -> Self {
        if overlay {
            Self::OverlayCurrent
        } else {
            Self::NewPage
        }
    }

    /// Returns `true` when `par("new")` requests overlaying the active page.
    ///
    /// # Returns
    /// `true` for [`Self::OverlayCurrent`], `false` for [`Self::NewPage`].
    #[must_use]
    pub const fn is_overlay(self) -> bool {
        matches!(self, Self::OverlayCurrent)
    }
}

/// Complete base `graphics::par(...)` state attached to each open graphics device.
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
    /// Multi-figure cell advancement order (`mfrow` row-major vs `mfcol` column-major).
    pub mf_order: MultiFigureOrder,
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
    /// Page-clearing vs overlay behavior for the next `plot.new()` call (`new`).
    pub next_frame: NextFrameMode,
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
            mf_order: MultiFigureOrder::RowMajor,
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
            next_frame: NextFrameMode::NewPage,
        }
    }

    /// Margin line height in device points (`1.2 * ps * cex`, matching R's `cin[2]`).
    ///
    /// # Returns
    /// Line spacing in points.
    #[inline]
    #[must_use]
    pub const fn line_height_pt(&self) -> f64 {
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
    /// * `unit_str` - Unit string (`"npc"`, `"native"`, `"inches"`, `"cm"`, `"mm"`, `"pt"`, `"lines"`, `"snpc"`).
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
    /// Constructs a validated [`ViewportTransform`].
    ///
    /// # Arguments
    /// * `bounds_pt` - `[left_pt, top_pt, width_pt, height_pt]` rectangle in device points (`width_pt > 0`, `height_pt > 0`).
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
    pub fn new(
        bounds_pt: [f64; 4],
        xscale: [f64; 2],
        yscale: [f64; 2],
        font_size_pt: f64,
        line_height_pt: f64,
    ) -> RookResult<Self> {
        let [left_pt, top_pt, width_pt, height_pt] = bounds_pt;
        if !bounds_pt.iter().all(|v| v.is_finite()) || width_pt <= 0.0 || height_pt <= 0.0 {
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

    /// Builds the active base-plot [`ViewportTransform`] from `(page_width_pt, page_height_pt)` and [`GraphicalParams`].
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
            [left_pt, top_pt, right_pt - left_pt, bottom_pt - top_pt],
            [par.usr[0], par.usr[1]],
            [par.usr[2], par.usr[3]],
            par.ps * par.cex,
            par.line_height_pt(),
        )?;
        vp.xlog = par.xlog;
        vp.ylog = par.ylog;
        Ok(vp)
    }

    /// Converts a length/extent [`UnitExpr`] along horizontal (`is_x = true`) or vertical (`false`) axis into points.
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

    /// Maps a position [`UnitExpr`] along Y (growing upward from bottom-left) into device Y points.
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
    /// Computes the normalized `[x0, x1, y0, y1]` (`[0, 1]` bottom-up R `fig` box) for `panel_id`.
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

/// Active node in a device's `grid::` viewport stack (`pushViewport` / `popViewport` / `upViewport`).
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
