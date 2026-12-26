// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch integration tests for `grDevices::` color spaces, palettes, rasters, multi-device
//! lifecycle, `wasmCanvasDevice`, and `grid::` units, `gpar`, viewports, and grob trees.

use super::{assert_fresh_r_errs, assert_script_true};
use rook_error::{RookResult, ensure};

/// Verifies `grDevices::` color spaces (`colors`, `rgb`, `gray`, `hsv`, `hcl`), palettes, `col2rgb`, `adjustcolor`, and `as.raster`.
///
/// # Returns
/// `Ok(())` when all color-space, palette, and raster assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grdevices_colors_palettes_and_rasters() -> RookResult<()> {
    let _ = assert_script_true(
        r##"
        c_all <- colors()
        c_dist <- colours(distinct = TRUE)
        ok_colors <- length(c_all) == 657L && length(c_dist) < 657L && length(c_dist) > 450L

        m3 <- matrix(c(1, 0, 0, 1, 0, 1), nrow = 2L, ncol = 3L)
        m4 <- cbind(m3, c(0.5, 1.0))
        r_vec <- rgb(c(1, 0), 0, c(0, 1), alpha = c(1, 0.5), names = c("a", "b"))
        r_m3 <- rgb(m3); r_m4 <- rgb(m4); r_m3a <- rgb(m3, alpha = c(0.5, 1)); r_emp <- rgb(numeric(0), 1, 1)
        ok_rgb <- length(r_vec) == 2L && identical(names(r_vec), c("a", "b")) &&
            r_m3[1L] == "#FF0000" && length(r_m4) == 2L && length(r_m3a) == 2L && length(r_emp) == 0L

        ok_gray <- gray(c(0, 1))[2L] == "#FFFFFF" && grey(0.5, alpha = 0.5) == "#80808080" && length(gray(numeric(0))) == 0L
        ok_hsv <- hsv() == "#FF0000" && length(hsv(c(0, 0.5), 0.8, 0.9, alpha = 0.5)) == 2L && length(hsv(numeric(0))) == 0L
        h_gamut <- hcl(c(120, 10), c(20, 300), c(65, 90), fixup = FALSE)
        ok_hcl <- !is.na(h_gamut[1L]) && is.na(h_gamut[2L]) && nzchar(hcl()) && nzchar(hcl(alpha = 0.5)) && length(hcl(numeric(0))) == 0L
        ok_pals <- length(hcl.colors(5L, "Plasma", alpha = 0.8, rev = TRUE)) == 5L &&
            length(palette.colors(4L, "Okabe-Ito", alpha = 0.9)) == 4L &&
            length(palette.colors(palette = "R4")) == 8L &&
            length(palette.colors(12L, "R4", recycle = TRUE)) == 12L

        old_pal <- palette("Okabe-Ito")
        p_now <- palette()
        palette(c("red", "#00FF00", "3"))
        palette(old_pal)
        c_mat <- col2rgb(c("red", NA_character_, "#11223380"), alpha = TRUE)
        c_lgl <- col2rgb(c(TRUE, FALSE, NA))
        c_int <- col2rgb(c(1L, 2L, NA_integer_))
        adj1 <- adjustcolor(c("red", "blue"), alpha.f = 0.5, offset = c(0.1, 0, 0, 0))
        adj2 <- adjustcolor("green", transform = diag(c(0.5, 0.8, 1, 0.5)))
        ok_adj <- length(p_now) >= 1L && nrow(c_mat) == 4L && ncol(c_lgl) == 3L && ncol(c_int) == 3L &&
            length(adj1) == 2L && nzchar(adj2)

        ras_chr <- as.raster(matrix(c("red", "blue", "green", "white"), 2L, 2L))
        ras_id <- as.raster(ras_chr)
        ras_gray <- as.raster(matrix(c(0, 0.5, 0.8, 1), 2L, 2L))
        ras_rgb <- as.raster(array(0.5, dim = c(2L, 2L, 3L)))
        ras_rgba <- as.raster(array(0.5, dim = c(2L, 3L, 4L)))
        ok_ras <- is.raster(ras_chr) && identical(ras_chr, ras_id) && !is.raster(1:3) &&
            is.raster(ras_gray) && is.raster(ras_rgb) && is.raster(ras_rgba)

        ok_colors && ok_rgb && ok_gray && ok_hsv && ok_hcl && ok_pals && ok_adj && ok_ras
        "##,
        "grDevices colors, palettes, and rasters",
    )?;
    Ok(())
}

/// Verifies `grDevices::` SVG/PDF/PNG/`wasmCanvasDevice` lifecycle, `recordPlot`/`replayPlot`, and stream draining.
///
/// # Returns
/// `Ok(())` when all multi-device lifecycle, VFS file emission, and WASM canvas stream assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grdevices_multi_device_lifecycle_and_wasm_stream() -> RookResult<()> {
    let mut sess = assert_script_true(
        r#"
        null_before <- dev.cur() == 1L && is.null(dev.list()) && dev.next() == 1L && dev.prev() == 1L
        svg("out_%03d.svg", width = 5, height = 4, pointsize = 11, bg = "white")
        id_svg <- dev.cur()
        plot.new(); plot.window(c(0, 10), c(0, 10))
        dev.control("enable")
        points(c(2, 8), c(3, 7), pch = 19, col = "red")
        rec <- recordPlot()
        dev.control("inhibit")
        sz_in <- dev.size("in"); sz_cm <- dev.size("cm"); sz_px <- dev.size("px")

        pdf("multi.pdf", width = 6, height = 5, onefile = TRUE, title = "Multi", paper = "a4", colormodel = "gray", compress = TRUE)
        id_pdf <- dev.cur()
        replayPlot(rec)
        pdf("page_%d.pdf", onefile = FALSE, paper = "a4r", colormodel = "cmyk", compress = FALSE)
        plot.new()
        pdf("letter.pdf", paper = "letter")
        pdf("legal.pdf", paper = "legal")

        png("img_px.png", width = 120, height = 90, units = "px", res = -1)
        sz_png_px <- dev.size("px")
        plot.new()
        png("img_in.png", width = 2, height = 1.5, units = "in", res = 72)
        png("img_cm.png", width = 5, height = 4, units = "cm", res = 72)
        png("img_mm.png", width = 50, height = 40, units = "mm", res = 72)
        wasmCanvasDevice(width = 4, height = 3, bg = "white")
        plot.new()

        lst <- dev.list()
        nxt <- dev.next(id_svg)
        prv <- dev.prev(id_pdf)
        dev.set(id_svg); dev.set(); dev.off(id_svg); graphics.off()

        null_before && length(lst) >= 6L && nxt == id_pdf && prv == id_svg && length(sz_px) == 2L &&
            abs(sz_in[1L] - 5) < 1e-6 && sz_cm[1L] > 12 && abs(sz_png_px[1L] - 120) < 1e-6 &&
            dev.cur() == 1L && file.exists("out_001.svg") && file.exists("multi.pdf") &&
            file.exists("page_1.pdf") && file.exists("img_px.png")
        "#,
        "grDevices multi-device lifecycle",
    )?;
    ensure(
        !sess.take_wasm_canvas_stream().is_empty(),
        "wasmCanvasDevice stream captured before graphics.off()",
    )?;
    ensure(
        sess.take_wasm_canvas_stream().is_empty(),
        "second take_wasm_canvas_stream() returns empty after drain",
    )
}

/// Exercises `grDevices::` color spaces, palettes, rasters, multi-device lifecycle, and `recordPlot`/`replayPlot`.
///
/// # Returns
/// `Ok(())` when all `grDevices::` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn grdevices_color_spaces_palettes_and_device_lifecycle_cover_all_branches() -> RookResult<()> {
    verify_grdevices_colors_palettes_and_rasters()?;
    verify_grdevices_multi_device_lifecycle_and_wasm_stream()?;
    assert_fresh_r_errs(&[
        "colors(distinct = NA)",
        "rgb(1, 0, 0, names = c('a', 'b'))",
        "hcl.colors(-1L)",
        "palette.colors(-1L)",
        "adjustcolor('red', transform = 1:4)",
        "pdf('bad.pdf', paper = 'tabloid')",
        "png('bad.png', units = 'pt')",
        "png('bad.png', width = 0, height = 100)",
        "dev.off()",
        "svg('s.svg'); dev.size('mm')",
        "svg('s.svg'); dev.control('bad')",
        "replayPlot(list())",
    ])
}

/// Verifies `grid::` `unit`, `unit.c`, `convert*` across all 11 units, `gpar`, `get.gpar`, `grid.layout`, and viewport navigation.
///
/// # Returns
/// `Ok(())` when all `grid::` unit conversion, `gpar`, and viewport tree checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grid_units_gpar_and_viewports() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        library(grid)
        png("grid_vp.png", width = 320, height = 240)
        grid.newpage()

        u1 <- unit(c(0.2, 0.8), "npc")
        u2 <- unit(1:2, c("cm", "mm"))
        u_str <- unit(1, "strwidth", data = "Hello")
        uc <- unit.c(u1, u2, u_str)
        all_units <- c("npc", "native", "inches", "cm", "mm", "pt", "lines", "snpc", "char", "strwidth", "strheight")
        for (tu in all_units) {
            cx_v <- convertX(unit(0.5, "npc"), tu, valueOnly = TRUE)
            cy_u <- convertY(unit(0.5, "npc"), tu, valueOnly = FALSE)
            cw_v <- convertWidth(unit(1, "inches"), tu, valueOnly = TRUE)
            ch_u <- convertHeight(unit(2, "lines"), tu, valueOnly = FALSE)
        }

        gp1 <- gpar(col = "navy", fill = "gold", alpha = 0.8, lwd = 1.5, lex = 1.1,
                    lty = "dashed", lineend = "butt", linejoin = "mitre",
                    fontsize = 11, cex = 1.1, fontface = "bold.italic", fontfamily = "sans")
        gp2 <- gpar(col = 2L, lineend = 2L, linejoin = 2L, fontface = 2L)
        gg_all <- get.gpar()
        gg_sub <- get.gpar(c("col", "lwd"))
        lay <- grid.layout(nrow = 2L, ncol = 2L)

        vp_outer <- viewport(x = 0.5, y = 0.5, width = 0.85, height = 0.85,
                             xscale = c(0, 10), yscale = c(0, 10), clip = "on",
                             gp = gp1, layout = lay, name = "outer")
        vp_inner <- viewport(x = unit(0.5, "npc"), y = unit(0.5, "npc"),
                             width = 0.6, height = 0.6, just = c("left", "bottom"),
                             clip = TRUE, gp = gp2, name = "inner")
        pushViewport(vp_outer); pushViewport(vp_inner)
        cur_in <- current.viewport(); cur_tr <- current.vpTree()
        upViewport(1L); downViewport("inner"); upViewport(0L)
        seekViewport("inner"); seekViewport("ROOT"); downViewport("outer")
        popViewport(0L); dev.off()

        inherits(uc, "unit") && length(uc) == 5L && inherits(cy_u, "unit") && inherits(ch_u, "unit") &&
            is.numeric(cx_v) && is.numeric(cw_v) && inherits(gg_all, "gpar") && length(gg_sub) == 2L &&
            cur_in$name == "inner" && inherits(cur_tr, "viewport")
        "#,
        "grid units, gpar, and viewports",
    )?;
    Ok(())
}

/// Verifies all `*Grob` constructors, `gList`, `gTree`, `grid.draw`, and `grid.*` immediate primitives.
///
/// # Returns
/// `Ok(())` when all `grid::` grob-tree and immediate-drawing assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grid_grobs_gtree_and_immediate_primitives() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        library(grid)
        png("grid_scene.png", width = 320, height = 240)
        grid.newpage()
        gp1 <- gpar(col = "navy", fill = "gold", alpha = 0.8, lwd = 1.5, lty = "dashed")
        gp2 <- gpar(col = 2L, lineend = 2L, linejoin = 2L, fontface = 2L)
        pushViewport(viewport(width = 0.85, height = 0.85, xscale = c(0, 10), yscale = c(0, 10), name = "outer"))

        g_custom <- grob(x = 1, cl = "myGrob")
        g_pts <- pointsGrob(c(2, 5, 8), c(2, 6, 8), pch = c(1L, 19L, 21L), gp = gp1)
        g_lns <- linesGrob(c(0.1, 0.5, 0.9), c(0.2, 0.8, 0.4), gp = gp2)
        g_seg <- segmentsGrob(0.1, 0.1, 0.9, 0.9, gp = gp1)
        g_rct <- rectGrob(0.5, 0.5, 0.4, 0.3, just = c("right", "top"), hjust = 0.5, vjust = 0.5, gp = gp1)
        g_cir <- circleGrob(0.5, 0.5, r = 0.2, gp = gp1)
        g_pol <- polygonGrob(c(0.1, 0.4, 0.25, 0.6, 0.9, 0.75), c(0.1, 0.1, 0.4, 0.6, 0.6, 0.9), id = c(1L, 1L, 1L, 2L, 2L, 2L), gp = gp1)
        g_txt <- textGrob(expression(alpha^2 + beta), x = 0.5, y = 0.5, just = c(0.5, 0.5), rot = 15, gp = gp1)
        ras <- as.raster(matrix(c("red", "blue", "green", "white"), 2L, 2L))
        g_ras <- rasterGrob(ras, x = 0.3, y = 0.3, width = 0.2, height = 0.2, interpolate = FALSE)
        g_xax <- xaxisGrob(at = c(2, 5, 8), label = c("two", "five", "eight"), main = TRUE)
        g_yax <- yaxisGrob(main = FALSE, label = FALSE)

        tree <- gTree(
            children = gList(g_custom, g_pts, g_lns, g_seg, g_rct, g_cir, g_pol, g_txt, g_ras, g_xax, g_yax),
            vp = viewport(width = 0.9, height = 0.9, xscale = c(0, 10), yscale = c(0, 10), name = "tree_vp"),
            cl = "customTree"
        )
        grid.draw(NULL); grid.draw(tree)

        grid.points(c(3, 7), c(4, 6))
        grid.lines(c(0.2, 0.8), c(0.3, 0.7))
        grid.segments(0.2, 0.8, 0.8, 0.2)
        grid.rect(width = 0.2, height = 0.2, gp = gpar(fill = "tomato"))
        grid.circle(r = 0.1, gp = gpar(fill = "skyblue"))
        grid.polygon(c(0.2, 0.4, 0.3), c(0.2, 0.2, 0.4))
        grid.text("Grid Hello", x = 0.5, y = 0.9, gp = gpar(fontface = "italic"))
        grid.raster(ras, width = 0.15, height = 0.15)
        grid.xaxis(main = FALSE); grid.yaxis(main = TRUE); grid.rect(draw = FALSE)

        popViewport(0L); dev.off()
        inherits(tree, "gTree") && file.exists("grid_scene.png")
        "#,
        "grid grob tree and immediate primitives",
    )?;
    Ok(())
}

/// Exercises `grid::` units, `gpar`, viewports, `gTree`/`gList`, and all `*Grob` + `grid.*` primitives.
///
/// # Returns
/// `Ok(())` when all `grid::` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn grid_units_gpar_viewports_and_grobs_cover_all_branches() -> RookResult<()> {
    verify_grid_units_gpar_and_viewports()?;
    verify_grid_grobs_gtree_and_immediate_primitives()?;
    assert_fresh_r_errs(&[
        "library(grid); unit(numeric(0), 'npc')",
        "library(grid); unit(1, 'badunit')",
        "library(grid); viewport(xscale = c(2, 2))",
        "library(grid); viewport(yscale = c(5, 5))",
        "library(grid); svg('g.svg'); grid.newpage(); popViewport(1L)",
        "library(grid); svg('g.svg'); grid.newpage(); upViewport(1L)",
        "library(grid); svg('g.svg'); grid.newpage(); downViewport('missing_vp')",
    ])
}

/// Verifies `grDevices::` empty-color, 1D-raster, multi-device, and active `wasmCanvasDevice` snapshot edge branches.
///
/// # Returns
/// `Ok(())` when all `grDevices::` and live `WasmCanvas` edge checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grdevices_and_wasm_canvas_edge_branches() -> RookResult<()> {
    let mut sess_empty = assert_script_true(
        r#"
        svg("bg_dev.svg")
        wasmCanvasDevice(width = 4, height = 3)
        plot(1:3)
        c_f <- colors(distinct = FALSE)
        c_t <- colours(distinct = TRUE)
        hc_noa <- hcl.colors(3L, alpha = NULL)
        pc_a <- palette.colors(3L, alpha = 0.5)
        palette(c("red", "blue")); palette("Okabe-Ito")
        e1 <- c(
            length(rgb(numeric(0), 1, 1)), length(rgb(1, numeric(0), 1)), length(rgb(1, 1, numeric(0))),
            length(rgb(1, 1, 1, alpha = numeric(0))), length(gray(0.5, alpha = numeric(0))),
            length(hsv(1, numeric(0), 1)), length(hsv(1, 1, numeric(0))), length(hsv(1, 1, 1, alpha = numeric(0))),
            length(hcl(1, numeric(0), 50)), length(hcl(1, 30, numeric(0))), length(hcl(1, 30, 50, alpha = numeric(0)))
        )
        rgb_m <- rgb(matrix(c(0.1, 0.2, 0.3, 0.4, 0.5, 0.6), 2L, 3L), alpha = c(0.5, 0.8))
        ras1d <- as.raster(c("red", "blue"))
        graphics.off()
        wasmCanvasDevice(width = 3, height = 3)
        all(e1 == 0L) && length(c_f) > length(c_t) && length(hc_noa) == 3L &&
            length(pc_a) == 3L && length(rgb_m) == 2L && is.raster(ras1d)
        "#,
        "grDevices empty-color, 1D-raster, and no-page WasmCanvas edges",
    )?;
    // Drain prior closed wasmCanvasDevice page from graphics.off(), then verify active no-page snapshot!
    let _ = sess_empty.take_wasm_canvas_stream();
    let mut sess_nopage = assert_script_true(
        "wasmCanvasDevice(width = 3, height = 3); TRUE",
        "open active WasmCanvas with no page yet",
    )?;
    ensure(
        sess_nopage.take_wasm_canvas_stream().is_empty(),
        "empty WasmCanvas snapshot before page creation",
    )?;
    let mut sess_live = assert_script_true(
        "wasmCanvasDevice(width = 3, height = 3); plot(1:3); TRUE",
        "draw page on active WasmCanvas",
    )?;
    ensure(
        !sess_live.take_wasm_canvas_stream().is_empty(),
        "live active WasmCanvas page snapshot",
    )
}

/// Verifies `grid::` fresh-device `pushViewport`/`grid.draw`, sibling viewports, `fontface`, and `grDevices` fallback edges.
///
/// # Returns
/// `Ok(())` when all `grid::` fresh-device, viewport, and grob edge checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_grid_fresh_device_and_viewport_grob_edges() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        library(grid)
        svg("fresh_vp.svg")
        pushViewport(viewport(name = "v1")); upViewport(1L); pushViewport(viewport(name = "v2"))
        dev.off()

        svg("fresh_draw.svg")
        grid.draw(rectGrob(vp = viewport(width = 0.5), gp = gpar(fontface = "bold")))
        grid.draw(textGrob("sym", gp = gpar(fontface = "symbol")))
        grid.draw(textGrob("pl", gp = gpar(fontface = "plain")))
        grid.text(character(0))
        pointsGrob(x = 1, 2)
        dev.off()

        svg("multi_a.svg"); svg("multi_b.svg")
        palette(NA_character_); palette("red"); palette("R4")
        rgb(0.5, NULL, 0.5); rgb(0.5); rgb(array(0.5, c(1L, 1L, 3L))); rgb(matrix(0.5, 2L, 2L))
        png("res_na.png", res = NA); dev.off()

        svg("pop_nopage.svg"); popViewport(0L); dev.off()

        grid.newpage()
        pushViewport(structure(list(name = "noclip_vp"), class = "viewport"))
        current.viewport(); popViewport()
        pushViewport(viewport(name = "sib_a")); pushViewport(viewport(name = "sib_a_child"))
        upViewport(0L); pushViewport(viewport(name = "sib_b")); upViewport(0L)
        downViewport("sib_b"); seekViewport("ROOT")

        gpar(1)
        gList(NULL, rectGrob(custom_attr = 42L))
        grob(1, cl = character(0)); grob(name = "plain_grob")
        grid.draw(structure(1L, class = "gList"))
        grid.draw(structure(1L, class = "grob"))
        grid.draw(gTree())
        grid.draw(gTree(children = gList(rectGrob()), vp = viewport()))
        grid.rect(just = numeric(0), hjust = "bad", vjust = "bad")
        grid.rect(just = 0.2); grid.rect(just = c(0.2, 0.8))
        grid.lines(x = 1:2, y = 1:2)
        grid.lines(x = c(NA, 0.5), y = c(0.5, NA))
        grid.lines(x = c(0.1, 0.9), y = c(0.1, 0.9), gp = gpar(lty = "blank"))
        grid.segments(gp = gpar(lty = "blank"))
        grid.polygon(x = c(0.1, 0.2), y = c(0.1, 0.2), id = c(1L, 1L, 1L))
        grid.xaxis(label = FALSE)
        grid.yaxis(main = TRUE, label = TRUE)
        grid.yaxis(main = FALSE, label = TRUE)
        grid.yaxis(main = FALSE, label = FALSE)
        graphics.off()
        TRUE
        "#,
        "grid fresh-device, sibling viewport, and grob edge branches",
    )?;
    Ok(())
}

/// Exhausts remaining `grDevices::`, `wasmCanvasDevice`, and `grid::` edge and error branches.
///
/// # Returns
/// `Ok(())` when all remaining `grDevices::` and `grid::` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn exhaust_remaining_grdevices_and_grid_branches() -> RookResult<()> {
    verify_grdevices_and_wasm_canvas_edge_branches()?;
    verify_grid_fresh_device_and_viewport_grob_edges()?;
    assert_fresh_r_errs(&[
        "graphics.off(); recordPlot()",
        "rgb(new.env())",
        "png('b.png', width = 100, height = 0)",
        "png('b.png', width = 99999, height = 100)",
        "png('b.png', width = NA, height = 100, res = -1)",
        "svg('/no_such_dir_xyz/bad.svg'); plot(1:2); dev.off()",
        "rgb(2, 0, 0)",
        "gray(-0.5)",
        "hsv(2, 0, 0)",
        "hcl(0, 30, 50, alpha = 2)",
        "adjustcolor('notacolor', 0.5)",
        "as.raster('notacolor')",
        "as.raster(matrix(2, 1L, 1L))",
        "as.raster(array(2, c(1L, 1L, 3L)))",
        "svg('a.svg', width = -1)",
        "svg('a.svg', 7, 7, 12, 'badbg')",
        "pdf('a.pdf', colormodel = 'bad')",
        "pdf('a.pdf', width = -1)",
        "pdf('a.pdf', 7, 7, TRUE, 't', 'special', 'badbg')",
        "pdf('a.pdf', 7, 7, TRUE, 't', '', '1.4', 'special', 'badbg')",
        "pdf('a.pdf', 7, 7, TRUE, '', 't', 'special', 'black', 'badbg')",
        "pdf('a.pdf', bg = 'badbg')",
        "png('a.png', 100, 100, 'px', 12, 'badbg')",
        "wasmCanvasDevice(width = -1)",
        "wasmCanvasDevice(7, 7, 12, 'badbg')",
        "library(grid); graphics.off(); popViewport()",
        "library(grid); graphics.off(); upViewport()",
        "library(grid); graphics.off(); downViewport('a')",
        "library(grid); unit(1, character(0))",
        "library(grid); convertX(1, 'badunit')",
        "library(grid); grid.draw(linesGrob(gp = gpar(lineend = 'bad')))",
        "library(grid); grid.draw(linesGrob(gp = gpar(linejoin = 'bad')))",
        "library(grid); viewport(default.units = 'badunit')",
        "library(grid); viewport(xscale = 1)",
        "library(grid); viewport(yscale = 1)",
        "library(grid); pushViewport(viewport(gp = gpar(lineend = 'bad')))",
        "library(grid); pushViewport(viewport(width = 0))",
        "library(grid); pushViewport(viewport(name = 'vp_r')); downViewport('ROOT')",
        "library(grid); grid.draw(gList(rectGrob(gp = gpar(lineend = 'bad'))))",
        "library(grid); grid.rect(vp = viewport(gp = gpar(lineend = 'bad')))",
        "library(grid); grid.draw(gTree(children = gList(rectGrob(gp = gpar(lineend = 'bad')))))",
        "library(grid); grid.raster(matrix(2.0, 2L, 2L))",
    ])
}
