// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust deterministic `SVG`, `PDF` 1.7, `PNG`, and `Canvas2D` emitters (`rook-rt::graphics_devices`).
//!
//! Operates directly on [`crate::graphics_ir::ScenePage`] with zero external `cairo`, `X11`,
//! `Quartz`, or `GDI` system dependencies.
#![allow(clippy::suboptimal_flops)]

use crate::compression::{crc32_ieee, zlib_compress};
use crate::graphics_ir::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, MathExpr, PdfColorModel, ScenePage,
    ScenePrimitive, f64_channel_to_u8, layout_math_expr, measure_text_width_pt, slice_copy,
    usize_to_pt_f64,
};
use core::fmt::Write as _;

/// Binary magic header (`"RKCV"`) for `wasmCanvasDevice` scene packets.
pub const WASM_CANVAS_MAGIC: [u8; 4] = *b"RKCV";

/// Protocol version (`1`) for `wasmCanvasDevice` binary command streams.
pub const WASM_CANVAS_VERSION: u8 = 1;

/// Base64 encoding alphabet (`RFC 4648`) used for inline SVG `<image href="data:image/png;base64,...">`.
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Encodes `bytes` as standard `RFC 4648` Base64 ASCII text.
///
/// # Arguments
/// * `bytes` - Raw byte slice.
///
/// # Returns
/// Base64-encoded `String`.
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
        if has1 {
            out.push(char::from(slice_copy(
                BASE64_TABLE,
                (triple >> 6) & 0x3F,
                b'A',
            )));
        } else {
            out.push('=');
        }
        if has2 {
            out.push(char::from(slice_copy(BASE64_TABLE, triple & 0x3F, b'A')));
        } else {
            out.push('=');
        }
        i = i.saturating_add(3);
    }
    out
}

/// Expands a positioned [`MathExpr`] into concrete [`ScenePrimitive::TextSpan`] and
/// [`ScenePrimitive::Polyline`] primitives honoring `(x, y, hadj, vadj, rot_deg)`.
///
/// # Arguments
/// * `x` - Anchor X coordinate in points.
/// * `y` - Anchor Y coordinate in points.
/// * `expr` - Plotmath expression tree.
/// * `col` - Ink color.
/// * `font_size_pt` - Base font size in points.
/// * `hadj` - Horizontal justification (`[0, 1]`).
/// * `vadj` - Vertical justification (`[0, 1]`).
/// * `rot_deg` - Counter-clockwise rotation angle in degrees.
///
/// # Returns
/// Lowered vector of [`ScenePrimitive`]s.
#[allow(clippy::too_many_arguments)]
#[must_use]
pub fn expand_math_to_primitives(
    x: f64,
    y: f64,
    expr: &MathExpr,
    col: ColorRgba8,
    font_size_pt: f64,
    hadj: f64,
    vadj: f64,
    rot_deg: f64,
) -> Vec<ScenePrimitive> {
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
            "symbol".to_owned()
        } else {
            "sans".to_owned()
        };
        out.push(ScenePrimitive::TextSpan {
            x: sx,
            y: sy,
            text: sp.text,
            col,
            font_size_pt: sp.font_size_pt,
            font_face: sp.face,
            family,
            hadj: 0.0,
            vadj: 0.0,
            rot_deg,
        });
    }
    out
}

// =============================================================================
// 1. Deterministic W3C SVG 1.1 Vector Emitter (`svg()`)
// =============================================================================

/// Escapes XML special characters (`&`, `<`, `>`, `"`, `'`).
///
/// # Arguments
/// * `raw` - Input UTF-8 string.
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

/// Formats an SVG `fill` or `stroke` attribute pair (including `*-opacity` when `0 < a < 255`).
///
/// # Arguments
/// * `attr_name` - `"fill"` or `"stroke"`.
/// * `color_opt` - Optional [`ColorRgba8`].
///
/// # Returns
/// SVG attribute fragment.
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

/// Formats SVG stroke dash/cap/join attributes.
///
/// # Arguments
/// * `lwd` - Line width in points.
/// * `lty` - [`LineType`].
/// * `lend` - [`LineEnd`].
/// * `ljoin` - [`LineJoin`].
///
/// # Returns
/// SVG attribute string.
fn svg_stroke_style(lwd: f64, lty: LineType, lend: LineEnd, ljoin: LineJoin) -> String {
    let cap = match lend {
        LineEnd::Round => "round",
        LineEnd::Butt => "butt",
        LineEnd::Square => "square",
    };
    let join = match ljoin {
        LineJoin::Round => "round",
        LineJoin::Mitre => "miter",
        LineJoin::Bevel => "bevel",
    };
    let mut out = format!(
        "stroke-width=\"{:.2}\" stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\"",
        lwd.max(0.1)
    );
    let dashes = lty.dash_pattern_pt(lwd);
    if !dashes.is_empty() {
        let joined: Vec<String> = dashes.into_iter().map(|d| format!("{d:.2}")).collect();
        let _ = write!(out, " stroke-dasharray=\"{}\"", joined.join(","));
    }
    out
}

/// Renders a single [`ScenePage`] into a deterministic, self-contained W3C SVG 1.1 document.
///
/// # Arguments
/// * `page` - Source [`ScenePage`].
///
/// # Returns
/// Complete UTF-8 SVG 1.1 document text.
#[must_use]
pub fn render_scene_svg(page: &ScenePage) -> String {
    let w = page.width_pt.max(1.0);
    let h = page.height_pt.max(1.0);
    let mut defs = String::new();
    let mut body = String::new();
    if !page.bg.is_transparent() {
        let bg_paint = svg_paint_attrs("fill", Some(page.bg));
        let _ = writeln!(
            body,
            "  <rect x=\"0.00\" y=\"0.00\" width=\"{w:.2}\" height=\"{h:.2}\" {bg_paint} stroke=\"none\"/>"
        );
    }

    let mut clip_seq: usize = 0;
    let mut open_clip_group = false;
    for prim in &page.primitives {
        emit_svg_primitive(
            &mut body,
            &mut defs,
            &mut clip_seq,
            &mut open_clip_group,
            None,
            prim,
        );
    }
    if open_clip_group {
        body.push_str("  </g>\n");
    }

    let mut svg = String::with_capacity(body.len().saturating_add(defs.len()).saturating_add(256));
    let _ = writeln!(svg, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{w:.2}pt\" height=\"{h:.2}pt\" viewBox=\"0 0 {w:.2} {h:.2}\">"
    );
    if !defs.is_empty() {
        svg.push_str("  <defs>\n");
        svg.push_str(&defs);
        svg.push_str("  </defs>\n");
    }
    svg.push_str(&body);
    svg.push_str("</svg>\n");
    svg
}

/// Appends a single [`ScenePrimitive`] as SVG 1.1 markup onto `out` (and `<clipPath>` entries onto `defs`).
///
/// # Arguments
/// * `out` - Destination SVG body buffer.
/// * `defs` - Destination `<defs>` buffer.
/// * `clip_seq` - Monotonic clip-path ID counter.
/// * `open_clip_group` - Tracks whether a `<g clip-path="...">` group is currently open.
/// * `override_indent` - Optional indentation override for nested `<g class="rook-plotmath">` children.
/// * `prim` - Primitive to emit.
#[allow(clippy::too_many_lines)]
fn emit_svg_primitive(
    out: &mut String,
    defs: &mut String,
    clip_seq: &mut usize,
    open_clip_group: &mut bool,
    override_indent: Option<&str>,
    prim: &ScenePrimitive,
) {
    let indent = override_indent.unwrap_or(if *open_clip_group { "    " } else { "  " });
    match prim {
        ScenePrimitive::ClipRect {
            x,
            y,
            width,
            height,
        } => {
            if *open_clip_group {
                out.push_str("  </g>\n");
            }
            *clip_seq = clip_seq.saturating_add(1);
            let id_num = *clip_seq;
            let _ = writeln!(
                defs,
                "    <clipPath id=\"rook_clip_{id_num}\"><rect x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\"/></clipPath>",
                width.max(0.0),
                height.max(0.0)
            );
            let _ = writeln!(out, "  <g clip-path=\"url(#rook_clip_{id_num})\">");
            *open_clip_group = true;
        }
        ScenePrimitive::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ljoin,
        } => {
            if points.len() < 2 || *lty == LineType::Blank || stroke.is_transparent() {
                return;
            }
            let pts: Vec<String> = points
                .iter()
                .filter(|(px, py)| px.is_finite() && py.is_finite())
                .map(|(px, py)| format!("{px:.2},{py:.2}"))
                .collect();
            if pts.len() >= 2 {
                let st_paint = svg_paint_attrs("stroke", Some(*stroke));
                let st_style = svg_stroke_style(*lwd, *lty, *lend, *ljoin);
                let _ = writeln!(
                    out,
                    "{indent}<polyline fill=\"none\" {st_paint} {st_style} points=\"{}\"/>",
                    pts.join(" ")
                );
            }
        }
        ScenePrimitive::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => {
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
                let eff_stroke = if *lty == LineType::Blank {
                    None
                } else {
                    *stroke
                };
                let f_paint = svg_paint_attrs("fill", *fill);
                let s_paint = svg_paint_attrs("stroke", eff_stroke);
                let s_style = svg_stroke_style(*lwd, *lty, LineEnd::Round, LineJoin::Round);
                let rule = if *even_odd { "evenodd" } else { "nonzero" };
                let _ = writeln!(
                    out,
                    "{indent}<path d=\"{}\" fill-rule=\"{rule}\" {f_paint} {s_paint} {s_style}/>",
                    d.trim_end()
                );
            }
        }
        ScenePrimitive::Rect {
            x,
            y,
            width,
            height,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let rx = if *width < 0.0 { x + width } else { *x };
            let ry = if *height < 0.0 { y + height } else { *y };
            let rw = width.abs();
            let rh = height.abs();
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            let f_paint = svg_paint_attrs("fill", *fill);
            let s_paint = svg_paint_attrs("stroke", eff_stroke);
            let s_style = svg_stroke_style(*lwd, *lty, LineEnd::Square, LineJoin::Mitre);
            let _ = writeln!(
                out,
                "{indent}<rect x=\"{rx:.2}\" y=\"{ry:.2}\" width=\"{rw:.2}\" height=\"{rh:.2}\" {f_paint} {s_paint} {s_style}/>"
            );
        }
        ScenePrimitive::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            let f_paint = svg_paint_attrs("fill", *fill);
            let s_paint = svg_paint_attrs("stroke", eff_stroke);
            let s_style = svg_stroke_style(*lwd, *lty, LineEnd::Round, LineJoin::Round);
            let _ = writeln!(
                out,
                "{indent}<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"{:.2}\" {f_paint} {s_paint} {s_style}/>",
                r.max(0.0)
            );
        }
        ScenePrimitive::RasterRgba {
            x,
            y,
            width,
            height,
            cols,
            rows,
            rgba,
            interpolate,
        } => {
            let cw = u32::try_from(*cols).unwrap_or(0);
            let rh = u32::try_from(*rows).unwrap_or(0);
            if cw > 0 && rh > 0 {
                let png_bytes = encode_rgba_png(cw, rh, rgba);
                let b64 = encode_base64(&png_bytes);
                let rendering = if *interpolate { "auto" } else { "pixelated" };
                let _ = writeln!(
                    out,
                    "{indent}<image x=\"{x:.2}\" y=\"{y:.2}\" width=\"{:.2}\" height=\"{:.2}\" preserveAspectRatio=\"none\" image-rendering=\"{rendering}\" href=\"data:image/png;base64,{b64}\"/>",
                    width.abs(),
                    height.abs()
                );
            }
        }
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
        } => {
            if col.is_transparent() || text.is_empty() {
                return;
            }
            let fam_css = match family.to_ascii_lowercase().as_str() {
                "serif" | "times" => "Times, 'Times New Roman', serif",
                "mono" | "courier" => "Courier, 'Courier New', monospace",
                _ => "Helvetica, Arial, sans-serif",
            };
            let weight = match font_face {
                FontFace::Bold | FontFace::BoldItalic => "bold",
                FontFace::Plain | FontFace::Italic | FontFace::Symbol => "normal",
            };
            let style = match font_face {
                FontFace::Italic | FontFace::BoldItalic => "italic",
                FontFace::Plain | FontFace::Bold | FontFace::Symbol => "normal",
            };
            let anchor = if (*hadj - 0.5).abs() < 0.15 {
                "middle"
            } else if *hadj >= 0.85 {
                "end"
            } else {
                "start"
            };
            let dy_shift = (*vadj) * 0.74 * (*font_size_pt);
            let f_paint = svg_paint_attrs("fill", Some(*col));
            let transform_attr = if rot_deg.abs() > 1e-6 {
                format!(
                    " transform=\"translate({x:.2},{y:.2}) rotate({:.2})\"",
                    -rot_deg
                )
            } else {
                format!(" transform=\"translate({x:.2},{y:.2})\"")
            };
            let _ = writeln!(
                out,
                "{indent}<text x=\"0.00\" y=\"{dy_shift:.2}\"{transform_attr} font-family=\"{fam_css}\" font-size=\"{font_size_pt:.2}\" font-weight=\"{weight}\" font-style=\"{style}\" text-anchor=\"{anchor}\" {f_paint}>{}</text>",
                xml_escape(text)
            );
        }
        ScenePrimitive::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        } => {
            let expanded = expand_math_to_primitives(
                *x,
                *y,
                expr,
                *col,
                *font_size_pt,
                *hadj,
                *vadj,
                *rot_deg,
            );
            let _ = writeln!(out, "{indent}<g class=\"rook-plotmath\">");
            let child_indent = format!("{indent}  ");
            for child in &expanded {
                emit_svg_primitive(
                    out,
                    defs,
                    clip_seq,
                    open_clip_group,
                    Some(&child_indent),
                    child,
                );
            }
            let _ = writeln!(out, "{indent}</g>");
        }
    }
}

// =============================================================================
// 2. Pure-Rust Multi-Page PDF 1.7 Vector Stream Emitter (`pdf()`)
// =============================================================================

/// Escapes parentheses and backslashes inside a PDF literal string `(...)`, mapping non-ASCII
/// characters to `WinAnsi` / Symbol approximations.
///
/// # Arguments
/// * `text` - Source UTF-8 string.
/// * `is_symbol_font` - `true` when encoding against Type1 `/Symbol`.
///
/// # Returns
/// Escaped PDF byte vector.
fn pdf_escape_literal_bytes(text: &str, is_symbol_font: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len().saturating_add(4));
    for ch in text.chars() {
        let b: u8 = if is_symbol_font {
            match ch {
                '\u{03B1}' => b'a',
                '\u{03B2}' => b'b',
                '\u{03B3}' => b'g',
                '\u{03B4}' => b'd',
                '\u{03B5}' => b'e',
                '\u{03B8}' => b'q',
                '\u{03BB}' => b'l',
                '\u{03BC}' => b'm',
                '\u{03C0}' => b'p',
                '\u{03C1}' => b'r',
                '\u{03C3}' => b's',
                '\u{03C4}' => b't',
                '\u{03C6}' => b'f',
                '\u{03C7}' => b'c',
                '\u{03C8}' => b'y',
                '\u{03C9}' => b'w',
                '\u{0393}' => b'G',
                '\u{0394}' => b'D',
                '\u{0398}' => b'Q',
                '\u{039B}' => b'L',
                '\u{03A0}' => b'P',
                '\u{03A3}' => b'S',
                '\u{03A9}' => b'W',
                '\u{221E}' => 0xA5,
                '\u{2211}' => 0xE5,
                '\u{220F}' => 0xD5,
                '\u{222B}' => 0xF2,
                '\u{2202}' => 0xB6,
                '\u{00B1}' => 0xB1,
                '\u{00D7}' => 0xB4,
                '\u{00B7}' => 0xD7,
                '\u{2264}' => 0xA3,
                '\u{2265}' => 0xB3,
                '\u{2260}' => 0xB9,
                '\u{2248}' => 0xBB,
                '\u{2192}' => 0xAE,
                c if c.is_ascii() => u8::try_from(u32::from(c)).unwrap_or(b'?'),
                _ => b'?',
            }
        } else if ch.is_ascii() || ('\u{00A0}'..='\u{00FF}').contains(&ch) {
            u8::try_from(u32::from(ch)).unwrap_or(b'?')
        } else {
            b'?'
        };
        match b {
            b'(' | b')' | b'\\' => {
                out.push(b'\\');
                out.push(b);
            }
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Formats a PDF fill (`is_stroke = false`) or stroke (`is_stroke = true`) color command in `colormodel`.
///
/// # Arguments
/// * `c` - [`ColorRgba8`].
/// * `colormodel` - [`PdfColorModel`].
/// * `is_stroke` - `true` for stroke color operator, `false` for non-stroking fill operator.
///
/// # Returns
/// PDF content-stream color operator line.
fn pdf_color_cmd(c: ColorRgba8, colormodel: PdfColorModel, is_stroke: bool) -> String {
    let rf = f64::from(c.r) / 255.0;
    let gf = f64::from(c.g) / 255.0;
    let bf = f64::from(c.b) / 255.0;
    match colormodel {
        PdfColorModel::Srgb => {
            let op = if is_stroke { "RG" } else { "rg" };
            format!("{rf:.4} {gf:.4} {bf:.4} {op}\n")
        }
        PdfColorModel::Gray => {
            let lum = (0.2126 * rf + 0.7152 * gf + 0.0722 * bf).clamp(0.0, 1.0);
            let op = if is_stroke { "G" } else { "g" };
            format!("{lum:.4} {op}\n")
        }
        PdfColorModel::Cmyk => {
            let max_c = rf.max(gf).max(bf);
            let k = 1.0 - max_c;
            let (cy, mg, yl) = if max_c <= 1e-9 {
                (0.0, 0.0, 0.0)
            } else {
                (
                    (max_c - rf) / max_c,
                    (max_c - gf) / max_c,
                    (max_c - bf) / max_c,
                )
            };
            let op = if is_stroke { "K" } else { "k" };
            format!("{cy:.4} {mg:.4} {yl:.4} {k:.4} {op}\n")
        }
    }
}

/// Renders one or more [`ScenePage`]s into a self-contained, multi-page **PDF 1.7** document.
///
/// Uses pure-Rust `FlateDecode` (`RFC 1950` `zlib`) stream compression when `compress` is `true`,
/// and embeds standard Type1 font metrics (`/F1`..`/F7`) with zero external C dependencies.
///
/// # Arguments
/// * `pages` - Ordered pages to emit (emits a default `504 x 504` blank page if empty).
/// * `title` - Document `/Title` metadata.
/// * `colormodel` - Output [`PdfColorModel`].
/// * `compress` - Whether to `FlateDecode`-compress content and image streams.
///
/// # Returns
/// Valid PDF 1.7 binary document bytes.
#[allow(clippy::too_many_lines)]
#[must_use]
pub fn render_pages_pdf(
    pages: &[ScenePage],
    title: &str,
    colormodel: PdfColorModel,
    compress: bool,
) -> Vec<u8> {
    let fallback_page = [ScenePage::new(504.0, 504.0, ColorRgba8::WHITE)];
    let active_pages: &[ScenePage] = if pages.is_empty() {
        &fallback_page
    } else {
        pages
    };

    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3..=9: Standard Type1 Fonts (/F1../F7)
    // 10: Info dictionary
    // 11..: Page objects, Content stream objects, ExtGState alpha map, XObject raster streams
    let mut objects: Vec<(usize, Vec<u8>)> = Vec::new();
    let fonts = [
        (3_usize, "F1", "Helvetica"),
        (4_usize, "F2", "Helvetica-Bold"),
        (5_usize, "F3", "Helvetica-Oblique"),
        (6_usize, "F4", "Helvetica-BoldOblique"),
        (7_usize, "F5", "Symbol"),
        (8_usize, "F6", "Courier"),
        (9_usize, "F7", "Times-Roman"),
    ];
    for &(oid, _, base_font) in &fonts {
        let body = if base_font == "Symbol" {
            format!("<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} >>").into_bytes()
        } else {
            format!(
                "<< /Type /Font /Subtype /Type1 /BaseFont /{base_font} /Encoding /WinAnsiEncoding >>"
            )
            .into_bytes()
        };
        objects.push((oid, body));
    }

    let mut info_bytes = b"<< /Title (".to_vec();
    info_bytes.extend_from_slice(&pdf_escape_literal_bytes(title, false));
    info_bytes.extend_from_slice(b") /Producer (rook R 4.6 clean-room PDF 1.7) >>");
    objects.push((10, info_bytes));

    let mut next_obj_id: usize = 11;
    let mut page_obj_ids: Vec<usize> = Vec::with_capacity(active_pages.len());

    for page in active_pages {
        let h_pt = page.height_pt.max(1.0);
        let w_pt = page.width_pt.max(1.0);
        let mut content = Vec::new();
        let mut alphas_used: Vec<u8> = Vec::new();
        let mut xobjects: Vec<(String, usize)> = Vec::new();

        // Outer graphics state saved before any ClipRect
        content.extend_from_slice(b"q\n");
        if !page.bg.is_transparent() {
            append_pdf_alpha(&mut content, &mut alphas_used, page.bg.a);
            content.extend_from_slice(pdf_color_cmd(page.bg, colormodel, false).as_bytes());
            let _ = writeln!(
                VectorWriter(&mut content),
                "0.00 0.00 {w_pt:.2} {h_pt:.2} re f"
            );
        }

        let mut clip_active = false;
        for prim in &page.primitives {
            emit_pdf_primitive(
                prim,
                h_pt,
                colormodel,
                compress,
                &mut content,
                &mut clip_active,
                &mut alphas_used,
                &mut xobjects,
                &mut objects,
                &mut next_obj_id,
            );
        }
        if clip_active {
            content.extend_from_slice(b"Q\n");
        }
        content.extend_from_slice(b"Q\n");

        let content_oid = next_obj_id;
        next_obj_id = next_obj_id.saturating_add(1);
        objects.push((content_oid, build_pdf_stream_obj(&content, compress, "")));

        let page_oid = next_obj_id;
        next_obj_id = next_obj_id.saturating_add(1);
        page_obj_ids.push(page_oid);

        let mut font_res = String::from("<<");
        for &(foid, fname, _) in &fonts {
            let _ = write!(font_res, " /{fname} {foid} 0 R");
        }
        font_res.push_str(" >>");

        let mut ext_gs = String::from("<< /GS255 << /Type /ExtGState /ca 1.0 /CA 1.0 >>");
        for &a in &alphas_used {
            let af = f64::from(a) / 255.0;
            let _ = write!(
                ext_gs,
                " /GS{a} << /Type /ExtGState /ca {af:.4} /CA {af:.4} >>"
            );
        }
        ext_gs.push_str(" >>");

        let mut xobj_res = String::new();
        if !xobjects.is_empty() {
            xobj_res.push_str(" /XObject <<");
            for (xname, xoid) in &xobjects {
                let _ = write!(xobj_res, " /{xname} {xoid} 0 R");
            }
            xobj_res.push_str(" >>");
        }

        let page_dict = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w_pt:.2} {h_pt:.2}] /Resources << /Font {font_res} /ExtGState {ext_gs}{xobj_res} >> /Contents {content_oid} 0 R >>"
        );
        objects.push((page_oid, page_dict.into_bytes()));
    }

    let kids_str: Vec<String> = page_obj_ids.iter().map(|id| format!("{id} 0 R")).collect();
    let pages_dict = format!(
        "<< /Type /Pages /Kids [{}] /Count {} >>",
        kids_str.join(" "),
        page_obj_ids.len()
    );
    objects.push((2, pages_dict.into_bytes()));
    objects.push((1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()));
    objects.sort_by_key(|(oid, _)| *oid);

    let mut pdf = Vec::with_capacity(4096);
    pdf.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (oid, body) in &objects {
        offsets.push(pdf.len());
        let _ = writeln!(VectorWriter(&mut pdf), "{oid} 0 obj");
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    }

    let xref_offset = pdf.len();
    let _ = writeln!(VectorWriter(&mut pdf), "xref\n0 {next_obj_id}");
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets {
        let _ = writeln!(VectorWriter(&mut pdf), "{off:010} 00000 n ");
    }
    let _ = writeln!(
        VectorWriter(&mut pdf),
        "trailer\n<< /Size {next_obj_id} /Root 1 0 R /Info 10 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
    );
    pdf
}

/// Thin `core::fmt::Write` adapter over `&mut Vec<u8>`.
struct VectorWriter<'a>(
    /// Destination byte buffer.
    &'a mut Vec<u8>,
);

impl core::fmt::Write for VectorWriter<'_> {
    /// Appends UTF-8 bytes of `s` onto the backing byte vector.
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

/// Wraps `raw_stream` into a PDF `<< /Length ... [/Filter /FlateDecode] extra_dict >> stream ... endstream` byte block.
///
/// # Arguments
/// * `raw_stream` - Uncompressed stream payload.
/// * `compress` - Whether to compress with `zlib` (`/FlateDecode`).
/// * `extra_dict` - Extra PDF dictionary entries (e.g. `/Type /XObject ...`).
///
/// # Returns
/// Serialized PDF stream object body.
fn build_pdf_stream_obj(raw_stream: &[u8], compress: bool, extra_dict: &str) -> Vec<u8> {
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

/// Emits a `/GS{alpha} gs` PDF opacity state command, recording `alpha` in `alphas_used` if `< 255`.
///
/// # Arguments
/// * `content` - PDF content stream buffer.
/// * `alphas_used` - Unique `< 255` alpha values referenced on this page.
/// * `alpha` - Alpha channel (`0..=255`).
fn append_pdf_alpha(content: &mut Vec<u8>, alphas_used: &mut Vec<u8>, alpha: u8) {
    if alpha < 255 && !alphas_used.contains(&alpha) {
        alphas_used.push(alpha);
    }
    let _ = writeln!(VectorWriter(content), "/GS{alpha} gs");
}

/// Appends PDF stroke width, line cap, line join, and dash pattern commands.
///
/// # Arguments
/// * `content` - PDF content stream buffer.
/// * `lwd` - Stroke width in points.
/// * `lty` - [`LineType`].
/// * `lend` - [`LineEnd`].
/// * `ljoin` - [`LineJoin`].
fn append_pdf_stroke_style(
    content: &mut Vec<u8>,
    lwd: f64,
    lty: LineType,
    lend: LineEnd,
    ljoin: LineJoin,
) {
    let cap = match lend {
        LineEnd::Butt => 0,
        LineEnd::Round => 1,
        LineEnd::Square => 2,
    };
    let join = match ljoin {
        LineJoin::Mitre => 0,
        LineJoin::Round => 1,
        LineJoin::Bevel => 2,
    };
    let dashes = lty.dash_pattern_pt(lwd);
    if dashes.is_empty() {
        let _ = writeln!(
            VectorWriter(content),
            "{:.2} w {cap} J {join} j [] 0 d",
            lwd.max(0.1)
        );
    } else {
        let parts: Vec<String> = dashes.into_iter().map(|d| format!("{d:.2}")).collect();
        let _ = writeln!(
            VectorWriter(content),
            "{:.2} w {cap} J {join} j [{}] 0 d",
            lwd.max(0.1),
            parts.join(" ")
        );
    }
}

/// Emits a single [`ScenePrimitive`] into a PDF 1.7 content stream (flipping `y_pdf = page_h - y_pt`).
///
/// # Arguments
/// * `prim` - Scene primitive to serialize.
/// * `page_h` - Page height in points.
/// * `colormodel` - Target [`PdfColorModel`].
/// * `compress` - Whether embedded raster streams use `FlateDecode`.
/// * `content` - Mutable PDF page content stream buffer.
/// * `clip_active` - Tracks whether an active `q ... W n` clip state is open.
/// * `alphas_used` - Distinct `< 255` alpha values referenced on this page.
/// * `xobjects` - Registered `(ImN, obj_id)` image `XObjects` on this page.
/// * `objects` - Document-wide `(obj_id, bytes)` indirect object table.
/// * `next_obj_id` - Monotonic indirect object ID counter.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn emit_pdf_primitive(
    prim: &ScenePrimitive,
    page_h: f64,
    colormodel: PdfColorModel,
    compress: bool,
    content: &mut Vec<u8>,
    clip_active: &mut bool,
    alphas_used: &mut Vec<u8>,
    xobjects: &mut Vec<(String, usize)>,
    objects: &mut Vec<(usize, Vec<u8>)>,
    next_obj_id: &mut usize,
) {
    match prim {
        ScenePrimitive::ClipRect {
            x,
            y,
            width,
            height,
        } => {
            if *clip_active {
                content.extend_from_slice(b"Q\n");
            }
            let py = page_h - (*y + *height);
            let _ = writeln!(
                VectorWriter(content),
                "q {x:.2} {py:.2} {:.2} {:.2} re W n",
                width.max(0.0),
                height.max(0.0)
            );
            *clip_active = true;
        }
        ScenePrimitive::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ljoin,
        } => {
            if points.len() < 2 || *lty == LineType::Blank || stroke.is_transparent() {
                return;
            }
            let mut iter = points
                .iter()
                .filter(|(px, py)| px.is_finite() && py.is_finite());
            let Some(&(fx, fy)) = iter.next() else {
                return;
            };
            append_pdf_alpha(content, alphas_used, stroke.a);
            content.extend_from_slice(pdf_color_cmd(*stroke, colormodel, true).as_bytes());
            append_pdf_stroke_style(content, *lwd, *lty, *lend, *ljoin);
            let _ = write!(VectorWriter(content), "{fx:.2} {:.2} m", page_h - fy);
            let mut count = 0_usize;
            for &(px, py) in iter {
                let _ = write!(VectorWriter(content), " {px:.2} {:.2} l", page_h - py);
                count = count.saturating_add(1);
            }
            if count > 0 {
                content.extend_from_slice(b" S\n");
            } else {
                content.extend_from_slice(b" n\n");
            }
        }
        ScenePrimitive::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => {
            let fc_opt = fill.filter(|c| !c.is_transparent());
            let sc_opt = if *lty == LineType::Blank {
                None
            } else {
                stroke.filter(|c| !c.is_transparent())
            };
            let has_fill = fc_opt.is_some();
            let has_stroke = sc_opt.is_some();
            if !has_fill && !has_stroke {
                return;
            }
            if let Some(fc) = fc_opt {
                append_pdf_alpha(content, alphas_used, fc.a);
                content.extend_from_slice(pdf_color_cmd(fc, colormodel, false).as_bytes());
            }
            if let Some(sc) = sc_opt {
                if !has_fill {
                    append_pdf_alpha(content, alphas_used, sc.a);
                }
                content.extend_from_slice(pdf_color_cmd(sc, colormodel, true).as_bytes());
                append_pdf_stroke_style(content, *lwd, *lty, LineEnd::Round, LineJoin::Round);
            }
            let mut wrote_subpath = false;
            for ring in rings {
                let mut iter = ring
                    .iter()
                    .filter(|(px, py)| px.is_finite() && py.is_finite());
                if let Some(&(fx, fy)) = iter.next() {
                    let _ = write!(VectorWriter(content), "{fx:.2} {:.2} m", page_h - fy);
                    for &(px, py) in iter {
                        let _ = write!(VectorWriter(content), " {px:.2} {:.2} l", page_h - py);
                    }
                    content.extend_from_slice(b" h ");
                    wrote_subpath = true;
                }
            }
            if wrote_subpath {
                let op = match (has_fill, has_stroke, *even_odd) {
                    (true, true, true) => "B*\n",
                    (true, true, false) => "B\n",
                    (true, false, true) => "f*\n",
                    (true, false, false) => "f\n",
                    (false, _, _) => "S\n",
                };
                content.extend_from_slice(op.as_bytes());
            }
        }
        ScenePrimitive::Rect {
            x,
            y,
            width,
            height,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let rx = if *width < 0.0 { x + width } else { *x };
            let ry_top = if *height < 0.0 { y + height } else { *y };
            let rw = width.abs();
            let rh = height.abs();
            let py = page_h - (ry_top + rh);
            let fc_opt = fill.filter(|c| !c.is_transparent());
            let sc_opt = if *lty == LineType::Blank {
                None
            } else {
                stroke.filter(|c| !c.is_transparent())
            };
            let has_fill = fc_opt.is_some();
            let has_stroke = sc_opt.is_some();
            if !has_fill && !has_stroke {
                return;
            }
            if let Some(fc) = fc_opt {
                append_pdf_alpha(content, alphas_used, fc.a);
                content.extend_from_slice(pdf_color_cmd(fc, colormodel, false).as_bytes());
            }
            if let Some(sc) = sc_opt {
                if !has_fill {
                    append_pdf_alpha(content, alphas_used, sc.a);
                }
                content.extend_from_slice(pdf_color_cmd(sc, colormodel, true).as_bytes());
                append_pdf_stroke_style(content, *lwd, *lty, LineEnd::Square, LineJoin::Mitre);
            }
            let op = match (has_fill, has_stroke) {
                (true, true) => "B",
                (true, false) => "f",
                (false, _) => "S",
            };
            let _ = writeln!(
                VectorWriter(content),
                "{rx:.2} {py:.2} {rw:.2} {rh:.2} re {op}"
            );
        }
        ScenePrimitive::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let rad = r.max(0.0);
            if rad <= 0.0 {
                return;
            }
            let fc_opt = fill.filter(|c| !c.is_transparent());
            let sc_opt = if *lty == LineType::Blank {
                None
            } else {
                stroke.filter(|c| !c.is_transparent())
            };
            let has_fill = fc_opt.is_some();
            let has_stroke = sc_opt.is_some();
            if !has_fill && !has_stroke {
                return;
            }
            if let Some(fc) = fc_opt {
                append_pdf_alpha(content, alphas_used, fc.a);
                content.extend_from_slice(pdf_color_cmd(fc, colormodel, false).as_bytes());
            }
            if let Some(sc) = sc_opt {
                if !has_fill {
                    append_pdf_alpha(content, alphas_used, sc.a);
                }
                content.extend_from_slice(pdf_color_cmd(sc, colormodel, true).as_bytes());
                append_pdf_stroke_style(content, *lwd, *lty, LineEnd::Round, LineJoin::Round);
            }
            // 4-segment cubic Bezier circle (`kappa = 0.5522847498`)
            let k = 0.552_284_749_8 * rad;
            let py = page_h - *cy;
            let _ = write!(
                VectorWriter(content),
                "{:.2} {py:.2} m {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {py:.2} c {:.2} {:.2} {:.2} {:.2} {cx:.2} {:.2} c {:.2} {:.2} {:.2} {:.2} {:.2} {py:.2} c h ",
                cx + rad,
                cx + rad,
                py + k,
                cx + k,
                py + rad,
                py + rad,
                cx - k,
                py + rad,
                cx - rad,
                py + k,
                cx - rad,
                cx - rad,
                py - k,
                cx - k,
                py - rad,
                py - rad,
                cx + k,
                py - rad,
                cx + rad,
                py - k,
                cx + rad,
            );
            let op = match (has_fill, has_stroke) {
                (true, true) => "B\n",
                (true, false) => "f\n",
                (false, _) => "S\n",
            };
            content.extend_from_slice(op.as_bytes());
        }
        ScenePrimitive::RasterRgba {
            x,
            y,
            width,
            height,
            cols,
            rows,
            rgba,
            interpolate,
        } => {
            if *cols == 0 || *rows == 0 {
                return;
            }
            let mut rgb_bytes = Vec::with_capacity(cols.saturating_mul(*rows).saturating_mul(3));
            let total_px = cols.saturating_mul(*rows);
            for idx in 0..total_px {
                let base = idx.saturating_mul(4);
                let r = slice_copy(rgba, base, 255);
                let g = slice_copy(rgba, base.saturating_add(1), 255);
                let b = slice_copy(rgba, base.saturating_add(2), 255);
                let a = slice_copy(rgba, base.saturating_add(3), 255);
                // Composite over white for PDF RGB XObject
                let af = f64::from(a) / 255.0;
                rgb_bytes.push(f64_channel_to_u8(f64::from(r) * af + 255.0 * (1.0 - af)));
                rgb_bytes.push(f64_channel_to_u8(f64::from(g) * af + 255.0 * (1.0 - af)));
                rgb_bytes.push(f64_channel_to_u8(f64::from(b) * af + 255.0 * (1.0 - af)));
            }
            let xoid = *next_obj_id;
            *next_obj_id = next_obj_id.saturating_add(1);
            let interp = if *interpolate { "true" } else { "false" };
            let dict = format!(
                " /Type /XObject /Subtype /Image /Width {cols} /Height {rows} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Interpolate {interp}"
            );
            objects.push((xoid, build_pdf_stream_obj(&rgb_bytes, compress, &dict)));
            let xname = format!("Im{}", xobjects.len().saturating_add(1));
            xobjects.push((xname.clone(), xoid));
            let rw = width.abs();
            let rh = height.abs();
            let py = page_h - (*y + rh);
            let _ = writeln!(
                VectorWriter(content),
                "q {rw:.2} 0 0 {rh:.2} {x:.2} {py:.2} cm /{xname} Do Q"
            );
        }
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
        } => {
            if col.is_transparent() || text.is_empty() {
                return;
            }
            let is_symbol = *font_face == FontFace::Symbol || family.eq_ignore_ascii_case("symbol");
            let font_tag = if is_symbol {
                "F5"
            } else if family.eq_ignore_ascii_case("mono") || family.eq_ignore_ascii_case("courier")
            {
                "F6"
            } else if family.eq_ignore_ascii_case("serif") || family.eq_ignore_ascii_case("times") {
                "F7"
            } else {
                match font_face {
                    FontFace::Plain | FontFace::Symbol => "F1",
                    FontFace::Bold => "F2",
                    FontFace::Italic => "F3",
                    FontFace::BoldItalic => "F4",
                }
            };
            let w_pt = measure_text_width_pt(text, *font_size_pt, *font_face, family);
            let horiz_shift = -(*hadj) * w_pt;
            let vert_shift = -(*vadj) * 0.72 * (*font_size_pt);
            let rad = rot_deg.to_radians();
            let cos_a = rad.cos();
            let sin_a = rad.sin();
            let py = page_h - *y;
            let tx = *x + horiz_shift * cos_a - vert_shift * sin_a;
            let ty = py + horiz_shift * sin_a + vert_shift * cos_a;

            append_pdf_alpha(content, alphas_used, col.a);
            content.extend_from_slice(pdf_color_cmd(*col, colormodel, false).as_bytes());
            let _ = write!(
                VectorWriter(content),
                "BT /{font_tag} {font_size_pt:.2} Tf {cos_a:.4} {sin_a:.4} {:.4} {cos_a:.4} {tx:.2} {ty:.2} Tm (",
                -sin_a
            );
            content.extend_from_slice(&pdf_escape_literal_bytes(text, is_symbol));
            content.extend_from_slice(b") Tj ET\n");
        }
        ScenePrimitive::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        } => {
            for child in
                expand_math_to_primitives(*x, *y, expr, *col, *font_size_pt, *hadj, *vadj, *rot_deg)
            {
                emit_pdf_primitive(
                    &child,
                    page_h,
                    colormodel,
                    compress,
                    content,
                    clip_active,
                    alphas_used,
                    xobjects,
                    objects,
                    next_obj_id,
                );
            }
        }
    }
}

// =============================================================================
// 3. Pure-Rust Subpixel-Anti-Aliased 2D Software Rasterizer & PNG Encoder (`png()`)
// =============================================================================

/// Encodes a row-major `RGBA8` pixel buffer (`width_px * height_px * 4` bytes) into a standard
/// `RFC 2083` **PNG** binary image (`zlib`-compressed `IDAT` + reflected `IEEE 802.3` `CRC-32`).
///
/// # Arguments
/// * `width_px` - Image width in pixels (`>= 1`).
/// * `height_px` - Image height in pixels (`>= 1`).
/// * `rgba` - Row-major `RGBA8` pixel buffer.
///
/// # Returns
/// Valid PNG image bytes.
#[must_use]
pub fn encode_rgba_png(width_px: u32, height_px: u32, rgba: &[u8]) -> Vec<u8> {
    let w = width_px.max(1);
    let h = height_px.max(1);
    let w_usize = usize::try_from(w).unwrap_or(1);
    let h_usize = usize::try_from(h).unwrap_or(1);
    let row_bytes = w_usize.saturating_mul(4);

    let mut raw_scanlines = Vec::with_capacity(h_usize.saturating_mul(row_bytes.saturating_add(1)));
    for row in 0..h_usize {
        raw_scanlines.push(0_u8); // Filter type 0 (None)
        let base = row.saturating_mul(row_bytes);
        for col_byte in 0..row_bytes {
            raw_scanlines.push(slice_copy(rgba, base.saturating_add(col_byte), 0));
        }
    }
    let idat_payload = zlib_compress(&raw_scanlines);

    let mut png = Vec::with_capacity(idat_payload.len().saturating_add(64));
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = [0_u8; 13];
    let wb = w.to_be_bytes();
    let hb = h.to_be_bytes();
    ihdr[0] = wb[0];
    ihdr[1] = wb[1];
    ihdr[2] = wb[2];
    ihdr[3] = wb[3];
    ihdr[4] = hb[0];
    ihdr[5] = hb[1];
    ihdr[6] = hb[2];
    ihdr[7] = hb[3];
    ihdr[8] = 8; // 8 bits per channel
    ihdr[9] = 6; // Color type 6 = Truecolor with alpha (RGBA)
    ihdr[10] = 0; // Deflate compression
    ihdr[11] = 0; // Adaptive filtering
    ihdr[12] = 0; // No interlace

    append_png_chunk(&mut png, *b"IHDR", &ihdr);
    append_png_chunk(&mut png, *b"IDAT", &idat_payload);
    append_png_chunk(&mut png, *b"IEND", &[]);
    png
}

/// Appends a framed PNG chunk (`[len_be32][tag_4][payload][crc32_be32]`) onto `dst`.
///
/// # Arguments
/// * `dst` - Destination PNG byte buffer.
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
type ScanlineEdge = (f64, f64, f64, f64);

/// Software RGBA8 framebuffer with active rectangular scissor clip.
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
    /// * `x0` - Left pixel coordinate.
    /// * `y0` - Top pixel coordinate.
    /// * `x1` - Right pixel coordinate.
    /// * `y1` - Bottom pixel coordinate.
    fn set_clip(&mut self, x0: f64, y0: f64, x1: f64, y1: f64) {
        let cx0 = Self::coord_to_idx(x0.min(x1), self.width);
        let cy0 = Self::coord_to_idx(y0.min(y1), self.height);
        let cx1 = Self::coord_to_idx(x0.max(x1).ceil(), self.width);
        let cy1 = Self::coord_to_idx(y0.max(y1).ceil(), self.height);
        self.clip = [cx0, cy0, cx1.max(cx0), cy1.max(cy0)];
    }

    /// Porter-Duff `SRC_OVER` blends `src` with fractional coverage `cov` (`[0.0, 1.0]`) onto pixel `(px, py)`.
    ///
    /// # Arguments
    /// * `px` - X pixel index (already clamped inside `self.clip`).
    /// * `py` - Y pixel index (already clamped inside `self.clip`).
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
        let sr = f64::from(src.r) / 255.0;
        let sg = f64::from(src.g) / 255.0;
        let sb = f64::from(src.b) / 255.0;
        let or = (sr * sa + dr * da * (1.0 - sa)) / out_a;
        let og = (sg * sa + dg * da * (1.0 - sa)) / out_a;
        let ob = (sb * sa + db * da * (1.0 - sa)) / out_a;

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

    /// Converts a non-negative `f64` coordinate into a clamped pixel index `0..=limit`.
    ///
    /// # Arguments
    /// * `val` - Floating-point pixel coordinate.
    /// * `limit` - Upper bound index.
    ///
    /// # Returns
    /// Clamped integer pixel index in `0..=limit`.
    fn coord_to_idx(val: f64, limit: usize) -> usize {
        let max_f = usize_to_pt_f64(limit);
        if !(0.0..=max_f).contains(&val) {
            return if val >= max_f { limit } else { 0 };
        }
        let fl = val.floor();
        // Binary search `0..=limit` in `O(log W)` (`<= 14` steps)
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

    /// Draws an anti-aliased line segment `(x0, y0) -> (x1, y1)` using signed distance field coverage.
    ///
    /// # Arguments
    /// * `x0` - Start X in pixels.
    /// * `y0` - Start Y in pixels.
    /// * `x1` - End X in pixels.
    /// * `y1` - End Y in pixels.
    /// * `col` - Stroke color.
    /// * `width_px` - Stroke thickness in pixels.
    /// * `cap` - Line cap style.
    #[allow(clippy::too_many_arguments)]
    fn draw_aa_segment(
        &mut self,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        col: ColorRgba8,
        width_px: f64,
        cap: LineEnd,
    ) {
        if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
            return;
        }
        let half_w = 0.5 * width_px.max(1.0);
        let pad = half_w + 1.5;
        let min_x = Self::coord_to_idx((x0.min(x1) - pad).floor(), self.width).max(self.clip[0]);
        let max_x = Self::coord_to_idx((x0.max(x1) + pad).ceil(), self.width).min(self.clip[2]);
        let min_y = Self::coord_to_idx((y0.min(y1) - pad).floor(), self.height).max(self.clip[1]);
        let max_y = Self::coord_to_idx((y0.max(y1) + pad).ceil(), self.height).min(self.clip[3]);

        let dx = x1 - x0;
        let dy = y1 - y0;
        let len_sq = dx * dx + dy * dy;
        let seg_len = len_sq.sqrt();
        for py in min_y..max_y {
            let cy = usize_to_pt_f64(py) + 0.5;
            for px in min_x..max_x {
                let cx = usize_to_pt_f64(px) + 0.5;
                let dist = if seg_len <= 1e-9 {
                    (cx - x0).hypot(cy - y0)
                } else {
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
                };
                let cov = (half_w + 0.5 - dist).clamp(0.0, 1.0);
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
                self.draw_aa_segment(x0, y0, x1, y1, col, width_px, cap);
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
            let ux = (x1 - x0) / rem_seg;
            let uy = (y1 - y0) / rem_seg;
            for _ in 0..65_536 {
                if rem_seg <= 1e-6 {
                    break;
                }
                let step = rem_seg.min(dash_rem);
                let nx = x0 + ux * step;
                let ny = y0 + uy * step;
                if pen_down {
                    self.draw_aa_segment(x0, y0, nx, ny, col, width_px, cap);
                }
                x0 = nx;
                y0 = ny;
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

    /// Collects non-horizontal finite edges `(x0, y0, x1, y1)` and `(min_y, max_y)` bounds across `rings`.
    ///
    /// # Arguments
    /// * `rings` - Closed polygon rings in pixel coordinates.
    ///
    /// # Returns
    /// `(edges, min_y, max_y)` tuple.
    fn collect_polygon_edges(rings: &[Vec<(f64, f64)>]) -> (Vec<ScanlineEdge>, f64, f64) {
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

    /// Fills a multi-ring polygon using 4x vertical supersampled scanline intersections (`even_odd` or `nonzero`).
    ///
    /// # Arguments
    /// * `rings` - Closed polygon rings in pixel coordinates.
    /// * `col` - Fill color.
    /// * `even_odd` - `true` for even-odd rule, `false` for non-zero winding.
    fn fill_polygon(&mut self, rings: &[Vec<(f64, f64)>], col: ColorRgba8, even_odd: bool) {
        if col.is_transparent() || rings.is_empty() {
            return;
        }
        let (edges, min_yf, max_yf) = Self::collect_polygon_edges(rings);
        if edges.is_empty() {
            return;
        }
        let py_start = Self::coord_to_idx(min_yf.floor(), self.height).max(self.clip[1]);
        let py_end = Self::coord_to_idx(max_yf.ceil(), self.height).min(self.clip[3]);
        let mut row_cov = vec![0.0_f64; self.width];
        let mut crossings: Vec<(f64, i32)> = Vec::new();

        for py in py_start..py_end {
            for slot in row_cov
                .iter_mut()
                .skip(self.clip[0])
                .take(self.clip[2].saturating_sub(self.clip[0]))
            {
                *slot = 0.0;
            }
            for sub in 0..4_u8 {
                let sy = usize_to_pt_f64(py) + (f64::from(sub) + 0.5) * 0.25;
                crossings.clear();
                for &(x0, y0, x1, y1) in &edges {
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
                        Self::accumulate_span_cov(
                            &mut row_cov,
                            self.clip[0],
                            self.clip[2],
                            xl,
                            xr,
                            0.25,
                        );
                        pair = pair.saturating_add(2);
                    }
                } else {
                    let mut winding = 0_i32;
                    let mut seg_start = 0.0_f64;
                    for &(cx, dir) in &crossings {
                        let prev = winding;
                        winding = winding.saturating_add(dir);
                        if prev == 0 {
                            seg_start = cx;
                        } else if winding == 0 {
                            Self::accumulate_span_cov(
                                &mut row_cov,
                                self.clip[0],
                                self.clip[2],
                                seg_start,
                                cx,
                                0.25,
                            );
                        }
                    }
                }
            }
            for px in self.clip[0]..self.clip[2] {
                let c = slice_copy(&row_cov, px, 0.0);
                if c > 0.0 {
                    self.blend_pixel(px, py, col, c);
                }
            }
        }
    }

    /// Accumulates fractional horizontal anti-aliased span coverage `[xl, xr]` into `row_cov`.
    ///
    /// # Arguments
    /// * `row_cov` - Per-pixel coverage accumulator row.
    /// * `clip_x0` - Left scissor bound.
    /// * `clip_x1` - Right exclusive scissor bound.
    /// * `xl` - Span left edge in pixels.
    /// * `xr` - Span right edge in pixels.
    /// * `weight` - Sub-scanline weight (`0.25` for 4x supersampling).
    fn accumulate_span_cov(
        row_cov: &mut [f64],
        clip_x0: usize,
        clip_x1: usize,
        xl: f64,
        xr: f64,
        weight: f64,
    ) {
        if xr <= xl {
            return;
        }
        let p0 = Self::coord_to_idx(xl.floor(), row_cov.len()).max(clip_x0);
        let p1 = Self::coord_to_idx(xr.ceil(), row_cov.len()).min(clip_x1);
        for (px, dst) in row_cov.iter_mut().enumerate().take(p1).skip(p0) {
            let cell_l = usize_to_pt_f64(px);
            let cell_r = cell_l + 1.0;
            let overlap = (xr.min(cell_r) - xl.max(cell_l)).clamp(0.0, 1.0);
            *dst += overlap * weight;
        }
    }

    /// Fills an anti-aliased axis-aligned rectangle `[x0, y0] .. [x1, y1]`.
    ///
    /// # Arguments
    /// * `x0` - First X corner in pixels.
    /// * `y0` - First Y corner in pixels.
    /// * `x1` - Opposite X corner in pixels.
    /// * `y1` - Opposite Y corner in pixels.
    /// * `col` - Fill color.
    fn fill_aa_rect(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, col: ColorRgba8) {
        if col.is_transparent() {
            return;
        }
        let lx = x0.min(x1);
        let rx = x0.max(x1);
        let ty = y0.min(y1);
        let by = y0.max(y1);
        let px0 = Self::coord_to_idx(lx.floor(), self.width).max(self.clip[0]);
        let px1 = Self::coord_to_idx(rx.ceil(), self.width).min(self.clip[2]);
        let py0 = Self::coord_to_idx(ty.floor(), self.height).max(self.clip[1]);
        let py1 = Self::coord_to_idx(by.ceil(), self.height).min(self.clip[3]);
        for py in py0..py1 {
            let cy0 = usize_to_pt_f64(py);
            let vert_overlap = (by.min(cy0 + 1.0) - ty.max(cy0)).clamp(0.0, 1.0);
            if vert_overlap <= 0.0 {
                continue;
            }
            for px in px0..px1 {
                let cx0 = usize_to_pt_f64(px);
                let horiz_overlap = (rx.min(cx0 + 1.0) - lx.max(cx0)).clamp(0.0, 1.0);
                let cov = horiz_overlap * vert_overlap;
                if cov > 0.0 {
                    self.blend_pixel(px, py, col, cov);
                }
            }
        }
    }

    /// Draws an anti-aliased filled and/or stroked circle at `(cx, cy)` with radius `r`.
    ///
    /// # Arguments
    /// * `cx` - Center X in pixels.
    /// * `cy` - Center Y in pixels.
    /// * `r` - Circle radius in pixels.
    /// * `fill` - Optional interior fill color.
    /// * `stroke` - Optional outline stroke color.
    /// * `stroke_w` - Outline stroke width in pixels.
    #[allow(clippy::too_many_arguments)]
    fn draw_aa_circle(
        &mut self,
        cx: f64,
        cy: f64,
        r: f64,
        fill: Option<ColorRgba8>,
        stroke: Option<ColorRgba8>,
        stroke_w: f64,
    ) {
        if r <= 0.0 {
            return;
        }
        let half_sw = if stroke.is_some() {
            0.5 * stroke_w.max(1.0)
        } else {
            0.0
        };
        let outer = r + half_sw + 1.5;
        let px0 = Self::coord_to_idx((cx - outer).floor(), self.width).max(self.clip[0]);
        let px1 = Self::coord_to_idx((cx + outer).ceil(), self.width).min(self.clip[2]);
        let py0 = Self::coord_to_idx((cy - outer).floor(), self.height).max(self.clip[1]);
        let py1 = Self::coord_to_idx((cy + outer).ceil(), self.height).min(self.clip[3]);
        for py in py0..py1 {
            let y = usize_to_pt_f64(py) + 0.5;
            for px in px0..px1 {
                let x = usize_to_pt_f64(px) + 0.5;
                let d = (x - cx).hypot(y - cy);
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

    /// Blits an `RGBA8` raster image onto `[x0, y0] .. [x0 + dst_width, y0 + dst_height]` using nearest or bilinear filtering.
    ///
    /// # Arguments
    /// * `x0` - Destination left X in pixels.
    /// * `y0` - Destination top Y in pixels.
    /// * `dst_width` - Destination width in pixels.
    /// * `dst_height` - Destination height in pixels.
    /// * `cols` - Source column count.
    /// * `rows` - Source row count.
    /// * `rgba` - Source row-major `RGBA8` bytes.
    /// * `interpolate` - Bilinear filtering when `true`, nearest-neighbor when `false`.
    #[allow(clippy::too_many_arguments)]
    fn blit_raster(
        &mut self,
        x0: f64,
        y0: f64,
        dst_width: f64,
        dst_height: f64,
        cols: usize,
        rows: usize,
        rgba: &[u8],
        interpolate: bool,
    ) {
        if cols == 0 || rows == 0 || dst_width.abs() <= 1e-6 || dst_height.abs() <= 1e-6 {
            return;
        }
        let lx = if dst_width < 0.0 { x0 + dst_width } else { x0 };
        let ty = if dst_height < 0.0 {
            y0 + dst_height
        } else {
            y0
        };
        let rw = dst_width.abs();
        let rh = dst_height.abs();
        let px0 = Self::coord_to_idx(lx.floor(), self.width).max(self.clip[0]);
        let px1 = Self::coord_to_idx((lx + rw).ceil(), self.width).min(self.clip[2]);
        let py0 = Self::coord_to_idx(ty.floor(), self.height).max(self.clip[1]);
        let py1 = Self::coord_to_idx((ty + rh).ceil(), self.height).min(self.clip[3]);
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

        for py in py0..py1 {
            let tex_v = ((usize_to_pt_f64(py) + 0.5) - ty) / rh;
            if !(0.0..=1.0).contains(&tex_v) {
                continue;
            }
            for px in px0..px1 {
                let tex_u = ((usize_to_pt_f64(px) + 0.5) - lx) / rw;
                if !(0.0..=1.0).contains(&tex_u) {
                    continue;
                }
                let col_px = if interpolate && cols > 1 && rows > 1 {
                    let gx = (tex_u * usize_to_pt_f64(cols.saturating_sub(1)))
                        .clamp(0.0, usize_to_pt_f64(cols.saturating_sub(1)));
                    let gy = (tex_v * usize_to_pt_f64(rows.saturating_sub(1)))
                        .clamp(0.0, usize_to_pt_f64(rows.saturating_sub(1)));
                    let ix = Self::coord_to_idx(gx, cols.saturating_sub(1));
                    let iy = Self::coord_to_idx(gy, rows.saturating_sub(1));
                    let fx = gx - usize_to_pt_f64(ix);
                    let fy = gy - usize_to_pt_f64(iy);
                    let c00 = sample(ix, iy);
                    let c10 = sample(ix.saturating_add(1), iy);
                    let c01 = sample(ix, iy.saturating_add(1));
                    let c11 = sample(ix.saturating_add(1), iy.saturating_add(1));
                    let bilerp = |k: usize| -> u8 {
                        let top =
                            slice_copy(&c00, k, 0.0) * (1.0 - fx) + slice_copy(&c10, k, 0.0) * fx;
                        let bot =
                            slice_copy(&c01, k, 0.0) * (1.0 - fx) + slice_copy(&c11, k, 0.0) * fx;
                        f64_channel_to_u8(top * (1.0 - fy) + bot * fy)
                    };
                    ColorRgba8::new(bilerp(0), bilerp(1), bilerp(2), bilerp(3))
                } else {
                    let ix =
                        Self::coord_to_idx(tex_u * usize_to_pt_f64(cols), cols.saturating_sub(1));
                    let iy =
                        Self::coord_to_idx(tex_v * usize_to_pt_f64(rows), rows.saturating_sub(1));
                    let rgba_px = sample(ix, iy);
                    ColorRgba8::new(
                        f64_channel_to_u8(rgba_px[0]),
                        f64_channel_to_u8(rgba_px[1]),
                        f64_channel_to_u8(rgba_px[2]),
                        f64_channel_to_u8(rgba_px[3]),
                    )
                };
                self.blend_pixel(px, py, col_px, 1.0);
            }
        }
    }

    /// Renders clean-room scalable vector-stroke Hershey-style glyphs onto the software framebuffer
    /// with arbitrary rotation, bold stroke weight, italic shear, and zero OS font dependencies.
    ///
    /// # Arguments
    /// * `x` - Anchor X in pixels.
    /// * `y` - Anchor Y in pixels.
    /// * `text` - UTF-8 text string.
    /// * `col` - Glyph stroke color.
    /// * `font_px` - Font size in pixels.
    /// * `face` - [`FontFace`].
    /// * `hadj` - Horizontal justification in `[0, 1]`.
    /// * `vadj` - Vertical justification in `[0, 1]`.
    /// * `rot_deg` - Rotation angle in degrees.
    #[allow(clippy::too_many_arguments)]
    fn draw_vector_text(
        &mut self,
        x: f64,
        y: f64,
        text: &str,
        col: ColorRgba8,
        font_px: f64,
        face: FontFace,
        hadj: f64,
        vadj: f64,
        rot_deg: f64,
    ) {
        if col.is_transparent() || text.is_empty() || font_px <= 0.5 {
            return;
        }
        let cell_w = 0.58 * font_px;
        let cap_h = 0.72 * font_px;
        let char_count = text.chars().count();
        let total_w = usize_to_pt_f64(char_count) * cell_w;
        let horiz_origin = -hadj * total_w;
        let vert_origin = vadj * cap_h;
        let shear = match face {
            FontFace::Italic | FontFace::BoldItalic => 0.20,
            FontFace::Plain | FontFace::Bold | FontFace::Symbol => 0.0,
        };
        let stroke_w = match face {
            FontFace::Bold | FontFace::BoldItalic => (font_px * 0.13).max(1.2),
            FontFace::Plain | FontFace::Italic | FontFace::Symbol => (font_px * 0.09).max(1.0),
        };
        let rad = (-rot_deg).to_radians();
        let cos_a = rad.cos();
        let sin_a = rad.sin();

        for (idx, ch) in text.chars().enumerate() {
            let gx0 = horiz_origin + usize_to_pt_f64(idx) * cell_w;
            for &(u0, v0, u1, v1) in glyph_strokes(ch) {
                // `u in [0, 1]` left->right inside `0.8 * cell_w`; `v in [0, 1]` baseline(0)->cap(1)
                let lx0 = gx0 + (u0 * 0.78 + 0.11 + v0 * shear) * cell_w;
                let ly0 = vert_origin - v0 * cap_h;
                let lx1 = gx0 + (u1 * 0.78 + 0.11 + v1 * shear) * cell_w;
                let ly1 = vert_origin - v1 * cap_h;
                let wx0 = x + lx0 * cos_a - ly0 * sin_a;
                let wy0 = y + lx0 * sin_a + ly0 * cos_a;
                let wx1 = x + lx1 * cos_a - ly1 * sin_a;
                let wy1 = y + lx1 * sin_a + ly1 * cos_a;
                self.draw_aa_segment(wx0, wy0, wx1, wy1, col, stroke_w, LineEnd::Round);
            }
        }
    }
}

/// Clean-room normalized `[u0, v0, u1, v1]` vector stroke table for ASCII and mathematical symbols.
///
/// # Arguments
/// * `ch` - Unicode character to stroke.
///
/// # Returns
/// Static slice of `(u0, v0, u1, v1)` normalized glyph line segments.
#[allow(clippy::too_many_lines)]
const fn glyph_strokes(ch: char) -> &'static [(f64, f64, f64, f64)] {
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
        '0' | 'O' | 'o' => &[
            (0.15, 0.15, 0.15, 0.85),
            (0.15, 0.85, 0.85, 0.85),
            (0.85, 0.85, 0.85, 0.15),
            (0.85, 0.15, 0.15, 0.15),
        ],
        '1' | 'I' | 'i' | 'l' | '|' => &[(0.5, 0.0, 0.5, 1.0)],
        '2' | 'Z' | 'z' => &[
            (0.1, 0.9, 0.9, 0.9),
            (0.9, 0.9, 0.1, 0.0),
            (0.1, 0.0, 0.9, 0.0),
        ],
        '3' => &[
            (0.1, 1.0, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.0),
            (0.2, 0.5, 0.9, 0.5),
            (0.1, 0.0, 0.9, 0.0),
        ],
        '4' => &[
            (0.1, 1.0, 0.1, 0.45),
            (0.1, 0.45, 0.9, 0.45),
            (0.75, 1.0, 0.75, 0.0),
        ],
        '5' | 'S' | 's' => &[
            (0.9, 1.0, 0.1, 1.0),
            (0.1, 1.0, 0.1, 0.5),
            (0.1, 0.5, 0.9, 0.5),
            (0.9, 0.5, 0.9, 0.0),
            (0.9, 0.0, 0.1, 0.0),
        ],
        '6' | 'G' | 'b' => &[
            (0.85, 1.0, 0.1, 1.0),
            (0.1, 1.0, 0.1, 0.0),
            (0.1, 0.0, 0.9, 0.0),
            (0.9, 0.0, 0.9, 0.5),
            (0.9, 0.5, 0.1, 0.5),
        ],
        '7' => &[(0.1, 1.0, 0.9, 1.0), (0.9, 1.0, 0.35, 0.0)],
        '8' | 'B' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.0),
            (0.1, 0.0, 0.9, 0.0),
            (0.1, 0.5, 0.9, 0.5),
        ],
        '9' | 'g' | 'q' => &[
            (0.1, 1.0, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.0),
            (0.1, 1.0, 0.1, 0.5),
            (0.1, 0.5, 0.9, 0.5),
        ],
        'A' | 'a' => &[
            (0.1, 0.0, 0.5, 1.0),
            (0.5, 1.0, 0.9, 0.0),
            (0.25, 0.38, 0.75, 0.38),
        ],
        'C' | 'c' => &[
            (0.9, 1.0, 0.1, 1.0),
            (0.1, 1.0, 0.1, 0.0),
            (0.1, 0.0, 0.9, 0.0),
        ],
        'D' | 'd' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.85, 0.75),
            (0.85, 0.75, 0.85, 0.25),
            (0.85, 0.25, 0.1, 0.0),
        ],
        'E' | 'e' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 1.0),
            (0.1, 0.5, 0.75, 0.5),
            (0.1, 0.0, 0.9, 0.0),
        ],
        'F' | 'f' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 1.0),
            (0.1, 0.5, 0.75, 0.5),
        ],
        'H' | 'h' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.9, 0.0, 0.9, 1.0),
            (0.1, 0.5, 0.9, 0.5),
        ],
        'L' => &[(0.1, 1.0, 0.1, 0.0), (0.1, 0.0, 0.9, 0.0)],
        'M' | 'm' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.5, 0.4),
            (0.5, 0.4, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.0),
        ],
        'N' | 'n' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 0.0),
            (0.9, 0.0, 0.9, 1.0),
        ],
        'P' | 'p' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.5),
            (0.9, 0.5, 0.1, 0.5),
        ],
        'R' | 'r' => &[
            (0.1, 0.0, 0.1, 1.0),
            (0.1, 1.0, 0.9, 1.0),
            (0.9, 1.0, 0.9, 0.5),
            (0.9, 0.5, 0.1, 0.5),
            (0.45, 0.5, 0.9, 0.0),
        ],
        'T' | 't' => &[(0.1, 1.0, 0.9, 1.0), (0.5, 1.0, 0.5, 0.0)],
        'U' | 'u' | 'V' | 'v' => &[
            (0.1, 1.0, 0.1, 0.0),
            (0.1, 0.0, 0.9, 0.0),
            (0.9, 0.0, 0.9, 1.0),
        ],
        'X' | 'x' | '*' | '\u{00D7}' => &[(0.1, 0.0, 0.9, 1.0), (0.1, 1.0, 0.9, 0.0)],
        'Y' | 'y' => &[
            (0.1, 1.0, 0.5, 0.5),
            (0.9, 1.0, 0.5, 0.5),
            (0.5, 0.5, 0.5, 0.0),
        ],
        _ => &[
            (0.15, 0.0, 0.15, 0.85),
            (0.15, 0.85, 0.85, 0.85),
            (0.85, 0.85, 0.85, 0.0),
            (0.15, 0.42, 0.85, 0.42),
        ],
    }
}

/// Rasterizes a [`ScenePage`] into a subpixel-anti-aliased `RGBA8` PNG binary image of `(width_px, height_px)`.
///
/// # Arguments
/// * `page` - Source [`ScenePage`].
/// * `width_px` - Target raster width in pixels (`>= 1`).
/// * `height_px` - Target raster height in pixels (`>= 1`).
///
/// # Returns
/// Valid PNG image bytes (`zlib`-compressed `IDAT` + `CRC-32`).
#[must_use]
pub fn render_scene_png(page: &ScenePage, width_px: u32, height_px: u32) -> Vec<u8> {
    let w_px = usize::try_from(width_px.max(1)).unwrap_or(1);
    let h_px = usize::try_from(height_px.max(1)).unwrap_or(1);
    let sx = usize_to_pt_f64(w_px) / page.width_pt.max(1.0);
    let sy = usize_to_pt_f64(h_px) / page.height_pt.max(1.0);
    let su = sx.min(sy);

    let mut canvas = RasterCanvas::new(w_px, h_px, page.bg);
    for prim in &page.primitives {
        rasterize_primitive(&mut canvas, prim, sx, sy, su);
    }
    encode_rgba_png(width_px.max(1), height_px.max(1), &canvas.pixels)
}

/// Dispatches a single [`ScenePrimitive`] onto `canvas` using `(sx, sy, su)` point-to-pixel scales.
///
/// # Arguments
/// * `canvas` - Target software [`RasterCanvas`].
/// * `prim` - Scene primitive to rasterize.
/// * `sx` - Horizontal points-to-pixels scale.
/// * `sy` - Vertical points-to-pixels scale.
/// * `su` - Uniform stroke/font points-to-pixels scale.
#[allow(clippy::too_many_lines)]
fn rasterize_primitive(
    canvas: &mut RasterCanvas,
    prim: &ScenePrimitive,
    sx: f64,
    sy: f64,
    su: f64,
) {
    match prim {
        ScenePrimitive::ClipRect {
            x,
            y,
            width,
            height,
        } => {
            canvas.set_clip(x * sx, y * sy, (x + width) * sx, (y + height) * sy);
        }
        ScenePrimitive::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ..
        } => {
            if *lty == LineType::Blank {
                return;
            }
            let scaled: Vec<(f64, f64)> =
                points.iter().map(|&(px, py)| (px * sx, py * sy)).collect();
            let dashes_px: Vec<f64> = lty
                .dash_pattern_pt(*lwd)
                .into_iter()
                .map(|d| d * su)
                .collect();
            canvas.draw_polyline(&scaled, *stroke, lwd * su, &dashes_px, *lend);
        }
        ScenePrimitive::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => {
            let scaled_rings: Vec<Vec<(f64, f64)>> = rings
                .iter()
                .map(|r| r.iter().map(|&(px, py)| (px * sx, py * sy)).collect())
                .collect();
            if let Some(fc) = *fill {
                canvas.fill_polygon(&scaled_rings, fc, *even_odd);
            }
            if *lty != LineType::Blank
                && let Some(sc) = *stroke
            {
                let dashes_px: Vec<f64> = lty
                    .dash_pattern_pt(*lwd)
                    .into_iter()
                    .map(|d| d * su)
                    .collect();
                for ring in &scaled_rings {
                    if let Some(&first) = ring.first() {
                        let mut closed = ring.clone();
                        closed.push(first);
                        canvas.draw_polyline(&closed, sc, lwd * su, &dashes_px, LineEnd::Round);
                    }
                }
            }
        }
        ScenePrimitive::Rect {
            x,
            y,
            width,
            height,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let x0 = x * sx;
            let y0 = y * sy;
            let x1 = (x + width) * sx;
            let y1 = (y + height) * sy;
            if let Some(fc) = *fill {
                canvas.fill_aa_rect(x0, y0, x1, y1, fc);
            }
            if *lty != LineType::Blank
                && let Some(sc) = *stroke
            {
                let dashes_px: Vec<f64> = lty
                    .dash_pattern_pt(*lwd)
                    .into_iter()
                    .map(|d| d * su)
                    .collect();
                let outline = [(x0, y0), (x1, y0), (x1, y1), (x0, y1), (x0, y0)];
                canvas.draw_polyline(&outline, sc, lwd * su, &dashes_px, LineEnd::Square);
            }
        }
        ScenePrimitive::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            canvas.draw_aa_circle(cx * sx, cy * sy, r * su, *fill, eff_stroke, lwd * su);
        }
        ScenePrimitive::RasterRgba {
            x,
            y,
            width,
            height,
            cols,
            rows,
            rgba,
            interpolate,
        } => {
            canvas.blit_raster(
                x * sx,
                y * sy,
                width * sx,
                height * sy,
                *cols,
                *rows,
                rgba,
                *interpolate,
            );
        }
        ScenePrimitive::TextSpan {
            x,
            y,
            text,
            col,
            font_size_pt,
            font_face,
            hadj,
            vadj,
            rot_deg,
            ..
        } => {
            canvas.draw_vector_text(
                x * sx,
                y * sy,
                text,
                *col,
                font_size_pt * su,
                *font_face,
                *hadj,
                *vadj,
                *rot_deg,
            );
        }
        ScenePrimitive::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        } => {
            for child in
                expand_math_to_primitives(*x, *y, expr, *col, *font_size_pt, *hadj, *vadj, *rot_deg)
            {
                rasterize_primitive(canvas, &child, sx, sy, su);
            }
        }
    }
}

// =============================================================================
// 4. WebAssembly HTML5 `<canvas>` / `OffscreenCanvas` Binary Stream Encoder
// =============================================================================

/// Binary opcode tags inside a `RKCV\x01` `wasmCanvasDevice` frame packet.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasStreamOpcode {
    /// `ClipRect(x: f64, y: f64, w: f64, h: f64)`.
    ClipRect = 1,
    /// `Polyline(rgba: [u8; 4], lwd: f64, lty: u8, lend: u8, ljoin: u8, n: u32, [x: f64, y: f64]*n)`.
    Polyline = 2,
    /// `Polygon(has_fill: u8, fill_rgba: [u8; 4], has_stroke: u8, stroke_rgba: [u8; 4], lwd: f64, lty: u8, even_odd: u8, n_rings: u32, [len: u32, (x,y)*len]*)`.
    Polygon = 3,
    /// `Rect(x: f64, y: f64, w: f64, h: f64, has_fill: u8, fill: [u8; 4], has_stroke: u8, stroke: [u8; 4], lwd: f64, lty: u8)`.
    Rect = 4,
    /// `Circle(cx: f64, cy: f64, r: f64, has_fill: u8, fill: [u8; 4], has_stroke: u8, stroke: [u8; 4], lwd: f64, lty: u8)`.
    Circle = 5,
    /// `RasterRgba(x: f64, y: f64, w: f64, h: f64, cols: u32, rows: u32, interp: u8, byte_len: u32, rgba_bytes)`.
    RasterRgba = 6,
    /// `TextSpan(x: f64, y: f64, rgba: [u8; 4], size_pt: f64, face: u8, hadj: f64, vadj: f64, rot_deg: f64, family_len: u32, family_utf8, text_len: u32, text_utf8)`.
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

/// Encodes a [`ScenePage`] into a compact little-endian `RKCV\x01` binary command stream for
/// zero-overhead HTML5 `<canvas>` / `OffscreenCanvas` replay in `share/wasm/rook.mjs`.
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

/// Appends a single [`ScenePrimitive`] (or lowered `MathText` sub-primitives) into a `Canvas2D` binary stream.
///
/// # Arguments
/// * `buf` - Destination byte buffer.
/// * `cmd_cnt` - Incremented by `1` for each concrete opcode emitted.
/// * `prim` - Primitive to serialize.
#[allow(clippy::too_many_lines)]
fn encode_canvas_primitive(buf: &mut Vec<u8>, cmd_cnt: &mut u32, prim: &ScenePrimitive) {
    let push_opt_col = |dst: &mut Vec<u8>, c_opt: Option<ColorRgba8>| {
        if let Some(c) = c_opt.filter(|col| !col.is_transparent()) {
            dst.push(1);
            dst.extend_from_slice(&[c.r, c.g, c.b, c.a]);
        } else {
            dst.push(0);
            dst.extend_from_slice(&[0, 0, 0, 0]);
        }
    };

    match prim {
        ScenePrimitive::ClipRect {
            x,
            y,
            width,
            height,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::ClipRect.as_byte());
            for v in [*x, *y, *width, *height] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
        }
        ScenePrimitive::Polyline {
            points,
            stroke,
            lwd,
            lty,
            lend,
            ljoin,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Polyline.as_byte());
            buf.extend_from_slice(&[stroke.r, stroke.g, stroke.b, stroke.a]);
            buf.extend_from_slice(&lwd.to_le_bytes());
            buf.push(u8::try_from(lty.code()).unwrap_or(1));
            buf.push(match lend {
                LineEnd::Round => 0,
                LineEnd::Butt => 1,
                LineEnd::Square => 2,
            });
            buf.push(match ljoin {
                LineJoin::Round => 0,
                LineJoin::Mitre => 1,
                LineJoin::Bevel => 2,
            });
            let n = u32::try_from(points.len()).unwrap_or(0);
            buf.extend_from_slice(&n.to_le_bytes());
            for &(px, py) in points {
                buf.extend_from_slice(&px.to_le_bytes());
                buf.extend_from_slice(&py.to_le_bytes());
            }
        }
        ScenePrimitive::Polygon {
            rings,
            fill,
            stroke,
            lwd,
            lty,
            even_odd,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Polygon.as_byte());
            push_opt_col(buf, *fill);
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            push_opt_col(buf, eff_stroke);
            buf.extend_from_slice(&lwd.to_le_bytes());
            buf.push(u8::try_from(lty.code()).unwrap_or(1));
            buf.push(u8::from(*even_odd));
            let nr = u32::try_from(rings.len()).unwrap_or(0);
            buf.extend_from_slice(&nr.to_le_bytes());
            for r in rings {
                let rl = u32::try_from(r.len()).unwrap_or(0);
                buf.extend_from_slice(&rl.to_le_bytes());
                for &(px, py) in r {
                    buf.extend_from_slice(&px.to_le_bytes());
                    buf.extend_from_slice(&py.to_le_bytes());
                }
            }
        }
        ScenePrimitive::Rect {
            x,
            y,
            width,
            height,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Rect.as_byte());
            for v in [*x, *y, *width, *height] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            push_opt_col(buf, *fill);
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            push_opt_col(buf, eff_stroke);
            buf.extend_from_slice(&lwd.to_le_bytes());
            buf.push(u8::try_from(lty.code()).unwrap_or(1));
        }
        ScenePrimitive::Circle {
            cx,
            cy,
            r,
            fill,
            stroke,
            lwd,
            lty,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::Circle.as_byte());
            for v in [*cx, *cy, *r] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            push_opt_col(buf, *fill);
            let eff_stroke = if *lty == LineType::Blank {
                None
            } else {
                *stroke
            };
            push_opt_col(buf, eff_stroke);
            buf.extend_from_slice(&lwd.to_le_bytes());
            buf.push(u8::try_from(lty.code()).unwrap_or(1));
        }
        ScenePrimitive::RasterRgba {
            x,
            y,
            width,
            height,
            cols,
            rows,
            rgba,
            interpolate,
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::RasterRgba.as_byte());
            for v in [*x, *y, *width, *height] {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            buf.extend_from_slice(&u32::try_from(*cols).unwrap_or(0).to_le_bytes());
            buf.extend_from_slice(&u32::try_from(*rows).unwrap_or(0).to_le_bytes());
            buf.push(u8::from(*interpolate));
            buf.extend_from_slice(&u32::try_from(rgba.len()).unwrap_or(0).to_le_bytes());
            buf.extend_from_slice(rgba);
        }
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
        } => {
            *cmd_cnt = cmd_cnt.saturating_add(1);
            buf.push(CanvasStreamOpcode::TextSpan.as_byte());
            buf.extend_from_slice(&x.to_le_bytes());
            buf.extend_from_slice(&y.to_le_bytes());
            buf.extend_from_slice(&[col.r, col.g, col.b, col.a]);
            buf.extend_from_slice(&font_size_pt.to_le_bytes());
            buf.push(u8::try_from(font_face.code()).unwrap_or(1));
            buf.extend_from_slice(&hadj.to_le_bytes());
            buf.extend_from_slice(&vadj.to_le_bytes());
            buf.extend_from_slice(&rot_deg.to_le_bytes());
            let fb = family.as_bytes();
            buf.extend_from_slice(&u32::try_from(fb.len()).unwrap_or(0).to_le_bytes());
            buf.extend_from_slice(fb);
            let tb = text.as_bytes();
            buf.extend_from_slice(&u32::try_from(tb.len()).unwrap_or(0).to_le_bytes());
            buf.extend_from_slice(tb);
        }
        ScenePrimitive::MathText {
            x,
            y,
            expr,
            col,
            font_size_pt,
            hadj,
            vadj,
            rot_deg,
        } => {
            for child in
                expand_math_to_primitives(*x, *y, expr, *col, *font_size_pt, *hadj, *vadj, *rot_deg)
            {
                encode_canvas_primitive(buf, cmd_cnt, &child);
            }
        }
    }
}
