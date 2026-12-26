// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5.5.1–5.5.3 integration tests for Wilkinson-Rogers formulas, contrasts, `lm`, and `IRLS` `glm`.

use super::{assert_all_err_substr, assert_checks, assert_err_cases, assert_session_checks, run_r};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::stats_models::{TermsSpec, build_design_matrix_from_frame};
use rook_eval::value::RVal;

/// Verifies Wilkinson-Rogers formula parsing, `na.omit`/`na.pass`, contrasts, `model.frame`, and `model.matrix`.
///
/// # Arguments
/// * `sess` - Active `RSession` retaining `df_mod` for `lm` fitting.
///
/// # Returns
/// `Ok(())` when all formula, contrast, and design-matrix checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_formulas_contrasts_and_design(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        f_parsed <- as.formula("y ~ (a + b)^2 - a:b + I(a^2) + offset(off) - 1", env = globalenv())
        trm <- terms(f_parsed)
        trm_del <- delete.response(trm)
        f_plus0 <- terms(y ~ a + 0)
        f_plus1 <- terms(y ~ 0 + a + 1)
        f_min0 <- terms(y ~ a - 0)
        f_un <- terms(y ~ +a + (-1) + (-b))
        f_dbl <- terms(y ~ a - 1.0 + 0.0)

        df_na <- data.frame(y = c(2, 4, NA, 8, 10), x = 1:5, g = factor(c("a", "b", "a", "b", "a")),
            o = ordered(c("lo", "md", "hi", "lo", "md"), levels = c("lo", "md", "hi")),
            ch = c("p", NA, "q", "p", "q"), lg = c(TRUE, FALSE, TRUE, NA, TRUE), rw = as.raw(1:5), cx = c(1+0i, 2+0i, 3+0i, 4+0i, 5+0i))
        df_na$mat <- cbind(m1 = 1:5, m2 = c(10, 20, 30, 40, 50))
        df_omit <- na.omit(df_na)
        df_pass <- na.pass(df_na)
        v_omit <- na.omit(c(1, NA, 3))
        v_clean <- na.omit(c(1, 2, 3))

        ct3 <- contr.treatment(3L); ct_id <- contr.treatment(c("a", "b"), contrasts = FALSE)
        cs3 <- contr.sum(3L); cs_id <- contr.sum(3L, contrasts = FALSE)
        ch3 <- contr.helmert(3L); ch_id <- contr.helmert(3L, contrasts = FALSE)
        cp4 <- contr.poly(5L, scores = c(1, 2, 4, 7, 11)); cp_id <- contr.poly(3L, contrasts = FALSE)

        fac <- factor(c("a", "b", "c", "a", "b", "c"))
        ord_f <- ordered(c("s", "m", "l"), levels = c("s", "m", "l"))
        c_ord_def <- contrasts(ord_f)
        c_unord_def <- contrasts(fac)
        contrasts(fac) <- "contr.sum"
        c_after <- contrasts(fac)

        df_mod <- data.frame(y = c(3.1, 5.0, 7.2, 8.9, 11.1, 13.0, 6.2, 8.1), x1 = c(1, 2, 3, 4, 5, 6, 2, 3),
            x2 = c(0, 1, 0, 1, 0, 1, 2, 2), g = factor(c("A", "A", "B", "B", "C", "C", "A", "B")),
            w = c(1, 1, 2, 2, 1, 1, 1, 0), off = rep(0.5, 8L), keep = rep(TRUE, 8L))
        mf <- model.frame(y ~ x1 + g + offset(off), data = df_mod, weights = w, subset = keep)
        mf_idem <- model.frame(mf)
        mm_noint <- model.matrix(~ g + x1 - 1, data = df_mod)
        mm_inter_only <- model.matrix(~ g:x1 - 1, data = df_mod)
        mm_custom <- model.matrix(~ g + x1, data = df_mod, contrasts.arg = list(g = "contr.helmert"))
        mm_matcol <- model.matrix(~ mat, data = df_omit)

        list(
            terms_ok = inherits(trm, "terms") && attr(trm, "intercept") == 0L && attr(trm_del, "response") == 0L &&
                       attr(f_plus0, "intercept") == 0L && attr(f_plus1, "intercept") == 1L && attr(f_min0, "intercept") == 1L &&
                       attr(f_un, "intercept") == 0L && attr(f_dbl, "intercept") == 0L,
            na_ok = nrow(df_omit) == 2L && inherits(attr(df_omit, "na.action"), "omit") && nrow(df_pass) == 5L &&
                    length(v_omit) == 2L && length(v_clean) == 3L && nrow(na.omit(df_omit)) == 2L,
            contr_ok = all(dim(ct3) == c(3L, 2L)) && all(dim(ct_id) == c(2L, 2L)) && all(colSums(cs3) == 0) &&
                       all(dim(cs_id) == c(3L, 3L)) && all(dim(ch3) == c(3L, 2L)) && all(dim(ch_id) == c(3L, 3L)) &&
                       colnames(cp4)[4] == "^4" && all(dim(cp_id) == c(3L, 3L)) &&
                       colnames(c_ord_def)[1] == ".L" && ncol(c_unord_def) == 2L && all(colSums(c_after) == 0),
            mf_mm_ok = identical(mf, mf_idem) && length(model.response(mf)) == 8L && is.null(model.response(model.frame(~ x1, data = df_mod))) &&
                       length(model.weights(mf)) == 8L && length(model.offset(mf)) == 8L &&
                       ncol(mm_noint) == 4L && ncol(mm_inter_only) == 3L && ncol(mm_custom) == 4L && ncol(mm_matcol) == 3L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `lm`, `lm.fit`/`lm.wfit`, `summary.lm`, `predict.lm`, `anova.lm`, and regression diagnostics.
///
/// # Arguments
/// * `sess` - Active `RSession` containing `df_mod`.
///
/// # Returns
/// `Ok(())` when all `lm` fits, predictions, and diagnostics pass.
///
/// # Errors
/// Propagates assertion failures or missing summary stdout.
fn verify_lm_fits_predictions_and_diagnostics(sess: &mut RSession) -> RookResult<()> {
    let stdout = assert_session_checks(
        sess,
        r#"
        fit1 <- lm(y ~ x1, data = df_mod)
        fit2 <- lm(y ~ x1 + x2 + g, data = df_mod, x = TRUE)
        fit_dot <- lm(y ~ ., data = df_mod[, c("y", "x1", "x2")])
        fit_w <- lm(y ~ x1 + x2, data = df_mod, weights = w, offset = off)
        fit_noint <- lm(y ~ x1 - 1, data = df_mod)
        df_alias <- data.frame(y = c(1, 3, 4, 7, 8), x1 = 1:5, dup = 2 * (1:5))
        fit_alias <- lm(y ~ x1 + dup, data = df_alias)

        lf_raw <- lm.fit(cbind(1, 1:5), c(2, 4, 6, 8, 10))
        lwf_raw <- lm.wfit(cbind(1, 1:5), c(3, 5, 7, 9, 11), w = rep(2, 5), offset = rep(1, 5))

        s2 <- summary(fit2)
        s_noint <- summary(fit_noint)
        print(fit2)
        print(s2)

        p_train <- predict(fit2)
        p_se <- predict(fit2, se.fit = TRUE)
        nd <- data.frame(x1 = c(2.5, 4.5), x2 = c(1, 0), g = factor(c("A", "C"), levels = c("A", "B", "C")))
        p_conf <- predict(fit2, newdata = nd, interval = "confidence")
        p_pred <- predict(fit1, newdata = data.frame(x1 = c(2, 4)), interval = "prediction", level = 0.90)

        an_seq <- anova(fit2)
        an_nest <- anova(fit1, fit2)
        print(an_seq)

        ll2 <- logLik(fit2); print(ll2)
        aic_one <- AIC(fit1); bic_one <- BIC(fit1); aic_ll <- AIC(ll2); aic_cmp <- AIC(fit1, fit2)
        ci2 <- confint(fit2); vc2 <- vcov(fit2)
        hv <- hatvalues(fit2); rs <- rstandard(fit2); rt_st <- rstudent(fit2); cd <- cooks.distance(fit2)

        coef.myobj <- function(object, ...) c(custom = 123)
        s3_coef <- coefficients(structure(list(), class = "myobj"))

        list(
            mm_fit_ok = all(dim(model.matrix(fit2)) == c(8L, 5L)) && all(dim(model.matrix(fit1)) == c(8L, 2L)),
            lm_fits = abs(coef(lf_raw)[2] - 2) < 1e-12 && abs(coef(lwf_raw)[2] - 2) < 1e-12 &&
                      fit_alias$rank == 2L && is.na(coef(fit_alias)["dup"]) &&
                      length(coef(fit_dot)) == 3L && nobs(fit_w) == 7L && s2$r.squared > 0.95 && s_noint$r.squared > 0.9,
            pred_ok = all(abs(p_train - fitted(fit2)) < 1e-12) && length(p_se$se.fit) == 8L &&
                      all(dim(p_conf) == c(2L, 3L)) && all(p_conf[, "lwr"] < p_conf[, "upr"]) &&
                      all(dim(p_pred) == c(2L, 3L)) && all(p_pred[, "lwr"] < p_pred[, "upr"]),
            anova_ok = nrow(an_seq) == 4L && nrow(an_nest) == 2L && is.finite(an_nest$F[2]),
            diag_ok = is.finite(aic_one) && is.finite(bic_one) && is.finite(aic_ll) && nrow(aic_cmp) == 2L &&
                      all(dim(ci2) == c(5L, 2L)) && all(dim(vc2) == c(5L, 5L)) &&
                      abs(deviance(fit1) - sum(resid(fit1)^2)) < 1e-11 && df.residual(fit2) == 3L &&
                      length(hv) == 8L && length(rs) == 8L && length(rt_st) == 8L && length(cd) == 8L &&
                      abs(sum(hv) - 5) < 1e-10 && s3_coef == 123
        )
        "#,
    )?;
    if !stdout.contains("Multiple R-squared:") || !stdout.contains("'log Lik.'") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing summary.lm / logLik print output in `{stdout}`"),
        });
    }
    Ok(())
}

/// Verifies Phase 5.5.1–5.5.2 Wilkinson-Rogers formulas, contrasts, `model.frame`, `model.matrix`, and `lm`.
///
/// # Returns
/// `Ok(())` when all formula, contrast, and `lm` checks pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_5_formulas_contrasts_and_lm_suite() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_formulas_contrasts_and_design(&mut sess)?;
    verify_lm_fits_predictions_and_diagnostics(&mut sess)?;

    assert_err_cases(&[
        ("as.formula(123)", "cannot coerce"),
        ("as.formula('')", "empty formula"),
        ("terms(y ~ .)", "no 'data' argument"),
        ("terms(y ~ (a + b)^0)", "invalid power"),
        ("na.fail(c(1, NA))", "missing values"),
        ("na.fail(data.frame(a = c(1, NA)))", "missing values"),
        ("contr.treatment(0)", "at least 1 level"),
        ("contr.sum(1)", "not enough degrees of freedom"),
        ("contr.helmert(1)", "not enough degrees of freedom"),
        ("contr.poly(3, scores = c(1, 1, 2))", "not all distinct"),
        (
            "f <- factor(c('a', 'b')); contrasts(f) <- 'bad'",
            "unknown contrast",
        ),
        (
            "f <- factor(c('a', 'b', 'c')); contrasts(f) <- matrix(1, 2, 1)",
            "does not match",
        ),
        ("lm(~ x, data = data.frame(x = 1:3))", "two-sided formula"),
        (
            "f <- lm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); predict(f, interval = 'bad')",
            "invalid 'interval'",
        ),
    ])
}

/// Runs all 7 `glm` families, link functions, predictions, residuals, and `summary.glm` checks.
///
/// # Returns
/// `Ok(())` when all `IRLS` `glm` checks and formatted outputs succeed.
///
/// # Errors
/// Propagates assertion failures or missing `glm` summary text.
fn verify_glm_families_and_summaries() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        df_g <- data.frame(x = c(0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0), cnt = c(1, 2, 3, 5, 8, 12, 18, 28),
            cnt_lin = c(4, 6, 7, 9, 11, 13, 14, 16), pos = c(2.1, 1.7, 1.3, 1.0, 0.8, 0.6, 0.5, 0.4),
            bin = c(0, 0, 0, 1, 0, 1, 1, 1), lgl = c(FALSE, FALSE, FALSE, TRUE, FALSE, TRUE, TRUE, TRUE),
            fac = factor(c("no", "no", "no", "yes", "no", "yes", "yes", "yes")),
            succ = c(1, 2, 3, 5, 6, 8, 9, 10), fail = c(9, 8, 7, 5, 4, 2, 1, 0))

        g_gaus <- glm(pos ~ x, family = "gaussian", data = df_g, x = TRUE)
        g_pois_log <- glm(cnt ~ x, family = poisson, data = df_g)
        g_pois_sq <- glm(cnt_lin ~ x, family = poisson(link = "sqrt"), data = df_g)
        g_pois_id <- glm(cnt_lin ~ x, family = poisson(link = identity), data = df_g)
        g_bin_lgt <- glm(bin ~ x, family = binomial(), data = df_g)
        g_bin_prb <- glm(lgl ~ x, family = binomial(link = probit), data = df_g)
        g_bin_cll <- glm(fac ~ x, family = binomial("cloglog"), data = df_g)
        g_bin_mat <- glm(cbind(succ, fail) ~ x, family = binomial, data = df_g)
        g_gam_inv <- glm(pos ~ x, family = Gamma(), data = df_g)
        g_gam_log <- glm(pos ~ x, family = Gamma(link = "log"), data = df_g)
        g_qbin <- glm(cbind(succ, fail) ~ x, family = quasibinomial(), data = df_g)
        g_qpois <- glm(cnt ~ x, family = quasipoisson(), data = df_g)
        g_q0 <- glm(pos ~ x, family = quasi(link = "identity", variance = "constant"), data = df_g)
        g_q1 <- glm(cnt ~ x, family = quasi(link = "log", variance = "mu"), data = df_g)
        g_q2 <- glm(pos ~ x, family = quasi(link = "log", variance = "mu^2"), data = df_g)
        g_q3 <- glm(cbind(succ, fail) ~ x, family = quasi(link = "logit", variance = "mu(1-mu)"), data = df_g)

        gf_raw <- glm.fit(cbind(1, df_g$x), df_g$cnt, family = poisson(), control = glm.control(epsilon = 1e-8, maxit = 30))

        sg_pois <- summary(g_pois_log)
        sg_gam <- summary(g_gam_log)
        sg_disp <- summary(g_qpois, dispersion = 1.5)
        print(g_pois_log)
        print(sg_pois)

        pr_link <- predict(g_bin_mat, type = "link", se.fit = TRUE)
        pr_resp <- predict(g_bin_mat, newdata = data.frame(x = c(1.0, 3.5)), type = "response", se.fit = TRUE)
        r_dev <- residuals(g_pois_log, type = "deviance")
        r_pea <- residuals(g_pois_log, type = "pearson")
        r_wrk <- residuals(g_pois_log, type = "working")
        r_rsp <- residuals.glm(g_pois_log, type = "response")

        vc_g <- vcov(g_pois_log)
        ci_g <- confint(g_pois_log)
        ll_p <- logLik(g_pois_log)
        ll_q <- logLik(g_qpois)
        an_g <- anova(glm(cnt ~ 1, family = poisson, data = df_g), g_pois_log)

        list(
            conv_all = g_gaus$converged && g_pois_log$converged && g_pois_sq$converged && g_pois_id$converged &&
                       g_bin_lgt$converged && g_bin_prb$converged && g_bin_cll$converged && g_bin_mat$converged &&
                       g_gam_inv$converged && g_gam_log$converged && g_qbin$converged && g_qpois$converged &&
                       g_q0$converged && g_q1$converged && g_q2$converged && g_q3$converged && gf_raw$converged,
            coef_match = max(abs(coef(gf_raw) - coef(g_pois_log))) < 1e-10 && coef(g_bin_mat)[2] > 0.5,
            disp_chk = sg_pois$dispersion == 1.0 && sg_gam$dispersion > 0 && sg_disp$dispersion == 1.5,
            pred_chk = length(pr_link$fit) == 8L && all(pr_resp$fit > 0 & pr_resp$fit < 1) && pr_resp$fit[1] < pr_resp$fit[2],
            res_chk = abs(sum(r_dev^2) - deviance(g_pois_log)) < 1e-9 && length(r_pea) == 8L && length(r_wrk) == 8L && length(r_rsp) == 8L,
            ic_chk = is.finite(AIC(g_gaus)) && is.finite(AIC(g_pois_log)) && is.finite(AIC(g_bin_mat)) && is.finite(AIC(g_gam_log)) &&
                     is.na(AIC(g_qpois)) && is.finite(ll_p) && is.na(ll_q) &&
                     all(dim(vc_g) == c(2L, 2L)) && all(dim(ci_g) == c(2L, 2L)) && nobs(g_pois_log) == 8L && nrow(an_g) == 2L
        )
        "#,
    )?;
    if !stdout.contains("Null Deviance:") || !stdout.contains("Residual deviance:") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing glm print output in `{stdout}`"),
        });
    }
    Ok(())
}

/// Verifies Phase 5.5.3 `glm` and `glm.fit` across all 7 families, link functions, residuals, and predictions.
///
/// # Returns
/// `Ok(())` when all `glm` checks and validation errors pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_5_glm_irls_all_families_suite() -> RookResult<()> {
    verify_glm_families_and_summaries()?;
    assert_err_cases(&[
        ("poisson(link = 'badlink')", "unrecognized GLM link"),
        ("quasi(variance = 'badvar')", "unknown quasi variance"),
        ("glm.control(epsilon = 0)", "invalid 'epsilon'"),
        ("glm(~ x, data = data.frame(x = 1:3))", "two-sided formula"),
        (
            "glm(y ~ x, family = binomial, data = data.frame(y = c(-0.2, 0.5), x = 1:2))",
            "0 <= y <= 1",
        ),
        (
            "g <- glm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); predict(g, type = 'bad')",
            "invalid predict.glm type",
        ),
        (
            "g <- glm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); residuals(g, type = 'bad')",
            "invalid residuals.glm type",
        ),
    ])
}

/// Exercises direct Rust `TermsSpec::parse_formula` and `build_design_matrix_from_frame` unit guards.
///
/// # Returns
/// `Ok(())` when all direct `TermsSpec` error guards trigger cleanly.
///
/// # Errors
/// Returns a quality-gate error if any invalid AST or frame unexpectedly succeeds.
fn verify_terms_spec_rust_api_guards() -> RookResult<()> {
    let plus_call = RVal::make_call(RVal::Symbol("+".to_owned()), Vec::new());
    let builtin_head_call = RVal::make_call(RVal::Builtin("~".to_owned()), Vec::new());
    let zero_arg_tilde = RVal::make_call(RVal::Symbol("~".to_owned()), Vec::new());
    ensure(
        TermsSpec::parse_formula(&RVal::Null, &[], 0).is_err()
            && TermsSpec::parse_formula(&plus_call, &[], 0).is_err()
            && TermsSpec::parse_formula(&builtin_head_call, &[], 0).is_err()
            && TermsSpec::parse_formula(&zero_arg_tilde, &[], 0).is_err(),
        "expected formula AST errors",
    )?;
    let raw_one_sided = RVal::make_call(
        RVal::Symbol("~".to_owned()),
        vec![(None, RVal::Symbol("z".to_owned()))],
    );
    let parsed_spec = TermsSpec::parse_formula(&raw_one_sided, &[], 77)?;
    let (empty_df, _) = run_r("data.frame(x = 1:2)")?;
    ensure(
        parsed_spec.formula_env == 77
            && build_design_matrix_from_frame(&parsed_spec, &RVal::Null, None).is_err()
            && build_design_matrix_from_frame(&parsed_spec, &empty_df.value, None).is_err(),
        "expected fallback_env 77 and design-matrix frame guards",
    )
}

/// Verifies NSE family shadowing, formula algebra, and contrast/design-matrix edge cases.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all formula and contrast edge cases pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_models_formula_and_contrast_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        df_v <- data.frame(y = c(1, 2, 3, 99), x = c(1, 2, 3, 4), keep = c(TRUE, TRUE, TRUE, FALSE))
        g_sub <- glm(y ~ x, family = gaussian, data = df_v, subset = keep)
        q_nse <- quasi(link = log, variance = "mu")
        shad_fam <- local({ poisson <- function(link) 99L; poisson(identity) })
        shad_prim <- local({ poisson <- identity; poisson(identity) })
        dc_fam <- do.call(poisson, list(link = identity))

        t_star <- terms(y ~ a * b)
        t_tf <- terms.formula(y ~ a + b)
        t_ivec <- terms(eval(call("~", quote(y), c(1L, 2L))))
        t_dvec <- terms(eval(call("~", quote(y), c(1.0, 2.0))))
        t_dup_off <- terms(y ~ offset(o) + offset(o) + a)
        t_nonsym <- terms(y ~ (function(z) z)(a))
        t_i1 <- terms(y ~ a + 1L)
        t_i0 <- terms(y ~ a + 0L)
        t_i2 <- terms(y ~ a + 2L)
        t_ina <- terms(y ~ a + NA_integer_)
        t_d2 <- terms(y ~ a + 2.5)
        t_dna <- terms(y ~ a + NA_real_)
        t_chr <- terms(y ~ a + "lit")
        f_bad_env <- y ~ x
        attr(f_bad_env, ".Environment") <- 123L
        del_be <- delete.response(f_bad_env)

        ct1 <- contr.treatment(1L)
        ct_na_lvl <- contr.treatment(c("a", NA))
        fac3 <- factor(c("a", "b", "c"))
        contrasts(fac3) <- "contr.treatment"
        contrasts(fac3) <- "contr.poly"
        c_no_contr <- contrasts(fac3, contrasts = FALSE)
        contrasts(fac3) <- matrix(c(1, 0, -1, 0, 1, -1), 3L, 2L)
        contrasts(fac3) <- matrix(c(1, 0, -1, 0, 1, -1), 3L, 2L, dimnames = list(NULL, c("u", "v")))
        ord1 <- ordered(c("a", "a"))
        c_ord1 <- contrasts(ord1)
        c_ord_noc <- contrasts(ordered(c("a", "b")), contrasts = FALSE)
        df_ord <- data.frame(y = c(1, 3, 6, 2, 5, 9), o3 = ordered(c("s", "m", "l", "s", "m", "l"), levels = c("s", "m", "l")),
            o1 = ordered(rep("only", 6L)), f_na = factor(c("a", "b", NA, "a", "b", "a")))
        df_ord$m_nocn <- matrix(1:12, 6L, 2L)
        df_ord$arr3 <- array(1:6, c(6L, 1L, 1L))
        mm_ord3 <- model.matrix(~ o3, data = df_ord)
        mm_ord1 <- model.matrix(~ o1, data = df_ord)
        mm_nocn <- model.matrix(~ m_nocn + arr3, data = df_ord)
        mf_na_pass <- model.frame(y ~ f_na, data = df_ord, na.action = na.pass)
        mm_na_fac <- model.matrix(structure(list(model = mf_na_pass), class = "lm"))
        t_from_mf <- terms(mf_na_pass)
        x_env <- 1:4
        mm_env <- model.matrix(~ x_env)
        mf_int_df <- model.frame(~ 1, data = data.frame(a = 1:3))
        mf_int_empty <- model.frame(~ 1)
        mf_same_var <- model.frame(x ~ x, data = data.frame(x = 1:3))
        mm_uncls_lst <- model.matrix(list(terms = ~ x), data = data.frame(x = 1:3))
        mm_other_cls <- model.matrix(structure(list(terms = ~ x), class = "other"), data = data.frame(x = 1:3))
        mm_lm_not_stored <- model.matrix(structure(list(terms = ~ x), class = "lm"), data = data.frame(x = 1:3))
        mm_glm_obj <- model.matrix(g_sub)
        mf_chr_omit <- model.frame(y ~ x, data = data.frame(y = c(1, NA, 3), x = 1:3), na.action = "na.omit")
        mf_null_na <- model.frame(y ~ x, data = data.frame(y = c(1, NA, 3), x = 1:3), na.action = NULL)
        na_lst <- na.omit(list(1, 2))
        mr_empty <- model.response(data.frame())

        list(
            vm_nse_ok = nobs(g_sub) == 3L && q_nse$link == "log" && shad_fam == 99L && is.function(shad_prim) && dc_fam$link == "identity",
            alg_ok = length(attr(t_star, "term.labels")) == 3L && inherits(t_tf, "terms") &&
                     length(attr(t_ivec, "term.labels")) == 1L && length(attr(t_dvec, "term.labels")) == 1L &&
                     attr(t_dup_off, "intercept") == 1L && length(attr(t_nonsym, "term.labels")) == 1L &&
                     attr(t_i1, "intercept") == 1L && attr(t_i0, "intercept") == 0L &&
                     length(attr(t_i2, "term.labels")) == 2L && length(attr(t_ina, "term.labels")) == 2L &&
                     length(attr(t_d2, "term.labels")) == 2L && length(attr(t_dna, "term.labels")) == 2L &&
                     length(attr(t_chr, "term.labels")) == 2L && attr(del_be, "response") == 0L,
            contr_mm_ok = ncol(ct1) == 1L && nrow(ct_na_lvl) == 2L && ncol(c_no_contr) == 3L && ncol(c_ord1) == 1L && ncol(c_ord_noc) == 2L &&
                          ncol(mm_ord3) == 3L && ncol(mm_ord1) == 2L && ncol(mm_nocn) == 4L && any(is.nan(mm_na_fac)) &&
                          inherits(t_from_mf, "terms") && nrow(mm_env) == 4L && nrow(mf_int_df) == 3L && nrow(mf_int_empty) == 0L && ncol(mf_same_var) == 1L &&
                          nrow(mm_uncls_lst) == 3L && nrow(mm_other_cls) == 3L && nrow(mm_lm_not_stored) == 3L && nrow(mm_glm_obj) == 3L &&
                          nrow(mf_chr_omit) == 2L && nrow(mf_null_na) == 2L && length(na_lst) == 2L && is.null(mr_empty)
        )
        "#,
    )?;
    Ok(())
}

/// Verifies rank-deficient, saturated, zero-weight, and minimal-summary `lm`/`glm` edge cases.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all `lm` and `glm` positive edge cases pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_models_lm_and_glm_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        lf_mid_alias <- lm.fit(cbind(1, 1:5, 1:5, (1:5)^2), c(1, 3, 7, 13, 21))
        lf_zero_col_norm <- lm.fit(cbind(1, 0, 1:4), 1:4)
        lf_wide <- lm.fit(matrix(c(1, 1, 1, 2, 1, 4), 2L, 3L), c(1, 3))
        df_s <- data.frame(y = c(2, 5, 9, 14), x1 = 1:4, x2 = c(0, 1, 0, 2), keep = c(TRUE, TRUE, TRUE, TRUE))
        fit_unw <- lm(y ~ x1, data = df_s, subset = keep, na.action = "na.omit", contrasts = list())
        fit_wt_s <- lm(y ~ x1, data = df_s, weights = c(1, 2, 1, 0))
        sum_wt_s <- summary(fit_wt_s)
        ll_wt_s <- logLik(fit_wt_s)
        fm_extr <- formula(fit_unw)
        fit_xm <- lm(y ~ x1, data = df_s, model = FALSE, x = TRUE)
        pr_xm <- predict(fit_xm, se.fit = TRUE)
        fit_sat <- lm(y ~ x1, data = data.frame(y = c(1, 3), x1 = c(1, 2)))
        sum_sat <- summary(fit_sat)
        pr_sat <- predict(fit_sat, se.fit = TRUE)
        rs_sat <- rstandard(fit_sat)
        rt_sat <- rstudent(fit_sat)
        cd_sat <- cooks.distance(fit_sat)
        an_sat <- anova(fit_sat)
        fit_df1 <- lm(y ~ x1, data = data.frame(y = c(1, 3.2, 4.9), x1 = c(1, 2, 3)))
        rt_df1 <- rstudent(fit_df1)
        fit_int_only <- lm(y ~ 1, data = df_s)
        sum_int_only <- summary(fit_int_only)
        fit_const_y <- lm(y ~ x1, data = data.frame(y = c(0, 0, 0, 0), x1 = 1:4))
        sum_const_y <- summary(fit_const_y)
        an_const_y <- anova(fit_const_y)
        fit_zero_col <- lm(y ~ 0, data = df_s)
        df_al2 <- data.frame(y = c(1, 3, 5, 8, 10), x1 = 1:5, dup = 2 * (1:5))
        an_alias <- anova(lm(y ~ x1 + dup, data = df_al2))
        an_rev <- anova(lm(y ~ x1 + x2, data = df_s), fit_unw)
        an_two_sat <- anova(lm(y ~ 1, data = data.frame(y = c(0, 0))), fit_sat)

        df_gz <- data.frame(x = 1:5, cnt0 = c(0, 2, 5, 9, 14), pos = c(1.2, 1.8, 2.5, 3.1, 4.0), w0 = c(1, 1, 1, 1, 0), off = rep(0.1, 5L), keep = rep(TRUE, 5L))
        g_w0_pois <- glm(cnt0 ~ x, family = poisson, data = df_gz, weights = w0, subset = keep, na.action = "na.omit", offset = off, contrasts = list(), control = list(epsilon = 1e-6, maxit = 25))
        g_w0_gam <- glm(pos ~ x, family = Gamma(link = "log"), data = df_gz, weights = w0)
        g_max1 <- glm(cnt0 ~ x, family = poisson, data = df_gz, control = list(maxit = 1))
        g_noint <- glm(cnt0 ~ x - 1, family = poisson, data = df_gz)
        g_zero_col <- glm(cnt0 ~ 0, family = poisson, data = df_gz)
        g_bin_zero_tot <- glm(cbind(c(0, 3, 7, 9), c(0, 7, 3, 1)) ~ c(1, 2, 3, 4), family = binomial, weights = c(1, 2, 1, 1))
        gf_full <- glm.fit(cbind(1, 1:4), c(0, 1, 0, 1), weights = rep(1, 4), offset = rep(0, 4), family = binomial())
        gf_bin_3d <- glm.fit(cbind(1, 1:3), array(c(0, 1, 0), c(3L, 1L, 1L)), family = binomial())
        gf_bin_1c <- glm.fit(cbind(1, 1:3), matrix(c(0, 1, 0), 3L, 1L), family = binomial())
        gf_w_all0 <- glm.fit(cbind(1, 1:3), c(1, 2, 3), weights = c(0, 0, 0))
        gf_chr_emp_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = character(0))
        gf_null_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = NULL)
        gf_list_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = list(family = "gaussian", link = "identity"))
        g_sat <- glm(y ~ x, family = gaussian, data = data.frame(y = c(1, 3), x = c(1, 2)))
        sg_sat <- summary(g_sat)
        pg_nose <- predict(g_w0_pois, se.fit = FALSE)
        sg_min <- summary.glm(list(coefficients = c(1.0), rank = 1L, df.residual = 1L, family = list(), qr = list(cov.unscaled = matrix(1.0, 1L, 1L))))
        sl_min <- summary.lm(list(coefficients = c(1.0), rank = 1L, df.residual = 1L, residuals = c(0.0, 0.0), fitted.values = c(1.0, 1.0), qr = list(cov.unscaled = matrix(1.0, 1L, 1L))))

        fv_alias <- fitted.values(fit_unw)
        nobs_unw <- nobs(fit_unw)
        pr_uncls <- predict(unclass(fit_unw), newdata = data.frame(x1 = c(2, 3)))
        hv_empty <- hatvalues(list(qr = list()))
        print.lm(NULL); print.summary.lm(NULL); print.glm(NULL); print.summary.glm(NULL)

        list(
            lm_e1 = lf_mid_alias$rank == 3L && lf_zero_col_norm$rank == 2L && lf_wide$rank == 2L && is.finite(sum_wt_s$r.squared) && is.finite(ll_wt_s) &&
                    inherits(fm_extr, "formula") && length(pr_xm$se.fit) == 4L &&
                    gf_bin_3d$converged && gf_bin_1c$converged && gf_w_all0$rank >= 0L && gf_chr_emp_fam$converged,
            lm_e2 = is.na(sum_sat$sigma) && all(is.na(pr_sat$se.fit)),
            lm_e3 = all(is.na(rs_sat)) && all(is.na(rt_sat)) && all(is.na(cd_sat)) && nrow(an_sat) == 2L && all(is.na(rt_df1)),
            lm_e4 = sum_int_only$r.squared == 0 && sum_const_y$r.squared == 0 && is.na(an_const_y[["F value"]][1L]),
            lm_e5 = fit_zero_col$rank == 0L && nrow(an_alias) == 3L && is.na(an_rev$F[2L]) && is.na(an_two_sat$F[2L]),
            glm_edge_ok = nobs(g_w0_pois) == 4L && is.finite(AIC(g_w0_gam)) && !g_max1$converged &&
                          length(coef(g_noint)) == 1L && g_zero_col$rank == 0L && g_bin_zero_tot$converged &&
                          gf_full$converged && gf_null_fam$converged && gf_list_fam$converged &&
                          is.na(sg_sat$dispersion) && length(pg_nose) == 5L && inherits(sg_min, "summary.glm") && inherits(sl_min, "summary.lm"),
            gen_ok = length(fv_alias) == 4L && nobs_unw == 4L && length(pr_uncls) == 2L && length(hv_empty) == 0L
        )
        "#,
    )?;
    Ok(())
}

/// Specific `(expression, expected_substring)` error cases for formula, `model.frame`, contrasts, and `lm`.
const FORMULA_CONTRAST_LM_ERR_CASES: &[(&str, &str)] = &[
    ("quasi(link = log, variance = stop('q_boom'))", "q_boom"),
    (
        "withCallingHandlers(model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = c('1', 'bad')), warning = function(w) stop('w_mf'))",
        "w_mf",
    ),
    (
        "f_w <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); withCallingHandlers(AIC(f_w, k = 'bad'), warning = function(w) stop('w_mod'))",
        "w_mod",
    ),
    ("as.formula('y ~ )')", "unexpected"),
    ("as.formula('1 + 2')", "not a '~' formula"),
    ("as.formula('123')", "not a '~' formula"),
    (
        "na.omit(structure(list(a = new.env(), b = c(1, NA)), class = 'data.frame', row.names = 1:2))",
        "not subsettable",
    ),
    (
        "model.frame(stop('resp_err') ~ x, data = data.frame(x = 1:2))",
        "resp_err",
    ),
    (
        "model.frame(y ~ stop('rhs_err'), data = data.frame(y = 1:2))",
        "rhs_err",
    ),
    (
        "model.frame(y ~ x, data = list(y = 1:3, x = 1:2))",
        "lengths differ",
    ),
    (
        "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), offset = 1:3)",
        "offsets",
    ),
    (
        "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = 1:3)",
        "weights",
    ),
    (
        "model.frame(y ~ x, data = data.frame(y = c(1, NA), x = 1:2), na.action = 'na.fail')",
        "missing values",
    ),
    ("model.response(1:3)", "model.frame"),
    ("contr.treatment(c(1L, 2L))", "invalid 'n'"),
    ("contr.treatment(-1L)", "invalid 'n'"),
    ("contr.treatment(character(0))", "empty levels"),
    (
        "contr.treatment(3L, base = 0)",
        "invalid number of levels or 'base'",
    ),
    ("contr.poly(1L)", "invalid levels"),
    ("contrasts(1:3)", "only to factors"),
    (
        "model.matrix(structure(list(model = structure(data.frame(x = 1:2), terms = ~ z)), class = 'lm'))",
        "not found in model.frame",
    ),
    (
        "x_nf <- 1:3; contrasts(x_nf) <- 'contr.sum'",
        "only to factors",
    ),
];

/// Grouped `(expected_substring, expressions)` error batches for formulas, `model.frame`, contrasts, and `lm`.
const FORMULA_CONTRAST_LM_SUBSTR_GROUPS: &[(&str, &[&str])] = &[
    (
        "no 'data'",
        &[
            "terms(y ~ (-.))",
            "terms(y ~ . + a)",
            "terms(y ~ a + .)",
            "terms(y ~ . - a)",
            "terms(y ~ a - .)",
            "terms(y ~ . : a)",
            "terms(y ~ a : .)",
            "terms(y ~ . * a)",
            "terms(y ~ a * .)",
            "terms(y ~ (.)^2)",
            "delete.response(~ .)",
            "model.frame(structure(data.frame(), terms = ~ .))",
            "model.frame(~ .)",
            "model.matrix(structure(list(model = structure(data.frame(), terms = ~ .)), class = 'lm'))",
            "model.matrix(~ .)",
            "lm(y ~ ., data = NULL)",
        ],
    ),
    (
        "cannot coerce",
        &[
            "as.formula(NA_character_)",
            "as.formula(quote(a + b))",
            "as.formula(quote((1)(x)))",
            "as.formula(list(1))",
            "as.formula(list(other = 1))",
            "terms(123)",
            "delete.response(123)",
            "model.frame(123)",
            "model.frame(data.frame(x = 1:2))",
            "model.frame(structure(data.frame(x = 1:2), terms = 123L))",
            "model.frame(y ~ offset(off), data = list(y = 1:2, off = list(new.env(), new.env())))",
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), offset = new.env())",
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = new.env())",
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), subset = new.env())",
            "contr.treatment(new.env())",
            "contr.treatment(3L, base = new.env())",
            "contr.sum(new.env())",
            "contr.poly(new.env())",
            "contr.poly(3L, scores = new.env())",
            "f <- factor(c('a', 'b')); contrasts(f) <- new.env()",
            "model.matrix(123)",
            "x_bad <- new.env(); model.matrix(~ x_bad)",
            "model.matrix(structure(list(model = 123), class = 'lm'))",
            "lm.fit(new.env(), 1:2)",
            "lm.fit(cbind(1, 1:2), new.env())",
            "lm.wfit(cbind(1, 1:2), 1:2, w = new.env())",
            "lm.fit(cbind(1, 1:2), 1:2, offset = new.env())",
            "lm.fit(cbind(1, 1:2), 1:2, tol = new.env())",
            "lm(123)",
            "y_bad <- new.env(); x_ok <- 1; lm(y_bad ~ x_ok)",
        ],
    ),
    (
        "missing",
        &[
            "as.formula()",
            "terms()",
            "delete.response()",
            "na.omit()",
            "model.frame()",
            "model.response()",
            "contr.treatment()",
            "contr.treatment(3L, contrasts = NA)",
            "contr.sum()",
            "contr.sum(3L, contrasts = NA)",
            "contr.poly()",
            "contr.poly(3L, contrasts = NA)",
            "contrasts()",
            "contrasts(factor('a'), contrasts = NA)",
            "model.matrix()",
            "lm.fit()",
            "lm()",
            "lm(y ~ x, data = data.frame(y = 1:2, x = 1:2), x = NA)",
            "lm(y ~ x, data = data.frame(y = 1:2, x = 1:2), model = NA)",
        ],
    ),
    (
        "least-squares QR",
        &[
            "lm.fit(matrix(numeric(0), 0, 1), numeric(0))",
            "lm.fit(cbind(1, 1:3), 1:2)",
            "lm.fit(cbind(1, 1:2), c(1, NA))",
            "lm.fit(cbind(1, c(1, NA)), 1:2)",
            "lm(y ~ x, data = data.frame(y = c(1, Inf), x = 1:2))",
        ],
    ),
    (
        "invalid number of levels",
        &[
            "contrasts(factor(character(0)))",
            "f0 <- factor(character(0)); model.matrix(~ f0)",
            "f0 <- factor(character(0)); model.matrix(~ f0 - 1)",
        ],
    ),
    (
        "weights must be finite",
        &[
            "lm.wfit(cbind(1, 1:2), 1:2, w = 1:3)",
            "lm.wfit(cbind(1, 1:2), 1:2, w = c(1, -1))",
            "lm.wfit(cbind(1, 1:2), 1:2, w = c(1, Inf))",
        ],
    ),
    (
        "offset must be finite",
        &[
            "lm.fit(cbind(1, 1:2), 1:2, offset = 1:3)",
            "lm.fit(cbind(1, 1:2), 1:2, offset = c(1, NA))",
        ],
    ),
    (
        "unknown contrast",
        &[
            "model.matrix(~ f, data = data.frame(f = factor(c('a', 'b'))), contrasts.arg = list(f = 'bad'))",
            "lm(y ~ f, data = data.frame(y = 1:2, f = factor(c('a', 'b'))), contrasts = list(f = 'bad'))",
        ],
    ),
];

/// Verifies formula, `terms`, `na.omit`, `model.frame`, contrasts, `model.matrix`, and `lm` error branches.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_formula_contrast_and_lm_errors() -> RookResult<()> {
    for &(needle, cases) in FORMULA_CONTRAST_LM_SUBSTR_GROUPS {
        assert_all_err_substr(cases, needle)?;
    }
    assert_err_cases(FORMULA_CONTRAST_LM_ERR_CASES)
}

/// Exhaustive formula, contrast, `lm`, `glm`, and `TermsSpec` unit coverage for `stats_models.rs` and `vm.rs`.
///
/// # Returns
/// `Ok(())` when all formula, contrast, and model edge cases pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_models_lm_glm_edge_coverage() -> RookResult<()> {
    verify_terms_spec_rust_api_guards()?;
    let mut sess = RSession::default();
    verify_models_formula_and_contrast_edges(&mut sess)?;
    verify_models_lm_and_glm_edges(&mut sess)?;
    verify_formula_contrast_and_lm_errors()
}
