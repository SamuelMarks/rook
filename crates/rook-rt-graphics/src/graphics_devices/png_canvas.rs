// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Software anti-aliased `PNG` rasterizer (`png()`) and `RKCV\x01` `Canvas2D` stream encoder.
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic anti-aliased software PNG rasterization avoids target-dependent FMA rounding"
)]

use super::{
    CanvasStreamOpcode, DevicePrimView, RasterRectSpec, ShapePaint, StrokeStyle, TextSpanSpec,
    WASM_CANVAS_MAGIC, WASM_CANVAS_VERSION, accumulate_subscanline_cov, collect_polygon_edges,
    coord_to_idx, encode_canvas_shape_paint, encode_rgba_png, expand_math_to_primitives,
    glyph_strokes, sample_raster_texel, sdf_segment_distance,
};
use crate::graphics_ir::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, ScenePage, ScenePrimitive,
    f64_channel_to_u8, slice_copy, usize_to_pt_f64,
};

/// Points-to-pixels scale factors `(sx, sy, su)` for software `PNG` rasterization.
#[derive(Debug, Clone, Copy)]
struct PixelScale {
    /// Horizontal points-to-pixels factor.
    sx: f64,
    /// Vertical points-to-pixels factor.
    sy: f64,
    /// Uniform stroke/font points-to-pixels factor (`sx.min(sy)`).
    su: f64,
}

/// Software `RGBA8` framebuffer with active rectangular scissor clip.
struct RasterCanvas {
    /// Width in pixels.
    width: usize,
    /// Height in pixels.
    height: usize,
    /// `[x_min, y_min, x_max_excl, y_max_excl]` scissor clip in pixel coordinates.
    clip: [usize; 4],
    /// Row-major `RGBA8` pixels.
    pixels: Vec<u8>,
}

impl RasterCanvas {
    /// Allocates a new [`RasterCanvas`] filled with `bg`.
    ///
    /// # Arguments
    /// * `width` - Pixel width (`>= 1`).
    /// * `height` - Pixel height (`>= 1`).
    /// * `bg` - Background fill color.
    ///
    /// # Returns
    /// Initialized [`RasterCanvas`].
    fn new(width: usize, height: usize, bg: ColorRgba8) -> Self {
        let total = width.saturating_mul(height);
        let mut pixels = Vec::with_capacity(total.saturating_mul(4));
        for _ in 0..total {
            pixels.extend_from_slice(&[bg.r, bg.g, bg.b, bg.a]);
        }
        Self {
            width,
            height,
            clip: [0, 0, width, height],
            pixels,
        }
    }

    /// Updates the active scissor rectangle in pixel coordinates.
    ///
    /// # Arguments
    /// * `rect` - `[x0, y0, x1, y1]` corner coordinates in pixels.
    fn set_clip(&mut self, rect: [f64; 4]) {
        let [x0, y0, x1, y1] = rect;
        let cx0 = coord_to_idx(x0.min(x1), self.width);
        let cy0 = coord_to_idx(y0.min(y1), self.height);
        let cx1 = coord_to_idx(x0.max(x1).ceil(), self.width);
        let cy1 = coord_to_idx(y0.max(y1).ceil(), self.height);
        self.clip = [cx0, cy0, cx1.max(cx0), cy1.max(cy0)];
    }

    /// Porter-Duff `SRC_OVER` blends `src` with fractional coverage `cov` onto pixel `(px, py)`.
    ///
    /// # Arguments
    /// * `px` - X pixel index (clamped inside `self.clip`).
    /// * `py` - Y pixel index (clamped inside `self.clip`).
    /// * `src` - Source [`ColorRgba8`].
    /// * `cov` - Anti-aliased subpixel coverage in `[0.0, 1.0]`.
    fn blend_pixel(&mut self, px: usize, py: usize, src: ColorRgba8, cov: f64) {
        let sa = (f64::from(src.a) / 255.0) * cov.clamp(0.0, 1.0);
        if sa <= 1.0 / 512.0 {
            return;
        }
        let base = py
            .saturating_mul(self.width)
            .saturating_add(px)
            .saturating_mul(4);
        let dr = f64::from(slice_copy(&self.pixels, base, 0)) / 255.0;
        let dg = f64::from(slice_copy(&self.pixels, base.saturating_add(1), 0)) / 255.0;
        let db = f64::from(slice_copy(&self.pixels, base.saturating_add(2), 0)) / 255.0;
        let da = f64::from(slice_copy(&self.pixels, base.saturating_add(3), 0)) / 255.0;

        let out_a = sa + da * (1.0 - sa);
        let or = ((f64::from(src.r) / 255.0) * sa + dr * da * (1.0 - sa)) / out_a;
        let og = ((f64::from(src.g) / 255.0) * sa + dg * da * (1.0 - sa)) / out_a;
        let ob = ((f64::from(src.b) / 255.0) * sa + db * da * (1.0 - sa)) / out_a;

        for (slot, ch) in self
            .pixels
            .iter_mut()
            .skip(base)
            .take(4)
            .zip([or, og, ob, out_a])
        {
            *slot = f64_channel_to_u8(ch * 255.0);
        }
    }

    /// Draws an anti-aliased line segment `seg` (`[x0, y0, x1, y1]`) using signed-distance coverage.
    ///
    /// # Arguments
    /// * `seg` - `[x0, y0, x1, y1]` segment endpoints in pixels.
    /// * `col` - Stroke color.
    /// * `width_px` - Stroke thickness in pixels.
    /// * `cap` - Line cap style.
    fn draw_aa_segment(&mut self, seg: [f64; 4], col: ColorRgba8, width_px: f64, cap: LineEnd) {
        if !seg.iter().all(|v| v.is_finite()) {
            return;
        }
        let [x0, y0, x1, y1] = seg;
        let half_w = 0.5 * width_px.max(1.0);
        let pad = half_w + 1.5;
        let min_x = coord_to_idx((x0.min(x1) - pad).floor(), self.width).max(self.clip[0]);
        let max_x = coord_to_idx((x0.max(x1) + pad).ceil(), self.width).min(self.clip[2]);
        let min_y = coord_to_idx((y0.min(y1) - pad).floor(), self.height).max(self.clip[1]);
        let max_y = coord_to_idx((y0.max(y1) + pad).ceil(), self.height).min(self.clip[3]);

        for py in min_y..max_y {
            let cy = usize_to_pt_f64(py) + 0.5;
            for px in min_x..max_x {
                let cx = usize_to_pt_f64(px) + 0.5;
                let cov = (half_w + 0.5 - sdf_segment_distance((cx, cy), seg, half_w, cap))
                    .clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, col, cov);
                }
            }
        }
    }

    /// Draws a polyline with optional dash pattern `[on_px, off_px, ...]`.
    ///
    /// # Arguments
    /// * `pts` - Vertex sequence in pixel coordinates.
    /// * `col` - Stroke color.
    /// * `width_px` - Stroke width in pixels.
    /// * `dashes_px` - Dash pattern lengths in pixels (`empty` = solid).
    /// * `cap` - Line cap style.
    fn draw_polyline(
        &mut self,
        pts: &[(f64, f64)],
        col: ColorRgba8,
        width_px: f64,
        dashes_px: &[f64],
        cap: LineEnd,
    ) {
        if pts.len() < 2 || col.is_transparent() {
            return;
        }
        if dashes_px.is_empty() {
            for idx in 0..pts.len().saturating_sub(1) {
                let (x0, y0) = slice_copy(pts, idx, (f64::NAN, f64::NAN));
                let (x1, y1) = slice_copy(pts, idx.saturating_add(1), (f64::NAN, f64::NAN));
                self.draw_aa_segment([x0, y0, x1, y1], col, width_px, cap);
            }
            return;
        }
        let mut dash_idx = 0_usize;
        let mut dash_rem = slice_copy(dashes_px, 0, 4.0).max(0.5);
        let mut pen_down = true;
        for idx in 0..pts.len().saturating_sub(1) {
            let (mut x0, mut y0) = slice_copy(pts, idx, (f64::NAN, f64::NAN));
            let (x1, y1) = slice_copy(pts, idx.saturating_add(1), (f64::NAN, f64::NAN));
            if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
                continue;
            }
            let mut rem_seg = (x1 - x0).hypot(y1 - y0);
            if rem_seg <= 1e-9 {
                continue;
            }
            let (ux, uy) = ((x1 - x0) / rem_seg, (y1 - y0) / rem_seg);
            for _ in 0..65_536 {
                if rem_seg <= 1e-6 {
                    break;
                }
                let step = rem_seg.min(dash_rem);
                let (nx, ny) = (x0 + ux * step, y0 + uy * step);
                if pen_down {
                    self.draw_aa_segment([x0, y0, nx, ny], col, width_px, cap);
                }
                (x0, y0) = (nx, ny);
                rem_seg -= step;
                dash_rem -= step;
                if dash_rem <= 1e-6 {
                    dash_idx = dash_idx
                        .saturating_add(1)
                        .checked_rem(dashes_px.len())
                        .unwrap_or(0);
                    dash_rem = slice_copy(dashes_px, dash_idx, 4.0).max(0.5);
                    pen_down = !pen_down;
                }
            }
        }
    }

    /// Fills a multi-ring polygon using 4x vertical supersampled scanline intersections.
    ///
    /// # Arguments
    /// * `rings` - Closed polygon rings in pixel coordinates.
    /// * `col` - Fill color.
    /// * `even_odd` - `true` for even-odd rule, `false` for non-zero winding.
    fn fill_polygon(&mut self, rings: &[Vec<(f64, f64)>], col: ColorRgba8, even_odd: bool) {
        if col.is_transparent() || rings.is_empty() {
            return;
        }
        let (edges, min_yf, max_yf) = collect_polygon_edges(rings);
        if edges.is_empty() {
            return;
        }
        let py_start = coord_to_idx(min_yf.floor(), self.height).max(self.clip[1]);
        let py_end = coord_to_idx(max_yf.ceil(), self.height).min(self.clip[3]);
        let mut row_cov = vec![0.0_f64; self.width];
        let mut crossings: Vec<(f64, i32)> = Vec::new();
        let clip_x = (self.clip[0], self.clip[2]);

        for py in py_start..py_end {
            for slot in row_cov
                .iter_mut()
                .skip(clip_x.0)
                .take(clip_x.1.saturating_sub(clip_x.0))
            {
                *slot = 0.0;
            }
            for sub in 0..4_u8 {
                let sy = usize_to_pt_f64(py) + (f64::from(sub) + 0.5) * 0.25;
                accumulate_subscanline_cov(
                    &edges,
                    sy,
                    even_odd,
                    clip_x,
                    &mut crossings,
                    &mut row_cov,
                );
            }
            for px in clip_x.0..clip_x.1 {
                let c = slice_copy(&row_cov, px, 0.0);
                if c > 0.0 {
                    self.blend_pixel(px, py, col, c);
                }
            }
        }
    }

    /// Fills an anti-aliased axis-aligned rectangle `[x0, y0] .. [x1, y1]`.
    ///
    /// # Arguments
    /// * `rect` - `[x0, y0, x1, y1]` opposite corners in pixels.
    /// * `col` - Fill color.
    fn fill_aa_rect(&mut self, rect: [f64; 4], col: ColorRgba8) {
        if col.is_transparent() {
            return;
        }
        let [x0, y0, x1, y1] = rect;
        let (lx, rx, ty, by) = (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1));
        let px0 = coord_to_idx(lx.floor(), self.width).max(self.clip[0]);
        let px1 = coord_to_idx(rx.ceil(), self.width).min(self.clip[2]);
        let py0 = coord_to_idx(ty.floor(), self.height).max(self.clip[1]);
        let py1 = coord_to_idx(by.ceil(), self.height).min(self.clip[3]);
        for py in py0..py1 {
            let cy0 = usize_to_pt_f64(py);
            let vert_overlap = (by.min(cy0 + 1.0) - ty.max(cy0)).clamp(0.0, 1.0);
            if vert_overlap <= 0.0 {
                continue;
            }
            for px in px0..px1 {
                let cx0 = usize_to_pt_f64(px);
                let cov = (rx.min(cx0 + 1.0) - lx.max(cx0)).clamp(0.0, 1.0) * vert_overlap;
                if cov > 0.0 {
                    self.blend_pixel(px, py, col, cov);
                }
            }
        }
    }

    /// Draws an anti-aliased filled and/or stroked circle `circle_px` (`[cx, cy, r]`).
    ///
    /// # Arguments
    /// * `circle_px` - `[cx, cy, r]` in pixels.
    /// * `fill` - Optional interior fill color.
    /// * `stroke` - Optional outline stroke color.
    /// * `stroke_w` - Outline stroke width in pixels.
    fn draw_aa_circle(
        &mut self,
        circle_px: [f64; 3],
        fill: Option<ColorRgba8>,
        stroke: Option<ColorRgba8>,
        stroke_w: f64,
    ) {
        let [cx, cy, r] = circle_px;
        if r <= 0.0 {
            return;
        }
        let half_sw = if stroke.is_some() {
            0.5 * stroke_w.max(1.0)
        } else {
            0.0
        };
        let outer = r + half_sw + 1.5;
        let px0 = coord_to_idx((cx - outer).floor(), self.width).max(self.clip[0]);
        let px1 = coord_to_idx((cx + outer).ceil(), self.width).min(self.clip[2]);
        let py0 = coord_to_idx((cy - outer).floor(), self.height).max(self.clip[1]);
        let py1 = coord_to_idx((cy + outer).ceil(), self.height).min(self.clip[3]);
        for py in py0..py1 {
            let y = usize_to_pt_f64(py) + 0.5;
            for px in px0..px1 {
                let d = (usize_to_pt_f64(px) + 0.5 - cx).hypot(y - cy);
                if let Some(fc) = fill.filter(|c| !c.is_transparent()) {
                    let fcov = (r + 0.5 - d).clamp(0.0, 1.0);
                    if fcov > 0.0 {
                        self.blend_pixel(px, py, fc, fcov);
                    }
                }
                if let Some(sc) = stroke.filter(|c| !c.is_transparent()) {
                    let scov = (half_sw + 0.5 - (d - r).abs()).clamp(0.0, 1.0);
                    if scov > 0.0 {
                        self.blend_pixel(px, py, sc, scov);
                    }
                }
            }
        }
    }

    /// Blits an `RGBA8` raster image onto `raster.rect` using nearest-neighbor or bilinear filtering.
    ///
    /// # Arguments
    /// * `raster` - Borrowed [`RasterRectSpec`] with pixel-space `rect`.
    fn blit_raster(&mut self, raster: &RasterRectSpec<'_>) {
        let [x0, y0, dst_w, dst_h] = raster.rect;
        if raster.cols == 0 || raster.rows == 0 || dst_w.abs() <= 1e-6 || dst_h.abs() <= 1e-6 {
            return;
        }
        let lx = if dst_w < 0.0 { x0 + dst_w } else { x0 };
        let ty = if dst_h < 0.0 { y0 + dst_h } else { y0 };
        let (rw, rh) = (dst_w.abs(), dst_h.abs());
        let px0 = coord_to_idx(lx.floor(), self.width).max(self.clip[0]);
        let px1 = coord_to_idx((lx + rw).ceil(), self.width).min(self.clip[2]);
        let py0 = coord_to_idx(ty.floor(), self.height).max(self.clip[1]);
        let py1 = coord_to_idx((ty + rh).ceil(), self.height).min(self.clip[3]);

        for py in py0..py1 {
            let tex_v = ((usize_to_pt_f64(py) + 0.5) - ty) / rh;
            if !(0.0..=1.0).contains(&tex_v) {
                continue;
            }
            for px in px0..px1 {
                let tex_u = ((usize_to_pt_f64(px) + 0.5) - lx) / rw;
                if (0.0..=1.0).contains(&tex_u) {
                    self.blend_pixel(px, py, sample_raster_texel(raster, (tex_u, tex_v)), 1.0);
                }
            }
        }
    }

    /// Renders clean-room scalable Hershey vector-stroke glyphs onto the software framebuffer.
    ///
    /// # Arguments
    /// * `span` - Borrowed [`TextSpanSpec`] with pixel-space `anchor` and `font_size`.
    fn draw_vector_text(&mut self, span: &TextSpanSpec<'_>) {
        if span.col.is_transparent() || span.text.is_empty() || span.font_size <= 0.5 {
            return;
        }
        let font_px = span.font_size;
        let (cell_w, cap_h) = (0.58 * font_px, 0.72 * font_px);
        let horiz_origin = -span.adj.0 * usize_to_pt_f64(span.text.chars().count()) * cell_w;
        let vert_origin = span.adj.1 * cap_h;
        let shear = match span.font_face {
            FontFace::Italic | FontFace::BoldItalic => 0.20,
            FontFace::Plain | FontFace::Bold | FontFace::Symbol => 0.0,
        };
        let stroke_w = match span.font_face {
            FontFace::Bold | FontFace::BoldItalic => (font_px * 0.13).max(1.2),
            FontFace::Plain | FontFace::Italic | FontFace::Symbol => (font_px * 0.09).max(1.0),
        };
        let (sin_a, cos_a) = (-span.rot_deg).to_radians().sin_cos();
        let (x, y) = span.anchor;

        for (idx, ch) in span.text.chars().enumerate() {
            let gx0 = horiz_origin + usize_to_pt_f64(idx) * cell_w;
            for &(u0, v0, u1, v1) in glyph_strokes(ch) {
                let (lx0, ly0) = (
                    gx0 + (u0 * 0.78 + 0.11 + v0 * shear) * cell_w,
                    vert_origin - v0 * cap_h,
                );
                let (lx1, ly1) = (
                    gx0 + (u1 * 0.78 + 0.11 + v1 * shear) * cell_w,
                    vert_origin - v1 * cap_h,
                );
                let seg = [
                    x + lx0 * cos_a - ly0 * sin_a,
                    y + lx0 * sin_a + ly0 * cos_a,
                    x + lx1 * cos_a - ly1 * sin_a,
                    y + lx1 * sin_a + ly1 * cos_a,
                ];
                self.draw_aa_segment(seg, span.col, stroke_w, LineEnd::Round);
            }
        }
    }
}

/// Rasterizes a [`ScenePage`] into a subpixel-anti-aliased `RGBA8` `PNG` image of `(width_px, height_px)`.
///
/// # Arguments
/// * `page` - Source [`ScenePage`].
/// * `width_px` - Target raster width in pixels (`>= 1`).
/// * `height_px` - Target raster height in pixels (`>= 1`).
///
/// # Returns
/// Valid `PNG` image bytes (`zlib`-compressed `IDAT` + `CRC-32`).
#[must_use]
pub fn render_scene_png(page: &ScenePage, width_px: u32, height_px: u32) -> Vec<u8> {
    let w_px = usize::try_from(width_px.max(1)).unwrap_or(1);
    let h_px = usize::try_from(height_px.max(1)).unwrap_or(1);
    let sx = usize_to_pt_f64(w_px) / page.width_pt.max(1.0);
    let sy = usize_to_pt_f64(h_px) / page.height_pt.max(1.0);
    let sc = PixelScale {
        sx,
        sy,
        su: sx.min(sy),
    };

    let mut canvas = RasterCanvas::new(w_px, h_px, page.bg);
    for prim in &page.primitives {
        rasterize_primitive(&mut canvas, prim, sc);
    }
    encode_rgba_png(width_px.max(1), height_px.max(1), &canvas.pixels)
}

/// Dispatches a single [`ScenePrimitive`] onto `canvas` using `sc` point-to-pixel scales.
///
/// # Arguments
/// * `canvas` - Target software [`RasterCanvas`].
/// * `prim` - Scene primitive to rasterize.
/// * `sc` - [`PixelScale`] point-to-pixel multipliers.
fn rasterize_primitive(canvas: &mut RasterCanvas, prim: &ScenePrimitive, sc: PixelScale) {
    match DevicePrimView::from_prim(prim) {
        DevicePrimView::ClipRect([x, y, w, h]) => {
            canvas.set_clip([x * sc.sx, y * sc.sy, (x + w) * sc.sx, (y + h) * sc.sy]);
        }
        DevicePrimView::Polyline(pts, stroke, style) => {
            rasterize_polyline(canvas, pts, stroke, style, sc);
        }
        DevicePrimView::Polygon(rings, paint, eo) => {
            rasterize_polygon(canvas, rings, paint, eo, sc);
        }
        DevicePrimView::Rect(rect, paint) => rasterize_rect(canvas, rect, paint, sc),
        DevicePrimView::Circle([cx, cy, r], paint) => {
            let eff_stroke = if paint.lty == LineType::Blank {
                None
            } else {
                paint.stroke
            };
            canvas.draw_aa_circle(
                [cx * sc.sx, cy * sc.sy, r * sc.su],
                paint.fill,
                eff_stroke,
                paint.lwd * sc.su,
            );
        }
        DevicePrimView::Raster(mut r) => {
            r.rect = [
                r.rect[0] * sc.sx,
                r.rect[1] * sc.sy,
                r.rect[2] * sc.sx,
                r.rect[3] * sc.sy,
            ];
            canvas.blit_raster(&r);
        }
        DevicePrimView::Text(mut sp) => {
            sp.anchor = (sp.anchor.0 * sc.sx, sp.anchor.1 * sc.sy);
            sp.font_size *= sc.su;
            canvas.draw_vector_text(&sp);
        }
        DevicePrimView::Math(pos, expr, col, sz, adj, rot) => {
            for child in expand_math_to_primitives(pos, expr, col, sz, adj, rot) {
                rasterize_primitive(canvas, &child, sc);
            }
        }
    }
}

/// Scales and strokes a [`ScenePrimitive::Polyline`] onto `canvas`.
///
/// # Arguments
/// * `canvas` - Target [`RasterCanvas`].
/// * `points` - Vertex list in points.
/// * `stroke` - Stroke color.
/// * `style` - [`StrokeStyle`] parameters.
/// * `sc` - [`PixelScale`] multipliers.
fn rasterize_polyline(
    canvas: &mut RasterCanvas,
    points: &[(f64, f64)],
    stroke: ColorRgba8,
    style: StrokeStyle,
    sc: PixelScale,
) {
    if style.lty == LineType::Blank {
        return;
    }
    let scaled: Vec<(f64, f64)> = points
        .iter()
        .map(|&(px, py)| (px * sc.sx, py * sc.sy))
        .collect();
    let dashes: Vec<f64> = style
        .lty
        .dash_pattern_pt(style.lwd)
        .into_iter()
        .map(|d| d * sc.su)
        .collect();
    canvas.draw_polyline(&scaled, stroke, style.lwd * sc.su, &dashes, style.lend);
}

/// Scales, fills, and outlines a [`ScenePrimitive::Polygon`] onto `canvas`.
///
/// # Arguments
/// * `canvas` - Target [`RasterCanvas`].
/// * `rings` - Closed vertex rings in points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
/// * `even_odd` - Even-odd winding rule flag.
/// * `sc` - [`PixelScale`] multipliers.
fn rasterize_polygon(
    canvas: &mut RasterCanvas,
    rings: &[Vec<(f64, f64)>],
    paint: ShapePaint,
    even_odd: bool,
    sc: PixelScale,
) {
    let scaled_rings: Vec<Vec<(f64, f64)>> = rings
        .iter()
        .map(|r| r.iter().map(|&(px, py)| (px * sc.sx, py * sc.sy)).collect())
        .collect();
    if let Some(fc) = paint.fill {
        canvas.fill_polygon(&scaled_rings, fc, even_odd);
    }
    if paint.lty != LineType::Blank
        && let Some(sc_col) = paint.stroke
    {
        let dashes: Vec<f64> = paint
            .lty
            .dash_pattern_pt(paint.lwd)
            .into_iter()
            .map(|d| d * sc.su)
            .collect();
        for ring in &scaled_rings {
            if let Some(&first) = ring.first() {
                let mut closed = ring.clone();
                closed.push(first);
                canvas.draw_polyline(&closed, sc_col, paint.lwd * sc.su, &dashes, LineEnd::Round);
            }
        }
    }
}

/// Scales, fills, and outlines a [`ScenePrimitive::Rect`] onto `canvas`.
///
/// # Arguments
/// * `canvas` - Target [`RasterCanvas`].
/// * `rect` - `[x, y, width, height]` in points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
/// * `sc` - [`PixelScale`] multipliers.
fn rasterize_rect(canvas: &mut RasterCanvas, rect: [f64; 4], paint: ShapePaint, sc: PixelScale) {
    let [x, y, width, height] = rect;
    let (x0, y0, x1, y1) = (
        x * sc.sx,
        y * sc.sy,
        (x + width) * sc.sx,
        (y + height) * sc.sy,
    );
    if let Some(fc) = paint.fill {
        canvas.fill_aa_rect([x0, y0, x1, y1], fc);
    }
    if paint.lty != LineType::Blank
        && let Some(sc_col) = paint.stroke
    {
        let dashes: Vec<f64> = paint
            .lty
            .dash_pattern_pt(paint.lwd)
            .into_iter()
            .map(|d| d * sc.su)
            .collect();
        let outline = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)];
        canvas.draw_polyline(
            &outline,
            sc_col,
            paint.lwd * sc.su,
            &dashes,
            LineEnd::Square,
        );
    }
}

/// Encodes a [`ScenePage`] into a compact little-endian `RKCV\x01` binary command stream.
///
/// Designed for zero-overhead HTML5 `<canvas>` / `OffscreenCanvas` replay in `share/wasm/rook.mjs`.
///
/// # Arguments
/// * `page` - Source [`ScenePage`].
///
/// # Returns
/// Serialized `RKCV\x01` binary packet.
#[must_use]
pub fn encode_scene_canvas_binary(page: &ScenePage) -> Vec<u8> {
    let mut payload = Vec::with_capacity(page.primitives.len().saturating_mul(48));
    let mut cmd_cnt: u32 = 0;
    for prim in &page.primitives {
        encode_canvas_primitive(&mut payload, &mut cmd_cnt, prim);
    }

    let mut buf = Vec::with_capacity(payload.len().saturating_add(29));
    buf.extend_from_slice(&WASM_CANVAS_MAGIC);
    buf.push(WASM_CANVAS_VERSION);
    buf.extend_from_slice(&page.width_pt.to_le_bytes());
    buf.extend_from_slice(&page.height_pt.to_le_bytes());
    buf.extend_from_slice(&[page.bg.r, page.bg.g, page.bg.b, page.bg.a]);
    buf.extend_from_slice(&cmd_cnt.to_le_bytes());
    buf.extend_from_slice(&payload);
    buf
}

/// Appends a single [`ScenePrimitive`] (or lowered `MathText` children) into a `Canvas2D` stream.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `cmd_cnt` - Incremented by `1` for each concrete opcode emitted.
/// * `prim` - Primitive to serialize.
fn encode_canvas_primitive(buf: &mut Vec<u8>, cmd_cnt: &mut u32, prim: &ScenePrimitive) {
    match DevicePrimView::from_prim(prim) {
        DevicePrimView::ClipRect(rect) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::ClipRect.as_byte());
            for v in rect {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        DevicePrimView::Polyline(pts, stroke, style) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            encode_canvas_polyline(buf, pts, stroke, style);
        }
        DevicePrimView::Polygon(rings, paint, eo) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            encode_canvas_polygon(buf, rings, paint, eo);
        }
        DevicePrimView::Rect(rect, paint) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Rect.as_byte());
            for v in rect {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            encode_canvas_shape_paint(buf, paint);
        }
        DevicePrimView::Circle(circle, paint) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Circle.as_byte());
            for v in circle {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            encode_canvas_shape_paint(buf, paint);
        }
        DevicePrimView::Raster(r) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            encode_canvas_raster(buf, &r);
        }
        DevicePrimView::Text(sp) => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            encode_canvas_text(buf, &sp);
        }
        DevicePrimView::Math(pos, expr, col, sz, adj, rot) => {
            for child in expand_math_to_primitives(pos, expr, col, sz, adj, rot) {
                encode_canvas_primitive(buf, cmd_cnt, &child);
            }
        }
    }
}

/// Encodes a [`CanvasStreamOpcode::Polyline`] record into `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `points` - Vertex coordinates in points.
/// * `stroke` - Stroke color.
/// * `style` - [`StrokeStyle`] parameters.
fn encode_canvas_polyline(
    buf: &mut Vec<u8>,
    points: &[(f64, f64)],
    stroke: ColorRgba8,
    style: StrokeStyle,
) {
    buf.push(CanvasStreamOpcode::Polyline.as_byte());
    buf.extend_from_slice(&[stroke.r, stroke.g, stroke.b, stroke.a]);
    buf.extend_from_slice(&style.lwd.to_le_bytes());
    buf.push(u8::try_from(style.lty.code()).unwrap_or(1));
    buf.push(match style.lend {
        LineEnd::Round => 0,
        LineEnd::Butt => 1,
        LineEnd::Square => 2,
    });
    buf.push(match style.ljoin {
        LineJoin::Round => 0,
        LineJoin::Mitre => 1,
        LineJoin::Bevel => 2,
    });
    buf.extend_from_slice(&u32::try_from(points.len()).unwrap_or(0).to_le_bytes());
    for &(px, py) in points {
        buf.extend_from_slice(&px.to_le_bytes());
        buf.extend_from_slice(&py.to_le_bytes());
    }
}

/// Encodes a [`CanvasStreamOpcode::Polygon`] record into `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `rings` - Closed vertex rings in points.
/// * `paint` - [`ShapePaint`] attributes.
/// * `even_odd` - Even-odd winding rule flag.
fn encode_canvas_polygon(
    buf: &mut Vec<u8>,
    rings: &[Vec<(f64, f64)>],
    paint: ShapePaint,
    even_odd: bool,
) {
    buf.push(CanvasStreamOpcode::Polygon.as_byte());
    encode_canvas_shape_paint(buf, paint);
    buf.push(u8::from(even_odd));
    buf.extend_from_slice(&u32::try_from(rings.len()).unwrap_or(0).to_le_bytes());
    for r in rings {
        buf.extend_from_slice(&u32::try_from(r.len()).unwrap_or(0).to_le_bytes());
        for &(px, py) in r {
            buf.extend_from_slice(&px.to_le_bytes());
            buf.extend_from_slice(&py.to_le_bytes());
        }
    }
}

/// Encodes a [`CanvasStreamOpcode::RasterRgba`] record into `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `raster` - Borrowed [`RasterRectSpec`] descriptor.
fn encode_canvas_raster(buf: &mut Vec<u8>, raster: &RasterRectSpec<'_>) {
    buf.push(CanvasStreamOpcode::RasterRgba.as_byte());
    for v in raster.rect {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&u32::try_from(raster.cols).unwrap_or(0).to_le_bytes());
    buf.extend_from_slice(&u32::try_from(raster.rows).unwrap_or(0).to_le_bytes());
    buf.push(u8::from(raster.interpolate));
    buf.extend_from_slice(&u32::try_from(raster.rgba.len()).unwrap_or(0).to_le_bytes());
    buf.extend_from_slice(raster.rgba);
}

/// Encodes a [`CanvasStreamOpcode::TextSpan`] record into `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `span` - Borrowed [`TextSpanSpec`] descriptor.
fn encode_canvas_text(buf: &mut Vec<u8>, span: &TextSpanSpec<'_>) {
    buf.push(CanvasStreamOpcode::TextSpan.as_byte());
    for v in <[f64; 2]>::from(span.anchor) {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&[span.col.r, span.col.g, span.col.b, span.col.a]);
    buf.extend_from_slice(&span.font_size.to_le_bytes());
    buf.push(u8::try_from(span.font_face.code()).unwrap_or(1));
    for v in [span.adj.0, span.adj.1, span.rot_deg] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    for bytes in [span.family.as_bytes(), span.text.as_bytes()] {
        buf.extend_from_slice(&u32::try_from(bytes.len()).unwrap_or(0).to_le_bytes());
        buf.extend_from_slice(bytes);
    }
}
