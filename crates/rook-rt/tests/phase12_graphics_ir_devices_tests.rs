// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch unit and integration tests for `rook-rt::graphics_ir` and `rook-rt::graphics_devices`.

use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    CanvasStreamOpcode, ColorRgba8, CoordUnit, DeviceBackendSpec, FontFace, GraphicalParams,
    GraphicsDeviceId, GraphicsDeviceManager, GraphicsDeviceState, LayoutGridSpec, LineEnd,
    LineJoin, LineType, MathExpr, PT_PER_INCH, PdfColorModel, ScenePage, ScenePrimitive, UnitExpr,
    ViewportTransform, WASM_CANVAS_MAGIC, WASM_CANVAS_VERSION, encode_base64, encode_rgba_png,
    encode_scene_canvas_binary, expand_math_to_primitives, f64_channel_to_u8, generate_hcl_colors,
    generate_palette_colors, layout_math_expr, lookup_plotmath_symbol, measure_text_width_pt,
    r_named_colors, render_pages_pdf, render_scene_png, render_scene_svg, usize_to_pt_f64,
};

/// Exercises `GraphicsDeviceId`, `f64_channel_to_u8`, 657 `r_named_colors`, `ColorRgba8` hex/palette/rgb/gray/hsv/hcl/adjust,
/// `generate_hcl_colors`, and `generate_palette_colors` across all branches and error paths.
#[test]
#[allow(clippy::too_many_lines)]
fn color_spaces_palettes_and_device_ids_cover_all_branches() -> RookResult<()> {
    // 1. f64_channel_to_u8 & usize_to_pt_f64
    ensure(
        f64_channel_to_u8(f64::NAN) == 0
            && f64_channel_to_u8(-5.0) == 0
            && f64_channel_to_u8(0.0) == 0
            && f64_channel_to_u8(127.6) == 128
            && f64_channel_to_u8(254.7) == 255
            && f64_channel_to_u8(255.0) == 255
            && f64_channel_to_u8(500.0) == 255
            && (usize_to_pt_f64(42) - 42.0).abs() < 1e-12,
        "f64_channel_to_u8 bounds and rounding",
    )?;

    // 2. GraphicsDeviceId
    ensure(
        GraphicsDeviceId::new(0).is_none(),
        "zero GraphicsDeviceId rejected",
    )?;
    let null_id = GraphicsDeviceId::NULL_DEVICE;
    let active_id = GraphicsDeviceId::new(2).ok_or_else(|| RookError::Runtime {
        message: "expected Some(2)".to_owned(),
        span: None,
    })?;
    ensure(
        null_id.raw() == 1
            && null_id.is_null_device()
            && null_id.to_string() == "1"
            && active_id.raw() == 2
            && !active_id.is_null_device()
            && active_id.to_string() == "2",
        "GraphicsDeviceId methods and Display",
    )?;

    // 3. Exact 657 named colors + distinct deduplication
    let all_cols = r_named_colors(false);
    let distinct_cols = r_named_colors(true);
    ensure(
        all_cols.len() == 657 && distinct_cols.len() < 657 && distinct_cols.len() > 450,
        "exact 657 R named colors and distinct filtering",
    )?;

    // 4. ColorRgba8 parsing (`#RGB`, `#RRGGBB`, `#RRGGBBAA`, transparent, numeric palette index, named, errors)
    let pal = ColorRgba8::default_r4_palette();
    ensure(pal.len() == 8, "R4 default palette has 8 entries")?;
    ensure(
        ColorRgba8::from_palette_index(0, &pal).is_transparent()
            && ColorRgba8::from_palette_index(-2, &pal).is_transparent()
            && ColorRgba8::from_palette_index(1, &[]).is_transparent()
            && ColorRgba8::from_palette_index(1, &pal) == ColorRgba8::BLACK
            && ColorRgba8::from_palette_index(9, &pal) == ColorRgba8::BLACK,
        "palette index lookup and wrapping",
    )?;
    ensure(
        ColorRgba8::parse_color_spec("", &pal)?.is_transparent()
            && ColorRgba8::parse_color_spec("transparent", &pal)?.is_transparent()
            && ColorRgba8::parse_color_spec("NA", &pal)?.is_transparent()
            && ColorRgba8::parse_color_spec("#F08", &pal)?.to_hex_string() == "#FF0088"
            && ColorRgba8::parse_color_spec("#12abEF", &pal)?.to_hex_string() == "#12ABEF"
            && ColorRgba8::parse_color_spec("#12345680", &pal)?.to_hex_string() == "#12345680"
            && ColorRgba8::parse_color_spec("2", &pal)? == ColorRgba8::rgb(0xDF, 0x53, 0x6B)
            && ColorRgba8::parse_color_spec("dark slate blue", &pal)?
                == ColorRgba8::rgb(72, 61, 139),
        "ColorRgba8::parse_color_spec valid forms",
    )?;
    for bad_spec in ["#12", "#12345", "#GG0000", "#ZZZ", "not_a_real_x11_color"] {
        ensure(
            ColorRgba8::parse_color_spec(bad_spec, &pal).is_err(),
            "invalid color spec rejected",
        )?;
    }

    // 5. from_rgb_scaled, from_gray_unit, from_hsv (all 6 hue sectors + errors), from_hcl (gamut + l<=0, l<=8, l>8, l>=100), adjust
    ensure(
        ColorRgba8::from_rgb_scaled(0.5, 0.0, 1.0, Some(0.5), 1.0)?.a == 128
            && ColorRgba8::from_rgb_scaled(1.0, 0.0, 0.0, None, f64::NAN).is_err()
            && ColorRgba8::from_rgb_scaled(1.0, 0.0, 0.0, None, 0.0).is_err()
            && ColorRgba8::from_rgb_scaled(1.5, 0.0, 0.0, None, 1.0).is_err()
            && ColorRgba8::from_rgb_scaled(-0.5, 0.0, 0.0, None, 1.0).is_err()
            && ColorRgba8::from_gray_unit(0.5, Some(1.0))?.r == 128,
        "from_rgb_scaled and from_gray_unit",
    )?;
    for h_sec in [0.05, 0.25, 0.42, 0.58, 0.75, 0.92] {
        let c = ColorRgba8::from_hsv(h_sec, 0.8, 0.9, Some(0.75))?;
        ensure(c.a == 191, "from_hsv across all 6 hue sectors")?;
    }
    ensure(
        ColorRgba8::from_hsv(1.2, 0.5, 0.5, None).is_err()
            && ColorRgba8::from_hsv(0.5, 0.5, 0.5, Some(-0.1)).is_err(),
        "from_hsv domain errors",
    )?;
    ensure(
        ColorRgba8::from_hcl(0.0, 0.0, 0.0, None, true)? == Some(ColorRgba8::BLACK)
            && ColorRgba8::from_hcl(0.0, 0.0, 100.0, None, true)? == Some(ColorRgba8::WHITE)
            && ColorRgba8::from_hcl(60.0, 10.0, 100.0, None, true)?.is_some()
            && ColorRgba8::from_hcl(120.0, 20.0, 5.0, Some(0.5), true)?.is_some()
            && ColorRgba8::from_hcl(240.0, 40.0, 65.0, None, true)?.is_some()
            && ColorRgba8::from_hcl(120.0, 20.0, 65.0, None, false)?.is_some()
            && ColorRgba8::from_hcl(10.0, 300.0, 90.0, None, false)?.is_none()
            && ColorRgba8::from_hcl(f64::NAN, 10.0, 50.0, None, true).is_err()
            && ColorRgba8::from_hcl(0.0, 10.0, 50.0, Some(2.0), true).is_err(),
        "from_hcl branches including fixup=false out-of-gamut and low luminance",
    )?;

    let adj = ColorRgba8::rgb(100, 150, 200).adjust(
        [0.5, 1.0, 1.0, 0.5],
        [0.1, 0.0, 0.0, 0.0],
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    );
    ensure(
        adj.a == 128 && adj.r > 50,
        "ColorRgba8::adjust affine transform",
    )?;

    // 6. generate_hcl_colors & generate_palette_colors across all named palettes & edge counts
    for pal_name in [
        "Viridis", "Plasma", "Inferno", "Cividis", "YlOrRd", "Heat", "Blues", "RdBu", "Spectral",
        "Terrain",
    ] {
        ensure(
            generate_hcl_colors(0, pal_name, None, false)?.is_empty()
                && generate_hcl_colors(1, pal_name, Some(0.8), false)?.len() == 1
                && generate_hcl_colors(5, pal_name, None, true)?.len() == 5,
            "generate_hcl_colors palettes and n=0/1/5",
        )?;
    }
    ensure(
        generate_hcl_colors(4, "UnknownPal", None, false).is_err()
            && generate_hcl_colors(4, "Viridis", Some(1.5), false).is_err(),
        "generate_hcl_colors error arms",
    )?;

    for q_name in ["Okabe-Ito", "R4", "R3", "ggplot2", "Dark 2", "Set 1"] {
        let full = generate_palette_colors(None, q_name, None, false)?;
        let cycled = generate_palette_colors(Some(12), q_name, Some(0.5), true)?;
        ensure(
            !full.is_empty() && cycled.len() == 12,
            "generate_palette_colors valid",
        )?;
    }
    ensure(
        generate_palette_colors(Some(20), "R4", None, false).is_err()
            && generate_palette_colors(None, "BadQual", None, false).is_err()
            && generate_palette_colors(None, "R4", Some(-0.2), false).is_err(),
        "generate_palette_colors error arms",
    )?;
    Ok(())
}

/// Exercises `LineType`, `LineEnd`, `LineJoin`, `FontFace`, `measure_text_width_pt`, `GraphicalParams`,
/// `CoordUnit`, `UnitExpr`, `ViewportTransform`, `MathExpr`, and `GraphicsDeviceManager` lifecycle.
#[test]
#[allow(clippy::too_many_lines)]
fn stroke_styles_viewports_plotmath_and_device_manager_cover_all_branches() -> RookResult<()> {
    // 1. LineType, LineEnd, LineJoin, FontFace
    for code in -1..=8 {
        let lt = LineType::from_code(code);
        let _ = lt.code();
        let _ = lt.dash_pattern_pt(1.5);
    }
    for nm in [
        "blank", "solid", "dashed", "dotted", "dotdash", "longdash", "twodash",
    ] {
        let lt = LineType::from_name(nm)?;
        let _ = lt.dash_pattern_pt(1.0);
    }
    ensure(
        LineType::from_name("wavy").is_err(),
        "invalid LineType rejected",
    )?;

    for code in 0..=3 {
        let _ = LineEnd::from_code(code);
        let _ = LineJoin::from_code(code);
    }
    for nm in ["round", "butt", "square"] {
        let _ = LineEnd::from_name(nm)?;
    }
    ensure(
        LineEnd::from_name("sharp").is_err(),
        "invalid LineEnd rejected",
    )?;
    for nm in ["round", "mitre", "miter", "bevel"] {
        let _ = LineJoin::from_name(nm)?;
    }
    ensure(
        LineJoin::from_name("chamfer").is_err(),
        "invalid LineJoin rejected",
    )?;

    for code in 1..=6 {
        let ff = FontFace::from_code(code);
        let _ = ff.code();
    }
    let w_sans = measure_text_width_pt("Hello (W) [m] i!", 12.0, FontFace::Bold, "sans");
    let w_mono = measure_text_width_pt("Hello", 12.0, FontFace::Plain, "mono");
    ensure(
        w_sans > 20.0 && w_mono > 10.0,
        "measure_text_width_pt proportional and mono",
    )?;

    // 2. GraphicalParams margin recomputation (`mfgrid` 1/2/4, narrow clamping, `pty = 's'`)
    let mut par = GraphicalParams::with_defaults(12.0, ColorRgba8::WHITE);
    par.mfgrid = [1, 2];
    par.recompute_plt_from_margins(500.0, 400.0);
    par.mfgrid = [2, 2];
    par.pty = 's';
    par.recompute_plt_from_margins(500.0, 400.0);
    par.mar = [40.0, 40.0, 40.0, 40.0];
    par.recompute_plt_from_margins(100.0, 100.0);
    ensure(
        par.plt[1] > par.plt[0] && par.plt[3] > par.plt[2],
        "recompute_plt_from_margins",
    )?;

    // 3. CoordUnit, UnitExpr (`Scalar`, `Add`, `Sub`, `Min`, `Max`), & ViewportTransform (`E1502`)
    for u_str in [
        "npc",
        "native",
        "inches",
        "cm",
        "mm",
        "pt",
        "lines",
        "snpc",
        "char",
        "strwidth",
        "strheight",
    ] {
        let cu = CoordUnit::from_unit_str(u_str)?;
        ensure(!cu.as_str().is_empty(), "CoordUnit round-trip")?;
    }
    ensure(
        matches!(
            CoordUnit::from_unit_str("furlongs"),
            Err(RookError::GraphicsViewportInvalid { .. })
        ),
        "unknown CoordUnit raises E1502",
    )?;
    ensure(
        ViewportTransform::new(
            f64::NAN,
            0.0,
            10.0,
            100.0,
            [0.0, 1.0],
            [0.0, 1.0],
            12.0,
            14.0,
        )
        .is_err()
            && ViewportTransform::new(0.0, 0.0, -10.0, 100.0, [0.0, 1.0], [0.0, 1.0], 12.0, 14.0)
                .is_err()
            && ViewportTransform::new(0.0, 0.0, 10.0, -5.0, [0.0, 1.0], [0.0, 1.0], 12.0, 14.0)
                .is_err()
            && ViewportTransform::new(
                0.0,
                0.0,
                100.0,
                100.0,
                [f64::NAN, 1.0],
                [0.0, 1.0],
                12.0,
                14.0,
            )
            .is_err()
            && ViewportTransform::new(0.0, 0.0, 100.0, 100.0, [1.0, 1.0], [0.0, 1.0], 12.0, 14.0)
                .is_err()
            && ViewportTransform::new(0.0, 0.0, 100.0, 100.0, [0.0, 1.0], [2.0, 2.0], 12.0, 14.0)
                .is_err(),
        "degenerate ViewportTransform raises E1502",
    )?;
    let mut bad_par = GraphicalParams::with_defaults(12.0, ColorRgba8::WHITE);
    bad_par.plt = [0.8, 0.2, 0.1, 0.9];
    ensure(
        ViewportTransform::from_base_par(400.0, 300.0, &bad_par).is_err(),
        "inverted par.plt raises E1502 in from_base_par",
    )?;
    bad_par.plt = [0.1, 0.9, 0.1, 0.9];
    ensure(
        ViewportTransform::from_base_par(400.0, 300.0, &bad_par).is_ok(),
        "valid par.plt succeeds in from_base_par",
    )?;

    let mut vp = ViewportTransform::new(
        10.0,
        20.0,
        200.0,
        100.0,
        [0.0, 10.0],
        [0.0, 5.0],
        12.0,
        14.4,
    )?;
    for cu in [
        CoordUnit::Npc,
        CoordUnit::Native,
        CoordUnit::Inches,
        CoordUnit::Cm,
        CoordUnit::Mm,
        CoordUnit::Pt,
        CoordUnit::Lines,
        CoordUnit::Snpc,
        CoordUnit::Char,
        CoordUnit::StrWidth,
        CoordUnit::StrHeight,
    ] {
        let u = UnitExpr::Scalar {
            value: 1.0,
            unit: cu,
            data_str: Some("test".to_owned()),
        };
        let _ = vp.resolve_extent_pt(&u, true);
        let _ = vp.resolve_extent_pt(&u, false);
        let _ = vp.resolve_pos_x_pt(&u);
        let _ = vp.resolve_pos_y_pt(&u);
    }
    let composite_u = UnitExpr::Add(
        Box::new(UnitExpr::Sub(
            Box::new(UnitExpr::scalar(0.5, CoordUnit::Npc)),
            Box::new(UnitExpr::scalar(4.0, CoordUnit::Pt)),
        )),
        Box::new(UnitExpr::Max(vec![
            UnitExpr::Min(vec![
                UnitExpr::scalar(10.0, CoordUnit::Pt),
                UnitExpr::scalar(20.0, CoordUnit::Pt),
            ]),
            UnitExpr::scalar(5.0, CoordUnit::Pt),
        ])),
    );
    ensure(
        vp.resolve_extent_pt(&composite_u, true) > 90.0,
        "composite UnitExpr evaluation",
    )?;
    vp.xlog = true;
    vp.ylog = true;
    vp.xscale = [0.0, 2.0];
    vp.yscale = [0.0, 2.0];
    ensure(
        vp.native_x_to_pt(-1.0).is_nan()
            && vp.native_y_to_pt(0.0).is_nan()
            && vp.native_x_to_pt(10.0).is_finite()
            && vp.native_y_to_pt(10.0).is_finite(),
        "logarithmic ViewportTransform mapping",
    )?;

    // 4. Plotmath symbols & layout engine
    for sym in [
        "alpha",
        "beta",
        "gamma",
        "delta",
        "epsilon",
        "theta",
        "lambda",
        "mu",
        "pi",
        "rho",
        "sigma",
        "tau",
        "phi",
        "chi",
        "psi",
        "omega",
        "Gamma",
        "Delta",
        "Theta",
        "Lambda",
        "Pi",
        "Sigma",
        "Omega",
        "infty",
        "sum",
        "prod",
        "integral",
        "partialdiff",
        "pm",
        "times",
        "cdot",
        "leq",
        "geq",
        "neq",
        "approx",
        "rightarrow",
    ] {
        ensure(
            lookup_plotmath_symbol(sym).is_some(),
            "lookup_plotmath_symbol table",
        )?;
    }
    ensure(
        lookup_plotmath_symbol("not_greek").is_none(),
        "unknown symbol returns None",
    )?;

    let math_tree = MathExpr::Row(vec![
        MathExpr::Accent {
            accent: "^".to_owned(),
            body: Box::new(MathExpr::Italic("y".to_owned())),
        },
        MathExpr::Plain(" = ".to_owned()),
        MathExpr::Frac(
            Box::new(MathExpr::Sup(
                Box::new(MathExpr::Bold("x".to_owned())),
                Box::new(MathExpr::Plain("2".to_owned())),
            )),
            Box::new(MathExpr::Sqrt(Box::new(MathExpr::Sub(
                Box::new(MathExpr::Symbol("\u{03C3}".to_owned())),
                Box::new(MathExpr::Plain("i".to_owned())),
            )))),
        ),
    ]);
    let mbox = layout_math_expr(&math_tree, 14.0);
    let expanded = expand_math_to_primitives(
        100.0,
        100.0,
        &math_tree,
        ColorRgba8::BLACK,
        14.0,
        0.5,
        0.5,
        15.0,
    );
    ensure(
        mbox.width_pt > 15.0 && expanded.len() >= 4,
        "plotmath layout and primitive expansion",
    )?;

    // 5. LayoutGridSpec, GraphicsDeviceState, and GraphicsDeviceManager (`E1501` + replayPlot scaling)
    let lgrid = LayoutGridSpec {
        rows: 2,
        cols: 2,
        cells: vec![1, 1, 2, 0],
        widths: vec![1.0, 2.0],
        heights: vec![1.0, 1.0],
        max_panel: 2,
        next_panel: 1,
    };
    let b1 = lgrid.figure_box_for_panel(1);
    let b99 = lgrid.figure_box_for_panel(99);
    ensure(
        (b1[2] - 0.5).abs() < 1e-12
            && (b1[3] - 1.0).abs() < 1e-12
            && b99[2].abs() < 1e-12
            && (b99[3] - 1.0).abs() < 1e-12,
        "LayoutGridSpec::figure_box_for_panel",
    )?;
    ensure(
        PdfColorModel::from_name("srgb")? == PdfColorModel::Srgb
            && PdfColorModel::from_name("gray")? == PdfColorModel::Gray
            && PdfColorModel::from_name("cmyk")? == PdfColorModel::Cmyk
            && PdfColorModel::from_name("hsv").is_err(),
        "PdfColorModel::from_name",
    )?;

    let mut mgr = GraphicsDeviceManager::default();
    ensure(
        mgr.dev_cur().0.is_null_device()
            && mgr.dev_list().is_empty()
            && mgr.dev_next(None).0.is_null_device()
            && mgr.dev_prev(None).0.is_null_device()
            && mgr.dev_set(0).0.is_null_device()
            && mgr.dev_size_pt() == (0.0, 0.0)
            && mgr.dev_off(None).is_err()
            && mgr.dev_control(true).is_err()
            && mgr.record_plot().is_err()
            && mgr
                .open_device(
                    DeviceBackendSpec::WasmCanvas,
                    -5.0,
                    100.0,
                    12.0,
                    ColorRgba8::WHITE,
                )
                .is_err(),
        "null device manager state and E1501/E1502 errors",
    )?;

    let id_svg = mgr.open_device(
        DeviceBackendSpec::Svg {
            filename: "a.svg".to_owned(),
        },
        400.0,
        300.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    // Before starting any page on id_svg: record_plot errors and dev_control(true) leaves display_list empty
    ensure(
        mgr.record_plot().is_err(),
        "record_plot before page start raises E1501",
    )?;
    mgr.dev_control(true)?;
    let id_pdf = mgr.open_device(
        DeviceBackendSpec::Pdf {
            filename: "b.pdf".to_owned(),
            onefile: true,
            title: "T".to_owned(),
            paper: "special".to_owned(),
            colormodel: PdfColorModel::Srgb,
            compress: true,
        },
        600.0,
        450.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    ensure(
        mgr.dev_list().len() == 2
            && mgr.dev_next(Some(id_svg.raw())).0 == id_pdf
            && mgr.dev_next(Some(id_pdf.raw())).0 == id_svg
            && mgr.dev_prev(None).0 == id_svg
            && mgr.dev_prev(Some(id_pdf.raw())).0 == id_svg
            && mgr.dev_prev(Some(id_svg.raw())).0 == id_pdf
            && mgr.dev_set(id_svg.raw()).0 == id_svg
            && mgr.dev_set(0).0 == id_svg
            && mgr.dev_set(999).0 == id_svg,
        "multi-device cycling and dev_set",
    )?;

    // Record on `id_svg`, replay onto differently sized `id_pdf` (exercising `scale_primitive` across all 8 variants!)
    {
        let dev = mgr.active_device_mut("test")?;
        ensure(
            dev.push_primitive(
                ScenePrimitive::ClipRect {
                    x: 0.0,
                    y: 0.0,
                    width: 100.0,
                    height: 100.0,
                },
                "test",
            )
            .is_err(),
            "push_primitive before page start raises E1501",
        )?;
        // Exercise new_overlay with current_page == None, active_screen (valid & out-of-range, with & without page),
        // layout_grid wrapping & current_page == None, and mfgrid wrapping & current_page == None
        dev.par.new_overlay = true;
        dev.screens = vec![[0.0, 0.5, 0.0, 1.0]];
        dev.active_screen = Some(1);
        dev.begin_base_plot_frame();
        dev.begin_base_plot_frame();
        dev.active_screen = Some(99);
        dev.layout_grid = Some(LayoutGridSpec {
            rows: 1,
            cols: 2,
            cells: vec![1, 2],
            widths: vec![1.0, 1.0],
            heights: vec![1.0],
            max_panel: 2,
            next_panel: 2,
        });
        dev.current_page = None;
        dev.begin_base_plot_frame();
        dev.begin_base_plot_frame();
        dev.begin_base_plot_frame();
        dev.layout_grid = None;
        dev.active_screen = None;
        dev.par.mfgrid = [1, 2];
        dev.par.mf_by_row = false;
        dev.par.mf_next_cell = 1;
        dev.current_page = None;
        dev.begin_base_plot_frame();
        dev.begin_base_plot_frame();
        dev.begin_base_plot_frame();
        dev.par.new_overlay = true;
        dev.begin_base_plot_frame();
    }
    mgr.dev_control(true)?;
    {
        let dev = mgr.active_device_mut("test")?;
        for prim in sample_all_scene_primitives(math_tree) {
            dev.push_primitive(prim, "test")?;
        }
    }
    // Calling dev_control(true) again when display_list is already non-empty
    mgr.dev_control(true)?;
    let snap = mgr.record_plot()?;
    mgr.dev_control(false)?;
    // Re-enabling display_list when current_page already has primitives copies from page.primitives
    {
        if let Ok(dev) = mgr.active_device_mut("test") {
            dev.display_list.clear();
        }
    }
    mgr.dev_control(true)?;
    mgr.dev_control(false)?;
    let snap2 = mgr.record_plot()?;
    ensure(
        snap.primitives.len() == snap2.primitives.len(),
        "record_plot with and without display_list",
    )?;
    mgr.dev_set(id_pdf.raw());
    mgr.replay_plot(&snap)?;

    ensure(
        mgr.dev_off(Some(999)).is_err() && mgr.dev_off(Some(0)).is_err(),
        "dev_off invalid IDs",
    )?;
    let (closed_pdf, _) = mgr.dev_off(Some(id_pdf.raw()))?;
    ensure(
        !closed_pdf.pages.is_empty(),
        "closed PDF device emits pages",
    )?;
    // Close the sole remaining active device via dev_off(None), then test replay_plot on null device and graphics_off
    let (closed_svg, after_last) = mgr.dev_off(None)?;
    ensure(
        !closed_svg.pages.is_empty()
            && after_last.0.is_null_device()
            && mgr.replay_plot(&snap).is_err(),
        "closing sole device returns to null device and replay_plot errors on null device",
    )?;
    let id_tmp = mgr.open_device(
        DeviceBackendSpec::WasmCanvas,
        200.0,
        150.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    ensure(!id_tmp.is_null_device(), "temporary device opened")?;
    let rest = mgr.graphics_off();
    ensure(
        rest.len() == 1 && mgr.dev_cur().0.is_null_device(),
        "graphics_off closes remaining devices",
    )?;

    // Empty grid_stack fallback on `current_grid_transform` and `start_fresh_page`
    let mut st = GraphicsDeviceState::new(
        id_svg,
        DeviceBackendSpec::WasmCanvas,
        200.0,
        150.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    st.grid_stack.clear();
    st.start_fresh_page();
    ensure(
        (st.current_grid_transform().width_pt - 200.0).abs() < 1e-12,
        "fallback root transform",
    )?;
    Ok(())
}

/// Builds a vector containing every [`ScenePrimitive`] variant (including XML special chars, dashed strokes,
/// translucent colors, multi-ring polygons, negative-width rects, rasters, rotated/serif/mono text, and `MathText`).
///
/// # Arguments
/// * `math_expr` - Sample plotmath AST node.
///
/// # Returns
/// Vector of sample [`ScenePrimitive`] items.
#[allow(clippy::too_many_lines)]
fn sample_all_scene_primitives(math_expr: MathExpr) -> Vec<ScenePrimitive> {
    let semi_red = ColorRgba8::new(220, 40, 40, 160);
    let semi_blue = ColorRgba8::new(30, 90, 220, 180);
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
        ScenePrimitive::Polyline {
            points: vec![(20.0, 20.0), (120.0, 80.0), (220.0, 40.0)],
            stroke: semi_red,
            lwd: 2.0,
            lty: LineType::Dashed,
            lend: LineEnd::Butt,
            ljoin: LineJoin::Mitre,
        },
        ScenePrimitive::Polyline {
            points: vec![(20.0, 30.0), (120.0, 90.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.5,
            lty: LineType::Solid,
            lend: LineEnd::Square,
            ljoin: LineJoin::Bevel,
        },
        ScenePrimitive::Polyline {
            points: vec![(30.0, 30.0), (30.0, 30.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Blank,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polygon {
            rings: vec![
                vec![(40.0, 100.0), (140.0, 100.0), (140.0, 180.0), (40.0, 180.0)],
                vec![(70.0, 120.0), (110.0, 120.0), (110.0, 160.0), (70.0, 160.0)],
            ],
            fill: Some(semi_blue),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.5,
            lty: LineType::DotDash,
            even_odd: true,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(160.0, 100.0), (210.0, 100.0), (185.0, 160.0)]],
            fill: Some(ColorRgba8::rgb(80, 200, 120)),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(220.0, 100.0), (260.0, 100.0), (240.0, 150.0)]],
            fill: None,
            stroke: Some(semi_red),
            lwd: 1.0,
            lty: LineType::Blank,
            even_odd: false,
        },
        ScenePrimitive::Rect {
            x: 150.0,
            y: 90.0,
            width: -40.0,
            height: -30.0,
            fill: Some(semi_red),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.2,
            lty: LineType::Dotted,
        },
        ScenePrimitive::Rect {
            x: 200.0,
            y: 50.0,
            width: 30.0,
            height: 25.0,
            fill: None,
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.0,
            lty: LineType::Blank,
        },
        ScenePrimitive::Circle {
            cx: 260.0,
            cy: 80.0,
            r: 22.0,
            fill: Some(semi_blue),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.5,
            lty: LineType::Solid,
        },
        ScenePrimitive::Circle {
            cx: 310.0,
            cy: 80.0,
            r: 15.0,
            fill: None,
            stroke: Some(semi_red),
            lwd: 1.5,
            lty: LineType::Blank,
        },
        ScenePrimitive::RasterRgba {
            x: 40.0,
            y: 200.0,
            width: 50.0,
            height: 40.0,
            cols: 2,
            rows: 2,
            rgba: vec![
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 128,
            ],
            interpolate: true,
        },
        ScenePrimitive::RasterRgba {
            x: 100.0,
            y: 200.0,
            width: -30.0,
            height: -25.0,
            cols: 2,
            rows: 2,
            rgba: vec![
                255, 0, 255, 255, 0, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
            ],
            interpolate: false,
        },
        ScenePrimitive::TextSpan {
            x: 180.0,
            y: 210.0,
            text: "A&B <C> \"D\" 'E' 0123456789 +-=.,:/()[] FHLMNPRTUY?".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 11.0,
            font_face: FontFace::Plain,
            family: "sans".to_owned(),
            hadj: 0.0,
            vadj: 0.5,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 200.0,
            y: 235.0,
            text: "Serif BoldItalic (\\)\n\r\u{00E9}\u{2603}".to_owned(),
            col: semi_red,
            font_size_pt: 12.0,
            font_face: FontFace::BoldItalic,
            family: "serif".to_owned(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 30.0,
        },
        ScenePrimitive::TextSpan {
            x: 260.0,
            y: 250.0,
            text: "Mono Right".to_owned(),
            col: semi_blue,
            font_size_pt: 10.0,
            font_face: FontFace::Bold,
            family: "mono".to_owned(),
            hadj: 1.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 150.0,
            y: 260.0,
            text: "\u{03B1}\u{03B2}\u{03B3}\u{03B4}\u{03B5}\u{03B8}\u{03BB}\u{03BC}\u{03C0}\u{03C1}\u{03C3}\u{03C4}\u{03C6}\u{03C7}\u{03C8}\u{03C9}\u{0393}\u{0394}\u{0398}\u{039B}\u{03A0}\u{03A3}\u{03A9}\u{221E}\u{2211}\u{220F}\u{222B}\u{2202}\u{00B1}\u{00D7}\u{00B7}\u{2264}\u{2265}\u{2260}\u{2248}\u{2192}x\u{2603}".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 11.0,
            font_face: FontFace::Symbol,
            family: "symbol".to_owned(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        },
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

/// Exercises `encode_base64`, `render_scene_svg`, `render_pages_pdf` (`srgb`/`gray`/`cmyk`, compressed & uncompressed),
/// `render_scene_png` + `encode_rgba_png`, and `encode_scene_canvas_binary` across all edge cases.
#[test]
#[allow(clippy::too_many_lines)]
fn svg_pdf_png_and_canvas_binary_devices_cover_all_branches() -> RookResult<()> {
    // 1. Base64 padding cases (len % 3 == 0, 1, 2)
    ensure(
        encode_base64(b"").is_empty()
            && encode_base64(b"f") == "Zg=="
            && encode_base64(b"fo") == "Zm8="
            && encode_base64(b"foo") == "Zm9v",
        "RFC 4648 Base64 padding",
    )?;

    let math_expr = MathExpr::Frac(
        Box::new(MathExpr::Italic("a".to_owned())),
        Box::new(MathExpr::Symbol("\u{03C0}".to_owned())),
    );
    let mut page = ScenePage::new(5.5 * PT_PER_INCH, 4.0 * PT_PER_INCH, ColorRgba8::WHITE);
    page.primitives = sample_all_scene_primitives(math_expr);

    // Also include degenerate / skipped / edge-case primitives across SVG, PDF, PNG, and RKCV
    page.primitives.extend([
        ScenePrimitive::ClipRect {
            x: -20.0,
            y: -20.0,
            width: 900.0,
            height: 900.0,
        },
        ScenePrimitive::TextSpan {
            x: 10.0,
            y: 10.0,
            text: "Italic".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::Italic,
            family: String::new(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 15.0,
            y: 15.0,
            text: "SansBold".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::Bold,
            family: "sans".to_owned(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 15.0,
            y: 15.0,
            text: "SansBI".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::BoldItalic,
            family: "sans".to_owned(),
            hadj: 0.5,
            vadj: 0.5,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 20.0,
            y: 20.0,
            text: "CourierTimes".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::Plain,
            family: "courier".to_owned(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 25.0,
            y: 25.0,
            text: "TimesFont".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::Plain,
            family: "times".to_owned(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 10.0,
            y: 10.0,
            text: String::new(),
            col: ColorRgba8::TRANSPARENT,
            font_size_pt: 10.0,
            font_face: FontFace::Plain,
            family: String::new(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 10.0,
            y: 10.0,
            text: String::new(),
            col: ColorRgba8::BLACK,
            font_size_pt: 10.0,
            font_face: FontFace::Plain,
            family: String::new(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::TextSpan {
            x: 10.0,
            y: 10.0,
            text: "micro".to_owned(),
            col: ColorRgba8::BLACK,
            font_size_pt: 0.05,
            font_face: FontFace::Plain,
            family: String::new(),
            hadj: 0.0,
            vadj: 0.0,
            rot_deg: 0.0,
        },
        ScenePrimitive::Circle {
            cx: 10.0,
            cy: 10.0,
            r: 0.0,
            fill: None,
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Circle {
            cx: 40.0,
            cy: 40.0,
            r: 8.0,
            fill: None,
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Circle {
            cx: 55.0,
            cy: 40.0,
            r: 8.0,
            fill: Some(ColorRgba8::BLACK),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::RasterRgba {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            cols: 0,
            rows: 0,
            rgba: Vec::new(),
            interpolate: false,
        },
        ScenePrimitive::RasterRgba {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            cols: 2,
            rows: 0,
            rgba: Vec::new(),
            interpolate: false,
        },
        ScenePrimitive::RasterRgba {
            x: 5.0,
            y: 5.0,
            width: 0.0,
            height: 10.0,
            cols: 1,
            rows: 1,
            rgba: vec![0, 0, 0, 255],
            interpolate: true,
        },
        ScenePrimitive::RasterRgba {
            x: 5.0,
            y: 5.0,
            width: 10.0,
            height: 0.0,
            cols: 1,
            rows: 1,
            rgba: vec![0, 0, 0, 255],
            interpolate: true,
        },
        ScenePrimitive::RasterRgba {
            x: 12.0,
            y: 12.0,
            width: 12.0,
            height: 12.0,
            cols: 1,
            rows: 2,
            rgba: vec![255, 0, 0, 255, 0, 0, 255, 0],
            interpolate: true,
        },
        ScenePrimitive::RasterRgba {
            x: 26.0,
            y: 12.0,
            width: 12.0,
            height: 12.0,
            cols: 2,
            rows: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 255],
            interpolate: true,
        },
        ScenePrimitive::Polyline {
            points: vec![(10.0, 10.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polyline {
            points: vec![(10.0, 10.0), (20.0, 20.0)],
            stroke: ColorRgba8::TRANSPARENT,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polyline {
            points: vec![(10.0, 10.0), (f64::NAN, 10.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polyline {
            points: vec![(f64::NAN, 10.0), (f64::NAN, 20.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polyline {
            points: vec![(35.0, 35.0), (35.0, 35.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Solid,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polyline {
            points: vec![(35.0, 35.0), (35.0, 35.0), (f64::NAN, 35.0), (45.0, 45.0)],
            stroke: ColorRgba8::BLACK,
            lwd: 1.0,
            lty: LineType::Dashed,
            lend: LineEnd::Round,
            ljoin: LineJoin::Round,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(10.0, 10.0), (20.0, 10.0), (15.0, 20.0)]],
            fill: None,
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        ScenePrimitive::Polygon {
            rings: Vec::new(),
            fill: Some(ColorRgba8::BLACK),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: true,
        },
        ScenePrimitive::Polygon {
            rings: vec![
                Vec::new(),
                vec![(f64::NAN, 10.0), (10.0, 10.0)],
                vec![(10.0, 10.0), (20.0, 10.0), (30.0, 10.0)],
            ],
            fill: Some(ColorRgba8::BLACK),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(50.0, 50.0), (70.0, 50.0), (60.0, 70.0)]],
            fill: Some(ColorRgba8::rgb(120, 40, 180)),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: true,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(50.0, 50.0), (70.0, 50.0), (60.0, 70.0)]],
            fill: None,
            stroke: Some(ColorRgba8::rgb(120, 40, 180)),
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        // Overlapping same-orientation winding rings (`winding` 0 -> 1 -> 2 -> 1 -> 0 + equal crossing `xr == xl`)
        ScenePrimitive::Polygon {
            rings: vec![
                vec![(60.0, 100.0), (110.0, 100.0), (110.0, 140.0), (60.0, 140.0)],
                vec![(70.0, 105.0), (100.0, 105.0), (100.0, 135.0), (70.0, 135.0)],
                vec![(80.0, 105.0), (80.0, 135.0), (80.0, 120.0)],
            ],
            fill: Some(ColorRgba8::rgb(40, 120, 80)),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(85.0, 105.0), (85.0, 135.0), (85.0, 120.0)]],
            fill: Some(ColorRgba8::rgb(40, 120, 80)),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: true,
        },
        ScenePrimitive::Polygon {
            rings: vec![vec![(10.0, 10.0), (20.0, 10.0), (15.0, 20.0)]],
            fill: Some(ColorRgba8::TRANSPARENT),
            stroke: Some(ColorRgba8::TRANSPARENT),
            lwd: 1.0,
            lty: LineType::Solid,
            even_odd: false,
        },
        ScenePrimitive::Rect {
            x: 10.0,
            y: 10.0,
            width: 5.0,
            height: 5.0,
            fill: None,
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Rect {
            x: 10.0,
            y: 10.0,
            width: 5.0,
            height: 5.0,
            fill: Some(ColorRgba8::TRANSPARENT),
            stroke: Some(ColorRgba8::BLACK),
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Rect {
            x: 10.0,
            y: 10.0,
            width: 5.0,
            height: 5.0,
            fill: Some(ColorRgba8::BLACK),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Rect {
            x: 12.25,
            y: 12.25,
            width: 0.0,
            height: 4.0,
            fill: Some(ColorRgba8::BLACK),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
        ScenePrimitive::Rect {
            x: 12.25,
            y: 12.25,
            width: 4.0,
            height: 0.0,
            fill: Some(ColorRgba8::BLACK),
            stroke: None,
            lwd: 1.0,
            lty: LineType::Solid,
        },
    ]);

    // 2. Deterministic SVG 1.1
    let svg = render_scene_svg(&page);
    let svg2 = render_scene_svg(&page);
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
    let svg_trans = render_scene_svg(&blank_transparent);
    ensure(
        !svg_trans.contains("<defs>"),
        "transparent blank SVG omits defs and bg rect",
    )?;

    // 3. Multi-page PDF 1.7 across `Srgb`, `Gray`, `Cmyk`, `compress = true/false`, and empty slice fallback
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

    // 4. Software anti-aliased PNG rasterizer (`render_scene_png` & `encode_rgba_png`)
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

    // 5. Binary `RKCV\x01` Canvas2D command stream
    let pkt = encode_scene_canvas_binary(&page);
    ensure(
        pkt.get(..4) == Some(&WASM_CANVAS_MAGIC)
            && pkt.get(4).copied() == Some(WASM_CANVAS_VERSION)
            && CanvasStreamOpcode::ClipRect.as_byte() == 1
            && CanvasStreamOpcode::TextSpan.as_byte() == 7
            && pkt.len() > 200,
        "RKCV\\x01 Canvas2D packet header and payload",
    )?;

    Ok(())
}
