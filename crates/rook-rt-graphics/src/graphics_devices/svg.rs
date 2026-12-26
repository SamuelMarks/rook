// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic standalone W3C `SVG` 1.1 vector emitter (`svg()`).
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic SVG 1.1 coordinate output avoids target-dependent FMA rounding"
)]

use super::{
    DevicePrimView, RasterRectSpec, ShapePaint, StrokeStyle, TextSpanSpec, encode_base64,
    encode_rgba_png, expand_math_to_primitives,
};
use crate::graphics_ir::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, ScenePage, ScenePrimitive,
};
use core::fmt::Write as _;

/// Escapes XML special characters (`&`, `<`, `>`, `"`, `'`).
///
/// # Arguments
/// * `raw` - Input `UTF-8` string.
///
/// # Returns
/// XML-safe escaped string.
fn xml_escape(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\'' => s.push_str("&apos;"),
            other => s.push(other),
        }
    }
    s
}

/// Formats an `SVG` `fill` or `stroke` attribute pair (including `*-opacity` when `0 < a < 255`).
///
/// # Arguments
/// * `attr_name` - `"fill"` or `"stroke"`.
/// * `color_opt` - Optional [`ColorRgba8`].
///
/// # Returns
/// `SVG` attribute fragment.
fn svg_paint_attrs(attr_name: &str, color_opt: Option<ColorRgba8>) -> String {
    let Some(c) = color_opt.filter(|col| !col.is_transparent()) else {
        return format!("{attr_name}=\"none\"");
    };
    let hex = format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b);
    if c.a == 255 {
        format!("{attr_name}=\"{hex}\"")
    } else {
        let op = f64::from(c.a) / 255.0;
        format!("{attr_name}=\"{hex}\" {attr_name}-opacity=\"{op:.4}\"")
    }
}

/// Formats `SVG` stroke dash, line-cap, and line-join attributes.
///
/// # Arguments
/// * `style` - [`StrokeStyle`] parameters.
///
/// # Returns
/// `SVG` stroke style attribute string.
fn svg_stroke_style(style: StrokeStyle) -> String {
    let cap = match style.lend {
        LineEnd::Round => "round",
        LineEnd::Butt => "butt",
        LineEnd::Square => "square",
    };
    let join = match style.ljoin {
        LineJoin::Round => "round",
        LineJoin::Mitre => "miter",
        LineJoin::Bevel => "bevel",
    };
    let mut out = format!(
        "stroke-width=\"{:.2}\" stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\"",
        style.lwd.max(0.1)
    );
    let dashes = style.lty.dash_pattern_pt(style.lwd);
    if !dashes.is_empty() {
        let joined: Vec<String> = dashes.into_iter().map(|d| format!("{d:.2}")).collect();
        let _ = write!(out, " stroke-dasharray=\"{}\"", joined.join(","));
    }
    out
}

/// Mutable emission buffers and `<clipPath>` state while serializing an `SVG` 1.1 page.
struct SvgEmitCtx {
    /// Destination `SVG` body markup buffer.
    body: String,
    /// Destination `<defs>` clip-path markup buffer.
    defs: String,
    /// Monotonic `<clipPath>` identifier counter.
    clip_seq: usize,
    /// Whether a `<g clip-path="...">` group is currently open.
    open_clip_group: bool,
}

impl SvgEmitCtx {
    /// Appends a single [`ScenePrimitive`] as `SVG` 1.1 markup onto `self.body` and `self.defs`.
    ///
    /// # Arguments
    /// * `override_indent` - Optional indentation override for nested `<g class="rook-plotmath">`.
    /// * `prim` - Primitive to emit.
    fn emit_primitive(&mut self, override_indent: Option<&str>, prim: &ScenePrimitive) {
        let indent = override_indent.unwrap_or(if self.open_clip_group { "    " } else { "  " });
        match DevicePrimView::from_prim(prim) {
            DevicePrimView::ClipRect(rect) => self.emit_clip_rect(rect),
            DevicePrimView::Polyline(pts, stroke, style) => {
                emit_svg_polyline(&mut self.body, indent, pts, stroke, style);
            }
            DevicePrimView::Polygon(rings, paint, eo) => {
                emit_svg_polygon(&mut self.body, indent, rings, paint, eo);
            }
            DevicePrimView::Rect(rect, paint) => emit_svg_rect(&mut self.body, indent, rect, paint),
            DevicePrimView::Circle(c, paint) => emit_svg_circle(&mut self.body, indent, c, paint),
            DevicePrimView::Raster(r) => emit_svg_raster(&mut self.body, indent, &r),
            DevicePrimView::Text(sp) => emit_svg_text(&mut self.body, indent, &sp),
            DevicePrimView::Math(pos, expr, col, sz, adj, rot) => {
                let expanded = expand_math_to_primitives(pos, expr, col, sz, adj, rot);
                let _ = writeln!(self.body, "{indent}<g class=\"rook-plotmath\">");
                let child_indent = format!("{indent}  ");
                for child in &expanded {
                    self.emit_primitive(Some(&child_indent), child);
                }
                let _ = writeln!(self.body, "{indent}</g>");
            }
        }
    }

    /// Opens a new `<clipPath>` definition and `<g clip-path="...">` group, closing any active clip group.
    ///
    /// # Arguments
    /// * `rect` - `[x, y, width, height]` clip bounds in points.
    fn emit_clip_rect(&mut self, rect: [f64; 4]) {
        if self.open_clip_group {
            self.body.push_str("  </g>\n");
        }
        self.clip_seq = self.clip_seq.saturating_add(1);
        let id_num = self.clip_seq;
        let [x, y, width, height] = rect;
        let _ = writeln!(
            self.defs,
            "    <clipPath id=\"rook_clip_{id_num}\"><rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\"/></clipPath>",
            width.max(0.0),
            height.max(0.0)
        );
        let _ = writeln!(self.body, "  <g clip-path=\"url(#rook_clip_{id_num})\">");
        self.open_clip_group = true;
    }
}

/// Emits an `SVG` `<polyline>` element when at least 2 finite vertices and a visible stroke exist.
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `points` - Vertex list in points.
/// * `stroke` - Stroke color.
/// * `style` - [`StrokeStyle`] parameters.
fn emit_svg_polyline(
    out: &mut String,
    indent: &str,
    points: &[(f64, f64)],
    stroke: ColorRgba8,
    style: StrokeStyle,
) {
    if points.len() < 2 || style.lty == LineType::Blank || stroke.is_transparent() {
        return;
    }
    let pts: Vec<String> = points
        .iter()
        .filter(|(px, py)| px.is_finite() && py.is_finite())
        .map(|(px, py)| format!("{px:.2},{py:.2}"))
        .collect();
    if pts.len() >= 2 {
        let st_paint = svg_paint_attrs("stroke", Some(stroke));
        let st_style = svg_stroke_style(style);
        let _ = writeln!(
            out,
            "{indent}<polyline fill=\"none\" {st_paint} {st_style} points=\"{}\"/>",
            pts.join(" ")
        );
    }
}

/// Emits a multi-ring `SVG` `<path>` element for a filled/stroked polygon.
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `rings` - Closed vertex rings in points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
/// * `even_odd` - `true` for `"evenodd"` fill rule, `false` for `"nonzero"`.
fn emit_svg_polygon(
    out: &mut String,
    indent: &str,
    rings: &[Vec<(f64, f64)>],
    paint: ShapePaint,
    even_odd: bool,
) {
    let mut d = String::new();
    for ring in rings {
        let mut iter = ring
            .iter()
            .filter(|(px, py)| px.is_finite() && py.is_finite());
        if let Some(&(fx, fy)) = iter.next() {
            let _ = write!(d, "M {fx:.2} {fy:.2}");
            for &(px, py) in iter {
                let _ = write!(d, " L {px:.2} {py:.2}");
            }
            d.push_str(" Z ");
        }
    }
    if !d.is_empty() {
        let eff_stroke = if paint.lty == LineType::Blank {
            None
        } else {
            paint.stroke
        };
        let f_paint = svg_paint_attrs("fill", paint.fill);
        let s_paint = svg_paint_attrs("stroke", eff_stroke);
        let s_style = svg_stroke_style(StrokeStyle {
            lwd: paint.lwd,
            lty: paint.lty,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        });
        let rule = if even_odd { "evenodd" } else { "nonzero" };
        let _ = writeln!(
            out,
            "{indent}<path d=\"{}\" fill-rule=\"{rule}\" {f_paint} {s_paint} {s_style}/>",
            d.trim_end()
        );
    }
}

/// Emits an `SVG` `<rect>` element normalizing negative widths or heights.
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `rect` - `[x, y, width, height]` in points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
fn emit_svg_rect(out: &mut String, indent: &str, rect: [f64; 4], paint: ShapePaint) {
    let [x, y, width, height] = rect;
    let rx = if width < 0.0 { x + width } else { x };
    let ry = if height < 0.0 { y + height } else { y };
    let rw = width.abs();
    let rh = height.abs();
    let eff_stroke = if paint.lty == LineType::Blank {
        None
    } else {
        paint.stroke
    };
    let f_paint = svg_paint_attrs("fill", paint.fill);
    let s_paint = svg_paint_attrs("stroke", eff_stroke);
    let s_style = svg_stroke_style(StrokeStyle {
        lwd: paint.lwd,
        lty: paint.lty,
        lend: LineEnd::Square,
        ljoin: LineJoin::Mitre,
    });
    let _ = writeln!(
        out,
        "{indent}<rect x=\"{rx:.2}\" y=\"{ry:.2}\" width=\"{rw:.2}\" height=\"{rh:.2}\" {f_paint} {s_paint} {s_style}/>"
    );
}

/// Emits an `SVG` `<circle>` element.
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `circle` - `[cx, cy, r]` in points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
fn emit_svg_circle(out: &mut String, indent: &str, circle: [f64; 3], paint: ShapePaint) {
    let [cx, cy, r] = circle;
    let eff_stroke = if paint.lty == LineType::Blank {
        None
    } else {
        paint.stroke
    };
    let f_paint = svg_paint_attrs("fill", paint.fill);
    let s_paint = svg_paint_attrs("stroke", eff_stroke);
    let s_style = svg_stroke_style(StrokeStyle {
        lwd: paint.lwd,
        lty: paint.lty,
        lend: LineEnd::Round,
        ljoin: LineJoin::Round,
    });
    let _ = writeln!(
        out,
        "{indent}<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{:.2}\" {f_paint} {s_paint} {s_style}/>",
        r.max(0.0)
    );
}

/// Emits an inline `Base64` `PNG` `<image>` element for a [`RasterRectSpec`].
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `raster` - Borrowed [`RasterRectSpec`] image descriptor.
fn emit_svg_raster(out: &mut String, indent: &str, raster: &RasterRectSpec<'_>) {
    let cw = u32::try_from(raster.cols).unwrap_or(0);
    let rh = u32::try_from(raster.rows).unwrap_or(0);
    if cw > 0 && rh > 0 {
        let [x, y, width, height] = raster.rect;
        let png_bytes = encode_rgba_png(cw, rh, raster.rgba);
        let b64 = encode_base64(&png_bytes);
        let rendering = if raster.interpolate {
            "auto"
        } else {
            "pixelated"
        };
        let _ = writeln!(
            out,
            "{indent}<image x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\" preserveAspectRatio=\"none\" image-rendering=\"{rendering}\" href=\"data:image/png;base64,{b64}\"/>",
            width.abs(),
            height.abs()
        );
    }
}

/// Emits an `SVG` `<text>` element with font family, weight, style, anchor, and rotation.
///
/// # Arguments
/// * `out` - Destination `SVG` body buffer.
/// * `indent` - Leading whitespace prefix.
/// * `span` - Borrowed [`TextSpanSpec`] text descriptor.
fn emit_svg_text(out: &mut String, indent: &str, span: &TextSpanSpec<'_>) {
    if span.col.is_transparent() || span.text.is_empty() {
        return;
    }
    let fam_css = match span.family.to_ascii_lowercase().as_str() {
        "serif" | "times" => "Times, 'Times New Roman', serif",
        "mono" | "courier" => "Courier, 'Courier New', monospace",
        _ => "Helvetica, Arial, sans-serif",
    };
    let weight = match span.font_face {
        FontFace::Bold | FontFace::BoldItalic => "bold",
        FontFace::Plain | FontFace::Italic | FontFace::Symbol => "normal",
    };
    let style = match span.font_face {
        FontFace::Italic | FontFace::BoldItalic => "italic",
        FontFace::Plain | FontFace::Bold | FontFace::Symbol => "normal",
    };
    let (hadj, vadj) = span.adj;
    let anchor = if (hadj - 0.5).abs() < 0.15 {
        "middle"
    } else if hadj >= 0.85 {
        "end"
    } else {
        "start"
    };
    let dy_shift = vadj * 0.74 * span.font_size;
    let f_paint = svg_paint_attrs("fill", Some(span.col));
    let (x, y) = span.anchor;
    let transform_attr = if span.rot_deg.abs() > 1e-6 {
        format!(
            " transform=\"translate({x:.2},{y:.2}) rotate({:.2})\"",
            -span.rot_deg
        )
    } else {
        format!(" transform=\"translate({x:.2},{y:.2})\"")
    };
    let _ = writeln!(
        out,
        "{indent}<text x=\"0.00\" y=\"{dy_shift:.2}\"{transform_attr} font-family=\"{fam_css}\" font-size=\"{:.2}\" font-weight=\"{weight}\" font-style=\"{style}\" text-anchor=\"{anchor}\" {f_paint}>{}</text>",
        span.font_size,
        xml_escape(span.text)
    );
}

/// Renders a single [`ScenePage`] into a deterministic, self-contained W3C `SVG` 1.1 document.
///
/// # Arguments
/// * `page` - Source [`ScenePage`].
///
/// # Returns
/// Complete `UTF-8` `SVG` 1.1 document text.
#[must_use]
pub fn render_scene_svg(page: &ScenePage) -> String {
    let w = page.width_pt.max(1.0);
    let h = page.height_pt.max(1.0);
    let mut ctx = SvgEmitCtx {
        body: String::new(),
        defs: String::new(),
        clip_seq: 0,
        open_clip_group: false,
    };
    if !page.bg.is_transparent() {
        let bg_paint = svg_paint_attrs("fill", Some(page.bg));
        let _ = writeln!(
            ctx.body,
            "  <rect x=\"0.00\" y=\"0.00\" width=\"{w:.2}\" height=\"{h:.2}\" {bg_paint} stroke=\"none\"/>"
        );
    }
    for prim in &page.primitives {
        ctx.emit_primitive(None, prim);
    }
    if ctx.open_clip_group {
        ctx.body.push_str("  </g>\n");
    }

    let mut svg = String::with_capacity(
        ctx.body
            .len()
            .saturating_add(ctx.defs.len())
            .saturating_add(256),
    );
    let _ = writeln!(svg, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{w:.2}pt\" height=\"{h:.2}pt\" viewBox=\"0 0 {w:.2} {h:.2}\">"
    );
    if !ctx.defs.is_empty() {
        svg.push_str("  <defs>\n");
        svg.push_str(&ctx.defs);
        svg.push_str("  </defs>\n");
    }
    svg.push_str(&ctx.body);
    svg.push_str("</svg>\n");
    svg
}
