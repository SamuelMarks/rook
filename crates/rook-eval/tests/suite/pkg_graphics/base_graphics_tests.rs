// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100%-branch integration tests for Base `graphics::` core primitives, `par`, `plotmath`,
//! statistical/multipanel charts, shadowed `curve` NSE, and Base `graphics::` error diagnostics.

use super::{assert_fresh_r_errs, assert_script_true};
use rook_error::RookResult;

/// Verifies `par`, `plot.default`, `plot.window`, `points`, `lines`, `segments`, `arrows`, `abline`, `rect`, `polygon`, `polypath`, `box`, and `grid`.
///
/// # Returns
/// `Ok(())` when all core shape, coordinate-window, and `par` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_par_plot_points_and_shapes() -> RookResult<()> {
    let _ = assert_script_true(
        r##"
        svg("core_shapes.svg", width = 8, height = 6)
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

        for (tp in c("p", "l", "b", "o", "h", "s", "S", "n")) {
            plot.default(c(1, 2, NA, 4, 5), c(2, 5, NA, 3, 6), type = tp, main = "T", sub = "S")
        }
        plot.default(cbind(1:4, c(2, 4, 3, 5)), asp = 1.0)
        plot.default(list(x = c(1, 10, 100), y = c(2, 20, 200)), log = "xy", asp = 0.5)
        plot.window(c(1, 100), c(1, 50), log = "xy")

        plot.default(1:27, 1:27, type = "n", xlim = c(0, 28), ylim = c(0, 28))
        points(1:26, 1:26, pch = 0:25, col = 1:8, bg = "gold", cex = 1.1, lwd = 1.2)
        points(27, 27, pch = "*", col = TRUE)
        lines(c(1, 10, 20), c(2, 15, 12), lty = 2L, lwd = 1.5, col = "tomato")
        segments(c(1, 5), c(1, 5), c(4, 9), c(4, 9), col = c("blue", NA), lty = c("solid", "blank"))
        segments(2, 3); segments(numeric(0), numeric(0))
        arrows(2, 2, 10, 12, length = 0.15, angle = 25, code = 1L)
        arrows(2, 4, 10, 14, length = 0.15, angle = 25, code = 2L)
        arrows(2, 6, 10, 16, length = 0.15, angle = 25, code = 3L)

        fit_lin <- lm(y ~ x, data = data.frame(x = 1:5, y = c(2, 4, 5, 4, 6)))
        abline(h = c(5, 10), v = c(8, 16), col = "gray60", lty = "dotted")
        abline(a = 1, b = 0.5, col = "red"); abline(c(2, 0.3), col = "green")
        abline(coef = c(3, 0.2), col = "purple"); abline(reg = fit_lin, col = "orange"); abline(fit_lin, col = "brown")

        rect(1, 1, 5, 4, col = "#33669940", border = "navy", lty = 1L, lwd = 1.2)
        rect(numeric(0), 1, 2, 2)
        polygon(c(6, 9, 8, NA, 10, 13, 12), c(1, 1, 4, NA, 1, 1, 4), col = c("pink", "cyan"))
        polygon(c(1, 2), c(1, 2))
        polypath(c(14, 20, 20, 14, NA, 16, 18, 18, 16), c(1, 1, 6, 6, NA, 2, 2, 4, 4), col = "gold", border = "black", rule = "evenodd")
        polypath(c(14, 17, 16), c(8, 8, 11), rule = "winding")

        for (bt in c("o", "l", "7", "c", "u", "]", "n")) { box(which = "plot", bty = bt) }
        box(which = "figure"); box(which = "inner"); box(which = "outer")
        grid(); grid(nx = 4L, ny = 3L); grid(nx = NA, ny = 0L)
        dev.off()
        is.list(p_all) && is.list(p_emp) && length(p_usr) == 4L && length(p_two) == 2L && file.exists("core_shapes.svg")
        "##,
        "base graphics par, plot, points, and shapes",
    )?;
    Ok(())
}

/// Verifies `text`, `plotmath`, `mtext`, `axis`, `Axis`, `legend`, `rasterImage`, `strwidth`, and `strheight`.
///
/// # Returns
/// `Ok(())` when all text, plotmath, axis, legend, and font-metric assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_text_plotmath_axes_legend_and_metrics() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        svg("core_base.svg", width = 8, height = 6)
        plot.default(1:27, 1:27, type = "n", xlim = c(0, 28), ylim = c(0, 28))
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
        is.list(leg_res) && length(sw_u) == 2L && length(sw_i) == 3L && sw_f > 0 &&
            length(sh_u) == 3L && sh_i > 0 && sh_f > 0 && file.exists("core_base.svg")
        "#,
        "base graphics text, plotmath, axes, legend, and metrics",
    )?;
    Ok(())
}

/// Exercises Base `graphics::` core primitives, `par`, `plotmath`, axes, legends, and font metrics.
///
/// # Returns
/// `Ok(())` when all core primitive positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn base_graphics_core_primitives_par_and_plotmath_cover_all_branches() -> RookResult<()> {
    verify_base_par_plot_points_and_shapes()?;
    verify_base_text_plotmath_axes_legend_and_metrics()?;
    assert_fresh_r_errs(&[
        "svg('e.svg'); plot.new(); plot.window(c(1), c(0, 1))",
        "svg('e.svg'); plot.new(); plot.window(c(-1, 5), c(1, 5), log = 'x')",
        "svg('e.svg'); plot.new(); plot.window(c(1, 5), c(0, 5), log = 'y')",
        "svg('e.svg'); plot.new(); polypath(c(0, 1, 1), c(0, 0, 1), rule = 'bad')",
        "svg('e.svg'); plot.new(); axis(5L)",
        "svg('e.svg'); plot.new(); box(which = 'bad')",
        "svg('e.svg'); plot.new(); legend('topright')",
        "svg('e.svg'); plot.new(); strwidth('a', units = 'cm')",
    ])
}

/// Verifies `hist`, `boxplot*`, `barplot`, `pie`, `image`, `contour`, and `filled.contour`.
///
/// # Returns
/// `Ok(())` when all statistical distribution and 2D surface chart checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_hist_boxplot_barplot_pie_and_surfaces() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        pdf("stats_part1.pdf", width = 8, height = 7)
        x_norm <- c(1.2, 2.3, 2.5, 3.1, 3.4, 3.8, 4.0, 4.2, 5.1, 6.4)
        h1 <- hist(x_norm)
        h_fd <- hist(x_norm, breaks = "FD", probability = TRUE, right = FALSE, col = "skyblue")
        h_sc <- hist(x_norm, breaks = "Scott", freq = TRUE)
        h_k <- hist(x_norm, breaks = 4L, xlim = c(0, 8), ylim = c(0, 6))
        h_neq <- hist(x_norm, breaks = c(0, 2.5, 4.0, 7.0), plot = FALSE)
        h_const <- hist(c(5, 5, 5), plot = FALSE)

        bp_vec <- boxplot(c(1, 2, 3, 4, 20), c(2, 3, 4, 5, -10), names = c("G1", "G2"))
        bp_mat <- boxplot(matrix(1:12, nrow = 4L, ncol = 3L), horizontal = TRUE, range = 0)
        bp_lst <- boxplot(list(a = c(1, 2, 3), b = numeric(0)), plot = FALSE)
        df_bp <- data.frame(y = c(1, 2, 3, 5, 6, 7), g = factor(c("A", "A", "A", "B", "B", "B")))
        bp_fml <- boxplot(y ~ g, data = df_bp, main = "Formula Box")
        bp_fml_tag <- boxplot(formula = y ~ g, data = df_bp)
        boxplot.my_bp <- function(x, ...) "custom_bp"
        bp_s3 <- boxplot(structure(1:3, class = "my_bp"))

        bm1 <- barplot(c(A = 3, B = -2, C = 5), col = c("red", "blue", "green"), main = "Bars")
        m_bar <- matrix(c(2, 3, 4, 5), nrow = 2L, ncol = 2L, dimnames = list(c("R1", "R2"), c("C1", "C2")))
        bm2 <- barplot(m_bar, beside = FALSE, horiz = TRUE)
        bm3 <- barplot(m_bar, beside = TRUE, xlim = c(0, 8), ylim = c(0, 7))
        pie(c(North = 30, South = 45, West = 25), main = "Pie")
        pie(c(10, 20, 30), clockwise = TRUE)

        z_surf <- outer(seq(-2, 2, length.out = 6L), seq(-2, 2, length.out = 6L), function(a, b) a^2 - b^2)
        image(z_surf, main = "Surface")
        image(0:2, 0:2, matrix(c(1, 2, 3, 4), 2L, 2L), zlim = c(0, 5))
        image(matrix(1, 1L, 1L))
        contour(z_surf, nlevels = 6L, main = "Contour")
        contour(1:2, 1:2, matrix(c(1, 0, 0, 1), 2L, 2L), levels = 0.5, add = FALSE)
        contour(1:2, 1:2, matrix(c(0, 1, 1, 0), 2L, 2L), levels = 0.5, add = TRUE)
        filled.contour(z_surf, nlevels = 8L, main = "Filled")
        dev.off()

        inherits(h1, "histogram") && inherits(h_fd, "histogram") && inherits(h_sc, "histogram") &&
            inherits(h_k, "histogram") && !h_neq$equidist && length(h_const$counts) >= 1L &&
            ncol(bp_vec$stats) == 2L && ncol(bp_mat$stats) == 3L && ncol(bp_lst$stats) == 2L &&
            ncol(bp_fml$stats) == 2L && ncol(bp_fml_tag$stats) == 2L && bp_s3 == "custom_bp" &&
            length(bm1) == 3L && length(bm2) == 2L && all(dim(bm3) == c(2L, 2L))
        "#,
        "hist, boxplot, barplot, pie, and surface charts",
    )?;
    Ok(())
}

/// Verifies `plot.formula`, `plot.lm`, `curve`, `qq*`, `pairs`, `matplot*`, `dotchart`, `stripchart`, `layout`, and `split.screen`.
///
/// # Returns
/// `Ok(())` when all diagnostic plots and multi-panel screen/layout checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_formula_curve_qq_pairs_matplot_and_screens() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        pdf("stats_charts.pdf", width = 8, height = 7)
        plot.my_pt <- function(x, ...) "custom_plot"
        p_s3 <- plot(structure(1:3, class = "my_pt"))
        df_bp <- data.frame(y = c(1, 2, 3, 5, 6, 7), g = factor(c("A", "A", "A", "B", "B", "B")))
        df_num <- data.frame(x = 1:6, y = c(2, 4, 3, 7, 6, 9))
        plot(y ~ x, data = df_num)
        plot(y ~ g, data = df_bp)
        plot(lm(y ~ x, data = df_num), which = 1:2)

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

        n_pan <- layout(matrix(c(1L, 1L, 2L, 3L), nrow = 2L, ncol = 2L, byrow = TRUE), widths = c(1, 2), heights = c(1, 1))
        layout.show(2L)
        sc_ids <- split.screen(c(2L, 2L))
        sc_sub <- split.screen(matrix(c(0, 0.5, 0.5, 1, 0, 1, 0, 1), nrow = 2L, ncol = 4L))
        screen(2L); plot(1:3, 1:3); erase.screen(2L)
        rem_sc <- close.screen(1L)
        all_cl <- close.screen(all.screens = TRUE)
        dev.off()

        p_s3 == "custom_plot" && length(cv1$x) == 15L && length(cv2$y) == 15L && length(cv3$x) == 9L &&
            length(qn1$x) == 6L && length(qn2$x) == 15L && length(qp1$x) == 6L && length(qp2$x) == 1L &&
            n_pan == 3L && length(sc_ids) == 4L && length(sc_sub) == 2L && length(rem_sc) > 0L && !all_cl
        "#,
        "statistical & multipanel charts",
    )?;
    Ok(())
}

/// Exercises statistical and multi-panel charts (`hist`, `boxplot*`, `barplot`, `pie`, `image`, `contour`, `curve`, `qq*`, `pairs`, `layout`, `split.screen`).
///
/// # Returns
/// `Ok(())` when all statistical and multipanel positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn base_graphics_statistical_and_multipanel_charts_cover_all_branches() -> RookResult<()> {
    verify_base_hist_boxplot_barplot_pie_and_surfaces()?;
    verify_base_formula_curve_qq_pairs_matplot_and_screens()?;
    assert_fresh_r_errs(&[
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
    ])
}

/// Verifies shadowed `curve` NSE, degenerate log/aspect limits, empty style vectors, and statistical micro-edges.
///
/// # Returns
/// `Ok(())` when all Base `graphics::` positive edge branches pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_shadow_curve_and_plot_edges() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
        ok_shadow1 <- local({ curve <- function(x) x + 1L; curve(5L) == 6L })
        ok_shadow2 <- local({ curve <- sin; curve(0) == 0 })

        svg("bg_dev.svg")
        plot.default(c(1, 10), c(1, 10), log = "xy", type = "h")
        points(c(-1, 2, NA), c(-1, NA, 2), pch = c(1L, 1L, NA_integer_), col = integer(0), lty = integer(0))
        abline(a = 0, b = 1, lwd = 1.5); grid(); grid(nx = 3L, ny = 3L)

        plot.default(c(1e-6, 1e7), c(5, 5), cex = 1.2, lwd = 1.5,
                     col = character(0), lty = character(0), pch = integer(0),
                     main = "Sci", col.main = "navy", cex.main = 1.1, font.main = 2L, col.lab = "black", cex.lab = 1.0)
        plot.default(c(0, 0), c(0, 0)); plot.default(c(5, 5), c(5, 5), log = "xy"); plot.default(c(-2, -1), c(-2, -1))
        plot.window(c(10, 0), c(10, 0), asp = 2.0)
        plot.window(c(0, 10), c(0, 10), asp = 0.05)
        plot.window(c(3, 3), c(4, 4))

        rasterImage(c("red", NA), 1, 1, 2, 2)
        segments(c(1, NA), c(1, 2), c(2, 3), c(2, NA), lwd = 1.5)
        segments(1, numeric(0), 2, 2); segments(1, 1, numeric(0), 2); segments(1, 1, 2, numeric(0))
        rect(c(1, NA), c(1, 2), c(2, 3), c(2, NA))
        rect(1, numeric(0), 2, 2); rect(1, 1, numeric(0), 2); rect(1, 1, 2, numeric(0))

        for (sd in 1:4) mtext("auto_at", side = sd, at = NA)
        title(main = "TM", sub = "TS", xlab = "TX", ylab = "TY", font.main = 2L, col.main = "darkred")
        text(c(2, NA), c(2, 3), labels = expression(over(a, b), bold(x^2 + y[1] + frac(a, b) + sqrt(c) + hat(d)), Sigma(x), -x))
        text(2, 2, labels = as.call(list(quote(`(`), quote(a + b))))
        text(2, 2, labels = as.call(list(1L, 2L)))

        par(las = 0L); for (sd in 1:4) axis(sd)
        par(las = 3L); for (sd in 1:4) axis(sd)
        par(bty = "n"); box(); par(bg = "transparent"); legend("top", "TransparentBg")

        hist(1:20, breaks = "Sturges"); hist(1:10, breaks = 2L); hist(c(1, 50), breaks = 7L)
        boxplot.default(list(c(1, 2, 2, 2, 3, 50), 2:6), horizontal = TRUE); boxplot.default(c(5, 5, 5))
        barplot(matrix(c(-2, 3, -1, 4), 2L, 2L), beside = FALSE, col = c("red", "blue")); barplot(c(0, 0))
        pie(c(2, 3), col = c("red", "blue"))
        image(matrix(c(1, NA, -5, 10), 2L, 2L), zlim = c(0, 5), col = c("black", "white"))
        contour(matrix(c(1, NA, 2, 3, 4, 5, 6, 7, 8), 3L, 3L), lty = "blank")
        filled.contour(matrix(1:9, 3L, 3L), col = c("white", "blue", "red"))

        layout(c(1L, 2L), widths = 1, heights = c(1, 2))
        split.screen(c(1L, 2L)); erase.screen(); close.screen(1L); close.screen(1:5)
        scr_empty <- screen()

        plot.formula(y ~ grp, data = data.frame(y = c(1, 2, 4, 5), grp = factor(c("a", "a", "b", "b"))), main = "CatF")
        plot.formula(y ~ x, data = data.frame(x = 1:4, y = 2:5), main = "NumF", xlab = "X", ylab = "Y")
        plot(lm(y ~ x, data = data.frame(x = 1:6, y = c(2, 4, 5, 4, 6, 8))))
        Axis(1:5, at = c(1, 3), side = 1L, labels = c("a", "b"))
        do.call(curve, list(sin, 0, 1, n = 5L))
        qqnorm(1:6, col = "red"); qqplot(1:5, 2:6, xlab = "QX", ylab = "QY", plot.it = FALSE)
        pairs(list(1:4, 2:5)); pairs(matrix(1:12, 4L, 3L, dimnames = list(NULL, c("A", "B", "C"))))
        matplot(1:4, cbind(1:4, 2:5), xlim = c(0, 5), ylim = c(0, 6), col = c("red", "blue"), lty = 1:2, main = "MP")
        matplot(cbind(1:4, 2:5)); dotchart(c(a = 1, b = 2, c = 3), main = "DC")
        stripchart(list(c(1, 1, 2), c(2, 3)), method = "stack", vertical = TRUE)
        dev.off()
        ok_shadow1 && ok_shadow2 && identical(scr_empty, FALSE)
        "#,
        "shadowed curve NSE and base plot edges",
    )?;
    Ok(())
}

/// Verifies micro-edges (`NA` options, `xpd`, `par(usr=5e-16)`), `abline` degenerate forms, and S3 fallback classes.
///
/// # Returns
/// `Ok(())` when all remaining Base `graphics::` micro-branch checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_base_micro_abline_and_s3_fallback_edges() -> RookResult<()> {
    let _ = assert_script_true(
        r#"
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
        hist(c(0, 75), breaks = 1L); boxplot.default(c(NA_real_, NA_real_)); barplot(c(1, NA, 3))
        contour(matrix(c(1, NA, 2, 3, 4, 5, 6, 7, 8), 3L, 3L))
        layout(matrix(1:2, 2L, 1L)); split.screen(c(1L, 2L)); erase.screen(); close.screen(all.screens = TRUE)
        plot.formula(y ~ grp, data = data.frame(y = 1:4, grp = c("a", "a", "b", "b")))
        do.call(curve, list(from = 0, to = 1, n = 4L, expr = sin))

        par(col = "red"); par(list("col")); par(structure(list("blue", "green"), names = c("col", NA)))
        layout(matrix(1:2, 1L, 2L))
        split.screen(c(1L, 2L)); split.screen(array(1L, c(2L, 1L, 1L))); split.screen(matrix(c(1, 2), 1L, 2L))
        erase.screen(0L); erase.screen(99L); close.screen(1L); close.screen(1:10)
        split.screen(c(1L, 2L)); close.screen(all.screens = TRUE)

        plot.new()
        plot.window(c(1, 10), c(1, 10), log = "y", asp = 1)
        plot.window(c(0, 10), c(0, 10), asp = -1)
        plot.window(c(0, 100), c(10, 0), asp = 1)
        plot(list(1:3)); plot(array(1:8, c(2L, 2L, 2L))); plot(matrix(1:3, 3L, 1L))
        plot(c(1, NA, 3), c(1, 2, NA), type = "l")
        plot(1:3, type = "h", lty = "blank"); plot(c(NA, 2, 3), c(1, NA, 3), type = "h")
        plot(1:3, axes = FALSE, frame.plot = FALSE, ann = FALSE)
        arrows(0, 0, 1, 1, length = 0); arrows(1, 1, 1, 1)

        plot(c(1, 10), c(1, 10), log = "xy")
        abline(h = -1); abline(v = -1); abline(reg = list(1)); abline(reg = list(other = 1))
        abline(reg = list(coefficients = 1)); abline(coef = 1); abline(a = 1)
        abline(a = NA, b = 1); abline(a = 1, b = NA); abline(h = 5, lty = "blank")
        par(usr = c(0, 800, 0, 800)); grid(nx = 2L, ny = 2L)

        plot(1:5); polygon(c(1, 2, 3), c(1, NA, 3))
        text(1, 1, list("a")); text(1, 1, expression(-x, +y)); text(1, 1, "a", adj = numeric(0)); text(1, 1, "a", adj = 0.5)
        for (sd in 1:4) axis(sd, tick = FALSE, labels = FALSE)
        axis(1, at = numeric(0), tick = TRUE)
        legend("topright", "A", lty = "blank"); legend(1, 2, "B"); legend("topright", NULL, "C")

        hist(c(0, 5, 10), breaks = c(0, 5, 10), right = FALSE, axes = FALSE)
        boxplot(array(1:8, c(2L, 2L, 2L))); boxplot(1:3, 4:6, names = c(NA, "B", "Extra"))
        barplot(array(1:8, c(2L, 2L, 2L)), plot = FALSE); barplot(1:3, axes = FALSE)
        pie(1:3, labels = "only_one")
        image(matrix(1:4, 2L, 2L), axes = FALSE); image(matrix(1:4, 2L, 2L), add = TRUE)
        contour(matrix(1:4, 2L, 2L), axes = FALSE); contour(matrix(1:4, 2L, 2L), add = TRUE)

        plot(structure(1:3, class = "unknown_plot_cls"))
        local({ y <- 1:3; x <- 4:6; plot.formula(y ~ x) })
        Axis(side = 1L); Axis(structure(1:3, class = "unknown_axis_cls"), side = 1L)
        boxplot(structure(1:3, class = "unknown_bx_cls"))
        local({ y <- 1:4; g <- structure(c(NA_integer_, 0L, 9L, 1L), levels = "a", class = "factor"); boxplot.formula(y ~ g) })
        curve(x^2, xlab = "CustomX"); pairs(cbind(1:3, 2:4), labels = c(NA, "B", "Extra"))
        matplot(array(1:8, c(2L, 2L, 2L)), 1:8); dotchart(1:3)
        graphics.off()
        TRUE
        "#,
        "base graphics micro, abline, and S3 fallback edges",
    )?;
    Ok(())
}

/// Exhaustive Base `graphics::` no-device, invalid-par, and chart validation error snippets.
const BASE_GRAPHICS_EXHAUST_ERRS: &[&str] = &[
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
    "split.screen(c(1L, 0L))",
    "plot.formula()",
    "plot.formula(~ x, data = data.frame(x = 1:3))",
    "plot.lm(list(fitted.values = 1:3))",
    "boxplot.formula()",
    "boxplot.formula(~ g, data = data.frame(g = 1:3))",
    "do.call(curve, list())",
    "curve(function(x) 1, 0, 1, n = 5L)",
    "qqplot(1:3, numeric(0))",
    "matplot(1:3, numeric(0))",
    "tryCatch(plot(c('1', 'bad')), warning = function(w) stop('w1'))",
    "tryCatch(plot.default(c('1', 'bad')), warning = function(w) stop('w2'))",
    "tryCatch(curve(x, from = 'bad', to = 1), warning = function(w) stop('w3'))",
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
    "svg('nopage.svg'); points(1, 1)",
    "svg('w.svg'); plot.new(); plot.window(c(0, 1), 1)",
    "svg('r.svg'); plot(1:2); rasterImage(matrix(2.0, 2L, 2L), 0, 0, 1, 1)",
    "graphics.off(); image(matrix(1:4, 2L, 2L), add = TRUE)",
    "graphics.off(); contour(matrix(1:4, 2L, 2L), add = TRUE)",
    "contour(array(1, c(1L, 1L, 1L)))",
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
];

/// Exhausts remaining Base `graphics::` edge branches, shadowed `curve` NSE, and error diagnostics.
///
/// # Returns
/// `Ok(())` when all remaining Base `graphics::` positive and negative checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn exhaust_remaining_base_graphics_branches() -> RookResult<()> {
    verify_base_shadow_curve_and_plot_edges()?;
    verify_base_micro_abline_and_s3_fallback_edges()?;
    assert_fresh_r_errs(BASE_GRAPHICS_EXHAUST_ERRS)
}
