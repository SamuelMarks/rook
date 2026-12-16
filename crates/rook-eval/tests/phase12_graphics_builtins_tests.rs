// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch integration tests for Phase 12 (`grDevices::`, Base `graphics::`, and `grid::`).

use rook_core::{FileId, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::value::{AtomicStorage, RVal};

/// Evaluates `script` in a fresh virtualized [`RSession`] and asserts it returns scalar `TRUE`.
///
/// # Arguments
/// * `script` - R script source text.
/// * `label` - Diagnostic assertion label.
///
/// # Returns
/// [`RSession`] after script execution.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn assert_r_true(script: &str, label: &str) -> RookResult<RSession> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let out = sess.eval_source(FileId::MIN, script)?;
    let is_true = matches!(
        &out.value,
        RVal::Atomic(vb) if matches!(&vb.storage, AtomicStorage::Logical(v) if v.as_slice() == [RLogical::True])
    );
    ensure(
        is_true,
        &format!("{label}: expected TRUE, got {:?}", out.value),
    )?;
    Ok(sess)
}

/// Evaluates `script` in a fresh [`RSession`] and verifies that an error is returned.
///
/// # Arguments
/// * `script` - R script expected to fail.
/// * `label` - Diagnostic assertion label.
///
/// # Returns
/// `Ok(())` when `script` raises an R error.
///
/// # Errors
/// Returns an assertion error if `script` unexpectedly succeeds.
fn assert_r_err(script: &str, label: &str) -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    ensure(
        sess.eval_source(FileId::MIN, script).is_err(),
        &format!("{label}: expected R error, but succeeded"),
    )
}

/// Exercises `grDevices::` color spaces, palettes, rasters, multi-device lifecycle, VFS file emission, and `recordPlot`/`replayPlot`.
#[test]
#[allow(clippy::too_many_lines)]
fn grdevices_color_spaces_palettes_and_device_lifecycle_cover_all_branches() -> RookResult<()> {
    let mut sess = assert_r_true(
        r##"
        c_all <- colors()
        c_dist <- colours(distinct = TRUE)
        ok_colors <- length(c_all) == 657L && length(c_dist) < 657L && length(c_dist) > 450L

        # rgb: scalar, vectorized, 3-col matrix, 4-col matrix, matrix + explicit alpha, names, empty
        m3 <- matrix(c(1, 0, 0, 1, 0, 1), nrow = 2L, ncol = 3L)
        m4 <- cbind(m3, c(0.5, 1.0))
        r_vec <- rgb(c(1, 0), 0, c(0, 1), alpha = c(1, 0.5), names = c("a", "b"))
        r_m3 <- rgb(m3)
        r_m4 <- rgb(m4)
        r_m3a <- rgb(m3, alpha = c(0.5, 1))
        r_emp <- rgb(numeric(0), 1, 1)
        ok_rgb <- length(r_vec) == 2L && identical(names(r_vec), c("a", "b")) &&
            r_m3[1L] == "#FF0000" && length(r_m4) == 2L && length(r_m3a) == 2L && length(r_emp) == 0L

        # gray/grey, hsv, hcl, hcl.colors, palette.colors, palette, col2rgb, adjustcolor
        ok_gray <- gray(c(0, 1)) [2L] == "#FFFFFF" && grey(0.5, alpha = 0.5) == "#80808080" &&
            length(gray(numeric(0))) == 0L
        ok_hsv <- hsv() == "#FF0000" && length(hsv(c(0, 0.5), 0.8, 0.9, alpha = 0.5)) == 2L &&
            length(hsv(numeric(0))) == 0L
        h_gamut <- hcl(c(120, 10), c(20, 300), c(65, 90), fixup = FALSE)
        ok_hcl <- !is.na(h_gamut[1L]) && is.na(h_gamut[2L]) && nzchar(hcl()) &&
            nzchar(hcl(alpha = 0.5)) && length(hcl(numeric(0))) == 0L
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
        ok_adj <- nrow(c_mat) == 4L && ncol(c_lgl) == 3L && ncol(c_int) == 3L &&
            length(adj1) == 2L && nzchar(adj2)

        # as.raster & is.raster across character matrix, grayscale matrix, 3D RGB & 4D RGBA arrays
        ras_chr <- as.raster(matrix(c("red", "blue", "green", "white"), 2L, 2L))
        ras_id <- as.raster(ras_chr)
        ras_gray <- as.raster(matrix(c(0, 0.5, 0.8, 1), 2L, 2L))
        ras_rgb <- as.raster(array(0.5, dim = c(2L, 2L, 3L)))
        ras_rgba <- as.raster(array(0.5, dim = c(2L, 3L, 4L)))
        ok_ras <- is.raster(ras_chr) && identical(ras_chr, ras_id) && !is.raster(1:3) &&
            is.raster(ras_gray) && is.raster(ras_rgb) && is.raster(ras_rgba)

        # Devices: dev.cur/list/next/prev/set/size/control/recordPlot/replayPlot/off/graphics.off
        null_before <- dev.cur() == 1L && is.null(dev.list()) && dev.next() == 1L && dev.prev() == 1L
        svg("out_%03d.svg", width = 5, height = 4, pointsize = 11, bg = "white")
        id_svg <- dev.cur()
        plot.new()
        plot.window(c(0, 10), c(0, 10))
        dev.control("enable")
        points(c(2, 8), c(3, 7), pch = 19, col = "red")
        rec <- recordPlot()
        dev.control("inhibit")
        sz_in <- dev.size("in")
        sz_cm <- dev.size("cm")
        sz_px <- dev.size("px")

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
        dev.set(id_svg)
        dev.set()
        dev.off(id_svg)
        graphics.off()

        ok_dev <- null_before && length(lst) >= 6L && nxt == id_pdf && prv == id_svg &&
            abs(sz_in[1L] - 5) < 1e-6 && sz_cm[1L] > 12 && abs(sz_png_px[1L] - 120) < 1e-6 &&
            dev.cur() == 1L &&
            file.exists("out_001.svg") && file.exists("multi.pdf") &&
            file.exists("page_1.pdf") && file.exists("img_px.png")

        flags <- c(
            ok_colors = ok_colors, ok_rgb = ok_rgb, ok_gray = ok_gray, ok_hsv = ok_hsv,
            ok_hcl = ok_hcl, ok_pals = ok_pals, ok_adj = ok_adj, ok_ras = ok_ras, ok_dev = ok_dev
        )
        if (!all(flags)) stop(paste(names(flags)[!flags], collapse = ","))
        TRUE
        "##,
        "grDevices comprehensive test",
    )?;
    ensure(
        !sess.take_wasm_canvas_stream().is_empty(),
        "wasmCanvasDevice stream captured before graphics.off()",
    )?;
    ensure(
        sess.take_wasm_canvas_stream().is_empty(),
        "second take_wasm_canvas_stream() returns empty after drain",
    )?;

    // Error paths for grDevices::
    for bad in [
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
    ] {
        assert_r_err(bad, bad)?;
    }
    Ok(())
}

/// Exercises Base `graphics::` core primitives (`par`, `plot.window`, `plot.default`, `points`, `lines`,
/// `segments`, `arrows`, `abline`, `rect`, `polygon`, `polypath`, `text`, `plotmath`, `mtext`, `title`,
/// `axis`, `Axis`, `box`, `grid`, `legend`, `rasterImage`, `strwidth`, `strheight`).
#[test]
#[allow(clippy::too_many_lines)]
fn base_graphics_core_primitives_par_and_plotmath_cover_all_branches() -> RookResult<()> {
    let _ = assert_r_true(
        r##"
        svg("core_base.svg", width = 8, height = 6)

        # 1. `par()` full query, empty query, single query, multi query, all mutations, and list restore
        p_all <- par()
        p_emp <- par(character(0))
        p_usr <- par("usr")
        p_two <- par(c("mar", "col"), no.readonly = TRUE)
        old_p <- par(
            bg = "white", fg = "black", col = "navy", col.axis = "gray20",
            col.lab = "gray10", col.main = "darkred", col.sub = "gray30",
            cex = 1.05, cex.axis = 0.9, cex.lab = 1.0, cex.main = 1.2, cex.sub = 0.85,
            lwd = 1.2, lty = "dashed", pch = 16L,
            font = 2L, font.axis = 1L, font.lab = 3L, font.main = 4L, font.sub = 1L,
            ps = 11, family = "sans", mar = c(4.5, 4.2, 3.5, 1.8), oma = c(1, 1, 1, 1),
            mfcol = c(1L, 1L), mfrow = c(1L, 1L), fig = c(0, 1, 0, 1),
            plt = c(0.15, 0.9, 0.15, 0.85), usr = c(0, 10, 0, 10),
            las = 1L, adj = 0.5, srt = 0, xpd = TRUE, pty = "s", bty = "o",
            tcl = -0.4, mgp = c(2.5, 0.8, 0), ann = TRUE, xaxs = "i", yaxs = "i", new = FALSE,
            unknown_par_ignored = 1L
        )
        par(xpd = NA)
        par(xpd = FALSE, pty = "m", xaxs = "r", yaxs = "r")
        par(old_p)

        # 2. plot.default across types ("p","l","b","o","h","s","S","n"), 2-col matrix, list(x,y), asp, log
        for (tp in c("p", "l", "b", "o", "h", "s", "S", "n")) {
            plot.default(c(1, 2, NA, 4, 5), c(2, 5, NA, 3, 6), type = tp, main = "T", sub = "S")
        }
        plot.default(cbind(1:4, c(2, 4, 3, 5)), asp = 1.0)
        plot.default(list(x = c(1, 10, 100), y = c(2, 20, 200)), log = "xy", asp = 0.5)
        plot.window(c(1, 100), c(1, 50), log = "xy")

        # 3. All pch symbols (0..25 + character '*'), lines, points, segments, arrows, abline
        plot.default(1:27, 1:27, type = "n", xlim = c(0, 28), ylim = c(0, 28))
        points(1:26, 1:26, pch = 0:25, col = 1:8, bg = "gold", cex = 1.1, lwd = 1.2)
        points(27, 27, pch = "*", col = TRUE)
        lines(c(1, 10, 20), c(2, 15, 12), lty = 2L, lwd = 1.5, col = "tomato")
        segments(c(1, 5), c(1, 5), c(4, 9), c(4, 9), col = c("blue", NA), lty = c("solid", "blank"))
        segments(2, 3)
        segments(numeric(0), numeric(0))
        arrows(2, 2, 10, 12, length = 0.15, angle = 25, code = 1L)
        arrows(2, 4, 10, 14, length = 0.15, angle = 25, code = 2L)
        arrows(2, 6, 10, 16, length = 0.15, angle = 25, code = 3L)

        fit_lin <- lm(y ~ x, data = data.frame(x = 1:5, y = c(2, 4, 5, 4, 6)))
        abline(h = c(5, 10), v = c(8, 16), col = "gray60", lty = "dotted")
        abline(a = 1, b = 0.5, col = "red")
        abline(c(2, 0.3), col = "green")
        abline(coef = c(3, 0.2), col = "purple")
        abline(reg = fit_lin, col = "orange")
        abline(fit_lin, col = "brown")

        # 4. rect, polygon, polypath (with NA sub-rings), box variants, grid variants
        rect(1, 1, 5, 4, col = "#33669940", border = "navy", lty = 1L, lwd = 1.2)
        rect(numeric(0), 1, 2, 2)
        polygon(c(6, 9, 8, NA, 10, 13, 12), c(1, 1, 4, NA, 1, 1, 4), col = c("pink", "cyan"))
        polygon(c(1, 2), c(1, 2))
        polypath(c(14, 20, 20, 14, NA, 16, 18, 18, 16), c(1, 1, 6, 6, NA, 2, 2, 4, 4),
                 col = "gold", border = "black", rule = "evenodd")
        polypath(c(14, 17, 16), c(8, 8, 11), rule = "winding")

        for (bt in c("o", "l", "7", "c", "u", "]", "n")) {
            box(which = "plot", bty = bt)
        }
        box(which = "figure")
        box(which = "inner")
        box(which = "outer")
        grid()
        grid(nx = 4L, ny = 3L)
        grid(nx = NA, ny = 0L)

        # 5. text, plotmath expressions, mtext (sides 1..4, outer), title, axis (sides 1..4), Axis S3, legend, rasterImage, strwidth/strheight
        text(5, 20)
        for (p_side in 1:4) {
            text(10, 15, labels = "pos", pos = p_side, adj = c(0.2, 0.8), font = 2L)
        }
        pm_expr <- expression(
            hat(y) == frac(bold(x)^2 + italic(beta)[i], sqrt(plain(sigma) * (alpha %+-% 1))),
            tilde(mu) != bar(z) %*% pi,
            paste(a <= b, ", ", c >= d, ", ", sin(theta, phi))
        )
        text(c(8, 12, 16), c(22, 24, 26), labels = pm_expr)
        text(18, 22, labels = quote(alpha + beta / gamma - delta))

        for (sd in 1:4) {
            mtext("margin", side = sd, line = 0.5, outer = FALSE, at = 10, cex = 0.8, adj = 0.5, font = 1L)
            mtext("outer", side = sd, line = 0.2, outer = TRUE, at = 0.5)
            axis(sd, las = 2L)
        }
        mtext(character(0))
        axis(1L, at = c(5, 15), labels = c("Five", "Fifteen"), tick = TRUE)
        axis(3L, at = c(5, 15), labels = FALSE, tick = FALSE)
        Axis(1:10, side = 1L)
        Axis.my_ax <- function(x = NULL, at = NULL, ..., side, labels = NULL) axis(side = side, at = c(2, 4))
        Axis(structure(1:5, class = "my_ax"), side = 1L)

        leg_res <- legend("topright", legend = c("A", "B"), fill = c("red", "blue"), lty = c(1L, 2L), pch = c(1L, 19L))
        legend("bottomleft", c("C", "D"), bty = "n", col = "darkgreen", pch = 16L)
        legend("center", legend = pm_expr[1L], lty = 1L)
        legend(2, 25, legend = c("XY"), pch = 2L)

        ras <- as.raster(matrix(c("red", "gold", "blue", "white"), 2L, 2L))
        rasterImage(ras, 18, 10, 25, 16, interpolate = TRUE)

        sw_u <- strwidth(c("hello", "world"), units = "user")
        sw_i <- strwidth(pm_expr, units = "inches", cex = 1.2, font = 2L)
        sw_f <- strwidth("hello", units = "figure")
        sh_u <- strheight(pm_expr, units = "user")
        sh_i <- strheight("hello", units = "inches")
        sh_f <- strheight("hello", units = "figure")

        dev.off()
        is.list(p_all) && is.list(p_emp) && length(p_usr) == 4L && length(p_two) == 2L &&
            is.list(leg_res) && length(sw_u) == 2L && length(sw_i) == 3L && sw_f > 0 &&
            length(sh_u) == 3L && sh_i > 0 && sh_f > 0 && file.exists("core_base.svg")
        "##,
        "base graphics core primitives & plotmath",
    )?;

    for bad in [
        "svg('e.svg'); plot.new(); plot.window(c(1), c(0, 1))",
        "svg('e.svg'); plot.new(); plot.window(c(-1, 5), c(1, 5), log = 'x')",
        "svg('e.svg'); plot.new(); plot.window(c(1, 5), c(0, 5), log = 'y')",
        "svg('e.svg'); plot.new(); polypath(c(0, 1, 1), c(0, 0, 1), rule = 'bad')",
        "svg('e.svg'); plot.new(); axis(5L)",
        "svg('e.svg'); plot.new(); box(which = 'bad')",
        "svg('e.svg'); plot.new(); legend('topright')",
        "svg('e.svg'); plot.new(); strwidth('a', units = 'cm')",
    ] {
        assert_r_err(bad, bad)?;
    }
    Ok(())
}

/// Exercises statistical & multi-panel charts (`hist`, `boxplot*`, `barplot`, `pie`, `image`, `contour`,
/// `filled.contour`, `plot.formula`, `plot.lm`, `curve`, `qq*`, `pairs`, `matplot*`, `dotchart`, `stripchart`,
/// `layout`, `layout.show`, `split.screen`/`screen`/`erase.screen`/`close.screen`).
#[test]
#[allow(clippy::too_many_lines)]
fn base_graphics_statistical_and_multipanel_charts_cover_all_branches() -> RookResult<()> {
    let _ = assert_r_true(
        r#"
        pdf("stats_charts.pdf", width = 8, height = 7)

        # 1. hist across Sturges, FD, Scott, scalar count, custom non-equidistant breaks, right=FALSE, plot=FALSE, constant
        x_norm <- c(1.2, 2.3, 2.5, 3.1, 3.4, 3.8, 4.0, 4.2, 5.1, 6.4)
        h1 <- hist(x_norm)
        h_fd <- hist(x_norm, breaks = "FD", probability = TRUE, right = FALSE, col = "skyblue")
        h_sc <- hist(x_norm, breaks = "Scott", freq = TRUE)
        h_k <- hist(x_norm, breaks = 4L, xlim = c(0, 8), ylim = c(0, 6))
        h_neq <- hist(x_norm, breaks = c(0, 2.5, 4.0, 7.0), plot = FALSE)
        h_const <- hist(c(5, 5, 5), plot = FALSE)

        # 2. boxplot, boxplot.default, boxplot.formula, S3 custom method
        bp_vec <- boxplot(c(1, 2, 3, 4, 20), c(2, 3, 4, 5, -10), names = c("G1", "G2"))
        bp_mat <- boxplot(matrix(1:12, nrow = 4L, ncol = 3L), horizontal = TRUE, range = 0)
        bp_lst <- boxplot(list(a = c(1, 2, 3), b = numeric(0)), plot = FALSE)
        df_bp <- data.frame(y = c(1, 2, 3, 5, 6, 7), g = factor(c("A", "A", "A", "B", "B", "B")))
        bp_fml <- boxplot(y ~ g, data = df_bp, main = "Formula Box")
        bp_fml_tag <- boxplot(formula = y ~ g, data = df_bp)
        boxplot.my_bp <- function(x, ...) "custom_bp"
        bp_s3 <- boxplot(structure(1:3, class = "my_bp"))

        # 3. barplot (vector, negative, stacked matrix, beside matrix, horiz) & pie
        bm1 <- barplot(c(A = 3, B = -2, C = 5), col = c("red", "blue", "green"), main = "Bars")
        m_bar <- matrix(c(2, 3, 4, 5), nrow = 2L, ncol = 2L, dimnames = list(c("R1", "R2"), c("C1", "C2")))
        bm2 <- barplot(m_bar, beside = FALSE, horiz = TRUE)
        bm3 <- barplot(m_bar, beside = TRUE, xlim = c(0, 8), ylim = c(0, 7))
        pie(c(North = 30, South = 45, West = 25), main = "Pie")
        pie(c(10, 20, 30), clockwise = TRUE)

        # 4. image, contour, filled.contour (including 2x2 saddle hitting Marching Squares masks 5 & 10)
        z_surf <- outer(seq(-2, 2, length.out = 6L), seq(-2, 2, length.out = 6L), function(a, b) a^2 - b^2)
        image(z_surf, main = "Surface")
        image(0:2, 0:2, matrix(c(1, 2, 3, 4), 2L, 2L), zlim = c(0, 5))
        image(matrix(1, 1L, 1L))
        contour(z_surf, nlevels = 6L, main = "Contour")
        contour(1:2, 1:2, matrix(c(1, 0, 0, 1), 2L, 2L), levels = 0.5, add = FALSE)
        contour(1:2, 1:2, matrix(c(0, 1, 1, 0), 2L, 2L), levels = 0.5, add = TRUE)
        filled.contour(z_surf, nlevels = 8L, main = "Filled")

        # 5. plot S3 generic, plot.formula (numeric & factor), plot.lm, curve (NSE, fn, add, closure), qq*, pairs, matplot*, dotchart, stripchart
        plot.my_pt <- function(x, ...) "custom_plot"
        p_s3 <- plot(structure(1:3, class = "my_pt"))
        df_num <- data.frame(x = 1:6, y = c(2, 4, 3, 7, 6, 9))
        plot(y ~ x, data = df_num)
        plot(y ~ g, data = df_bp)
        m_lm <- lm(y ~ x, data = df_num)
        plot(m_lm, which = 1:2)

        cv1 <- curve(x^2 + 1, from = -2, to = 2, n = 15L)
        cv2 <- curve(sin, add = TRUE, n = 15L, col = "red")
        run_curve_fn <- function() curve(x * 3, 0, 2, n = 9L)
        cv3 <- run_curve_fn()

        qn1 <- qqnorm(c(1, 2, 3, 4, 5, 6))
        qqline(c(1, 2, 3, 4, 5, 6), col = "red")
        qn2 <- qqnorm(1:15, plot.it = FALSE)
        qp1 <- qqplot(1:8, c(2, 3, 5, 7, 8, 9), plot.it = TRUE)
        qp2 <- qqplot(1, 2, plot.it = FALSE)

        pairs(df_num, labels = c("X", "Y"))
        pairs(matrix(1:18, nrow = 6L, ncol = 3L))
        matplot(matrix(1:12, nrow = 4L, ncol = 3L), type = "b")
        matlines(1:4, matrix(2:9, nrow = 4L, ncol = 2L))
        matpoints(1:4, matrix(1:8, nrow = 4L, ncol = 2L))

        dotchart(c(A = 2.5, B = 4.0, C = 1.8), main = "Dots", xlab = "Val")
        stripchart(list(g1 = c(1, 1, 2, 3), g2 = c(2, 4, 5)), method = "stack", vertical = TRUE)
        stripchart(c(1, 2, 3, 4), method = "jitter", jitter = 0.15)
        stripchart(c(1, 2, 3), method = "overplot")

        # 6. layout, layout.show, split.screen, screen, erase.screen, close.screen
        n_pan <- layout(matrix(c(1L, 1L, 2L, 3L), nrow = 2L, ncol = 2L, byrow = TRUE),
                        widths = c(1, 2), heights = c(1, 1))
        layout.show(2L)
        sc_ids <- split.screen(c(2L, 2L))
        sc_sub <- split.screen(matrix(c(0, 0.5, 0.5, 1, 0, 1, 0, 1), nrow = 2L, ncol = 4L))
        screen(2L)
        plot(1:3, 1:3)
        erase.screen(2L)
        rem_sc <- close.screen(1L)
        all_cl <- close.screen(all.screens = TRUE)

        dev.off()
        inherits(h1, "histogram") && !h_neq$equidist && length(h_const$counts) >= 1L &&
            ncol(bp_vec$stats) == 2L && ncol(bp_mat$stats) == 3L && ncol(bp_lst$stats) == 2L &&
            ncol(bp_fml$stats) == 2L && bp_s3 == "custom_bp" && p_s3 == "custom_plot" &&
            length(bm1) == 3L && length(bm2) == 2L && all(dim(bm3) == c(2L, 2L)) &&
            length(cv1$x) == 15L && length(cv2$y) == 15L && length(cv3$x) == 9L &&
            length(qn1$x) == 6L && length(qn2$x) == 15L && length(qp1$x) == 6L && length(qp2$x) == 1L &&
            n_pan == 3L && length(sc_ids) == 4L && length(sc_sub) == 2L && length(rem_sc) > 0L && !all_cl
        "#,
        "statistical & multipanel charts",
    )?;

    for bad in [
        "hist(numeric(0))",
        "hist(1:5, breaks = 'BadAlg')",
        "hist(1:5, breaks = c(3, 2, 1))",
        "hist(1:10, breaks = c(2, 5, 8))",
        "barplot(numeric(0))",
        "pie(c(1, -2, 3))",
        "image(1:4)",
        "contour(matrix(1, 1L, 1L))",
        "plot.lm(list())",
        "curve(1, 0, 1, n = 5L)",
        "qqnorm(numeric(0))",
        "qqline(1)",
        "qqplot(numeric(0), 1:3)",
        "pairs(matrix(1:4, 4L, 1L))",
        "matplot(1:3, 1:4)",
        "dotchart(numeric(0))",
        "layout(matrix(0L, 2L, 2L))",
        "split.screen(c(0L, 2L))",
        "split.screen(c(1L, 2L)); screen(9L)",
    ] {
        assert_r_err(bad, bad)?;
    }
    Ok(())
}

/// Exercises `grid::` (`unit`, `unit.c`, `convert*`, `gpar`, `get.gpar`, `grid.layout`, `viewport`,
/// `pushViewport`/`popViewport`/`upViewport`/`downViewport`/`seekViewport`, `grob`/`gTree`/`gList`,
/// and all 20 `*Grob` + `grid.*` primitives) across SVG, PDF, and PNG backends.
#[test]
#[allow(clippy::too_many_lines)]
fn grid_units_gpar_viewports_and_grobs_cover_all_branches() -> RookResult<()> {
    let _ = assert_r_true(
        r#"
        library(grid)
        png("grid_scene.png", width = 320, height = 240)
        grid.newpage()

        # 1. unit, unit.c, and convertX / convertY / convertWidth / convertHeight across all 11 units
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

        # 2. gpar, get.gpar, grid.layout, viewport, push/up/down/seek/pop/current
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
        pushViewport(vp_outer)
        pushViewport(vp_inner)
        cur_in <- current.viewport()
        cur_tr <- current.vpTree()
        upViewport(1L)
        downViewport("inner")
        upViewport(0L)
        seekViewport("inner")
        seekViewport("ROOT")
        downViewport("outer")

        # 3. All *Grob constructors, gList, gTree, grid.draw, and grid.* immediate primitives
        g_custom <- grob(x = 1, cl = "myGrob")
        g_pts <- pointsGrob(c(2, 5, 8), c(2, 6, 8), pch = c(1L, 19L, 21L), gp = gp1)
        g_lns <- linesGrob(c(0.1, 0.5, 0.9), c(0.2, 0.8, 0.4), gp = gp2)
        g_seg <- segmentsGrob(0.1, 0.1, 0.9, 0.9, gp = gp1)
        g_rct <- rectGrob(0.5, 0.5, 0.4, 0.3, just = c("right", "top"), hjust = 0.5, vjust = 0.5, gp = gp1)
        g_cir <- circleGrob(0.5, 0.5, r = 0.2, gp = gp1)
        g_pol <- polygonGrob(c(0.1, 0.4, 0.25, 0.6, 0.9, 0.75),
                             c(0.1, 0.1, 0.4, 0.6, 0.6, 0.9),
                             id = c(1L, 1L, 1L, 2L, 2L, 2L), gp = gp1)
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
        grid.draw(NULL)
        grid.draw(tree)

        grid.points(c(3, 7), c(4, 6))
        grid.lines(c(0.2, 0.8), c(0.3, 0.7))
        grid.segments(0.2, 0.8, 0.8, 0.2)
        grid.rect(width = 0.2, height = 0.2, gp = gpar(fill = "tomato"))
        grid.circle(r = 0.1, gp = gpar(fill = "skyblue"))
        grid.polygon(c(0.2, 0.4, 0.3), c(0.2, 0.2, 0.4))
        grid.text("Grid Hello", x = 0.5, y = 0.9, gp = gpar(fontface = "italic"))
        grid.raster(ras, width = 0.15, height = 0.15)
        grid.xaxis(main = FALSE)
        grid.yaxis(main = TRUE)
        grid.rect(draw = FALSE)

        popViewport(0L)
        dev.off()

        inherits(uc, "unit") && length(uc) == 5L && inherits(cy_u, "unit") && inherits(ch_u, "unit") &&
            is.numeric(cx_v) && is.numeric(cw_v) && inherits(gg_all, "gpar") && length(gg_sub) == 2L &&
            cur_in$name == "inner" && inherits(cur_tr, "viewport") &&
            inherits(tree, "gTree") && file.exists("grid_scene.png")
        "#,
        "grid viewport & grob tree",
    )?;

    for bad in [
        "library(grid); unit(numeric(0), 'npc')",
        "library(grid); unit(1, 'badunit')",
        "library(grid); viewport(xscale = c(2, 2))",
        "library(grid); viewport(yscale = c(5, 5))",
        "library(grid); svg('g.svg'); grid.newpage(); popViewport(1L)",
        "library(grid); svg('g.svg'); grid.newpage(); upViewport(1L)",
        "library(grid); svg('g.svg'); grid.newpage(); downViewport('missing_vp')",
    ] {
        assert_r_err(bad, bad)?;
    }
    Ok(())
}

/// Exercises remaining edge branches across `grDevices::`, `graphics::`, `grid::`, and shadowed `curve` NSE.
#[test]
#[allow(clippy::too_many_lines)]
fn exhaust_remaining_graphics_and_grid_branches() -> RookResult<()> {
    let mut sess = assert_r_true(
        r#"
        # 1. Shadowed `curve` NSE branches in `vm.rs` + evaluated `do.call(curve, ...)`
        ok_shadow1 <- local({ curve <- function(x) x + 1L; curve(5L) == 6L })
        ok_shadow2 <- local({ curve <- sin; curve(0) == 0 })

        # 2. Active multi-device + live WasmCanvas snapshot before dev.off()
        svg("bg_dev.svg")
        wasmCanvasDevice(width = 4, height = 3)
        plot(1:3)

        # 3. Color/palette/empty-vector & 1D raster edge paths
        c_f <- colors(distinct = FALSE)
        c_t <- colours(distinct = TRUE)
        hc_noa <- hcl.colors(3L, alpha = NULL)
        pc_a <- palette.colors(3L, alpha = 0.5)
        palette(c("red", "blue"))
        palette("Okabe-Ito")
        e1 <- c(
            length(rgb(numeric(0), 1, 1)),
            length(rgb(1, numeric(0), 1)),
            length(rgb(1, 1, numeric(0))),
            length(rgb(1, 1, 1, alpha = numeric(0))),
            length(gray(0.5, alpha = numeric(0))),
            length(hsv(1, numeric(0), 1)),
            length(hsv(1, 1, numeric(0))),
            length(hsv(1, 1, 1, alpha = numeric(0))),
            length(hcl(1, numeric(0), 50)),
            length(hcl(1, 30, numeric(0))),
            length(hcl(1, 30, 50, alpha = numeric(0)))
        )
        rgb_m <- rgb(matrix(c(0.1, 0.2, 0.3, 0.4, 0.5, 0.6), 2L, 3L), alpha = c(0.5, 0.8))
        ras1d <- as.raster(c("red", "blue"))

        # 4. Log axes, degenerate limits, inverted plot.window + asp, empty style vectors, plotmath flattening
        plot.default(c(1, 10), c(1, 10), log = "xy", type = "h")
        points(c(-1, 2, NA), c(-1, NA, 2), pch = c(1L, 1L, NA_integer_), col = integer(0), lty = integer(0))
        abline(a = 0, b = 1, lwd = 1.5)
        grid()
        grid(nx = 3L, ny = 3L)

        plot.default(c(1e-6, 1e7), c(5, 5), cex = 1.2, lwd = 1.5,
                     col = character(0), lty = character(0), pch = integer(0),
                     main = "Sci", col.main = "navy", cex.main = 1.1, font.main = 2L, col.lab = "black", cex.lab = 1.0)
        plot.default(c(0, 0), c(0, 0))
        plot.default(c(5, 5), c(5, 5), log = "xy")
        plot.default(c(-2, -1), c(-2, -1))
        plot.window(c(10, 0), c(10, 0), asp = 2.0)
        plot.window(c(0, 10), c(0, 10), asp = 0.05)
        plot.window(c(3, 3), c(4, 4))

        rasterImage(c("red", NA), 1, 1, 2, 2)
        segments(c(1, NA), c(1, 2), c(2, 3), c(2, NA), lwd = 1.5)
        segments(1, numeric(0), 2, 2)
        segments(1, 1, numeric(0), 2)
        segments(1, 1, 2, numeric(0))
        rect(c(1, NA), c(1, 2), c(2, 3), c(2, NA))
        rect(1, numeric(0), 2, 2)
        rect(1, 1, numeric(0), 2)
        rect(1, 1, 2, numeric(0))

        for (sd in 1:4) mtext("auto_at", side = sd, at = NA)
        title(main = "TM", sub = "TS", xlab = "TX", ylab = "TY", font.main = 2L, col.main = "darkred")
        text(c(2, NA), c(2, 3), labels = expression(
            over(a, b),
            bold(x^2 + y[1] + frac(a, b) + sqrt(c) + hat(d)),
            Sigma(x),
            -x
        ))
        text(2, 2, labels = as.call(list(quote(`(`), quote(a + b))))
        text(2, 2, labels = as.call(list(1L, 2L)))

        par(las = 0L); for (sd in 1:4) axis(sd)
        par(las = 3L); for (sd in 1:4) axis(sd)
        par(bty = "n"); box()
        par(bg = "transparent")
        legend("top", "TransparentBg")

        # 5. Statistical/multipanel edge paths
        hist(1:20, breaks = "Sturges")
        hist(1:10, breaks = 2L)
        hist(c(1, 50), breaks = 7L)
        boxplot.default(list(c(1, 2, 2, 2, 3, 50), 2:6), horizontal = TRUE)
        boxplot.default(c(5, 5, 5))
        barplot(matrix(c(-2, 3, -1, 4), 2L, 2L), beside = FALSE, col = c("red", "blue"))
        barplot(c(0, 0))
        pie(c(2, 3), col = c("red", "blue"))
        image(matrix(c(1, NA, -5, 10), 2L, 2L), zlim = c(0, 5), col = c("black", "white"))
        contour(matrix(c(1, NA, 2, 3, 4, 5, 6, 7, 8), 3L, 3L), lty = "blank")
        filled.contour(matrix(1:9, 3L, 3L), col = c("white", "blue", "red"))

        layout(c(1L, 2L), widths = 1, heights = c(1, 2))
        split.screen(c(1L, 2L))
        erase.screen()
        close.screen(1L)
        close.screen(1:5)
        scr_empty <- screen()

        df_cat <- data.frame(y = c(1, 2, 4, 5), grp = factor(c("a", "a", "b", "b")))
        plot.formula(y ~ grp, data = df_cat, main = "CatF")
        plot.formula(y ~ x, data = data.frame(x = 1:4, y = 2:5), main = "NumF", xlab = "X", ylab = "Y")
        fit_m <- lm(y ~ x, data = data.frame(x = 1:6, y = c(2, 4, 5, 4, 6, 8)))
        plot(fit_m)
        Axis(1:5, at = c(1, 3), side = 1L, labels = c("a", "b"))
        do.call(curve, list(sin, 0, 1, n = 5L))
        qqnorm(1:6, col = "red")
        qqplot(1:5, 2:6, xlab = "QX", ylab = "QY", plot.it = FALSE)
        pairs(list(1:4, 2:5))
        pairs(matrix(1:12, 4L, 3L, dimnames = list(NULL, c("A", "B", "C"))))
        matplot(1:4, cbind(1:4, 2:5), xlim = c(0, 5), ylim = c(0, 6), col = c("red", "blue"), lty = 1:2, main = "MP")
        matplot(cbind(1:4, 2:5))
        dotchart(c(a = 1, b = 2, c = 3), main = "DC")
        stripchart(list(c(1, 1, 2), c(2, 3)), method = "stack", vertical = TRUE)

        # 6. Fresh-device grid pushViewport / grid.draw + grob vp + fontface variants
        library(grid)
        svg("fresh_vp.svg")
        pushViewport(viewport(name = "v1"))
        upViewport(1L)
        pushViewport(viewport(name = "v2"))
        dev.off()

        svg("fresh_draw.svg")
        grid.draw(rectGrob(vp = viewport(width = 0.5), gp = gpar(fontface = "bold")))
        grid.draw(textGrob("sym", gp = gpar(fontface = "symbol")))
        grid.draw(textGrob("pl", gp = gpar(fontface = "plain")))
        grid.text(character(0))
        pointsGrob(x = 1, 2)
        dev.off()

        # 7. Remaining micro-branches (`opt_bool`/`opt_str` NA, `xpd=TRUE`, `par(usr=5e-16)`, all-NA data, `norm>7` hist, etc.)
        svg("micro_edges.svg", bg = "white")
        plot.default(1:2, axes = NA, ann = logical(0), type = NA_character_)
        par(xpd = TRUE); points(2, 2, pch = NA_integer_); par(xpd = FALSE)
        lines(c(1, NA, 3, 4), c(1, NA, 3, 4), lty = NA_character_)
        polygon(c(1, 2, NA, 3, 4, 5), c(1, 2, NA, 3, 3, 5))
        box(bty = "N")
        par(usr = c(0, 5e-16, 0, 1)); axis(1L)
        plot.default(c(NA_real_, NA_real_))
        plot.default(c(-1, -2), c(-1, -2), log = "xy")
        plot.default(c(1, 10), c(1, 10), log = "xy")
        par(las = 1L); for (sd in 1:4) axis(sd, at = c(-1, 2))
        par(las = integer(0))
        hist(c(0, 75), breaks = 1L)
        boxplot.default(c(NA_real_, NA_real_))
        barplot(c(1, NA, 3))
        contour(matrix(c(1, NA, 2, 3, 4, 5, 6, 7, 8), 3L, 3L))
        layout(matrix(1:2, 2L, 1L))
        split.screen(c(1L, 2L))
        erase.screen()
        close.screen(all.screens = TRUE)
        plot.formula(y ~ grp, data = data.frame(y = 1:4, grp = c("a", "a", "b", "b")))
        do.call(curve, list(from = 0, to = 1, n = 4L, expr = sin))
        dev.off()

        wasmCanvasDevice(width = 3, height = 3)

        ok_shadow1 && ok_shadow2 && all(e1 == 0L) && length(c_f) > length(c_t) &&
            length(hc_noa) == 3L && length(pc_a) == 3L && length(rgb_m) == 2L &&
            is.raster(ras1d) && identical(scr_empty, FALSE)
        "#,
        "exhaust remaining graphics & grid branches",
    )?;
    // Active WasmCanvas device with no page yet (`current_page` is `None`), then after `plot(1:3)`!
    ensure(
        sess.take_wasm_canvas_stream().is_empty(),
        "empty WasmCanvas snapshot before page creation",
    )?;
    let mut sess_live = assert_r_true(
        r"
        wasmCanvasDevice(width = 3, height = 3)
        plot(1:3)
        TRUE
        ",
        "draw page on active WasmCanvas",
    )?;
    ensure(
        !sess_live.take_wasm_canvas_stream().is_empty(),
        "live active WasmCanvas page snapshot",
    )?;

    let _ = assert_r_true(
        r#"
        library(grid)
        svg("multi_a.svg")
        svg("multi_b.svg")
        par(col = "red")
        par(list("col"))
        par(structure(list("blue", "green"), names = c("col", NA)))
        layout(matrix(1:2, 1L, 2L))
        split.screen(c(1L, 2L))
        split.screen(array(1L, c(2L, 1L, 1L)))
        split.screen(matrix(c(1, 2), 1L, 2L))
        erase.screen(0L)
        erase.screen(99L)
        close.screen(1L)
        close.screen(1:10)
        split.screen(c(1L, 2L))
        close.screen(all.screens = TRUE)

        palette(NA_character_)
        palette("red")
        palette("R4")
        rgb(0.5, NULL, 0.5)
        rgb(0.5)
        rgb(array(0.5, c(1L, 1L, 3L)))
        rgb(matrix(0.5, 2L, 2L))
        png("res_na.png", res = NA)
        dev.off()

        plot.new()
        plot.window(c(1, 10), c(1, 10), log = "y", asp = 1)
        plot.window(c(0, 10), c(0, 10), asp = -1)
        plot.window(c(0, 100), c(10, 0), asp = 1)

        plot(list(1:3))
        plot(array(1:8, c(2L, 2L, 2L)))
        plot(matrix(1:3, 3L, 1L))
        plot(c(1, NA, 3), c(1, 2, NA), type = "l")
        plot(1:3, type = "h", lty = "blank")
        plot(c(NA, 2, 3), c(1, NA, 3), type = "h")
        plot(1:3, axes = FALSE, frame.plot = FALSE, ann = FALSE)
        arrows(0, 0, 1, 1, length = 0)
        arrows(1, 1, 1, 1)

        plot(c(1, 10), c(1, 10), log = "xy")
        abline(h = -1)
        abline(v = -1)
        abline(reg = list(1))
        abline(reg = list(other = 1))
        abline(reg = list(coefficients = 1))
        abline(coef = 1)
        abline(a = 1)
        abline(a = NA, b = 1)
        abline(a = 1, b = NA)
        abline(h = 5, lty = "blank")
        par(usr = c(0, 800, 0, 800))
        grid(nx = 2L, ny = 2L)

        plot(1:5)
        polygon(c(1, 2, 3), c(1, NA, 3))
        text(1, 1, list("a"))
        text(1, 1, expression(-x, +y))
        text(1, 1, "a", adj = numeric(0))
        text(1, 1, "a", adj = 0.5)
        axis(1, tick = FALSE, labels = FALSE)
        axis(2, tick = FALSE, labels = FALSE)
        axis(3, tick = FALSE, labels = FALSE)
        axis(4, tick = FALSE, labels = FALSE)
        axis(1, at = numeric(0), tick = TRUE)
        legend("topright", "A", lty = "blank")
        legend(1, 2, "B")
        legend("topright", NULL, "C")

        hist(c(0, 5, 10), breaks = c(0, 5, 10), right = FALSE, axes = FALSE)
        boxplot(array(1:8, c(2L, 2L, 2L)))
        boxplot(1:3, 4:6, names = c(NA, "B", "Extra"))
        barplot(array(1:8, c(2L, 2L, 2L)), plot = FALSE)
        barplot(1:3, axes = FALSE)
        pie(1:3, labels = "only_one")
        image(matrix(1:4, 2L, 2L), axes = FALSE)
        image(matrix(1:4, 2L, 2L), add = TRUE)
        contour(matrix(1:4, 2L, 2L), axes = FALSE)
        contour(matrix(1:4, 2L, 2L), add = TRUE)

        svg("pop_nopage.svg")
        popViewport(0L)
        dev.off()

        grid.newpage()
        pushViewport(structure(list(name = "noclip_vp"), class = "viewport"))
        current.viewport()
        popViewport()
        pushViewport(viewport(name = "sib_a"))
        pushViewport(viewport(name = "sib_a_child"))
        upViewport(0L)
        pushViewport(viewport(name = "sib_b"))
        upViewport(0L)
        downViewport("sib_b")
        seekViewport("ROOT")

        gpar(1)
        gList(NULL, rectGrob(custom_attr = 42L))
        grob(1, cl = character(0))
        grob(name = "plain_grob")
        grid.draw(structure(1L, class = "gList"))
        grid.draw(structure(1L, class = "grob"))
        grid.draw(gTree())
        grid.draw(gTree(children = gList(rectGrob()), vp = viewport()))
        grid.rect(just = numeric(0), hjust = "bad", vjust = "bad")
        grid.rect(just = 0.2)
        grid.rect(just = c(0.2, 0.8))
        grid.lines(x = 1:2, y = 1:2)
        grid.lines(x = c(NA, 0.5), y = c(0.5, NA))
        grid.lines(x = c(0.1, 0.9), y = c(0.1, 0.9), gp = gpar(lty = "blank"))
        grid.segments(gp = gpar(lty = "blank"))
        grid.polygon(x = c(0.1, 0.2), y = c(0.1, 0.2), id = c(1L, 1L, 1L))
        grid.xaxis(label = FALSE)
        grid.yaxis(main = TRUE, label = TRUE)
        grid.yaxis(main = FALSE, label = TRUE)
        grid.yaxis(main = FALSE, label = FALSE)

        plot(structure(1:3, class = "unknown_plot_cls"))
        local({ y <- 1:3; x <- 4:6; plot.formula(y ~ x) })
        Axis(side = 1L)
        Axis(structure(1:3, class = "unknown_axis_cls"), side = 1L)
        boxplot(structure(1:3, class = "unknown_bx_cls"))
        local({
            y <- 1:4
            g <- structure(c(NA_integer_, 0L, 9L, 1L), levels = "a", class = "factor")
            boxplot.formula(y ~ g)
        })
        curve(x^2, xlab = "CustomX")
        pairs(cbind(1:3, 2:4), labels = c(NA, "B", "Extra"))
        matplot(array(1:8, c(2L, 2L, 2L)), 1:8)
        dotchart(1:3)
        graphics.off()
        TRUE
        "#,
        "cover all remaining base & grid edge branches",
    )?;

    for bad in [
        "graphics.off(); plot.window(c(0, 1), c(0, 1))",
        "graphics.off(); points(1, 1)",
        "graphics.off(); segments(0, 0, 1, 1)",
        "graphics.off(); abline(0, 1)",
        "graphics.off(); rect(0, 0, 1, 1)",
        "graphics.off(); polygon(1:3, 1:3)",
        "graphics.off(); text(1, 1, 'a')",
        "graphics.off(); mtext('a')",
        "graphics.off(); title('a')",
        "graphics.off(); axis(1)",
        "graphics.off(); box()",
        "graphics.off(); grid()",
        "graphics.off(); legend('top', 'a')",
        "graphics.off(); rasterImage(matrix('red', 1L, 1L), 0, 0, 1, 1)",
        "graphics.off(); qqline(1:5)",
        "graphics.off(); recordPlot()",
        "rgb(new.env())",
        "plot(1:3, col = 'notacolor')",
        "plot(1:3, lty = 'badlty')",
        "plot(1:3, xlim = 1)",
        "par(list(col = 'notacolor'))",
        "svg('e.svg'); plot.new(); plot.window(c(-1, 2), c(1, 2), log = 'x')",
        "svg('e.svg'); plot.new(); plot.window(c(1, 2), c(-1, 2), log = 'y')",
        "svg('e.svg'); plot(1:3); axis(NA)",
        "svg('e.svg'); plot(1:3); box(which = 'bad')",
        "svg('e.svg'); plot(1:3); legend()",
        "split.screen()",
        "split.screen(c(0L, 0L))",
        "split.screen(c(1L, 2L)); screen(0L)",
        "plot.formula()",
        "plot.formula(~ x, data = data.frame(x = 1:3))",
        "plot.lm(list(fitted.values = 1:3))",
        "boxplot.formula()",
        "boxplot.formula(~ g, data = data.frame(g = 1:3))",
        "do.call(curve, list())",
        "curve(function(x) 1, 0, 1, n = 5L)",
        "qqplot(1:3, numeric(0))",
        "matplot(1:3, numeric(0))",
        "png('b.png', width = 100, height = 0)",
        "png('b.png', width = 99999, height = 100)",
        "png('b.png', width = NA, height = 100, res = -1)",
        "svg('/no_such_dir_xyz/bad.svg'); plot(1:2); dev.off()",
        "tryCatch(plot(c('1', 'bad')), warning = function(w) stop('w1'))",
        "tryCatch(plot.default(c('1', 'bad')), warning = function(w) stop('w2'))",
        "tryCatch(curve(x, from = 'bad', to = 1), warning = function(w) stop('w3'))",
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
        "png('a.png', 100, 100, 'px', 12, 'badbg')",
        "wasmCanvasDevice(width = -1)",
        "wasmCanvasDevice(7, 7, 12, 'badbg')",
        "par(mar = 1:2)",
        "par(mgp = 1:2)",
        "par(list(lty = 'badlty'))",
        "svg('p.svg'); plot.new(); par(plt = c(0.9, 0.1, 0.1, 0.9)); points(1, 1)",
        "svg('p.svg'); par(plt = c(0.9, 0.1, 0.1, 0.9)); strwidth('a')",
        "plot.default(1:3, 1:3, 'p', c(1, NA))",
        "plot.default(1:3, 1:3, 'p', c(0, 1), c(1, NA))",
        "plot.default(1:3, 1:3, log = 'x', xlim = c(-1, 2))",
        "hist(1:5, breaks = numeric(0))",
        "hist(1:5, breaks = c(0, 3))",
        "pie(numeric(0))",
        "pie(c(1, NA))",
        "image(matrix(numeric(0), 0L, 2L))",
        "image(matrix(numeric(0), 2L, 0L))",
        "image(matrix(1:4, 2L, 2L), zlim = 1)",
        "contour(matrix(1:2, 2L, 1L))",
        "library(grid); graphics.off(); popViewport()",
        "library(grid); graphics.off(); upViewport()",
        "library(grid); graphics.off(); downViewport('a')",
        "library(grid); unit(1, character(0))",
        "library(grid); convertX(1, 'badunit')",
        "library(grid); grid.draw(linesGrob(gp = gpar(lineend = 'bad')))",
        "library(grid); grid.draw(linesGrob(gp = gpar(linejoin = 'bad')))",
        "pdf('a.pdf', 7, 7, TRUE, 't', '', '1.4', 'special', 'badbg')",
        "pdf('a.pdf', 7, 7, TRUE, '', 't', 'special', 'black', 'badbg')",
        "svg('nopage.svg'); points(1, 1)",
        "svg('w.svg'); plot.new(); plot.window(c(0, 1), 1)",
        "svg('r.svg'); plot(1:2); rasterImage(matrix(2.0, 2L, 2L), 0, 0, 1, 1)",
        "graphics.off(); image(matrix(1:4, 2L, 2L), add = TRUE)",
        "graphics.off(); contour(matrix(1:4, 2L, 2L), add = TRUE)",
        "contour(array(1, c(1L, 1L, 1L)))",
        "split.screen(c(1L, 0L))",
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
        "pdf('a.pdf', bg = 'badbg')",
        "Axis()",
        "f_boom <- function(x) stop('boom_fn'); curve(f_boom)",
        "plot(1:3, 1:3, 'p', 1)",
        "plot.formula(123)",
        "plot.formula(no_such_y_123 ~ no_such_x_123)",
        "plot.formula(x ~ 1, data = data.frame(x = 1:3))",
        "plot.lm(list(fitted.values = numeric(0), residuals = numeric(0)), which = 2L)",
        "plot.lm(list(fitted.values = 1, residuals = 1), which = 2L)",
        "boxplot.formula(123)",
        "boxplot.formula(no_such_y_123 ~ no_such_g_123)",
        "boxplot.formula(y ~ 1, data = data.frame(y = 1:3))",
        "curve(no_such_fn_symbol_123)",
        "curve(x^2, from = stop('boom_from'))",
        "curve(function(x) stop('boom_fn'))",
        "graphics.off(); curve(x^2, add = TRUE)",
        "curve(x^2, xlim = 1)",
        "qqnorm(1:5, ylim = 1)",
        "pairs(1:4)",
        "pairs(array(1:8, c(2L, 2L, 2L)))",
        "matplot(numeric(0), numeric(0))",
        "graphics.off(); matlines(1:3, 1:3)",
        "filled.contour(array(1, c(1L, 1L, 1L)))",
        "filled.contour(matrix(1, 1L, 1L))",
    ] {
        assert_r_err(bad, bad)?;
    }
    Ok(())
}
