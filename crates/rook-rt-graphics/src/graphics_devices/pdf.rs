// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust multi-page `PDF` 1.7 vector stream emitter (`pdf()`).
#![allow(
    clippy::suboptimal_flops,
    reason = "Cross-target deterministic PDF 1.7 coordinate streams avoid target-dependent FMA rounding"
)]

use super::{
    DevicePrimView, RasterRectSpec, ShapePaint, StrokeStyle, TextSpanSpec, VectorWriter,
    build_pdf_stream_obj, expand_math_to_primitives,
};
use crate::graphics_ir::{
    ColorRgba8, FontFace, LineEnd, LineJoin, LineType, PdfColorModel, ScenePage, ScenePrimitive,
    f64_channel_to_u8, measure_text_width_pt, slice_copy,
};
use core::fmt::Write as _;

/// Standard Type1 `PDF` font table `(obj_id, resource_tag, base_font_name)`.
const PDF_STANDARD_FONTS: [(usize, &str, &str); 7] = [
    (3, "F1", "Helvetica"),
    (4, "F2", "Helvetica-Bold"),
    (5, "F3", "Helvetica-Oblique"),
    (6, "F4", "Helvetica-BoldOblique"),
    (7, "F5", "Symbol"),
    (8, "F6", "Courier"),
    (9, "F7", "Times-Roman"),
];

/// Ordered Unicode characters mapped to Type1 `/Symbol` glyph codes in [`SYMBOL_GLYPH_CODES`].
const SYMBOL_GLYPH_CHARS: &str = concat!(
    "\u{03B1}\u{03B2}\u{03B3}\u{03B4}\u{03B5}\u{03B8}\u{03BB}\u{03BC}",
    "\u{03C0}\u{03C1}\u{03C3}\u{03C4}\u{03C6}\u{03C7}\u{03C8}\u{03C9}",
    "\u{0393}\u{0394}\u{0398}\u{039B}\u{03A0}\u{03A3}\u{03A9}\u{221E}",
    "\u{2211}\u{220F}\u{222B}\u{2202}\u{00B1}\u{00D7}\u{00B7}\u{2264}",
    "\u{2265}\u{2260}\u{2248}\u{2192}",
);

/// Parallel single-byte Type1 `/Symbol` glyph codes corresponding to [`SYMBOL_GLYPH_CHARS`].
const SYMBOL_GLYPH_CODES: &[u8; 36] =
    b"abgdeqlmprstfcywGDQLPSW\xA5\xE5\xD5\xF2\xB6\xB1\xB4\xD7\xA3\xB3\xB9\xBB\xAE";

/// Maps a Unicode Greek or math character to its single-byte Type1 `/Symbol` encoding.
///
/// # Arguments
/// * `ch` - Unicode character.
///
/// # Returns
/// Single-byte `/Symbol` glyph code (or `b'?'` if unmapped).
fn map_symbol_font_byte(ch: char) -> u8 {
    for (sym, &code) in SYMBOL_GLYPH_CHARS.chars().zip(SYMBOL_GLYPH_CODES.iter()) {
        if sym == ch {
            return code;
        }
    }
    if ch.is_ascii() {
        u8::try_from(u32::from(ch)).unwrap_or(b'?')
    } else {
        b'?'
    }
}

/// Escapes parentheses and backslashes inside a `PDF` literal string `(...)`.
///
/// Maps non-ASCII characters to `WinAnsi` or Type1 `/Symbol` single-byte encodings.
///
/// # Arguments
/// * `text` - Source `UTF-8` string.
/// * `is_symbol_font` - `true` when encoding against Type1 `/Symbol`.
///
/// # Returns
/// Escaped `PDF` byte vector.
fn pdf_escape_literal_bytes(text: &str, is_symbol_font: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len().saturating_add(4));
    for ch in text.chars() {
        let b: u8 = if is_symbol_font {
            map_symbol_font_byte(ch)
        } else if ch.is_ascii() || ('\u{00A0}'..='\u{00FF}').contains(&ch) {
            u8::try_from(u32::from(ch)).unwrap_or(b'?')
        } else {
            b'?'
        };
        match b {
            b'(' | b')' | b'\\' => out.extend_from_slice(&[b'\\', b]),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Formats a `PDF` fill (`is_stroke = false`) or stroke (`is_stroke = true`) color operator line.
///
/// # Arguments
/// * `c` - [`ColorRgba8`].
/// * `colormodel` - [`PdfColorModel`].
/// * `is_stroke` - `true` for stroke color operator, `false` for non-stroking fill operator.
///
/// # Returns
/// `PDF` content-stream color operator line.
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

/// Per-page mutable content stream and resource state during `PDF` 1.7 serialization.
struct PdfPageCtx {
    /// Page height in points (used for `y_pdf = page_h - y_pt` inversion).
    page_h: f64,
    /// Page content stream byte buffer.
    content: Vec<u8>,
    /// Tracks whether an active `q ... re W n` clip state is open.
    clip_active: bool,
    /// Distinct `< 255` alpha values referenced on this page.
    alphas_used: Vec<u8>,
    /// Registered `(ImN, obj_id)` image `XObjects` on this page.
    xobjects: Vec<(String, usize)>,
}

impl PdfPageCtx {
    /// Emits a `/GS{alpha} gs` `PDF` opacity state command, recording `alpha` if `< 255`.
    ///
    /// # Arguments
    /// * `alpha` - Alpha channel (`0..=255`).
    fn append_alpha(&mut self, alpha: u8) {
        if alpha < 255 && !self.alphas_used.contains(&alpha) {
            self.alphas_used.push(alpha);
        }
        let _ = writeln!(VectorWriter(&mut self.content), "/GS{alpha} gs");
    }

    /// Appends `PDF` stroke width, line cap, line join, and dash pattern commands.
    ///
    /// # Arguments
    /// * `style` - [`StrokeStyle`] parameters.
    fn append_stroke_style(&mut self, style: StrokeStyle) {
        let cap = match style.lend {
            LineEnd::Butt => 0,
            LineEnd::Round => 1,
            LineEnd::Square => 2,
        };
        let join = match style.ljoin {
            LineJoin::Mitre => 0,
            LineJoin::Round => 1,
            LineJoin::Bevel => 2,
        };
        let dashes = style.lty.dash_pattern_pt(style.lwd);
        let dash_spec = if dashes.is_empty() {
            String::new()
        } else {
            dashes
                .into_iter()
                .map(|d| format!("{d:.2}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let _ = writeln!(
            VectorWriter(&mut self.content),
            "{:.2} w {cap} J {join} j [{dash_spec}] 0 d",
            style.lwd.max(0.1)
        );
    }

    /// Configures fill and stroke `PDF` paint commands for a closed shape (`Polygon`, `Rect`, `Circle`).
    ///
    /// # Arguments
    /// * `colormodel` - Output [`PdfColorModel`].
    /// * `paint` - [`ShapePaint`] fill and stroke colors.
    /// * `cap_join` - `(LineEnd, LineJoin)` stroke cap and join styles.
    ///
    /// # Returns
    /// `Some((has_fill, has_stroke))` when at least one of fill or stroke is visible, else `None`.
    fn apply_shape_paint(
        &mut self,
        colormodel: PdfColorModel,
        paint: ShapePaint,
        cap_join: (LineEnd, LineJoin),
    ) -> Option<(bool, bool)> {
        let fc_opt = paint.fill.filter(|c| !c.is_transparent());
        let sc_opt = if paint.lty == LineType::Blank {
            None
        } else {
            paint.stroke.filter(|c| !c.is_transparent())
        };
        let (has_fill, has_stroke) = (fc_opt.is_some(), sc_opt.is_some());
        if !has_fill && !has_stroke {
            return None;
        }
        if let Some(fc) = fc_opt {
            self.append_alpha(fc.a);
            self.content
                .extend_from_slice(pdf_color_cmd(fc, colormodel, false).as_bytes());
        }
        if let Some(sc) = sc_opt {
            if !has_fill {
                self.append_alpha(sc.a);
            }
            self.content
                .extend_from_slice(pdf_color_cmd(sc, colormodel, true).as_bytes());
            self.append_stroke_style(StrokeStyle {
                lwd: paint.lwd,
                lty: paint.lty,
                lend: cap_join.0,
                ljoin: cap_join.1,
            });
        }
        Some((has_fill, has_stroke))
    }
}

/// Multi-page `PDF` 1.7 document object table builder.
struct PdfDocBuilder {
    /// Output color space (`Srgb`, `Gray`, `Cmyk`).
    colormodel: PdfColorModel,
    /// Whether to `FlateDecode`-compress content and image streams.
    compress: bool,
    /// Indirect `PDF` objects `(obj_id, serialized_body)`.
    objects: Vec<(usize, Vec<u8>)>,
    /// Monotonic indirect object ID counter (`starts at 11`).
    next_obj_id: usize,
}

impl PdfDocBuilder {
    /// Initializes a [`PdfDocBuilder`] pre-populated with Type1 font objects `3..=9` and `/Info` object `10`.
    ///
    /// # Arguments
    /// * `title` - Document `/Title` metadata.
    /// * `colormodel` - Output [`PdfColorModel`].
    /// * `compress` - Stream `FlateDecode` compression flag.
    ///
    /// # Returns
    /// Initialized [`PdfDocBuilder`].
    fn new(title: &str, colormodel: PdfColorModel, compress: bool) -> Self {
        let mut objects: Vec<(usize, Vec<u8>)> = Vec::new();
        for &(oid, _, base_font) in &PDF_STANDARD_FONTS {
            let enc = if base_font == "Symbol" {
                ""
            } else {
                " /Encoding /WinAnsiEncoding"
            };
            let dict = format!("<< /Type /Font /Subtype /Type1 /BaseFont /{base_font}{enc} >>");
            objects.push((oid, dict.into_bytes()));
        }
        let mut info_bytes = b"<< /Title (".to_vec();
        info_bytes.extend_from_slice(&pdf_escape_literal_bytes(title, false));
        info_bytes.extend_from_slice(b") /Producer (rook R 4.6 clean-room PDF 1.7) >>");
        objects.push((10, info_bytes));
        Self {
            colormodel,
            compress,
            objects,
            next_obj_id: 11,
        }
    }

    /// Serializes a single [`ScenePage`] into content and `/Page` objects, returning the `/Page` object ID.
    ///
    /// # Arguments
    /// * `page` - Source [`ScenePage`].
    ///
    /// # Returns
    /// Indirect `PDF` object ID of the emitted `/Page` dictionary.
    fn emit_page(&mut self, page: &ScenePage) -> usize {
        let (w_pt, h_pt) = (page.width_pt.max(1.0), page.height_pt.max(1.0));
        let mut pctx = PdfPageCtx {
            page_h: h_pt,
            content: Vec::new(),
            clip_active: false,
            alphas_used: Vec::new(),
            xobjects: Vec::new(),
        };

        pctx.content.extend_from_slice(b"q\n");
        if !page.bg.is_transparent() {
            pctx.append_alpha(page.bg.a);
            pctx.content
                .extend_from_slice(pdf_color_cmd(page.bg, self.colormodel, false).as_bytes());
            let _ = writeln!(
                VectorWriter(&mut pctx.content),
                "0.00 0.00 {w_pt:.2} {h_pt:.2} re f"
            );
        }

        for prim in &page.primitives {
            self.emit_primitive(&mut pctx, prim);
        }
        if pctx.clip_active {
            pctx.content.extend_from_slice(b"Q\n");
        }
        pctx.content.extend_from_slice(b"Q\n");

        let content_oid = self.next_obj_id;
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        self.objects.push((
            content_oid,
            build_pdf_stream_obj(&pctx.content, self.compress, ""),
        ));

        let page_oid = self.next_obj_id;
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        self.objects.push((
            page_oid,
            format_pdf_page_dict(w_pt, h_pt, content_oid, &pctx).into_bytes(),
        ));
        page_oid
    }

    /// Emits a single [`ScenePrimitive`] into `pctx` (flipping `y_pdf = page_h - y_pt`).
    ///
    /// # Arguments
    /// * `pctx` - Active [`PdfPageCtx`].
    /// * `prim` - Scene primitive to serialize.
    fn emit_primitive(&mut self, pctx: &mut PdfPageCtx, prim: &ScenePrimitive) {
        match DevicePrimView::from_prim(prim) {
            DevicePrimView::ClipRect(rect) => emit_pdf_clip(pctx, rect),
            DevicePrimView::Polyline(pts, stroke, style) => {
                emit_pdf_polyline(pctx, self.colormodel, pts, stroke, style);
            }
            DevicePrimView::Polygon(rings, paint, eo) => {
                emit_pdf_polygon(pctx, self.colormodel, rings, paint, eo);
            }
            DevicePrimView::Rect(rect, paint) => emit_pdf_rect(pctx, self.colormodel, rect, paint),
            DevicePrimView::Circle(c, paint) => emit_pdf_circle(pctx, self.colormodel, c, paint),
            DevicePrimView::Raster(r) => self.emit_raster(pctx, &r),
            DevicePrimView::Text(sp) => emit_pdf_text(pctx, self.colormodel, &sp),
            DevicePrimView::Math(pos, expr, col, sz, adj, rot) => {
                for child in expand_math_to_primitives(pos, expr, col, sz, adj, rot) {
                    self.emit_primitive(pctx, &child);
                }
            }
        }
    }

    /// Registers an `/XObject /Subtype /Image` stream and emits its `cm /ImN Do` operator into `pctx`.
    ///
    /// # Arguments
    /// * `pctx` - Active [`PdfPageCtx`].
    /// * `raster` - Borrowed [`RasterRectSpec`] image descriptor.
    fn emit_raster(&mut self, pctx: &mut PdfPageCtx, raster: &RasterRectSpec<'_>) {
        if raster.cols == 0 || raster.rows == 0 {
            return;
        }
        let total_px = raster.cols.saturating_mul(raster.rows);
        let mut rgb_bytes = Vec::with_capacity(total_px.saturating_mul(3));
        for idx in 0..total_px {
            let base = idx.saturating_mul(4);
            let af = f64::from(slice_copy(raster.rgba, base.saturating_add(3), 255)) / 255.0;
            for ch_off in 0..3 {
                let c = f64::from(slice_copy(raster.rgba, base.saturating_add(ch_off), 255));
                rgb_bytes.push(f64_channel_to_u8(c * af + 255.0 * (1.0 - af)));
            }
        }
        let xoid = self.next_obj_id;
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        let interp = if raster.interpolate { "true" } else { "false" };
        let dict = format!(
            " /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Interpolate {interp}",
            raster.cols, raster.rows
        );
        self.objects
            .push((xoid, build_pdf_stream_obj(&rgb_bytes, self.compress, &dict)));
        let xname = format!("Im{}", pctx.xobjects.len().saturating_add(1));
        pctx.xobjects.push((xname.clone(), xoid));
        let [x, y, width, height] = raster.rect;
        let (rw, rh) = (width.abs(), height.abs());
        let py = pctx.page_h - (y + rh);
        let _ = writeln!(
            VectorWriter(&mut pctx.content),
            "q {rw:.2} 0 0 {rh:.2} {x:.2} {py:.2} cm /{xname} Do Q"
        );
    }

    /// Finalizes `/Pages`, `/Catalog`, indirect objects, `xref` table, and trailer into `PDF` 1.7 bytes.
    ///
    /// # Arguments
    /// * `page_obj_ids` - Indirect object IDs of all emitted `/Page` dictionaries.
    ///
    /// # Returns
    /// Complete binary `PDF` 1.7 document.
    fn finish(mut self, page_obj_ids: &[usize]) -> Vec<u8> {
        let kids_str: Vec<String> = page_obj_ids.iter().map(|id| format!("{id} 0 R")).collect();
        let pages_dict = format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids_str.join(" "),
            page_obj_ids.len()
        );
        self.objects.push((2, pages_dict.into_bytes()));
        self.objects
            .push((1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()));
        self.objects.sort_by_key(|(oid, _)| *oid);

        let mut pdf = Vec::with_capacity(4096);
        pdf.extend_from_slice(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
        let mut offsets = Vec::with_capacity(self.objects.len());
        for (oid, body) in &self.objects {
            offsets.push(pdf.len());
            let _ = writeln!(VectorWriter(&mut pdf), "{oid} 0 obj");
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }

        let xref_offset = pdf.len();
        let next_id = self.next_obj_id;
        let _ = writeln!(VectorWriter(&mut pdf), "xref\n0 {next_id}");
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets {
            let _ = writeln!(VectorWriter(&mut pdf), "{off:010} 00000 n ");
        }
        let _ = writeln!(
            VectorWriter(&mut pdf),
            "trailer\n<< /Size {next_id} /Root 1 0 R /Info 10 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
        );
        pdf
    }
}

/// Formats the `/Type /Page` resource and media-box dictionary string for an emitted page.
///
/// # Arguments
/// * `w_pt` - Page width in points.
/// * `h_pt` - Page height in points.
/// * `content_oid` - Indirect object ID of the page's `/Contents` stream.
/// * `pctx` - Page alpha and `XObject` resource records.
///
/// # Returns
/// Serialized `/Page` dictionary string.
fn format_pdf_page_dict(w_pt: f64, h_pt: f64, content_oid: usize, pctx: &PdfPageCtx) -> String {
    let mut font_res = String::from("<<");
    for &(foid, fname, _) in &PDF_STANDARD_FONTS {
        let _ = write!(font_res, " /{fname} {foid} 0 R");
    }
    font_res.push_str(" >>");

    let mut ext_gs = String::from("<< /GS255 << /Type /ExtGState /ca 1.0 /CA 1.0 >>");
    for &a in &pctx.alphas_used {
        let af = f64::from(a) / 255.0;
        let _ = write!(
            ext_gs,
            " /GS{a} << /Type /ExtGState /ca {af:.4} /CA {af:.4} >>"
        );
    }
    ext_gs.push_str(" >>");

    let mut xobj_res = String::new();
    if !pctx.xobjects.is_empty() {
        xobj_res.push_str(" /XObject <<");
        for (xname, xoid) in &pctx.xobjects {
            let _ = write!(xobj_res, " /{xname} {xoid} 0 R");
        }
        xobj_res.push_str(" >>");
    }
    format!(
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {w_pt:.2} {h_pt:.2}] /Resources << /Font {font_res} /ExtGState {ext_gs}{xobj_res} >> /Contents {content_oid} 0 R >>"
    )
}

/// Emits a `q x py w h re W n` rectangular clip command into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `rect` - `[x, y, width, height]` clip bounds in top-down device points.
fn emit_pdf_clip(pctx: &mut PdfPageCtx, rect: [f64; 4]) {
    if pctx.clip_active {
        pctx.content.extend_from_slice(b"Q\n");
    }
    let [x, y, width, height] = rect;
    let py = pctx.page_h - (y + height);
    let _ = writeln!(
        VectorWriter(&mut pctx.content),
        "q {x:.2} {py:.2} {:.2} {:.2} re W n",
        width.max(0.0),
        height.max(0.0)
    );
    pctx.clip_active = true;
}

/// Emits a stroked `PDF` polyline path (`m ... l S`) into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `colormodel` - Output [`PdfColorModel`].
/// * `points` - Vertex list in top-down device points.
/// * `stroke` - Stroke color.
/// * `style` - [`StrokeStyle`] parameters.
fn emit_pdf_polyline(
    pctx: &mut PdfPageCtx,
    colormodel: PdfColorModel,
    points: &[(f64, f64)],
    stroke: ColorRgba8,
    style: StrokeStyle,
) {
    if points.len() < 2 || style.lty == LineType::Blank || stroke.is_transparent() {
        return;
    }
    let mut iter = points
        .iter()
        .filter(|(px, py)| px.is_finite() && py.is_finite());
    let Some(&(fx, fy)) = iter.next() else {
        return;
    };
    pctx.append_alpha(stroke.a);
    pctx.content
        .extend_from_slice(pdf_color_cmd(stroke, colormodel, true).as_bytes());
    pctx.append_stroke_style(style);
    let page_h = pctx.page_h;
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "{fx:.2} {:.2} m",
        page_h - fy
    );
    let mut count = 0_usize;
    for &(px, py) in iter {
        let _ = write!(
            VectorWriter(&mut pctx.content),
            " {px:.2} {:.2} l",
            page_h - py
        );
        count = count.saturating_add(1);
    }
    pctx.content
        .extend_from_slice(if count > 0 { b" S\n" } else { b" n\n" });
}

/// Emits a multi-ring `PDF` polygon (`m ... l h` + `B*`/`B`/`f*`/`f`/`S`) into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `colormodel` - Output [`PdfColorModel`].
/// * `rings` - Closed vertex rings in top-down device points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
/// * `even_odd` - `true` for even-odd winding (`f*` / `B*`), `false` for non-zero (`f` / `B`).
fn emit_pdf_polygon(
    pctx: &mut PdfPageCtx,
    colormodel: PdfColorModel,
    rings: &[Vec<(f64, f64)>],
    paint: ShapePaint,
    even_odd: bool,
) {
    let Some((has_fill, has_stroke)) =
        pctx.apply_shape_paint(colormodel, paint, (LineEnd::Round, LineJoin::Round))
    else {
        return;
    };
    let page_h = pctx.page_h;
    let mut wrote_subpath = false;
    for ring in rings {
        let mut iter = ring
            .iter()
            .filter(|(px, py)| px.is_finite() && py.is_finite());
        if let Some(&(fx, fy)) = iter.next() {
            let _ = write!(
                VectorWriter(&mut pctx.content),
                "{fx:.2} {:.2} m",
                page_h - fy
            );
            for &(px, py) in iter {
                let _ = write!(
                    VectorWriter(&mut pctx.content),
                    " {px:.2} {:.2} l",
                    page_h - py
                );
            }
            pctx.content.extend_from_slice(b" h ");
            wrote_subpath = true;
        }
    }
    if wrote_subpath {
        let op = match (has_fill, has_stroke, even_odd) {
            (true, true, true) => "B*\n",
            (true, true, false) => "B\n",
            (true, false, true) => "f*\n",
            (true, false, false) => "f\n",
            (false, _, _) => "S\n",
        };
        pctx.content.extend_from_slice(op.as_bytes());
    }
}

/// Emits a `PDF` rectangle (`x py w h re B/f/S`) into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `colormodel` - Output [`PdfColorModel`].
/// * `rect` - `[x, y, width, height]` in top-down device points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
fn emit_pdf_rect(
    pctx: &mut PdfPageCtx,
    colormodel: PdfColorModel,
    rect: [f64; 4],
    paint: ShapePaint,
) {
    let [x, y, width, height] = rect;
    let rx = if width < 0.0 { x + width } else { x };
    let ry_top = if height < 0.0 { y + height } else { y };
    let (rw, rh) = (width.abs(), height.abs());
    let py = pctx.page_h - (ry_top + rh);
    let Some((has_fill, has_stroke)) =
        pctx.apply_shape_paint(colormodel, paint, (LineEnd::Square, LineJoin::Mitre))
    else {
        return;
    };
    let op = match (has_fill, has_stroke) {
        (true, true) => "B",
        (true, false) => "f",
        (false, _) => "S",
    };
    let _ = writeln!(
        VectorWriter(&mut pctx.content),
        "{rx:.2} {py:.2} {rw:.2} {rh:.2} re {op}"
    );
}

/// Emits a 4-segment cubic Bezier `PDF` circle (`kappa = 0.5522847498`) into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `colormodel` - Output [`PdfColorModel`].
/// * `circle` - `[cx, cy, r]` in top-down device points.
/// * `paint` - [`ShapePaint`] fill and stroke attributes.
fn emit_pdf_circle(
    pctx: &mut PdfPageCtx,
    colormodel: PdfColorModel,
    circle: [f64; 3],
    paint: ShapePaint,
) {
    let [cx, cy, r] = circle;
    let rad = r.max(0.0);
    if rad <= 0.0 {
        return;
    }
    let Some((has_fill, has_stroke)) =
        pctx.apply_shape_paint(colormodel, paint, (LineEnd::Round, LineJoin::Round))
    else {
        return;
    };
    let k = 0.552_284_749_8 * rad;
    let py = pctx.page_h - cy;
    let (x0, x1, y0, y1) = (cx - rad, cx + rad, py - rad, py + rad);
    let _ = write!(VectorWriter(&mut pctx.content), "{x1:.2} {py:.2} m ");
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "{x1:.2} {:.2} {:.2} {y1:.2} {cx:.2} {y1:.2} c ",
        py + k,
        cx + k
    );
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "{:.2} {y1:.2} {x0:.2} {:.2} {x0:.2} {py:.2} c ",
        cx - k,
        py + k
    );
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "{x0:.2} {:.2} {:.2} {y0:.2} {cx:.2} {y0:.2} c ",
        py - k,
        cx - k
    );
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "{:.2} {y0:.2} {x1:.2} {:.2} {x1:.2} {py:.2} c h ",
        cx + k,
        py - k
    );
    let op = match (has_fill, has_stroke) {
        (true, true) => "B\n",
        (true, false) => "f\n",
        (false, _) => "S\n",
    };
    pctx.content.extend_from_slice(op.as_bytes());
}

/// Emits a `BT /Fn size Tf a b c d tx ty Tm (...) Tj ET` `PDF` text span into `pctx`.
///
/// # Arguments
/// * `pctx` - Active [`PdfPageCtx`].
/// * `colormodel` - Output [`PdfColorModel`].
/// * `span` - Borrowed [`TextSpanSpec`] text descriptor.
fn emit_pdf_text(pctx: &mut PdfPageCtx, colormodel: PdfColorModel, span: &TextSpanSpec<'_>) {
    if span.col.is_transparent() || span.text.is_empty() {
        return;
    }
    let is_symbol =
        span.font_face == FontFace::Symbol || span.family.eq_ignore_ascii_case("symbol");
    let font_tag = if is_symbol {
        "F5"
    } else if span.family.eq_ignore_ascii_case("mono")
        || span.family.eq_ignore_ascii_case("courier")
    {
        "F6"
    } else if span.family.eq_ignore_ascii_case("serif") || span.family.eq_ignore_ascii_case("times")
    {
        "F7"
    } else {
        match span.font_face {
            FontFace::Plain | FontFace::Symbol => "F1",
            FontFace::Bold => "F2",
            FontFace::Italic => "F3",
            FontFace::BoldItalic => "F4",
        }
    };
    let w_pt = measure_text_width_pt(span.text, span.font_size, span.font_face, span.family);
    let horiz_shift = -span.adj.0 * w_pt;
    let vert_shift = -span.adj.1 * 0.72 * span.font_size;
    let (sin_a, cos_a) = span.rot_deg.to_radians().sin_cos();
    let py = pctx.page_h - span.anchor.1;
    let tx = span.anchor.0 + horiz_shift * cos_a - vert_shift * sin_a;
    let ty = py + horiz_shift * sin_a + vert_shift * cos_a;

    pctx.append_alpha(span.col.a);
    pctx.content
        .extend_from_slice(pdf_color_cmd(span.col, colormodel, false).as_bytes());
    let _ = write!(
        VectorWriter(&mut pctx.content),
        "BT /{font_tag} {:.2} Tf {cos_a:.4} {sin_a:.4} {:.4} {cos_a:.4} {tx:.2} {ty:.2} Tm (",
        span.font_size,
        -sin_a
    );
    pctx.content
        .extend_from_slice(&pdf_escape_literal_bytes(span.text, is_symbol));
    pctx.content.extend_from_slice(b") Tj ET\n");
}

/// Renders one or more [`ScenePage`]s into a self-contained, multi-page `PDF` 1.7 document.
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
/// Valid `PDF` 1.7 binary document bytes.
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
    let mut builder = PdfDocBuilder::new(title, colormodel, compress);
    let mut page_obj_ids = Vec::with_capacity(active_pages.len());
    for page in active_pages {
        page_obj_ids.push(builder.emit_page(page));
    }
    builder.finish(&page_obj_ids)
}
