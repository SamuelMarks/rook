// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch integration tests for `rook-rt-graphics::graphics_devices`.

use rook_error::{RookResult, ensure};
use rook_rt_graphics::{
    CanvasStreamOpcode, ColorRgba8, FontFace, LineEnd, LineJoin, LineType, MathExpr, PT_PER_INCH,
    PdfColorModel, ScenePage, ScenePrimitive, WASM_CANVAS_MAGIC, WASM_CANVAS_VERSION,
    encode_base64, encode_rgba_png, encode_scene_canvas_binary, render_pages_pdf, render_scene_png,
    render_scene_svg,
};

/// Constructs a [`ScenePrimitive::TextSpan`] test fixture.
///
/// # Arguments
/// * `pos` - `(x, y)` anchor in points.
/// * `text` - Label string.
/// * `col` - Text color.
/// * `font` - `(font_size_pt, font_face, family)` tuple.
/// * `layout` - `(hadj, vadj, rot_deg)` tuple.
///
/// # Returns
/// [`ScenePrimitive::TextSpan`].
fn mk_text(
    pos: (f64, f64),
    text: &str,
    col: ColorRgba8,
    font: (f64, FontFace, &str),
    layout: (f64, f64, f64),
) -> ScenePrimitive {
    ScenePrimitive::TextSpan {
        x: pos.0,
        y: pos.1,
        text: text.to_owned(),
        col,
        font_size_pt: font.0,
        font_face: font.1,
        family: font.2.to_owned(),
        hadj: layout.0,
        vadj: layout.1,
        rot_deg: layout.2,
    }
}

/// Constructs a [`ScenePrimitive::Polyline`] test fixture.
///
/// # Arguments
/// * `points` - Vertex list in points.
/// * `stroke` - Stroke color.
/// * `lwd` - Line width in points.
/// * `lty` - Line dash type.
/// * `cap_join` - `(LineEnd, LineJoin)` styles.
///
/// # Returns
/// [`ScenePrimitive::Polyline`].
const fn mk_polyline(
    points: Vec<(f64, f64)>,
    stroke: ColorRgba8,
    lwd: f64,
    lty: LineType,
    cap_join: (LineEnd, LineJoin),
) -> ScenePrimitive {
    ScenePrimitive::Polyline {
        points,
        stroke,
        lwd,
        lty,
        lend: cap_join.0,
        ljoin: cap_join.1,
    }
}

/// Constructs a [`ScenePrimitive::Polygon`] test fixture.
///
/// # Arguments
/// * `rings` - Closed vertex rings in points.
/// * `fill` - Optional fill color.
/// * `stroke` - Optional stroke color.
/// * `lwd` - Stroke width in points.
/// * `lty` - Stroke line type.
/// * `even_odd` - Even-odd winding rule flag.
///
/// # Returns
/// [`ScenePrimitive::Polygon`].
const fn mk_poly(
    rings: Vec<Vec<(f64, f64)>>,
    fill: Option<ColorRgba8>,
    stroke: Option<ColorRgba8>,
    lwd: f64,
    lty: LineType,
    even_odd: bool,
) -> ScenePrimitive {
    ScenePrimitive::Polygon {
        rings,
        fill,
        stroke,
        lwd,
        lty,
        even_odd,
    }
}

/// Constructs a [`ScenePrimitive::Rect`] test fixture.
///
/// # Arguments
/// * `rect` - `[x, y, width, height]` in points.
/// * `fill` - Optional fill color.
/// * `stroke` - Optional border color.
/// * `lwd` - Border width in points.
/// * `lty` - Border line type.
///
/// # Returns
/// [`ScenePrimitive::Rect`].
const fn mk_rect(
    rect: [f64; 4],
    fill: Option<ColorRgba8>,
    stroke: Option<ColorRgba8>,
    lwd: f64,
    lty: LineType,
) -> ScenePrimitive {
    ScenePrimitive::Rect {
        x: rect[0],
        y: rect[1],
        width: rect[2],
        height: rect[3],
        fill,
        stroke,
        lwd,
        lty,
    }
}

/// Constructs a [`ScenePrimitive::Circle`] test fixture.
///
/// # Arguments
/// * `c` - `[cx, cy, r]` in points.
/// * `fill` - Optional fill color.
/// * `stroke` - Optional outline color.
/// * `lwd` - Outline width in points.
/// * `lty` - Outline line type.
///
/// # Returns
/// [`ScenePrimitive::Circle`].
const fn mk_circle(
    c: [f64; 3],
    fill: Option<ColorRgba8>,
    stroke: Option<ColorRgba8>,
    lwd: f64,
    lty: LineType,
) -> ScenePrimitive {
    ScenePrimitive::Circle {
        cx: c[0],
        cy: c[1],
        r: c[2],
        fill,
        stroke,
        lwd,
        lty,
    }
}

/// Constructs a [`ScenePrimitive::RasterRgba`] test fixture.
///
/// # Arguments
/// * `rect` - `[x, y, width, height]` destination box in points.
/// * `dims` - `(cols, rows)` pixel dimensions.
/// * `rgba` - Row-major `RGBA8` bytes.
/// * `interpolate` - Bilinear filtering flag.
///
/// # Returns
/// [`ScenePrimitive::RasterRgba`].
const fn mk_raster(
    rect: [f64; 4],
    dims: (usize, usize),
    rgba: Vec<u8>,
    interpolate: bool,
) -> ScenePrimitive {
    ScenePrimitive::RasterRgba {
        x: rect[0],
        y: rect[1],
        width: rect[2],
        height: rect[3],
        cols: dims.0,
        rows: dims.1,
        rgba,
        interpolate,
    }
}

/// Builds sample `ClipRect` and `Polyline` primitives across cap, join, and dash styles.
///
/// # Returns
/// Vector of clip and polyline [`ScenePrimitive`] items.
fn sample_clip_and_polyline_primitives() -> Vec<ScenePrimitive> {
    let semi_red = ColorRgba8::new(220, 40, 40, 160);
    vec![
        ScenePrimitive::ClipRect {
            x: 5.0,
            y: 5.0,
            width: 390.0,
            height: 290.0,
        },
        ScenePrimitive::ClipRect {
            x: 10.0,
            y: 10.0,
            width: 380.0,
            height: 280.0,
        },
        mk_polyline(
            vec![(20.0, 20.0), (120.0, 80.0), (220.0, 40.0)],
            semi_red,
            2.0,
            LineType::Dashed,
            (LineEnd::Butt, LineJoin::Mitre),
        ),
        mk_polyline(
            vec![(20.0, 30.0), (120.0, 90.0)],
            ColorRgba8::BLACK,
            1.5,
            LineType::Solid,
            (LineEnd::Square, LineJoin::Bevel),
        ),
        mk_polyline(
            vec![(30.0, 30.0), (30.0, 30.0)],
            ColorRgba8::BLACK,
            1.0,
            LineType::Blank,
            (LineEnd::Round, LineJoin::Round),
        ),
    ]
}

/// Builds sample `Polygon`, `Rect`, and `Circle` primitives exercising fills, strokes, and winding rules.
///
/// # Returns
/// Vector of closed-shape [`ScenePrimitive`] items.
fn sample_closed_shape_primitives() -> Vec<ScenePrimitive> {
    let semi_red = ColorRgba8::new(220, 40, 40, 160);
    let semi_blue = ColorRgba8::new(30, 90, 220, 180);
    let outer = vec![(40.0, 100.0), (140.0, 100.0), (140.0, 180.0), (40.0, 180.0)];
    let hole = vec![(70.0, 120.0), (110.0, 120.0), (110.0, 160.0), (70.0, 160.0)];
    let mut out = sample_clip_and_polyline_primitives();
    out.extend([
        mk_poly(
            vec![outer, hole],
            Some(semi_blue),
            Some(ColorRgba8::BLACK),
            1.5,
            LineType::DotDash,
            true,
        ),
        mk_poly(
            vec![vec![(160.0, 100.0), (210.0, 100.0), (185.0, 160.0)]],
            Some(ColorRgba8::rgb(80, 200, 120)),
            None,
            1.0,
            LineType::Solid,
            false,
        ),
        mk_poly(
            vec![vec![(220.0, 100.0), (260.0, 100.0), (240.0, 150.0)]],
            None,
            Some(semi_red),
            1.0,
            LineType::Blank,
            false,
        ),
        mk_rect(
            [150.0, 90.0, -40.0, -30.0],
            Some(semi_red),
            Some(ColorRgba8::BLACK),
            1.2,
            LineType::Dotted,
        ),
        mk_rect(
            [200.0, 50.0, 30.0, 25.0],
            None,
            Some(ColorRgba8::BLACK),
            1.0,
            LineType::Blank,
        ),
        mk_circle(
            [260.0, 80.0, 22.0],
            Some(semi_blue),
            Some(ColorRgba8::BLACK),
            1.5,
            LineType::Solid,
        ),
        mk_circle(
            [310.0, 80.0, 15.0],
            None,
            Some(semi_red),
            1.5,
            LineType::Blank,
        ),
    ]);
    out
}

/// Builds sample `RasterRgba`, `TextSpan` (XML escapes, `WinAnsi`/Symbol, Hershey glyphs), and `MathText`.
///
/// # Arguments
/// * `math_expr` - Plotmath AST fixture.
///
/// # Returns
/// Vector of raster, text, and mathematical [`ScenePrimitive`] items.
fn sample_raster_text_and_math_primitives(math_expr: MathExpr) -> Vec<ScenePrimitive> {
    let semi_red = ColorRgba8::new(220, 40, 40, 160);
    let semi_blue = ColorRgba8::new(30, 90, 220, 180);
    let all_sym = concat!(
        "\u{03B1}\u{03B2}\u{03B3}\u{03B4}\u{03B5}\u{03B8}\u{03BB}\u{03BC}",
        "\u{03C0}\u{03C1}\u{03C3}\u{03C4}\u{03C6}\u{03C7}\u{03C8}\u{03C9}",
        "\u{0393}\u{0394}\u{0398}\u{039B}\u{03A0}\u{03A3}\u{03A9}\u{221E}",
        "\u{2211}\u{220F}\u{222B}\u{2202}\u{00B1}\u{00D7}\u{00B7}\u{2264}",
        "\u{2265}\u{2260}\u{2248}\u{2192}x\u{2603}",
    );
    vec![
        mk_raster(
            [40.0, 200.0, 50.0, 40.0],
            (2, 2),
            vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 128,
            ],
            true,
        ),
        mk_raster(
            [100.0, 200.0, -30.0, -25.0],
            (2, 2),
            vec![
                255, 0, 255, 255, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
            ],
            false,
        ),
        mk_text(
            (180.0, 210.0),
            "A&B <C> \"D\" 'E' 0123456789 +-=.,:/()[] FHLMNPRTUY?",
            ColorRgba8::BLACK,
            (11.0, FontFace::Plain, "sans"),
            (0.0, 0.5, 0.0),
        ),
        mk_text(
            (200.0, 235.0),
            "Serif BoldItalic (\\)\n\r\u{00E9}\u{2603}",
            semi_red,
            (12.0, FontFace::BoldItalic, "serif"),
            (0.5, 0.5, 30.0),
        ),
        mk_text(
            (260.0, 250.0),
            "Mono Right",
            semi_blue,
            (10.0, FontFace::Bold, "mono"),
            (1.0, 0.0, 0.0),
        ),
        mk_text(
            (150.0, 260.0),
            all_sym,
            ColorRgba8::BLACK,
            (11.0, FontFace::Symbol, "symbol"),
            (0.5, 0.5, 0.0),
        ),
        ScenePrimitive::MathText {
            x: 220.0,
            y: 190.0,
            expr: math_expr,
            col: ColorRgba8::BLACK,
            font_size_pt: 12.0,
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        },
    ]
}

/// Builds a vector containing every [`ScenePrimitive`] variant across standard rendering styles.
///
/// # Arguments
/// * `math_expr` - Sample plotmath AST node.
///
/// # Returns
/// Combined vector of all 8 [`ScenePrimitive`] variants.
pub(super) fn sample_all_scene_primitives(math_expr: MathExpr) -> Vec<ScenePrimitive> {
    let mut out = sample_closed_shape_primitives();
    out.extend(sample_raster_text_and_math_primitives(math_expr));
    out
}

/// Builds degenerate and boundary `ClipRect`, `TextSpan`, and `Circle` primitives for branch coverage.
///
/// # Returns
/// Edge-case text and circle [`ScenePrimitive`] vector.
fn edge_case_text_and_circle_primitives() -> Vec<ScenePrimitive> {
    let blk = ColorRgba8::BLACK;
    vec![
        ScenePrimitive::ClipRect {
            x: -20.0,
            y: -20.0,
            width: 900.0,
            height: 900.0,
        },
        mk_text(
            (10.0, 10.0),
            "Italic",
            blk,
            (10.0, FontFace::Italic, ""),
            (0.5, 0.5, 0.0),
        ),
        mk_text(
            (15.0, 15.0),
            "SansBold",
            blk,
            (10.0, FontFace::Bold, "sans"),
            (0.5, 0.5, 0.0),
        ),
        mk_text(
            (15.0, 15.0),
            "SansBI",
            blk,
            (10.0, FontFace::BoldItalic, "sans"),
            (0.5, 0.5, 0.0),
        ),
        mk_text(
            (20.0, 20.0),
            "CourierTimes",
            blk,
            (10.0, FontFace::Plain, "courier"),
            (0.0, 0.0, 0.0),
        ),
        mk_text(
            (25.0, 25.0),
            "TimesFont",
            blk,
            (10.0, FontFace::Plain, "times"),
            (0.0, 0.0, 0.0),
        ),
        mk_text(
            (10.0, 10.0),
            "",
            ColorRgba8::TRANSPARENT,
            (10.0, FontFace::Plain, ""),
            (0.0, 0.0, 0.0),
        ),
        mk_text(
            (10.0, 10.0),
            "",
            blk,
            (10.0, FontFace::Plain, ""),
            (0.0, 0.0, 0.0),
        ),
        mk_text(
            (10.0, 10.0),
            "micro",
            blk,
            (0.05, FontFace::Plain, ""),
            (0.0, 0.0, 0.0),
        ),
        mk_circle([10.0, 10.0, 0.0], None, None, 1.0, LineType::Solid),
        mk_circle([40.0, 40.0, 8.0], None, Some(blk), 1.0, LineType::Solid),
        mk_circle([55.0, 40.0, 8.0], Some(blk), None, 1.0, LineType::Solid),
        mk_circle([65.0, 40.0, 6.0], None, None, 1.0, LineType::Solid),
    ]
}

/// Builds degenerate and 1-D `RasterRgba` and `NaN`/zero-length `Polyline` primitives.
///
/// # Returns
/// Edge-case raster and polyline [`ScenePrimitive`] vector.
fn edge_case_raster_and_polyline_primitives() -> Vec<ScenePrimitive> {
    let blk = ColorRgba8::BLACK;
    let rr = (LineEnd::Round, LineJoin::Round);
    vec![
        mk_raster([0.0, 0.0, 10.0, 10.0], (0, 0), Vec::new(), false),
        mk_raster([0.0, 0.0, 10.0, 10.0], (2, 0), Vec::new(), false),
        mk_raster([5.0, 5.0, 0.0, 10.0], (1, 1), vec![0, 0, 0, 255], true),
        mk_raster([5.0, 5.0, 10.0, 0.0], (1, 1), vec![0, 0, 0, 255], true),
        mk_raster(
            [12.0, 12.0, 12.0, 12.0],
            (1, 2),
            vec![255, 0, 0, 255, 0, 0, 255, 0],
            true,
        ),
        mk_raster(
            [26.0, 12.0, 12.0, 12.0],
            (2, 1),
            vec![255, 0, 0, 255, 0, 255, 0, 255],
            true,
        ),
        mk_polyline(vec![(10.0, 10.0)], blk, 1.0, LineType::Solid, rr),
        mk_polyline(
            vec![(10.0, 10.0), (20.0, 20.0)],
            ColorRgba8::TRANSPARENT,
            1.0,
            LineType::Solid,
            rr,
        ),
        mk_polyline(
            vec![(10.0, 10.0), (f64::NAN, 10.0)],
            blk,
            1.0,
            LineType::Solid,
            rr,
        ),
        mk_polyline(
            vec![(f64::NAN, 10.0), (f64::NAN, 20.0)],
            blk,
            1.0,
            LineType::Solid,
            rr,
        ),
        mk_polyline(
            vec![(35.0, 35.0), (35.0, 35.0)],
            blk,
            1.0,
            LineType::Solid,
            rr,
        ),
        mk_polyline(
            vec![(35.0, 35.0), (35.0, 35.0), (f64::NAN, 35.0), (45.0, 45.0)],
            blk,
            1.0,
            LineType::Dashed,
            rr,
        ),
    ]
}

/// Builds degenerate, transparent, and overlapping-winding `Polygon` primitives.
///
/// # Returns
/// Edge-case polygon [`ScenePrimitive`] vector.
fn edge_case_polygon_primitives() -> Vec<ScenePrimitive> {
    let blk = ColorRgba8::BLACK;
    let purp = ColorRgba8::rgb(120, 40, 180);
    let grn = ColorRgba8::rgb(40, 120, 80);
    let overlap_rings = vec![
        vec![(60.0, 100.0), (110.0, 100.0), (110.0, 140.0), (60.0, 140.0)],
        vec![(70.0, 105.0), (100.0, 105.0), (100.0, 135.0), (70.0, 135.0)],
        vec![(80.0, 105.0), (80.0, 135.0), (80.0, 120.0)],
    ];
    let tri = vec![(50.0, 50.0), (70.0, 50.0), (60.0, 70.0)];
    let tiny = vec![(10.0, 10.0), (20.0, 10.0), (15.0, 20.0)];
    let mut out = vec![
        mk_poly(vec![tiny.clone()], None, None, 1.0, LineType::Solid, false),
        mk_poly(Vec::new(), Some(blk), Some(blk), 1.0, LineType::Solid, true),
        mk_poly(
            vec![
                Vec::new(),
                vec![(f64::NAN, 10.0), (10.0, 10.0)],
                vec![(10.0, 10.0), (20.0, 10.0), (30.0, 10.0)],
            ],
            Some(blk),
            Some(blk),
            1.0,
            LineType::Solid,
            false,
        ),
        mk_poly(
            vec![tri.clone()],
            Some(purp),
            None,
            1.0,
            LineType::Solid,
            true,
        ),
        mk_poly(vec![tri], None, Some(purp), 1.0, LineType::Solid, false),
        mk_poly(overlap_rings, Some(grn), None, 1.0, LineType::Solid, false),
        mk_poly(
            vec![vec![(85.0, 105.0), (85.0, 135.0), (85.0, 120.0)]],
            Some(grn),
            None,
            1.0,
            LineType::Solid,
            true,
        ),
        mk_poly(
            vec![tiny],
            Some(ColorRgba8::TRANSPARENT),
            Some(ColorRgba8::TRANSPARENT),
            1.0,
            LineType::Solid,
            false,
        ),
    ];
    out.extend(edge_case_rect_primitives());
    out
}

/// Builds zero-dimension and transparent `Rect` primitives.
///
/// # Returns
/// Edge-case rectangle [`ScenePrimitive`] vector.
fn edge_case_rect_primitives() -> Vec<ScenePrimitive> {
    let blk = ColorRgba8::BLACK;
    vec![
        mk_rect([10.0, 10.0, 5.0, 5.0], None, None, 1.0, LineType::Solid),
        mk_rect(
            [10.0, 10.0, 5.0, 5.0],
            Some(ColorRgba8::TRANSPARENT),
            Some(blk),
            1.0,
            LineType::Solid,
        ),
        mk_rect(
            [10.0, 10.0, 5.0, 5.0],
            Some(blk),
            None,
            1.0,
            LineType::Solid,
        ),
        mk_rect(
            [12.25, 12.25, 0.0, 4.0],
            Some(blk),
            None,
            1.0,
            LineType::Solid,
        ),
        mk_rect(
            [12.25, 12.25, 4.0, 0.0],
            Some(blk),
            None,
            1.0,
            LineType::Solid,
        ),
    ]
}

/// Assembles the full exhaustive [`ScenePage`] exercising all emitter paths and edge cases.
///
/// # Returns
/// Populated `5.5in x 4.0in` [`ScenePage`].
fn build_exhaustive_device_test_page() -> ScenePage {
    let math_expr = MathExpr::Frac(
        Box::new(MathExpr::Italic("a".to_owned())),
        Box::new(MathExpr::Symbol("\u{03C0}".to_owned())),
    );
    let mut page = ScenePage::new(5.5 * PT_PER_INCH, 4.0 * PT_PER_INCH, ColorRgba8::WHITE);
    page.primitives = sample_all_scene_primitives(math_expr);
    page.primitives
        .extend(edge_case_text_and_circle_primitives());
    page.primitives
        .extend(edge_case_raster_and_polyline_primitives());
    page.primitives.extend(edge_case_polygon_primitives());
    page
}

/// Exercises `encode_base64` padding modes and deterministic W3C `SVG` 1.1 emission (`render_scene_svg`).
#[test]
fn base64_and_svg_device_cover_all_branches() -> RookResult<()> {
    ensure(
        encode_base64(b"").is_empty()
            && encode_base64(b"f") == "Zg=="
            && encode_base64(b"fo") == "Zm8="
            && encode_base64(b"foo") == "Zm9v",
        "RFC 4648 Base64 padding",
    )?;

    let page = build_exhaustive_device_test_page();
    let (svg, svg2) = (render_scene_svg(&page), render_scene_svg(&page));
    ensure(
        svg == svg2
            && svg.starts_with("<?xml version=\"1.0\"")
            && svg.contains("<clipPath id=\"rook_clip_1\">")
            && svg.contains("<polyline ")
            && svg.contains("<path ")
            && svg.contains("<circle ")
            && svg.contains("data:image/png;base64,")
            && svg.contains("class=\"rook-plotmath\""),
        "deterministic W3C SVG 1.1 emission",
    )?;

    let blank_transparent = ScenePage::new(100.0, 80.0, ColorRgba8::TRANSPARENT);
    ensure(
        !render_scene_svg(&blank_transparent).contains("<defs>"),
        "transparent blank SVG omits defs",
    )?;
    Ok(())
}

/// Exercises `render_pages_pdf` (`srgb`/`gray`/`cmyk`), `render_scene_png`, and `encode_scene_canvas_binary`.
#[test]
fn pdf_png_and_wasm_canvas_devices_cover_all_branches() -> RookResult<()> {
    let page = build_exhaustive_device_test_page();
    let blank_transparent = ScenePage::new(100.0, 80.0, ColorRgba8::TRANSPARENT);

    let pdf_empty = render_pages_pdf(&[], "Empty", PdfColorModel::Srgb, false);
    let pdf_srgb = render_pages_pdf(
        &[page.clone(), blank_transparent.clone()],
        "Plot (1)",
        PdfColorModel::Srgb,
        true,
    );
    let pdf_gray = render_pages_pdf(
        core::slice::from_ref(&page),
        "Gray",
        PdfColorModel::Gray,
        false,
    );
    let pdf_cmyk = render_pages_pdf(
        core::slice::from_ref(&page),
        "CMYK",
        PdfColorModel::Cmyk,
        true,
    );
    ensure(
        pdf_empty.starts_with(b"%PDF-1.7\n")
            && pdf_srgb.starts_with(b"%PDF-1.7\n")
            && pdf_srgb.ends_with(b"%%EOF\n")
            && pdf_gray.starts_with(b"%PDF-1.7\n")
            && pdf_cmyk.starts_with(b"%PDF-1.7\n"),
        "PDF 1.7 binary structure across srgb, gray, and cmyk",
    )?;

    let png = render_scene_png(&page, 220, 160);
    let png_trans = render_scene_png(&blank_transparent, 32, 24);
    let raw_png = encode_rgba_png(
        2,
        2,
        &[255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 0],
    );
    ensure(
        png.starts_with(b"\x89PNG\r\n\x1a\n")
            && png_trans.starts_with(b"\x89PNG\r\n\x1a\n")
            && raw_png.starts_with(b"\x89PNG\r\n\x1a\n")
            && png.len() > 400,
        "PNG magic header and IDAT encoding",
    )?;

    let pkt = encode_scene_canvas_binary(&page);
    ensure(
        pkt.get(..4) == Some(&WASM_CANVAS_MAGIC)
            && pkt.get(4).copied() == Some(WASM_CANVAS_VERSION)
            && CanvasStreamOpcode::ClipRect.as_byte() == 1
            && CanvasStreamOpcode::Polyline.as_byte() == 2
            && CanvasStreamOpcode::Polygon.as_byte() == 3
            && CanvasStreamOpcode::Rect.as_byte() == 4
            && CanvasStreamOpcode::Circle.as_byte() == 5
            && CanvasStreamOpcode::RasterRgba.as_byte() == 6
            && CanvasStreamOpcode::TextSpan.as_byte() == 7
            && pkt.len() > 200,
        "RKCV\\x01 Canvas2D packet header and payload",
    )?;
    Ok(())
}
