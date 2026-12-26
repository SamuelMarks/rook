// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5.5.4 integration tests for `"htest"` hypothesis tests, `kmeans` clustering, and model error edges.

use super::{assert_all_err_substr, assert_checks, assert_err_cases, assert_session_checks};
use rook_error::{RookError, RookResult};
use rook_eval::RSession;

/// Verifies `t.test`, `wilcox.test`, `chisq.test`, `fisher.test`, `prop.test`, and `binom.test`.
///
/// # Arguments
/// * `sess` - Active `RSession` retaining `x1`, `x2`, and `df_grp`.
///
/// # Returns
/// Captured stdout containing `print.htest` output.
///
/// # Errors
/// Propagates assertion failures.
fn verify_htest_location_and_contingency(sess: &mut RSession) -> RookResult<String> {
    assert_session_checks(
        sess,
        r#"
        x1 <- c(2.1, 2.4, 2.8, 3.0, 3.2, 3.5)
        x2 <- c(1.0, 1.2, 1.5, 1.7, 1.9, 2.0)
        df_grp <- data.frame(val = c(x1, x2), grp = factor(rep(c("G1", "G2"), each = 6L)))

        tt_1s <- t.test(x1, mu = 2.0); print(tt_1s)
        tt_pr <- t.test(x1, x2, paired = TRUE, alternative = "greater")
        tt_wl <- t.test(x1, x2, alternative = "two.sided")
        tt_eq <- t.test(x1, x2, var.equal = TRUE, alternative = "less")
        tt_fm <- t.test(val ~ grp, data = df_grp, var.equal = TRUE)

        wt_1e <- wilcox.test(x1, mu = 1.5, alternative = "greater"); wt_1l <- wilcox.test(x1, mu = 4.0, alternative = "less")
        wt_1t <- wilcox.test(c(1, 1, 2, 3, 0), mu = 0, correct = TRUE); wt_pr <- wilcox.test(x1, x2, paired = TRUE)
        wt_2e <- wilcox.test(x1, x2); wt_2a <- wilcox.test(c(1, 1, 2, 3), c(4, 4, 5, 6), correct = FALSE, alternative = "less")
        wt_fm <- wilcox.test(val ~ grp, data = df_grp)

        mat22 <- matrix(c(12, 3, 4, 15), nrow = 2L)
        cq_y <- chisq.test(mat22); cq_ny <- chisq.test(mat22, correct = FALSE)
        cq_vec <- chisq.test(c("A", "A", "B", "B", "A", "B"), c("X", "X", "Y", "Y", "X", "Y"))
        cq_1d <- chisq.test(c(25, 25, 25, 25)); cq_1p <- chisq.test(c(10, 30), p = c(1, 3), rescale.p = TRUE)

        ft_2s <- fisher.test(mat22); ft_ls <- fisher.test(mat22, alternative = "less"); ft_gr <- fisher.test(mat22, alternative = "greater")
        ft_b0 <- fisher.test(matrix(c(0, 5, 5, 0), 2L), conf.int = FALSE); ft_b1 <- fisher.test(matrix(c(5, 0, 0, 5), 2L))
        ft_vc <- fisher.test(c(1, 1, 0, 0, 1, 0), c(1, 1, 0, 0, 0, 1))

        pt_1 <- prop.test(18, 20, p = 0.5, alternative = "greater")
        pt_1l <- prop.test(2, 20, p = 0.5, alternative = "less", correct = FALSE)
        pt_1t <- prop.test(10, 20)
        pt_2 <- prop.test(c(18, 5), c(20, 20))
        pt_2l <- prop.test(c(5, 18), c(20, 20), alternative = "less", correct = FALSE)
        pt_3 <- prop.test(cbind(c(10, 20, 30), c(30, 20, 10)))
        bt_1 <- binom.test(18, 20, p = 0.5)
        bt_pair <- binom.test(c(0, 10), alternative = "less")
        bt_all <- binom.test(c(10, 0), alternative = "greater")
        bt_p0 <- binom.test(0, 5, p = 0)
        bt_p1 <- binom.test(5, 5, p = 1)

        list(
            tt_ok = tt_1s$p.value < 0.05 && tt_pr$p.value < 0.01 && tt_wl$p.value < 0.01 &&
                    tt_eq$p.value > 0.9 && abs(tt_fm$statistic - tt_eq$statistic) < 1e-12,
            wt_ok = wt_1e$p.value < 0.05 && wt_1l$p.value < 0.05 && is.finite(wt_1t$p.value) &&
                    wt_pr$p.value < 0.05 && wt_2e$p.value < 0.01 && wt_2a$p.value < 0.05 && is.finite(wt_fm$p.value),
            cq_ft_ok = cq_y$p.value < 0.01 && cq_ny$statistic > cq_y$statistic && is.finite(cq_vec$p.value) &&
                       cq_1d$statistic == 0 && cq_1p$statistic == 0 &&
                       ft_2s$p.value < 0.01 && ft_gr$p.value < 0.01 && ft_ls$p.value > 0.99 &&
                       ft_b0$estimate == 0 && is.infinite(ft_b1$estimate) && is.finite(ft_vc$p.value),
            pt_bt_ok = pt_1$p.value < 0.01 && pt_1l$p.value < 0.01 && pt_1t$p.value == 1 &&
                       pt_2$p.value < 0.01 && pt_2l$p.value < 0.01 && pt_3$parameter == 2 &&
                       bt_1$p.value < 0.01 && bt_pair$conf.int[1] == 0 && bt_all$conf.int[2] == 1 &&
                       bt_p0$p.value == 1 && bt_p1$p.value == 1
        )
        "#,
    )
}

/// Verifies `ks.test`, `var.test`, `cor.test`, `shapiro.test`, and all 4 `kmeans` clustering algorithms.
///
/// # Arguments
/// * `sess` - Active `RSession` containing `x1`, `x2`, and `df_grp`.
///
/// # Returns
/// Captured stdout containing `print.kmeans` output.
///
/// # Errors
/// Propagates assertion failures.
fn verify_htest_goodness_and_kmeans(sess: &mut RSession) -> RookResult<String> {
    assert_session_checks(
        sess,
        r#"
        ks_1 <- ks.test(c(-1.2, -0.4, 0.1, 0.6, 1.3), "pnorm", mean = 0, sd = 1)
        ks_2 <- ks.test(x1, x2)
        ks_g <- ks.test(x1, x2, alternative = "greater")
        ks_l <- ks.test(x1, x2, alternative = "less")
        ks_big <- ks.test(1:100, 201:300)

        vt_2s <- var.test(x1, x2)
        vt_ls <- var.test(x1, x2, alternative = "less")
        vt_gr <- var.test(x1, x2, alternative = "greater")
        vt_fm <- var.test(val ~ grp, data = df_grp)

        ct_p <- cor.test(x1, x2, method = "pearson")
        ct_pl <- cor.test(x1, x2, method = "pearson", alternative = "less")
        ct_pg <- cor.test(x1, x2, method = "pearson", alternative = "greater")
        ct_s <- cor.test(x1, x2, method = "spearman")
        ct_k <- cor.test(x1, x2, method = "kendall")

        sw_3 <- shapiro.test(c(1.0, 2.0, 4.0))
        sw_5 <- shapiro.test(c(1.0, 2.1, 2.9, 4.2, 5.0))
        sw_8 <- shapiro.test(c(-1.5, -0.8, -0.3, 0.0, 0.2, 0.7, 1.1, 1.6))
        sw_20 <- shapiro.test(qnorm((1:20) / 21))

        pts <- rbind(
            matrix(c(0.0, 0.1, 0.2, 0.0, 0.1, 0.2), ncol = 2L),
            matrix(c(10.0, 10.1, 10.2, 10.0, 10.1, 10.2), ncol = 2L)
        )
        set.seed(42L)
        km_hw <- kmeans(pts, centers = 2L, nstart = 3L, algorithm = "Hartigan-Wong")
        km_ll <- kmeans(pts, centers = rbind(c(0, 10), c(10, 0)), algorithm = "Lloyd")
        km_fg <- kmeans(pts, centers = 2L, algorithm = "Forgy")
        km_mq <- kmeans(pts, centers = rbind(c(0.0, 0.1), c(0.2, 0.0)), algorithm = "MacQueen")
        print(km_hw)

        list(
            ks_vt_ct_sw = ks_1$p.value > 0.5 && ks_2$statistic == 1 && ks_g$p.value <= 1 && ks_l$p.value < 0.05 && ks_big$p.value == 0 &&
                          is.finite(vt_2s$p.value) && vt_ls$conf.int[1] == 0 && is.infinite(vt_gr$conf.int[2]) && abs(vt_fm$statistic - vt_2s$statistic) < 1e-12 &&
                          ct_p$estimate > 0.95 && is.finite(ct_pl$p.value) && ct_pg$p.value < 0.01 && ct_s$estimate > 0.95 && ct_k$estimate > 0.9 &&
                          sw_3$p.value > 0.1 && sw_5$p.value > 0.5 && sw_8$p.value > 0.5 && sw_20$p.value > 0.8,
            km_ok = km_hw$tot.withinss < 0.2 && km_hw$betweenss > 100 && all(sort(km_hw$size) == c(3L, 3L)) &&
                    is.finite(km_ll$tot.withinss) && is.finite(km_fg$tot.withinss) && is.finite(km_mq$tot.withinss)
        )
        "#,
    )
}

/// Verifies Phase 5.5.4 `"htest"` suite and `kmeans` clustering.
///
/// # Returns
/// `Ok(())` when all `"htest"` and `kmeans` checks pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_5_htest_and_kmeans_suite() -> RookResult<()> {
    let mut sess = RSession::default();
    let out1 = verify_htest_location_and_contingency(&mut sess)?;
    let out2 = verify_htest_goodness_and_kmeans(&mut sess)?;
    if !out1.contains("One Sample t-test") || !out2.contains("K-means clustering:") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing htest/kmeans print output in `{out1}{out2}`"),
        });
    }

    assert_err_cases(&[
        ("t.test(1:3, alternative = 'bad')", "alternative"),
        ("t.test(1:3, conf.level = 1.5)", "conf.level"),
        ("t.test(1)", "not enough"),
        ("t.test(c(2, 2, 2))", "essentially constant"),
        ("t.test(1:4, paired = TRUE)", "missing for paired"),
        ("t.test(1:4, 1:3, paired = TRUE)", "same length"),
        (
            "t.test(y ~ g, data = data.frame(y = 1:3, g = factor(c('a', 'b', 'c'))))",
            "exactly 2 levels",
        ),
        ("wilcox.test(c(0, 0, 0))", "all zero"),
        ("chisq.test(c(5, 5), p = c(0.2, 0.2))", "sum to 1"),
        ("fisher.test(matrix(1:6, 2, 3))", "2x2"),
        (
            "prop.test(c(1, 2, 3), c(5, 5, 5), alternative = 'less')",
            "more than 2 groups",
        ),
        ("binom.test(6, 5)", "invalid 'x' or 'n'"),
        ("ks.test(numeric(0), 'pnorm')", "not enough"),
        ("var.test(1:4, c(2, 2, 2))", "zero variance"),
        ("cor.test(1:2, 1:2)", "not enough"),
        ("shapiro.test(1:2)", "between 3 and 5000"),
        ("shapiro.test(c(5, 5, 5, 5))", "identical"),
        (
            "kmeans(matrix(1:6, 3, 2), centers = 5)",
            "more cluster centers",
        ),
        (
            "kmeans(matrix(1:6, 3, 2), centers = 2, algorithm = 'bad')",
            "unknown kmeans",
        ),
    ])
}

/// Verifies positive asymptotic/exact/tie/empty-cluster edge branches in `stats_htest.rs`.
///
/// # Returns
/// `Ok(())` when all positive `"htest"` and `kmeans` edge branches pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_htest_and_kmeans_positive_edges() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        tt_na_inf <- t.test(c(1, 2, 4, NA, Inf))
        tt_pair_na <- t.test(c(1, NA, 3, Inf, 6, 8), c(0, 2, NA, 5, 2, 3), paired = TRUE)
        ks_zero <- ks.test(1:10, 1:10)
        print.htest(NULL); print.htest(list(1)); print.htest(list(other = 1))

        t.test.myht <- function(x, ...) 77L
        s3_tt <- t.test(structure(1:4, class = "myht"))
        s3_tt_fall <- t.test(structure(c(1, 2, 4, 7), class = "unhandled_ht"))

        y_env <- c(1, 2, 3, 10, 11, 12)
        g_env <- factor(c("a", "a", "a", "b", "b", "b"))
        tt_env <- t.test(y_env ~ g_env)
        df_sub <- data.frame(y = c(1, 2, 3, 10, 11, 12, 99), g = factor(c("a", "a", "a", "b", "b", NA, "a")), keep = c(TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, FALSE))
        tt_sub_na <- t.test(y ~ g, data = df_sub, subset = keep, na.action = "na.pass")

        w1_lo <- wilcox.test(c(-3, -2, -1, 0.5), exact = TRUE)
        w1_ag <- wilcox.test(c(1, 1, 2, 3, 4), alternative = "greater", exact = FALSE, correct = TRUE)
        w1_al <- wilcox.test(c(1, 1, 2, 3, 4), mu = 5, alternative = "less", exact = FALSE, correct = TRUE)
        w1_nc <- wilcox.test(c(1, 2, 3, 4, 5), exact = FALSE, correct = FALSE)
        w2_lo <- wilcox.test(c(1, 2, 3), c(4, 5, 6), exact = TRUE)
        w2_el <- wilcox.test(c(1, 2, 3), c(4, 5, 6), alternative = "less", exact = TRUE)
        w2_eg <- wilcox.test(c(4, 5, 6), c(1, 2, 3), alternative = "greater", exact = TRUE)
        w2_at <- wilcox.test(1:4, 5:8, exact = FALSE, correct = TRUE, alternative = "two.sided")
        w2_ag <- wilcox.test(5:8, 1:4, exact = FALSE, correct = TRUE, alternative = "greater")
        w2_al <- wilcox.test(1:4, 5:8, exact = FALSE, correct = TRUE, alternative = "less")
        w2_big_y <- wilcox.test(1:3, 101:150)
        w2_big_x <- wilcox.test(1:50, 101:103)

        cq_32 <- chisq.test(matrix(c(10, 20, 30, 15, 25, 35), 3L, 2L))
        cq_1row <- chisq.test(matrix(c(10, 20, 30), 1L, 3L))
        cq_1col <- chisq.test(matrix(c(10, 20, 30), 3L, 1L))
        cq_3d <- chisq.test(array(1:8, c(2L, 2L, 2L)))
        cq_p_ok <- chisq.test(c(10, 30), p = c(0.25, 0.75))
        cq_xtab_na <- chisq.test(c("A", "A", "B", "B", NA), c("X", "X", "Y", "Y", "X"))
        ft_lo_ci <- fisher.test(matrix(c(0, 5, 5, 0), 2L, 2L), conf.int = TRUE)
        pt_mat1 <- prop.test(matrix(c(4, 6), 2L, 1L), c(10, 10))
        pt_3d <- prop.test(array(1:8, c(2L, 2L, 2L)), rep(10, 8L))
        pt_k2_p <- prop.test(c(5, 5), c(10, 10), p = c(0.5, 0.5), correct = TRUE)
        pt_x0 <- prop.test(0, 10); pt_xn <- prop.test(10, 10)
        pt_2g <- prop.test(c(9, 2), c(10, 10), alternative = "greater")

        ks_1g <- ks.test(c(0.1, 0.2, 0.3), pnorm, 0, 1, alternative = "greater")
        ks_1l <- ks.test(c(0.1, 0.2, 0.3), pnorm, alternative = "less")
        ct_sl <- cor.test(1:6, 6:1, method = "spearman", alternative = "less")
        ct_sg <- cor.test(1:6, 1:6, method = "spearman", alternative = "greater")
        ct_kl <- cor.test(1:6, 6:1, method = "kendall", alternative = "less")
        ct_kg <- cor.test(1:6, 1:6, method = "kendall", alternative = "greater")
        ct_ktie <- cor.test(c(1, 1, 2, 3), c(1, 2, 3, 4), method = "kendall")

        km_nc <- kmeans(matrix(c(0, 1, 2, 10, 11, 12), 6L, 1L), centers = matrix(c(0, 2), 2L, 1L), iter.max = 1L, algorithm = "Lloyd")
        km_sing_hw <- kmeans(matrix(c(0, 0.1, 10), 3L, 1L), centers = matrix(c(0.05, 10), 2L, 1L), algorithm = "Hartigan-Wong")
        km_sing_mq <- kmeans(matrix(c(0, 0.1, 10), 3L, 1L), centers = matrix(c(0.05, 10), 2L, 1L), algorithm = "MacQueen")
        km_emp <- kmeans(matrix(c(0, 0.1, 0.2), 3L, 1L), centers = matrix(c(0, 100), 2L, 1L), algorithm = "Lloyd")
        set.seed(2L)
        km_ns <- kmeans(matrix(c(0, 0.1, 0.2, 10, 10.1, 10.2, 50, 50.1, 50.2), 9L, 1L), centers = 3L, iter.max = 1L, nstart = 30L, algorithm = "Forgy")

        list(
            tt_ok = is.finite(tt_na_inf$p.value) && is.finite(tt_pair_na$p.value) && ks_zero$p.value == 1 &&
                    s3_tt == 77L && is.finite(s3_tt_fall$p.value) && is.finite(tt_env$p.value) && is.finite(tt_sub_na$p.value),
            wx_ok = is.finite(w1_lo$p.value) && is.finite(w1_ag$p.value) && is.finite(w1_al$p.value) && is.finite(w1_nc$p.value) &&
                    is.finite(w2_lo$p.value) && is.finite(w2_el$p.value) && is.finite(w2_eg$p.value) &&
                    is.finite(w2_at$p.value) && is.finite(w2_ag$p.value) && is.finite(w2_al$p.value) && is.finite(w2_big_y$p.value) && is.finite(w2_big_x$p.value),
            cq_pt_ok = cq_32$parameter == 2 && cq_1row$parameter == 2 && cq_1col$parameter == 2 && cq_3d$parameter == 7 && cq_p_ok$statistic == 0 &&
                       is.finite(cq_xtab_na$p.value) && ft_lo_ci$conf.int[1L] == 0 &&
                       is.finite(pt_mat1$p.value) && pt_3d$parameter == 7 && pt_k2_p$parameter == 2 && pt_x0$conf.int[1L] == 0 && pt_xn$conf.int[2L] == 1 && pt_2g$conf.int[2L] == 1,
            ks_ct_ok = is.finite(ks_1g$p.value) && is.finite(ks_1l$p.value) && ct_sl$p.value < 0.05 && ct_sg$p.value < 0.05 &&
                       ct_kl$estimate < -0.9 && ct_kl$p.value < 0.05 && ct_kg$p.value < 0.05 && is.finite(ct_ktie$p.value),
            km_ok = km_nc$ifault %in% c(0L, 2L) && all(sort(km_sing_hw$size) == c(1L, 2L)) &&
                    all(sort(km_sing_mq$size) == c(1L, 2L)) && any(km_emp$size == 0L) && is.finite(km_ns$tot.withinss)
        )
        "#,
    )?;
    Ok(())
}

/// Error cases for `t.test`, `wilcox.test`, `chisq.test`, and `fisher.test`.
const HTEST_LOC_TABLE_ERR_CASES: &[(&str, &str)] = &[
    (
        "withCallingHandlers(shapiro.test(c('1', '2', '4', 'bad')), warning = function(w) stop('w_ht'))",
        "w_ht",
    ),
    (
        ".Random.seed <- 1L; kmeans(matrix(1:6, 3, 2), 2)",
        ".Random.seed",
    ),
    ("t.test(1:4, alternative = '')", "alternative"),
    ("t.test(1:3, 1)", "not enough"),
    ("t.test(c(2, 2, 2), c(2, 2, 2))", "essentially constant"),
    ("t.test.formula(y ~ .)", "no 'data'"),
    (
        "t.test(~ x, data = data.frame(x = 1:4))",
        "response ~ group",
    ),
    (
        "t.test(y ~ a + b, data = data.frame(y = 1:4, a = 1:4, b = 1:4))",
        "response ~ group",
    ),
    ("wilcox.test(1:4, alternative = 'bad')", "alternative"),
    ("wilcox.test(1:3, c(NA_real_))", "not enough"),
    ("chisq.test(c('a', 'b'), c('x', 'y', 'z'))", "same length"),
    (
        "chisq.test(c('a', 'a', 'a'), c('x', 'y', 'x'))",
        "at least 2 levels",
    ),
    ("chisq.test(matrix(c(1, -1, 2, 3), 2, 2))", "nonnegative"),
    ("chisq.test(matrix(c(1, Inf, 2, 3), 2, 2))", "nonnegative"),
    ("chisq.test(matrix(0, 2, 2))", "positive"),
    ("chisq.test(matrix(c(0, 0, 5, 5), 2, 2))", "zero marginal"),
    ("chisq.test(c(5))", ">= 2"),
    ("chisq.test(c(5, -1))", ">= 2"),
    ("chisq.test(c(5, Inf))", ">= 2"),
    ("chisq.test(c(0, 0))", "positive"),
    ("chisq.test(c(5, 5), p = c(1))", "matching length"),
    ("fisher.test(c('a', 'b'), c('x'))", "same length"),
    ("fisher.test(matrix(c(1, 1e30, 2, 3), 2, 2))", "overflow"),
    (
        "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), alternative = 'bad')",
        "alternative",
    ),
    (
        "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), or = 0)",
        "positive finite",
    ),
    (
        "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), conf.level = 2)",
        "conf.level",
    ),
];

/// Verifies `t.test`, `wilcox.test`, `chisq.test`, and `fisher.test` error branches.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_htest_location_and_table_errors() -> RookResult<()> {
    assert_all_err_substr(
        &[
            "t.test(new.env())",
            "t.test(new.env(), 1:4)",
            "t.test(1:4, new.env())",
            "t.test(1:4, new.env(), paired = TRUE)",
            "t.test(new.env(), 1:4, paired = TRUE)",
            "t.test(1:4, mu = new.env())",
            "t.test(1:4, conf.level = new.env())",
            "t.test.formula(123)",
            "df_e <- structure(list(y = list(1, 2), g = c('a', 'b')), class = 'data.frame', row.names = 1:2); t.test(y ~ g, data = df_e)",
            "y_e2 <- 1.0; g_e2 <- new.env(); t.test(y_e2 ~ g_e2)",
            "wilcox.test(new.env())",
            "wilcox.test(new.env(), 1:4)",
            "wilcox.test(1:4, new.env())",
            "wilcox.test(1:4, new.env(), paired = TRUE)",
            "wilcox.test(1:4, mu = new.env())",
            "chisq.test(new.env(), 1:3)",
            "chisq.test(1:3, new.env())",
            "chisq.test(structure(list(1, 2, 3, 4), dim = c(2L, 2L)))",
            "chisq.test(new.env())",
            "chisq.test(c(5, 5), p = new.env())",
            "fisher.test(new.env())",
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), or = new.env())",
        ],
        "cannot coerce",
    )?;
    assert_all_err_substr(
        &[
            "t.test()",
            "t.test(1:4, paired = NA)",
            "t.test(1:4, var.equal = NA)",
            "t.test.formula()",
            "wilcox.test()",
            "wilcox.test(1:4, paired = NA)",
            "wilcox.test(1:4, exact = NA)",
            "wilcox.test(1:4, correct = NA)",
            "wilcox.test(1:4, paired = TRUE)",
            "chisq.test()",
            "chisq.test(1:3, correct = NA)",
            "chisq.test(c(5, 5), p = c(0.5, 0.5), rescale.p = NA)",
            "fisher.test()",
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), conf.int = NA)",
        ],
        "missing",
    )?;
    assert_all_err_substr(
        &[
            "t.test(1:4, alternative = NA_character_)",
            "wilcox.test(1:4, alternative = NA_character_)",
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), alternative = NA_character_)",
        ],
        "invalid 'alternative'",
    )?;
    assert_all_err_substr(
        &[
            "fisher.test(matrix(c(1, -1, 2, 3), 2, 2))",
            "fisher.test(matrix(c(1, 1.5, 2, 3), 2, 2))",
        ],
        "nonnegative integers",
    )?;
    assert_all_err_substr(
        &[
            "chisq.test(c(5, 5), p = c(0, 1))",
            "chisq.test(c(5, 5), p = c(Inf, 1))",
        ],
        "positive probabilities",
    )?;
    assert_err_cases(HTEST_LOC_TABLE_ERR_CASES)
}

/// Error cases for `prop.test`, `binom.test`, `ks.test`, `var.test`, `cor.test`, and `kmeans`.
const HTEST_PROP_KS_KMEANS_ERR_CASES: &[(&str, &str)] = &[
    ("prop.test(5, 10, alternative = 'bad')", "alternative"),
    ("prop.test(5, 10, conf.level = 2)", "conf.level"),
    ("prop.test(5, 10, p = c(0.5, 0.5))", "matching length"),
    ("prop.test(5, 10, p = 0)", "(0, 1)"),
    ("prop.test(5, 10, p = 1)", "(0, 1)"),
    ("prop.test(5, 10, p = Inf)", "(0, 1)"),
    ("binom.test(2, 5, p = -0.1)", "between 0 and 1"),
    ("binom.test(2, 5, p = 1.5)", "between 0 and 1"),
    ("binom.test(2, 5, p = Inf)", "between 0 and 1"),
    ("binom.test(2, 5, alternative = 'bad')", "alternative"),
    ("binom.test(2, 5, conf.level = 2)", "conf.level"),
    ("ks.test(1:3, 1:3, alternative = 'bad')", "alternative"),
    ("ks.test(1:3, c(NA_real_))", "not enough 'y'"),
    ("ks.test(1:3, 'nonexistent_cdf_fn')", "not found"),
    ("ks.test(1:3, function(x) stop('cdf_err'))", "cdf_err"),
    ("ks.test(1:3, function(x) 0.5)", "matching length"),
    ("var.test(1:3, 1:3, ratio = 0)", "positive"),
    ("var.test(1:3, 1:3, alternative = 'bad')", "alternative"),
    ("var.test(1:3, 1:3, conf.level = 2)", "conf.level"),
    ("var.test(1:3, 1)", "not enough"),
    ("cor.test(1:4, 1:4, alternative = 'bad')", "alternative"),
    (
        "cor.test(1:4, 1:4, method = NA_character_)",
        "invalid 'method'",
    ),
    ("cor.test(1:4, 1:4, method = 'bad')", "method"),
    ("cor.test(1:4, 1:4, conf.level = 2)", "conf.level"),
    ("kmeans(matrix(1:4, 2, 2), 1, iter.max = 0)", "positive"),
    (
        "kmeans(matrix(1:4, 2, 2), 1, algorithm = NA_character_)",
        "invalid 'algorithm'",
    ),
    (
        "kmeans(matrix(1:4, 2, 2), NA_integer_)",
        "invalid 'centers'",
    ),
    ("kmeans(matrix(1:4, 2, 2), -1L)", "invalid 'centers'"),
    ("kmeans(matrix(1:4, 2, 2), 0L)", "k == 0"),
    ("kmeans(matrix(1:6, 3, 2), matrix(1:3, 1, 3))", "dimensions"),
];

/// Verifies `prop.test`, `binom.test`, `ks.test`, `var.test`, `cor.test`, `shapiro.test`, and `kmeans` error branches.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_htest_prop_ks_and_kmeans_errors() -> RookResult<()> {
    assert_all_err_substr(
        &[
            "prop.test(structure(list(1, 2, 3, 4), dim = c(2L, 2L)))",
            "prop.test(new.env(), 10)",
            "prop.test(5, new.env())",
            "prop.test(5, 10, p = new.env())",
            "binom.test(new.env(), 5)",
            "binom.test(2, new.env())",
            "binom.test(2, 5, p = new.env())",
            "ks.test(new.env(), 1:3)",
            "ks.test(1:3, function(x) new.env())",
            "var.test(1:3, 1:3, ratio = new.env())",
            "var.test(new.env(), 1:3)",
            "var.test(1:3, new.env())",
            "cor.test(new.env(), 1:4)",
            "shapiro.test(new.env())",
            "kmeans(new.env(), 2)",
            "kmeans(matrix(1:4, 2, 2), 1, iter.max = new.env())",
            "kmeans(matrix(1:4, 2, 2), 1, nstart = new.env())",
            "kmeans(matrix(1:4, 2, 2), new.env())",
            "kmeans(matrix(1:6, 3, 2), structure(list(1, 2), dim = c(1L, 2L)))",
        ],
        "cannot coerce",
    )?;
    assert_all_err_substr(
        &[
            "prop.test()",
            "prop.test(5, 10, correct = NA)",
            "ks.test()",
            "ks.test(1:3)",
            "var.test()",
            "var.test(1:3)",
            "cor.test()",
            "cor.test(1:4)",
            "shapiro.test()",
            "kmeans()",
            "kmeans(matrix(c(1, NA, 3, 4), 2, 2), 1)",
            "kmeans(matrix(1:4, 2, 2))",
        ],
        "missing",
    )?;
    assert_all_err_substr(
        &[
            "prop.test(numeric(0), numeric(0))",
            "prop.test(c(1, 2), c(5))",
            "prop.test(-1, 5)",
            "prop.test(6, 5)",
            "prop.test(1, 0)",
            "prop.test(Inf, 5)",
            "prop.test(1, Inf)",
        ],
        "invalid counts",
    )?;
    assert_all_err_substr(
        &[
            "prop.test(5, 10, alternative = NA_character_)",
            "binom.test(2, 5, alternative = NA_character_)",
            "ks.test(1:3, 1:3, alternative = NA_character_)",
            "var.test(1:3, 1:3, alternative = NA_character_)",
            "cor.test(1:4, 1:4, alternative = NA_character_)",
        ],
        "invalid 'alternative'",
    )?;
    assert_err_cases(HTEST_PROP_KS_KMEANS_ERR_CASES)
}

/// Exhaustive branch, asymptotic/exact, and error-path tests for `stats_htest.rs`.
///
/// # Returns
/// `Ok(())` when all `"htest"` and `kmeans` edge and error branches pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_htest_and_kmeans_edge_and_error_coverage() -> RookResult<()> {
    verify_htest_and_kmeans_positive_edges()?;
    verify_htest_location_and_table_errors()?;
    verify_htest_prop_ks_and_kmeans_errors()
}

/// Error cases for `summary.lm`, `predict.lm`, and `glm.fit`.
const LM_PREDICT_GLM_FIT_ERR_CASES: &[(&str, &str)] = &[
    (
        "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, interval = NA_character_)",
        "invalid 'interval'",
    ),
    (
        "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3), model = FALSE, x = FALSE); predict(f, se.fit = TRUE)",
        "lacks 'model' or 'x'",
    ),
    (
        "f_nd <- lm(y ~ z_missing_var, data = data.frame(y = 1:3, z_missing_var = 1:3)); predict(f_nd, newdata = data.frame(other = 1:2))",
        "not found",
    ),
    (
        "predict.lm(list(model = data.frame(), terms = ~ .), se.fit = TRUE)",
        "no 'data'",
    ),
    (
        "predict.lm(list(model = data.frame(x = 1:2), terms = ~ z_missing), se.fit = TRUE)",
        "not found in model.frame",
    ),
    (
        "predict.lm(list(terms = y ~ .), newdata = NULL, se.fit = TRUE)",
        "lacks 'model' or 'x'",
    ),
    ("poisson(link = NA_character_)", "invalid 'link'"),
    ("quasi(link = NA_character_)", "invalid 'link'"),
    ("quasi(variance = NA_character_)", "invalid 'variance'"),
    ("quasi(link = 'badlink')", "unrecognized GLM link"),
    (
        "glm.fit(cbind(1, 1:2), 1:2, family = 123)",
        "not a valid GLM family",
    ),
    (
        "glm.fit(cbind(1, 1:2), 1:2, family = list(family = 'unknown'))",
        "unknown GLM family",
    ),
    (
        "glm.fit(cbind(1, 1:2), 1:2, family = list(family = 'gaussian', link = 'bad'))",
        "unrecognized GLM link",
    ),
    (
        "glm.fit(cbind(1, 1:2), 1:2, family = 'nonexistent_fam')",
        "not found",
    ),
    (
        "glm.fit(cbind(1, 1:2), 1:2, family = function() stop('fam_cb_err'))",
        "fam_cb_err",
    ),
    (
        "bad_fam_fn <- function() stop('bf_err'); glm.fit(cbind(1, 1:2), 1:2, family = 'bad_fam_fn')",
        "bf_err",
    ),
    (
        "glm.fit(cbind(1, 1:2), cbind(c(-1, 2), c(2, 2)), family = binomial())",
        "negative counts",
    ),
    ("glm.fit(cbind(1, 1:2), c(1, Inf))", "least-squares QR"),
];

/// Verifies `summary.lm`, `predict.lm`, and `glm.fit`/`glm` family validation error edges.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_lm_summary_predict_and_glm_fit_errors() -> RookResult<()> {
    assert_all_err_substr(
        &[
            "summary.lm(list(coefficients = new.env()))",
            "summary.lm(list(coefficients = 1, qr = list(cov.unscaled = new.env())))",
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, level = new.env())",
            "predict.lm(list(x = new.env()), se.fit = TRUE)",
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = new.env()), se.fit = TRUE)",
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list(r11.inv = new.env())), se.fit = TRUE)",
            "predict.lm(list(terms = 123), newdata = data.frame(x = 1))",
            "f_nd2 <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f_nd2, newdata = structure(list(x = list(new.env())), class = 'data.frame', row.names = 1L))",
            "predict.lm(list(model = data.frame(x = 1:2), terms = 123L), se.fit = TRUE)",
            "glm.control(epsilon = new.env())",
            "glm.control(maxit = new.env())",
            "glm.fit(new.env(), 1:2)",
            "glm.fit(cbind(1, 1:2), 1:2, weights = new.env())",
            "glm.fit(cbind(1, 1:2), 1:2, offset = new.env())",
            "glm.fit(cbind(1, 1:2), new.env())",
            "glm.fit(cbind(1, 1:2), structure(list(1, 2, 3, 4), dim = c(2L, 2L)), family = binomial())",
            "glm.fit(cbind(1, 1:2), list(new.env(), new.env()), family = binomial())",
            "glm(123)",
            "y_bad <- new.env(); x_ok <- 1; glm(y_bad ~ x_ok)",
            "summary.glm(list(coefficients = new.env()))",
            "summary.glm(list(coefficients = 1, family = gaussian(), qr = list(cov.unscaled = new.env())))",
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = new.env()))",
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list(r11.inv = new.env())))",
            "confint(list(), level = new.env())",
            "AIC(list(), k = new.env())",
            "AIC(structure(list(new.env()), class = 'logLik'))",
        ],
        "cannot coerce",
    )?;
    assert_all_err_substr(
        &[
            "summary.lm()",
            "summary.lm(list())",
            "summary.lm(list(coefficients = 1))",
            "summary.lm(list(coefficients = 1, qr = list()))",
            "predict.lm()",
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, se.fit = NA)",
            "predict.lm(list(x = matrix(1, 2, 1)), se.fit = TRUE)",
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1), se.fit = TRUE)",
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list()), se.fit = TRUE)",
            "glm.control(trace = NA)",
            "glm.fit()",
            "glm.fit(cbind(1, 1:2))",
        ],
        "missing",
    )?;
    assert_err_cases(LM_PREDICT_GLM_FIT_ERR_CASES)
}

/// Error cases for `glm`, `residuals.glm`, `predict.glm`, `logLik`, `AIC`, and `print.anova`.
const GLM_DIAG_ERR_CASES: &[(&str, &str)] = &[
    ("glm(y ~ ., data = NULL)", "no 'data'"),
    (
        "glm(y ~ f, data = data.frame(y = 1:2, f = factor(c('a', 'b'))), contrasts = list(f = 'bad'))",
        "unknown contrast",
    ),
    (
        "glm(y ~ x, family = binomial, data = data.frame(y = c(-1, 0.5), x = 1:2))",
        "0 <= y <= 1",
    ),
    (
        "glm(y ~ x, data = data.frame(y = c(1, Inf), x = 1:2))",
        "least-squares QR",
    ),
    (
        "residuals.glm(list(), type = NA_character_)",
        "invalid 'type'",
    ),
    (
        "predict.glm(list(), type = NA_character_)",
        "invalid 'type'",
    ),
    ("predict.glm(list())", "lacks 'model' or 'x'"),
    ("logLik(list())", "not a fitted"),
    ("AIC(list())", "not a fitted"),
    ("AIC(list(), list())", "not a fitted"),
    (
        "local({ print.data.frame <- function(x, ...) stop('pa_err'); print.anova(list()) })",
        "pa_err",
    ),
];

/// Verifies `glm`, `summary.glm`, `residuals.glm`, `predict.glm`, `AIC`, `anova`, and diagnostic error edges.
///
/// # Returns
/// `Ok(())` when all diagnostic error edges match.
///
/// # Errors
/// Propagates failed error assertions.
#[test]
fn phase5_model_diagnostics_and_glm_error_edges() -> RookResult<()> {
    verify_lm_summary_predict_and_glm_fit_errors()?;
    assert_all_err_substr(
        &[
            "glm(y ~ x, family = 123, data = data.frame(y = 1:2, x = 1:2))",
            "residuals.glm(list(family = 123))",
            "predict.glm(list(family = 123))",
        ],
        "not a valid GLM family",
    )?;
    assert_all_err_substr(
        &[
            "glm()",
            "glm(y ~ x, data = data.frame(y = 1:2, x = 1:2), x = NA)",
            "glm(y ~ x, data = data.frame(y = 1:2, x = 1:2), model = NA)",
            "summary.glm()",
            "summary.glm(list())",
            "summary.glm(list(coefficients = 1))",
            "summary.glm(list(coefficients = 1, family = gaussian()))",
            "summary.glm(list(coefficients = 1, family = gaussian(), qr = list()))",
            "residuals.glm()",
            "vcov.glm()",
            "vcov.glm(list())",
            "predict.glm()",
            "predict.glm(list(), se.fit = NA)",
            "predict.glm(list(x = matrix(1, 2, 1)))",
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1))",
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list()))",
            "confint(structure(list(), class = 'glm'))",
            "hatvalues(list())",
            "rstandard(list())",
            "anova(list())",
            "vcov(list())",
            "confint(list())",
            "anova()",
        ],
        "missing",
    )?;
    assert_err_cases(GLM_DIAG_ERR_CASES)
}
