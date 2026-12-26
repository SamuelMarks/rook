// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch integration tests for `rook-rt-graphics::graphics_ir`.

use super::graphics_devices_tests::sample_all_scene_primitives;
use rook_error::{RookError, RookResult, ensure};
use rook_rt_graphics::{
    ColorRgba8, CoordUnit, DeviceBackendSpec, FontFace, GraphicalParams, GraphicsDeviceId,
    GraphicsDeviceManager, GraphicsDeviceState, LayoutGridSpec, LineEnd, LineJoin, LineType,
    MathExpr, PdfColorModel, ScenePrimitive, UnitExpr, ViewportTransform,
    expand_math_to_primitives, f64_channel_to_u8, generate_hcl_colors, generate_palette_colors,
    layout_math_expr, lookup_plotmath_symbol, measure_text_width_pt, r_named_colors,
    usize_to_pt_f64,
};

/// Builds the canonical composite [`MathExpr`] fixture (`hat(y) = x^2 / sqrt(sigma[i])`).
///
/// # Returns
/// Sample [`MathExpr`] tree exercising all 10 `plotmath` AST variants.
fn sample_plotmath_tree() -> MathExpr {
    MathExpr::Row(vec![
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
    ])
}

/// Exercises `f64_channel_to_u8`, `GraphicsDeviceId`, 657 `r_named_colors`, and `ColorRgba8::parse_color_spec`.
#[test]
fn device_ids_channel_rounding_and_named_colors_cover_all_branches() -> RookResult<()> {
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

    let (all_cols, distinct_cols) = (r_named_colors(false), r_named_colors(true));
    ensure(
        all_cols.len() == 657 && distinct_cols.len() < 657 && distinct_cols.len() > 450,
        "exact 657 R named colors and distinct filtering",
    )?;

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
    Ok(())
}

/// Exercises `from_rgb_scaled`, `from_gray_unit`, `from_hsv`, `from_hcl`, and `ColorRgba8::adjust`.
#[test]
fn rgb_gray_hsv_hcl_and_adjust_color_cover_all_branches() -> RookResult<()> {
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
        ensure(
            ColorRgba8::from_hsv(h_sec, 0.8, 0.9, Some(0.75))?.a == 191,
            "from_hsv sectors",
        )?;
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

    let diag4 = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let adj =
        ColorRgba8::rgb(100, 150, 200).adjust([0.5, 1.0, 1.0, 0.5], [0.1, 0.0, 0.0, 0.0], diag4);
    ensure(
        adj.a == 128 && adj.r > 50,
        "ColorRgba8::adjust affine transform",
    )?;
    Ok(())
}

/// Exercises `generate_hcl_colors` and `generate_palette_colors` across all named palettes and error arms.
#[test]
fn hcl_and_qualitative_palette_generators_cover_all_branches() -> RookResult<()> {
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

/// Exercises `LineType`, `LineEnd`, `LineJoin`, `FontFace`, `measure_text_width_pt`, and `GraphicalParams`.
#[test]
fn stroke_styles_font_metrics_and_par_margins_cover_all_branches() -> RookResult<()> {
    for code in -1..=8 {
        let lt = LineType::from_code(code);
        let _ = (lt.code(), lt.dash_pattern_pt(1.5));
    }
    for nm in [
        "blank", "solid", "dashed", "dotted", "dotdash", "longdash", "twodash",
    ] {
        let _ = LineType::from_name(nm)?.dash_pattern_pt(1.0);
    }
    ensure(
        LineType::from_name("wavy").is_err(),
        "invalid LineType rejected",
    )?;

    for code in 0..=3 {
        let _ = (LineEnd::from_code(code), LineJoin::from_code(code));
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
        let _ = FontFace::from_code(code).code();
    }
    let w_sans = measure_text_width_pt("Hello (W) [m] i!", 12.0, FontFace::Bold, "sans");
    let w_mono = measure_text_width_pt("Hello", 12.0, FontFace::Plain, "mono");
    ensure(
        w_sans > 20.0 && w_mono > 10.0,
        "measure_text_width_pt proportional and mono",
    )?;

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
    Ok(())
}

/// Exercises `CoordUnit` parsing and `ViewportTransform` `E1502` validation errors.
#[test]
fn coord_units_and_viewport_validation_cover_all_branches() -> RookResult<()> {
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
        ensure(
            !CoordUnit::from_unit_str(u_str)?.as_str().is_empty(),
            "CoordUnit round-trip",
        )?;
    }
    ensure(
        matches!(
            CoordUnit::from_unit_str("furlongs"),
            Err(RookError::GraphicsViewportInvalid { .. })
        ),
        "unknown CoordUnit raises E1502",
    )?;
    for (l, w, h, xs, ys) in [
        (f64::NAN, 10.0, 100.0, [0.0, 1.0], [0.0, 1.0]),
        (0.0, -10.0, 100.0, [0.0, 1.0], [0.0, 1.0]),
        (0.0, 10.0, -5.0, [0.0, 1.0], [0.0, 1.0]),
        (0.0, 100.0, 100.0, [f64::NAN, 1.0], [0.0, 1.0]),
        (0.0, 100.0, 100.0, [1.0, 1.0], [0.0, 1.0]),
        (0.0, 100.0, 100.0, [0.0, 1.0], [2.0, 2.0]),
    ] {
        ensure(
            ViewportTransform::new([l, 0.0, w, h], xs, ys, 12.0, 14.0).is_err(),
            "degenerate E1502",
        )?;
    }
    let mut bad_par = GraphicalParams::with_defaults(12.0, ColorRgba8::WHITE);
    bad_par.plt = [0.8, 0.2, 0.1, 0.9];
    ensure(
        ViewportTransform::from_base_par(400.0, 300.0, &bad_par).is_err(),
        "inverted par.plt E1502",
    )?;
    bad_par.plt = [0.1, 0.9, 0.1, 0.9];
    ensure(
        ViewportTransform::from_base_par(400.0, 300.0, &bad_par).is_ok(),
        "valid par.plt ok",
    )?;
    Ok(())
}

/// Exercises `UnitExpr` extent/position resolution and `xlog`/`ylog` logarithmic transforms.
#[test]
fn unit_expr_resolution_and_log_scales_cover_all_branches() -> RookResult<()> {
    let mut vp = ViewportTransform::new(
        [10.0, 20.0, 200.0, 100.0],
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
        let _ = (
            vp.resolve_extent_pt(&u, true),
            vp.resolve_extent_pt(&u, false),
        );
        let _ = (vp.resolve_pos_x_pt(&u), vp.resolve_pos_y_pt(&u));
    }
    let _ = vp.resolve_extent_pt(&UnitExpr::scalar(1.0, CoordUnit::StrWidth), true);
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
    Ok(())
}

/// Exercises `lookup_plotmath_symbol`, `layout_math_expr`, and `expand_math_to_primitives`.
#[test]
fn plotmath_symbols_and_layout_cover_all_branches() -> RookResult<()> {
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

    let math_tree = sample_plotmath_tree();
    let mbox = layout_math_expr(&math_tree, 14.0);
    let expanded = expand_math_to_primitives(
        (100.0, 100.0),
        &math_tree,
        ColorRgba8::BLACK,
        14.0,
        (0.5, 0.5),
        15.0,
    );
    ensure(
        mbox.width_pt > 15.0 && expanded.len() >= 4,
        "plotmath layout and primitive expansion",
    )?;
    Ok(())
}

/// Exercises `LayoutGridSpec::figure_box_for_panel` and `PdfColorModel::from_name`.
#[test]
fn layout_grid_spec_and_pdf_colormodel_cover_all_branches() -> RookResult<()> {
    let lgrid = LayoutGridSpec {
        rows: 2,
        cols: 2,
        cells: vec![1, 1, 2, 0],
        widths: vec![1.0, 2.0],
        heights: vec![1.0, 1.0],
        max_panel: 2,
        next_panel: 1,
    };
    let (b1, b99) = (
        lgrid.figure_box_for_panel(1),
        lgrid.figure_box_for_panel(99),
    );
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
    let id = GraphicsDeviceId::new(2).unwrap_or(GraphicsDeviceId::NULL_DEVICE);
    let mut st = GraphicsDeviceState::new(
        id,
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

/// Exercises `GraphicsDeviceManager` null-device diagnostics (`E1501`/`E1502`) and multi-device cycling.
#[test]
fn device_manager_null_and_multidevice_cycling_cover_all_branches() -> RookResult<()> {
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

    let svg_spec = DeviceBackendSpec::Svg {
        filename: "a.svg".to_owned(),
    };
    let id_svg = mgr.open_device(svg_spec, 400.0, 300.0, 12.0, ColorRgba8::WHITE)?;
    ensure(
        mgr.record_plot().is_err(),
        "record_plot before page start raises E1501",
    )?;
    mgr.dev_control(true)?;
    let pdf_spec = DeviceBackendSpec::Pdf {
        filename: "b.pdf".to_owned(),
        onefile: true,
        title: "T".to_owned(),
        paper: "special".to_owned(),
        colormodel: PdfColorModel::Srgb,
        compress: true,
    };
    let id_pdf = mgr.open_device(pdf_spec, 600.0, 450.0, 12.0, ColorRgba8::WHITE)?;
    let png_spec = DeviceBackendSpec::Png {
        filename: "c.png".to_owned(),
        width_px: 320,
        height_px: 240,
        res_dpi: 96.0,
    };
    let id_png = mgr.open_device(png_spec, 240.0, 180.0, 12.0, ColorRgba8::WHITE)?;
    ensure(
        mgr.dev_list().len() == 3
            && mgr.dev_cur().1 == "png"
            && mgr.dev_size_pt() == (240.0, 180.0)
            && mgr.dev_next(Some(id_svg.raw())).0 == id_pdf
            && mgr.dev_next(Some(id_png.raw())).0 == id_svg
            && mgr.dev_prev(None).0 == id_pdf
            && mgr.dev_prev(Some(id_pdf.raw())).0 == id_svg
            && mgr.dev_prev(Some(id_svg.raw())).0 == id_png
            && mgr.dev_set(id_svg.raw()).0 == id_svg
            && mgr.dev_set(0).0 == id_svg
            && mgr.dev_set(999).0 == id_svg,
        "multi-device cycling and dev_set",
    )?;
    Ok(())
}

/// Exercises `begin_base_plot_frame` (`split.screen`, `layout`, `mfrow`/`mfcol`, `new_overlay`) on `dev`.
///
/// # Arguments
/// * `dev` - Mutable [`GraphicsDeviceState`] under test.
///
/// # Returns
/// `Ok(())` when all frame transition branches succeed.
///
/// # Errors
/// Propagates assertion failures.
fn exercise_plot_frame_modes(dev: &mut GraphicsDeviceState) -> RookResult<()> {
    let clip = ScenePrimitive::ClipRect {
        x: 0.0,
        y: 0.0,
        width: 100.0,
        height: 100.0,
    };
    ensure(
        dev.push_primitive(clip, "test").is_err(),
        "push_primitive before page start raises E1501",
    )?;
    dev.par.next_frame = rook_rt_graphics::NextFrameMode::OverlayCurrent;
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
        next_panel: 1,
    });
    dev.begin_base_plot_frame();
    if let Some(ref mut lg) = dev.layout_grid {
        lg.next_panel = 2;
    }
    dev.current_page = None;
    for _ in 0..4 {
        dev.begin_base_plot_frame();
    }
    dev.layout_grid = None;
    dev.active_screen = None;
    dev.par.mfgrid = [1, 1];
    dev.begin_base_plot_frame();
    dev.par.mfgrid = [1, 2];
    dev.par.mf_order = rook_rt_graphics::MultiFigureOrder::ColMajor;
    dev.par.mf_next_cell = 1;
    dev.current_page = None;
    for _ in 0..4 {
        dev.begin_base_plot_frame();
    }
    dev.par.mf_order = rook_rt_graphics::MultiFigureOrder::RowMajor;
    dev.par.mf_next_cell = 0;
    dev.begin_base_plot_frame();
    dev.par.next_frame = rook_rt_graphics::NextFrameMode::from_overlay_flag(true);
    ensure(dev.par.next_frame.is_overlay(), "overlay flag")?;
    dev.par.next_frame = rook_rt_graphics::NextFrameMode::from_overlay_flag(false);
    ensure(!dev.par.next_frame.is_overlay(), "new-page flag")?;
    dev.par.next_frame = rook_rt_graphics::NextFrameMode::OverlayCurrent;
    dev.begin_base_plot_frame();
    Ok(())
}

/// Exercises `recordPlot`, `replayPlot` (`scale_primitive` across all 8 variants), `dev_off`, and `graphics_off`.
#[test]
fn device_state_frames_record_replay_and_close_cover_all_branches() -> RookResult<()> {
    let mut mgr = GraphicsDeviceManager::new();
    let id_svg = mgr.open_device(
        DeviceBackendSpec::Svg {
            filename: "a.svg".to_owned(),
        },
        400.0,
        300.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    let pdf_spec = DeviceBackendSpec::Pdf {
        filename: "b.pdf".to_owned(),
        onefile: true,
        title: "T".to_owned(),
        paper: "special".to_owned(),
        colormodel: PdfColorModel::Srgb,
        compress: true,
    };
    let id_pdf = mgr.open_device(pdf_spec, 600.0, 450.0, 12.0, ColorRgba8::WHITE)?;
    mgr.dev_set(id_svg.raw());
    exercise_plot_frame_modes(mgr.active_device_mut("test")?)?;

    mgr.dev_control(true)?;
    for prim in sample_all_scene_primitives(sample_plotmath_tree()) {
        mgr.active_device_mut("test")?
            .push_primitive(prim, "test")?;
    }
    mgr.dev_control(true)?;
    let snap = mgr.record_plot()?;
    mgr.dev_control(false)?;
    mgr.active_device_mut("test")?.display_list.clear();
    mgr.dev_control(true)?;
    mgr.dev_control(false)?;
    ensure(
        snap.primitives.len() == mgr.record_plot()?.primitives.len(),
        "record_plot parity",
    )?;
    mgr.dev_set(id_pdf.raw());
    mgr.replay_plot(&snap)?;

    ensure(
        mgr.dev_off(Some(999)).is_err() && mgr.dev_off(Some(0)).is_err(),
        "dev_off invalid IDs",
    )?;
    let (closed_pdf, _) = mgr.dev_off(Some(id_pdf.raw()))?;
    let (closed_svg, after_last) = mgr.dev_off(None)?;
    ensure(
        !closed_pdf.pages.is_empty()
            && !closed_svg.pages.is_empty()
            && after_last.0.is_null_device()
            && mgr.replay_plot(&snap).is_err(),
        "closing sole device returns to null device and replay_plot errors on null device",
    )?;

    let mut def_mgr = GraphicsDeviceManager::default();
    let id_wasm_a = def_mgr.open_device(
        DeviceBackendSpec::WasmCanvas,
        200.0,
        150.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    let id_wasm_b = def_mgr.open_device(
        DeviceBackendSpec::WasmCanvas,
        200.0,
        150.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    ensure(
        def_mgr.dev_cur().1 == "wasmCanvas"
            && def_mgr.dev_next(None).0 == id_wasm_a
            && def_mgr
                .active_device_mut("test")?
                .current_grid_transform()
                .width_pt
                > 0.0,
        "WasmCanvas device_name, dev_next(None) wrap, and current_grid_transform",
    )?;
    let _ = def_mgr.dev_off(Some(id_wasm_a.raw()))?;
    let id_wasm_c = def_mgr.open_device(
        DeviceBackendSpec::WasmCanvas,
        200.0,
        150.0,
        12.0,
        ColorRgba8::WHITE,
    )?;
    def_mgr.dev_set(id_wasm_b.raw());
    let (_, after_active_close) = def_mgr.dev_off(Some(id_wasm_b.raw()))?;
    ensure(
        after_active_close.0 == id_wasm_c && def_mgr.graphics_off().len() == 1,
        "closing active multi-device advances to next_candidate and graphics_off drains",
    )?;
    Ok(())
}
