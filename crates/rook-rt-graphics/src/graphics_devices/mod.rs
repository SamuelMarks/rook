// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust deterministic `SVG`, `PDF` 1.7, `PNG`, and `Canvas2D` emitters (`rook-rt-graphics::graphics_devices`).
//!
//! Operates directly on [`crate::graphics_ir::ScenePage`] with zero external `cairo`, `X11`,
//! `Quartz`, or `GDI` system dependencies.
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic vector/raster geometry avoids target-dependent FMA rounding"
)]

/// Multi-page `PDF` 1.7 `xref` / Catalog / Helvetica Type1 stream emitter (`render_pages_pdf`).
///
mod pdf;
/// Anti-aliased software `PNG` rasterizer (`render_scene_png`) and `RKCV\x01` `Canvas2D` encoder.
///
mod png_canvas;
/// Deterministic standalone W3C `SVG` 1.1 vector emitter (`render_scene_svg`).
///
mod svg;

pub use pdf::render_pages_pdf;
pub use png_canvas::{encode_scene_canvas_binary, render_scene_png};
pub use svg::render_scene_svg;

use crate::graphics_ir::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, MathExpr, ScenePrimitive, f64_channel_to_u8,
    layout_math_expr, slice_copy, usize_to_pt_f64,
};
pub(crate) use crate::graphics_ir::{
    DevicePrimView, RasterRectSpec, ShapePaint, StrokeStyle, TextSpanSpec,
};
use rook_rt_io::compression::{crc32_ieee, zlib_compress};

/// Binary magic header (`"RKCV"`) for `wasmCanvasDevice` scene packets.
pub const WASM_CANVAS_MAGIC: [u8; 4] = *b"RKCV";

/// Protocol version (`1`) for `wasmCanvasDevice` binary command streams.
pub const WASM_CANVAS_VERSION: u8 = 1;

/// `Base64` encoding alphabet (`RFC 4648`) used for inline `SVG` `<image href="data:image/png;base64,...">`.
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Binary opcode tags inside a `RKCV\x01` `wasmCanvasDevice` frame packet.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasStreamOpcode {
    /// `ClipRect(x: f64, y: f64, w: f64, h: f64)`.
    ClipRect = 1,
    /// `Polyline(rgba: [u8; 4], lwd: f64, lty: u8, lend: u8, ljoin: u8, n: u32, [x: f64, y: f64]*n)`.
    Polyline = 2,
    /// `Polygon(has_fill, fill, has_stroke, stroke, lwd, lty, even_odd, n_rings, rings...)`.
    Polygon = 3,
    /// `Rect(x, y, w, h, has_fill, fill, has_stroke, stroke, lwd, lty)`.
    Rect = 4,
    /// `Circle(cx, cy, r, has_fill, fill, has_stroke, stroke, lwd, lty)`.
    Circle = 5,
    /// `RasterRgba(x, y, w, h, cols, rows, interp, byte_len, rgba_bytes)`.
    RasterRgba = 6,
    /// `TextSpan(x, y, rgba, size_pt, face, hadj, vadj, rot_deg, family, text)`.
    TextSpan = 7,
}

impl CanvasStreamOpcode {
    /// Returns the wire-format tag byte (`1..=7`) for this opcode.
    ///
    /// # Returns
    /// Wire-format opcode byte.
    #[must_use]
    pub const fn as_byte(self) -> u8 {
        match self {
            Self::ClipRect => 1,
            Self::Polyline => 2,
            Self::Polygon => 3,
            Self::Rect => 4,
            Self::Circle => 5,
            Self::RasterRgba => 6,
            Self::TextSpan => 7,
        }
    }
}

/// Appends a 5-byte `[has_color: u8, r, g, b, a]` optional color field onto `dst`.
///
/// # Arguments
/// * `dst` - Destination byte buffer.
/// * `c_opt` - Optional [`ColorRgba8`].
pub(crate) fn push_canvas_opt_col(dst: &mut Vec<u8>, c_opt: Option<ColorRgba8>) {
    if let Some(c) = c_opt.filter(|col| !col.is_transparent()) {
        dst.extend_from_slice(&[1, c.r, c.g, c.b, c.a]);
    } else {
        dst.extend_from_slice(&[0, 0, 0, 0, 0]);
    }
}

/// Appends shared `[fill, stroke, lwd_f64_le, lty_u8]` shape paint bytes onto `buf`.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `paint` - [`ShapePaint`] attributes.
pub(crate) fn encode_canvas_shape_paint(buf: &mut Vec<u8>, paint: ShapePaint) {
    push_canvas_opt_col(buf, paint.fill);
    let eff_stroke = if paint.lty == LineType::Blank {
        None
    } else {
        paint.stroke
    };
    push_canvas_opt_col(buf, eff_stroke);
    buf.extend_from_slice(&paint.lwd.to_le_bytes());
    buf.push(u8::try_from(paint.lty.code()).unwrap_or(1));
}

/// Thin `core::fmt::Write` adapter over `&mut Vec<u8>`.
pub(crate) struct VectorWriter<'a>(
    /// Destination byte buffer.
    pub(crate) &'a mut Vec<u8>,
);

impl core::fmt::Write for VectorWriter<'_> {
    /// Appends `UTF-8` bytes of `s` onto the backing byte vector.
    ///
    /// # Arguments
    /// * `s` - String fragment.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible (`Ok(())` always).
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// Wraps `raw_stream` into a `PDF` `<< ... /Length N [/Filter /FlateDecode] >> stream ... endstream` object.
///
/// # Arguments
/// * `raw_stream` - Uncompressed stream payload.
/// * `compress` - Whether to compress with `zlib` (`/FlateDecode`).
/// * `extra_dict` - Extra `PDF` dictionary entries (e.g. `/Type /XObject ...`).
///
/// # Returns
/// Serialized `PDF` stream object body.
pub(crate) fn build_pdf_stream_obj(raw_stream: &[u8], compress: bool, extra_dict: &str) -> Vec<u8> {
    use core::fmt::Write as _;
    let payload = if compress {
        zlib_compress(raw_stream)
    } else {
        raw_stream.to_vec()
    };
    let filter_str = if compress {
        " /Filter /FlateDecode"
    } else {
        ""
    };
    let mut out = Vec::with_capacity(payload.len().saturating_add(96));
    let _ = write!(
        VectorWriter(&mut out),
        "<<{extra_dict} /Length {}{filter_str} >>\nstream\n",
        payload.len()
    );
    out.extend_from_slice(&payload);
    out.extend_from_slice(b"\nendstream");
    out
}

/// Encodes `bytes` as standard `RFC 4648` `Base64` ASCII text.
///
/// # Arguments
/// * `bytes` - Raw byte slice.
///
/// # Returns
/// `Base64`-encoded `String`.
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity((bytes.len().saturating_add(2) / 3).saturating_mul(4));
    let mut i = 0_usize;
    while i < bytes.len() {
        let b0 = usize::from(slice_copy(bytes, i, 0));
        let has1 = i.saturating_add(1) < bytes.len();
        let has2 = i.saturating_add(2) < bytes.len();
        let b1 = if has1 {
            usize::from(slice_copy(bytes, i.saturating_add(1), 0))
        } else {
            0
        };
        let b2 = if has2 {
            usize::from(slice_copy(bytes, i.saturating_add(2), 0))
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(slice_copy(
            BASE64_TABLE,
            (triple >> 18) & 0x3F,
            b'A',
        )));
        out.push(char::from(slice_copy(
            BASE64_TABLE,
            (triple >> 12) & 0x3F,
            b'A',
        )));
        out.push(if has1 {
            char::from(slice_copy(BASE64_TABLE, (triple >> 6) & 0x3F, b'A'))
        } else {
            '='
        });
        out.push(if has2 {
            char::from(slice_copy(BASE64_TABLE, triple & 0x3F, b'A'))
        } else {
            '='
        });
        i = i.saturating_add(3);
    }
    out
}

/// Expands a positioned [`MathExpr`] into concrete `TextSpan` and `Polyline` primitives.
///
/// # Arguments
/// * `anchor_pt` - Anchor `(x, y)` coordinate in points.
/// * `expr` - Plotmath expression tree.
/// * `col` - Ink color.
/// * `font_size_pt` - Base font size in points.
/// * `adj` - `(hadj, vadj)` justification in `[0, 1]`.
/// * `rot_deg` - Counter-clockwise rotation angle in degrees.
///
/// # Returns
/// Lowered vector of [`ScenePrimitive`]s.
#[must_use]
pub fn expand_math_to_primitives(
    anchor_pt: (f64, f64),
    expr: &MathExpr,
    col: ColorRgba8,
    font_size_pt: f64,
    adj: (f64, f64),
    rot_deg: f64,
) -> Vec<ScenePrimitive> {
    let (x, y) = anchor_pt;
    let (hadj, vadj) = adj;
    let layout = layout_math_expr(expr, font_size_pt);
    let offset_horiz = -hadj * layout.width_pt;
    let total_h = layout.ascent_pt + layout.descent_pt;
    let offset_vert = (vadj * total_h) - layout.descent_pt;
    let rad = (-rot_deg).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let map_pt = |lx: f64, ly: f64| -> (f64, f64) {
        let rx = offset_horiz + lx;
        let ry = offset_vert + ly;
        (x + rx * cos_a - ry * sin_a, y + rx * sin_a + ry * cos_a)
    };

    let mut out = Vec::with_capacity(layout.spans.len().saturating_add(layout.rules.len()));
    for rl in layout.rules {
        let pts: Vec<(f64, f64)> = rl
            .points
            .into_iter()
            .map(|(px, py)| map_pt(px, py))
            .collect();
        out.push(ScenePrimitive::Polyline {
            points: pts,
            stroke: col,
            lwd: rl.lwd_pt,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
    }
    for sp in layout.spans {
        let (sx, sy) = map_pt(sp.dx_pt, sp.dy_pt);
        let family = if sp.face == FontFace::Symbol {
            "symbol"
        } else {
            "sans"
        };
        out.push(ScenePrimitive::TextSpan {
            x: sx,
            y: sy,
            text: sp.text,
            col,
            font_size_pt: sp.font_size_pt,
            font_face: sp.face,
            family: family.to_owned(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg,
        });
    }
    out
}

/// Encodes a row-major `RGBA8` pixel buffer into a standard `RFC 2083` `PNG` binary image.
///
/// Uses `zlib`-compressed `IDAT` scanlines and reflected `IEEE 802.3` `CRC-32` chunk trailers.
///
/// # Arguments
/// * `width_px` - Image width in pixels (`>= 1`).
/// * `height_px` - Image height in pixels (`>= 1`).
/// * `rgba` - Row-major `RGBA8` pixel buffer.
///
/// # Returns
/// Valid `PNG` image bytes.
#[must_use]
pub fn encode_rgba_png(width_px: u32, height_px: u32, rgba: &[u8]) -> Vec<u8> {
    let w = width_px.max(1);
    let h = height_px.max(1);
    let w_usize = usize::try_from(w).unwrap_or(1);
    let h_usize = usize::try_from(h).unwrap_or(1);
    let row_bytes = w_usize.saturating_mul(4);

    let mut raw_scanlines = Vec::with_capacity(h_usize.saturating_mul(row_bytes.saturating_add(1)));
    for row in 0..h_usize {
        raw_scanlines.push(0_u8);
        let base = row.saturating_mul(row_bytes);
        for col_byte in 0..row_bytes {
            raw_scanlines.push(slice_copy(rgba, base.saturating_add(col_byte), 0));
        }
    }
    let idat_payload = zlib_compress(&raw_scanlines);

    let mut png = Vec::with_capacity(idat_payload.len().saturating_add(64));
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let wb = w.to_be_bytes();
    let hb = h.to_be_bytes();
    let ihdr = [
        wb[0], wb[1], wb[2], wb[3], hb[0], hb[1], hb[2], hb[3], 8, 6, 0, 0, 0,
    ];
    append_png_chunk(&mut png, *b"IHDR", &ihdr);
    append_png_chunk(&mut png, *b"IDAT", &idat_payload);
    append_png_chunk(&mut png, *b"IEND", &[]);
    png
}

/// Appends a framed `PNG` chunk (`[len_be32][tag_4][payload][crc32_be32]`) onto `dst`.
///
/// # Arguments
/// * `dst` - Destination `PNG` byte buffer.
/// * `tag` - 4-byte ASCII chunk type.
/// * `payload` - Chunk data bytes.
fn append_png_chunk(dst: &mut Vec<u8>, tag: [u8; 4], payload: &[u8]) {
    let len_u32 = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    dst.extend_from_slice(&len_u32.to_be_bytes());
    let crc_start = dst.len();
    dst.extend_from_slice(&tag);
    dst.extend_from_slice(payload);
    let crc = crc32_ieee(dst.get(crc_start..).unwrap_or(&[]));
    dst.extend_from_slice(&crc.to_be_bytes());
}

/// Non-horizontal polygon edge segment `(x0, y0, x1, y1)` in pixel coordinates.
pub(crate) type ScanlineEdge = (f64, f64, f64, f64);

/// Converts a non-negative `f64` coordinate into a clamped pixel index `0..=limit`.
///
/// # Arguments
/// * `val` - Floating-point pixel coordinate.
/// * `limit` - Upper bound index.
///
/// # Returns
/// Clamped integer pixel index in `0..=limit`.
pub(crate) fn coord_to_idx(val: f64, limit: usize) -> usize {
    let max_f = usize_to_pt_f64(limit);
    if !(0.0..=max_f).contains(&val) {
        return if val >= max_f { limit } else { 0 };
    }
    let fl = val.floor();
    let mut lo = 0_usize;
    let mut hi = limit;
    while lo < hi {
        let mid = lo.saturating_add((hi.saturating_sub(lo).saturating_add(1)) / 2);
        if usize_to_pt_f64(mid) <= fl {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    lo
}

/// Computes signed distance from pixel center `center` to segment `seg` (`[x0, y0, x1, y1]`) under `cap`.
///
/// # Arguments
/// * `center` - `(cx, cy)` pixel center coordinate.
/// * `seg` - `[x0, y0, x1, y1]` segment endpoints in pixels.
/// * `half_w` - Half stroke width in pixels.
/// * `cap` - [`LineEnd`] cap geometry.
///
/// # Returns
/// Unsigned distance in pixels from `center` to the capped segment centerline.
pub(crate) fn sdf_segment_distance(
    center: (f64, f64),
    seg: [f64; 4],
    half_w: f64,
    cap: LineEnd,
) -> f64 {
    let (cx, cy) = center;
    let [x0, y0, x1, y1] = seg;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let seg_len = dx.hypot(dy);
    if seg_len <= 1e-9 {
        return (cx - x0).hypot(cy - y0);
    }
    let proj = ((cx - x0) * dx + (cy - y0) * dy) / seg_len;
    let perp = ((cx - x0) * (-dy) + (cy - y0) * dx).abs() / seg_len;
    match cap {
        LineEnd::Round => {
            let t = (proj / seg_len).clamp(0.0, 1.0);
            (cx - (x0 + t * dx)).hypot(cy - (y0 + t * dy))
        }
        LineEnd::Butt => {
            let along_excess = if proj < 0.0 {
                -proj
            } else if proj > seg_len {
                proj - seg_len
            } else {
                0.0
            };
            perp.max(along_excess)
        }
        LineEnd::Square => {
            let along_excess = if proj < -half_w {
                -half_w - proj
            } else if proj > seg_len + half_w {
                proj - (seg_len + half_w)
            } else {
                0.0
            };
            perp.max(along_excess)
        }
    }
}

/// Collects non-horizontal finite edges `(x0, y0, x1, y1)` and `(min_y, max_y)` bounds across `rings`.
///
/// # Arguments
/// * `rings` - Closed polygon rings in pixel coordinates.
///
/// # Returns
/// `(edges, min_y, max_y)` tuple.
pub(crate) fn collect_polygon_edges(rings: &[Vec<(f64, f64)>]) -> (Vec<ScanlineEdge>, f64, f64) {
    let mut min_yf = f64::INFINITY;
    let mut max_yf = f64::NEG_INFINITY;
    let mut edges: Vec<ScanlineEdge> = Vec::new();
    for ring in rings {
        let valid: Vec<(f64, f64)> = ring
            .iter()
            .copied()
            .filter(|(px, py)| px.is_finite() && py.is_finite())
            .collect();
        if valid.len() < 3 {
            continue;
        }
        for idx in 0..valid.len() {
            let (x0, y0) = slice_copy(&valid, idx, (0.0, 0.0));
            let (x1, y1) = slice_copy(
                &valid,
                idx.saturating_add(1).checked_rem(valid.len()).unwrap_or(0),
                (0.0, 0.0),
            );
            min_yf = min_yf.min(y0).min(y1);
            max_yf = max_yf.max(y0).max(y1);
            if (y1 - y0).abs() > 1e-9 {
                edges.push((x0, y0, x1, y1));
            }
        }
    }
    (edges, min_yf, max_yf)
}

/// Accumulates fractional horizontal anti-aliased span coverage `[xl, xr]` into `row_cov`.
///
/// # Arguments
/// * `row_cov` - Per-pixel coverage accumulator row.
/// * `clip_x` - `(clip_x0, clip_x1)` horizontal scissor bounds.
/// * `span` - `(xl, xr)` horizontal span edges in pixels.
/// * `weight` - Sub-scanline weight (`0.25` for 4x supersampling).
pub(crate) fn accumulate_span_cov(
    row_cov: &mut [f64],
    clip_x: (usize, usize),
    span: (f64, f64),
    weight: f64,
) {
    let (xl, xr) = span;
    if xr <= xl {
        return;
    }
    let p0 = coord_to_idx(xl.floor(), row_cov.len()).max(clip_x.0);
    let p1 = coord_to_idx(xr.ceil(), row_cov.len()).min(clip_x.1);
    for (px, dst) in row_cov.iter_mut().enumerate().take(p1).skip(p0) {
        let cell_l = usize_to_pt_f64(px);
        let cell_r = cell_l + 1.0;
        let overlap = (xr.min(cell_r) - xl.max(cell_l)).clamp(0.0, 1.0);
        *dst += overlap * weight;
    }
}

/// Evaluates one sub-scanline at `sy` across `edges` and accumulates `0.25` coverage spans into `row_cov`.
///
/// # Arguments
/// * `edges` - Non-horizontal polygon edges `(x0, y0, x1, y1)`.
/// * `sy` - Sub-scanline vertical pixel coordinate.
/// * `even_odd` - `true` for even-odd rule, `false` for non-zero winding.
/// * `clip_x` - `(clip_x0, clip_x1)` horizontal scissor bounds.
/// * `crossings` - Reusable `(x_cross, dir)` scratch vector.
/// * `row_cov` - Per-pixel coverage accumulator row.
pub(crate) fn accumulate_subscanline_cov(
    edges: &[ScanlineEdge],
    sy: f64,
    even_odd: bool,
    clip_x: (usize, usize),
    crossings: &mut Vec<(f64, i32)>,
    row_cov: &mut [f64],
) {
    crossings.clear();
    for &(x0, y0, x1, y1) in edges {
        let (ylo, yhi, dir) = if y0 < y1 {
            (y0, y1, 1_i32)
        } else {
            (y1, y0, -1_i32)
        };
        if sy >= ylo && sy < yhi {
            let t = (sy - y0) / (y1 - y0);
            crossings.push((x0 + t * (x1 - x0), dir));
        }
    }
    crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
    if even_odd {
        let mut pair = 0_usize;
        while pair.saturating_add(1) < crossings.len() {
            let xl = crossings.get(pair).map_or(0.0, |c| c.0);
            let xr = crossings.get(pair.saturating_add(1)).map_or(0.0, |c| c.0);
            accumulate_span_cov(row_cov, clip_x, (xl, xr), 0.25);
            pair = pair.saturating_add(2);
        }
    } else {
        let mut winding = 0_i32;
        let mut seg_start = 0.0_f64;
        for &(cx, dir) in crossings.iter() {
            let prev = winding;
            winding = winding.saturating_add(dir);
            if prev == 0 {
                seg_start = cx;
            } else if winding == 0 {
                accumulate_span_cov(row_cov, clip_x, (seg_start, cx), 0.25);
            }
        }
    }
}

/// Samples a nearest-neighbor or bilinearly filtered `RGBA8` texel at normalized `(tex_u, tex_v)`.
///
/// # Arguments
/// * `raster` - Source [`RasterRectSpec`].
/// * `uv` - `(tex_u, tex_v)` normalized texture coordinates in `[0.0, 1.0]`.
///
/// # Returns
/// Sampled [`ColorRgba8`].
pub(crate) fn sample_raster_texel(raster: &RasterRectSpec<'_>, uv: (f64, f64)) -> ColorRgba8 {
    let (cols, rows, rgba) = (raster.cols, raster.rows, raster.rgba);
    let sample = |sx: usize, sy: usize| -> [f64; 4] {
        let base = sy
            .min(rows.saturating_sub(1))
            .saturating_mul(cols)
            .saturating_add(sx.min(cols.saturating_sub(1)))
            .saturating_mul(4);
        [
            f64::from(slice_copy(rgba, base, 0)),
            f64::from(slice_copy(rgba, base.saturating_add(1), 0)),
            f64::from(slice_copy(rgba, base.saturating_add(2), 0)),
            f64::from(slice_copy(rgba, base.saturating_add(3), 0)),
        ]
    };
    if raster.interpolate && cols > 1 && rows > 1 {
        let max_x = usize_to_pt_f64(cols.saturating_sub(1));
        let max_y = usize_to_pt_f64(rows.saturating_sub(1));
        let gx = (uv.0 * max_x).clamp(0.0, max_x);
        let gy = (uv.1 * max_y).clamp(0.0, max_y);
        let ix = coord_to_idx(gx, cols.saturating_sub(1));
        let iy = coord_to_idx(gy, rows.saturating_sub(1));
        let fx = gx - usize_to_pt_f64(ix);
        let fy = gy - usize_to_pt_f64(iy);
        let (c00, c10) = (sample(ix, iy), sample(ix.saturating_add(1), iy));
        let (c01, c11) = (
            sample(ix, iy.saturating_add(1)),
            sample(ix.saturating_add(1), iy.saturating_add(1)),
        );
        let bilerp = |k: usize| -> u8 {
            let top = slice_copy(&c00, k, 0.0) * (1.0 - fx) + slice_copy(&c10, k, 0.0) * fx;
            let bot = slice_copy(&c01, k, 0.0) * (1.0 - fx) + slice_copy(&c11, k, 0.0) * fx;
            f64_channel_to_u8(top * (1.0 - fy) + bot * fy)
        };
        ColorRgba8::new(bilerp(0), bilerp(1), bilerp(2), bilerp(3))
    } else {
        let ix = coord_to_idx(uv.0 * usize_to_pt_f64(cols), cols.saturating_sub(1));
        let iy = coord_to_idx(uv.1 * usize_to_pt_f64(rows), rows.saturating_sub(1));
        let px = sample(ix, iy);
        ColorRgba8::new(
            f64_channel_to_u8(px[0]),
            f64_channel_to_u8(px[1]),
            f64_channel_to_u8(px[2]),
            f64_channel_to_u8(px[3]),
        )
    }
}

/// Normalized `[u0, v0, u1, v1]` Hershey vector glyph stroke segment.
type GlyphSeg = (f64, f64, f64, f64);

/// Indexed bank of multi-segment Hershey glyph stroke tables (`0..=20`).
const GLYPH_BANK: [&[GlyphSeg]; 21] = [
    &[
        (0.15, 0.15, 0.15, 0.85),
        (0.15, 0.85, 0.85, 0.85),
        (0.85, 0.85, 0.85, 0.15),
        (0.85, 0.15, 0.15, 0.15),
    ],
    &[
        (0.1, 0.9, 0.9, 0.9),
        (0.9, 0.9, 0.1, 0.0),
        (0.1, 0.0, 0.9, 0.0),
    ],
    &[
        (0.1, 1.0, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.0),
        (0.2, 0.5, 0.9, 0.5),
        (0.1, 0.0, 0.9, 0.0),
    ],
    &[
        (0.1, 1.0, 0.1, 0.45),
        (0.1, 0.45, 0.9, 0.45),
        (0.75, 1.0, 0.75, 0.0),
    ],
    &[
        (0.9, 1.0, 0.1, 1.0),
        (0.1, 1.0, 0.1, 0.5),
        (0.1, 0.5, 0.9, 0.5),
        (0.9, 0.5, 0.9, 0.0),
        (0.9, 0.0, 0.1, 0.0),
    ],
    &[
        (0.85, 1.0, 0.1, 1.0),
        (0.1, 1.0, 0.1, 0.0),
        (0.1, 0.0, 0.9, 0.0),
        (0.9, 0.0, 0.9, 0.5),
        (0.9, 0.5, 0.1, 0.5),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.0),
        (0.1, 0.0, 0.9, 0.0),
        (0.1, 0.5, 0.9, 0.5),
    ],
    &[
        (0.1, 1.0, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.0),
        (0.1, 1.0, 0.1, 0.5),
        (0.1, 0.5, 0.9, 0.5),
    ],
    &[
        (0.1, 0.0, 0.5, 1.0),
        (0.5, 1.0, 0.9, 0.0),
        (0.25, 0.38, 0.75, 0.38),
    ],
    &[
        (0.9, 1.0, 0.1, 1.0),
        (0.1, 1.0, 0.1, 0.0),
        (0.1, 0.0, 0.9, 0.0),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.85, 0.75),
        (0.85, 0.75, 0.85, 0.25),
        (0.85, 0.25, 0.1, 0.0),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 1.0),
        (0.1, 0.5, 0.75, 0.5),
        (0.1, 0.0, 0.9, 0.0),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 1.0),
        (0.1, 0.5, 0.75, 0.5),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.9, 0.0, 0.9, 1.0),
        (0.1, 0.5, 0.9, 0.5),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.5, 0.4),
        (0.5, 0.4, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.0),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 0.0),
        (0.9, 0.0, 0.9, 1.0),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.5),
        (0.9, 0.5, 0.1, 0.5),
    ],
    &[
        (0.1, 0.0, 0.1, 1.0),
        (0.1, 1.0, 0.9, 1.0),
        (0.9, 1.0, 0.9, 0.5),
        (0.9, 0.5, 0.1, 0.5),
        (0.45, 0.5, 0.9, 0.0),
    ],
    &[
        (0.1, 1.0, 0.1, 0.0),
        (0.1, 0.0, 0.9, 0.0),
        (0.9, 0.0, 0.9, 1.0),
    ],
    &[
        (0.1, 1.0, 0.5, 0.5),
        (0.9, 1.0, 0.5, 0.5),
        (0.5, 0.5, 0.5, 0.0),
    ],
    &[
        (0.15, 0.0, 0.15, 0.85),
        (0.15, 0.85, 0.85, 0.85),
        (0.85, 0.85, 0.85, 0.0),
        (0.15, 0.42, 0.85, 0.42),
    ],
];

/// Clean-room normalized `[u0, v0, u1, v1]` vector stroke table for ASCII and mathematical symbols.
///
/// # Arguments
/// * `ch` - Unicode character to stroke.
///
/// # Returns
/// Static slice of `(u0, v0, u1, v1)` normalized glyph line segments.
pub(crate) const fn glyph_strokes(ch: char) -> &'static [GlyphSeg] {
    match ch {
        ' ' => &[],
        '-' | '\u{2212}' => &[(0.1, 0.45, 0.9, 0.45)],
        '+' => &[(0.1, 0.45, 0.9, 0.45), (0.5, 0.15, 0.5, 0.75)],
        '=' => &[(0.1, 0.32, 0.9, 0.32), (0.1, 0.58, 0.9, 0.58)],
        '.' => &[(0.45, 0.0, 0.55, 0.08)],
        ',' => &[(0.5, 0.08, 0.35, -0.15)],
        ':' => &[(0.45, 0.1, 0.55, 0.18), (0.45, 0.55, 0.55, 0.63)],
        '/' => &[(0.1, 0.0, 0.9, 1.0)],
        '(' | '[' | '{' => &[(0.7, 1.0, 0.35, 0.5), (0.35, 0.5, 0.7, 0.0)],
        ')' | ']' | '}' => &[(0.3, 1.0, 0.65, 0.5), (0.65, 0.5, 0.3, 0.0)],
        '0' | 'O' | 'o' => GLYPH_BANK[0],
        '1' | 'I' | 'i' | 'l' | '|' => &[(0.5, 0.0, 0.5, 1.0)],
        '2' | 'Z' | 'z' => GLYPH_BANK[1],
        '3' => GLYPH_BANK[2],
        '4' => GLYPH_BANK[3],
        '5' | 'S' | 's' => GLYPH_BANK[4],
        '6' | 'G' | 'b' => GLYPH_BANK[5],
        '7' => &[(0.1, 1.0, 0.9, 1.0), (0.9, 1.0, 0.35, 0.0)],
        '8' | 'B' => GLYPH_BANK[6],
        '9' | 'g' | 'q' => GLYPH_BANK[7],
        'A' | 'a' => GLYPH_BANK[8],
        'C' | 'c' => GLYPH_BANK[9],
        'D' | 'd' => GLYPH_BANK[10],
        'E' | 'e' => GLYPH_BANK[11],
        'F' | 'f' => GLYPH_BANK[12],
        'H' | 'h' => GLYPH_BANK[13],
        'L' => &[(0.1, 1.0, 0.1, 0.0), (0.1, 0.0, 0.9, 0.0)],
        'M' | 'm' => GLYPH_BANK[14],
        'N' | 'n' => GLYPH_BANK[15],
        'P' | 'p' => GLYPH_BANK[16],
        'R' | 'r' => GLYPH_BANK[17],
        'T' | 't' => &[(0.1, 1.0, 0.9, 1.0), (0.5, 1.0, 0.5, 0.0)],
        'U' | 'u' | 'V' | 'v' => GLYPH_BANK[18],
        'X' | 'x' | '*' | '\u{00D7}' => &[(0.1, 0.0, 0.9, 1.0), (0.1, 1.0, 0.9, 0.0)],
        'Y' | 'y' => GLYPH_BANK[19],
        _ => GLYPH_BANK[20],
    }
}
