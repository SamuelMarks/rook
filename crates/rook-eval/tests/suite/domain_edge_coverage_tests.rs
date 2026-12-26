// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Targeted 100% branch and region coverage tests for `rook-eval-graphics`, `rook-eval-io`,
//! `rook-eval-pkg`, and `rook-eval-stats`.

use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::conn_builtins::eval_std_stream_ctor;
use rook_eval::dynlib_builtins::eval_dynlib_builtin;
use rook_eval::ffi_eval::eval_ffi_eval_builtin;
use rook_eval::graphics_builtins::take_wasm_canvas_stream;
use rook_eval::io_builtins::binary_io::f64_to_f32_bits;
use rook_eval::value::RVal;

/// Verifies `f64_to_f32_bits` across `Inf`, `NaN`, zero, overflow, normal ties-to-even, and subnormals.
///
/// # Returns
/// `Ok(())` when all IEEE-754 `f64` -> `f32` bit conversions match exact rounding rules.
///
/// # Errors
/// Propagates assertion failures.
fn verify_ieee_f64_to_f32_bits_all_branches() -> RookResult<()> {
    let normal_gt_half = f64::from_bits(0x3FF0_0000_1800_0000);
    let normal_tie_odd = f64::from_bits(0x3FF0_0000_3000_0000);
    let normal_tie_even = f64::from_bits(0x3FF0_0000_1000_0000);
    let sub_sh53_gt_half = f64::from_bits(0x3698_0000_0000_0000);
    let sub_sh53_le_half = f64::from_bits(0x3690_0000_0000_0000);
    let sub_tie_odd = f64::from_bits(0x36A8_0000_0000_0000);
    let sub_tie_even = f64::from_bits(0x36B4_0000_0000_0000);
    let deep_underflow = f64::from_bits(0x3600_0000_0000_0000);
    ensure(
        f64_to_f32_bits(f64::INFINITY) == 0x7F80_0000
            && f64_to_f32_bits(f64::NEG_INFINITY) == 0xFF80_0000
            && (f64_to_f32_bits(f64::NAN) & 0x7FC0_0000) == 0x7FC0_0000
            && f64_to_f32_bits(0.0) == 0
            && f64_to_f32_bits(-0.0) == 0x8000_0000
            && f64_to_f32_bits(1e300) == 0x7F80_0000
            && f64_to_f32_bits(normal_gt_half) == 0x3F80_0001
            && f64_to_f32_bits(normal_tie_odd) == 0x3F80_0002
            && f64_to_f32_bits(normal_tie_even) == 0x3F80_0000
            && f64_to_f32_bits(deep_underflow) == 0
            && f64_to_f32_bits(sub_sh53_gt_half) == 1
            && f64_to_f32_bits(sub_sh53_le_half) == 0
            && f64_to_f32_bits(f64::from_bits(0x36A0_0000_0000_0000)) == 1
            && f64_to_f32_bits(sub_tie_odd) == 2
            && f64_to_f32_bits(sub_tie_even) == 2,
        "f64_to_f32_bits covers all normal/subnormal/special rounding branches",
    )
}

/// Exercises graphics multi-device, grid clip, I/O seek/stream, FFI/dynlib, and stats validation edges.
///
/// # Returns
/// `Ok(())` when every remaining domain branch and region executes cleanly.
///
/// # Errors
/// Propagates runtime or assertion errors.
#[test]
fn graphics_io_pkg_and_stats_edge_paths_reach_100_percent_coverage() -> RookResult<()> {
    verify_ieee_f64_to_f32_bits_all_branches()?;
    let mut sess = RSession::with_in_memory_io(Vec::new());
    ensure(
        eval_std_stream_ctor("__unknown_stream__").is_err()
            && eval_dynlib_builtin(&mut sess.vm, "__unknown_dynlib__", &[]).is_err()
            && eval_ffi_eval_builtin(&mut sess.vm, "__unknown_ffi__", Vec::new()).is_err(),
        "unknown stream, dynlib, and FFI builtin names return errors",
    )?;

    let gfx_io_pkg_script = r#"
        e_ctrl <- tryCatch(dev.control("enable"), error = function(e) "err")
        svg("d1.svg")
        plot(1:2, 1:2)
        rec_p <- recordPlot()
        wasmCanvasDevice()
        image(matrix(1:4, 2, 2))
        pairs(matrix(1:8, 4, 2))
        layout(matrix(1:2, 1, 2))
        par(mar = c(4, 4, 2, 1))
        split.screen(c(1, 2))
        close.screen(all.screens = TRUE)
        library(grid)
        pushViewport(viewport(clip = "on"))
        pushViewport(viewport())
        grid.draw(rectGrob())
        popViewport()
        e_hcl <- tryCatch(hcl.colors(4L, palette = "__bad__"), error = function(e) "err")
        e_pcol <- tryCatch(palette.colors(4L, palette = "__bad__"), error = function(e) "err")
        e_pal <- tryCatch(palette("__bad_color__"), error = function(e) "err")
        e_rgb <- tryCatch(col2rgb("__bad_color__"), error = function(e) "err")

        writeLines("hello world", "seek_edge.txt")
        con <- file("seek_edge.txt", "rb")
        let_s1 <- tryCatch(seek(con, where = 1e20), error = function(e) 0)
        let_s2 <- tryCatch(seek(con, where = -1e20), error = function(e) 0)
        let_s3 <- tryCatch(seek(con, where = 1e16), error = function(e) 0)
        let_s4 <- tryCatch(seek(con, where = -4.0), error = function(e) 0)
        close(con)

        all(
            e_ctrl == "err",
            e_hcl == "err",
            e_pcol == "err",
            e_pal == "err",
            e_rgb == "err",
            is.numeric(let_s1),
            is.numeric(let_s2),
            is.numeric(let_s3),
            is.numeric(let_s4)
        )
    "#;
    let out1 = sess.eval_source(FileId::MIN, gfx_io_pkg_script)?;
    let stream_bytes = take_wasm_canvas_stream(&mut sess.vm);
    let out_rep = sess.eval_source(
        FileId::MIN,
        r#"
        graphics.off()
        tryCatch(replayPlot(rec_p), error = function(e) "err") == "err"
        "#,
    )?;
    ensure(
        out1.value == RVal::scalar_bool(true)
            && !stream_bytes.is_empty()
            && out_rep.value == RVal::scalar_bool(true),
        "graphics, IO, and RefClass edge assertions passed",
    )?;
    verify_stats_edge_script(&mut sess)
}

/// Exercises stats `qr.X`, sparse `solve`, `htest`, `kmeans`, contrasts, `formula`, and `glm` edges.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all stats validation and formula edge assertions evaluate to `TRUE`.
///
/// # Errors
/// Propagates runtime or assertion errors.
fn verify_stats_edge_script(sess: &mut RSession) -> RookResult<()> {
    let stats_script = r#"
        bad_cqr <- structure(list(qr = matrix(1+0i, 2, 2), qraux = numeric(0), pivot = 1:2, rank = 2L), class = "qr")
        s_qrx <- tryCatch(qr.X(bad_cqr), error = function(e) "err")
        s_sp <- tryCatch(solve(list(), Diagonal(2L)), error = function(e) "err")
        ct_inf <- cor.test(c(1, 2, 3, 4), c(1, Inf, 3, 4))
        e_cl1 <- tryCatch(t.test(1:5, conf.level = NaN), error = function(e) "err")
        e_cl2 <- tryCatch(t.test(1:5, conf.level = -0.5), error = function(e) "err")
        e_chi <- tryCatch(chisq.test(c("a", "b"), c("x", "x")), error = function(e) "err")
        wt_z <- suppressWarnings(wilcox.test(c(1, 2, 0), mu = 0))
        e_w2 <- tryCatch(wilcox.test(numeric(0), 1:3), error = function(e) "err")
        e_f1 <- tryCatch(fisher.test(matrix(1:6, 3, 2)), error = function(e) "err")
        e_f2 <- tryCatch(fisher.test(matrix(c(Inf, 1, 1, 1), 2, 2)), error = function(e) "err")
        e_f3 <- tryCatch(fisher.test(matrix(c(5, 1, 1, 5), 2, 2), or = Inf), error = function(e) "err")
        e_km1 <- tryCatch(kmeans(matrix(1:6, 3, 2), centers = matrix(numeric(0), 0, 2)), error = function(e) "err")
        e_km2 <- tryCatch(kmeans(matrix(1:4, 2, 2), centers = matrix(1:6, 3, 2)), error = function(e) "err")
        e_b1 <- tryCatch(binom.test(Inf, 10), error = function(e) "err")
        e_b2 <- tryCatch(binom.test(3, Inf), error = function(e) "err")
        e_b3 <- tryCatch(binom.test(-1, 10), error = function(e) "err")
        e_b4 <- tryCatch(binom.test(0, 0), error = function(e) "err")
        e_b5 <- tryCatch(binom.test(1.5, 10), error = function(e) "err")
        e_b6 <- tryCatch(binom.test(1, 10.5), error = function(e) "err")
        e_ct <- tryCatch(contr.treatment(3L, base = 5L), error = function(e) "err")
        e_cp <- tryCatch(contr.poly(3L, scores = 1:2), error = function(e) "err")
        mm_chr <- model.matrix(~ g, data = data.frame(g = c("a", "b", "a"), stringsAsFactors = FALSE))
        tm_bin <- terms(y ~ atan2(a, b))
        e_glm_b <- tryCatch(
            glm(cbind(c(2, 3), c(1, -1)) ~ x, family = binomial, data = data.frame(x = 1:2)),
            error = function(e) "err"
        )
        e_glm_c <- tryCatch(glm.control(epsilon = 1e-8, maxit = 0), error = function(e) "err")

        all(
            is.matrix(s_qrx),
            s_sp == "err",
            is.list(ct_inf),
            e_cl1 == "err",
            e_cl2 == "err",
            e_chi == "err",
            is.list(wt_z),
            e_w2 == "err",
            e_f1 == "err",
            e_f2 == "err",
            e_f3 == "err",
            e_km1 == "err",
            e_km2 == "err",
            e_b1 == "err",
            e_b2 == "err",
            e_b3 == "err",
            e_b4 == "err",
            e_b5 == "err",
            e_b6 == "err",
            e_ct == "err",
            e_cp == "err",
            ncol(mm_chr) == 2L,
            inherits(tm_bin, "terms"),
            e_glm_b == "err",
            e_glm_c == "err"
        )
    "#;
    let out2 = sess.eval_source(FileId::MIN, stats_script)?;
    ensure(
        out2.value == RVal::scalar_bool(true),
        "stats edge script returned TRUE",
    )
}
