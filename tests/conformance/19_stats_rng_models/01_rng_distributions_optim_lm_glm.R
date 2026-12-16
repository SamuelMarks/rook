# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 19: Deterministic PRNGs, Special Math, 20 d/p/q/r Distributions, FFT, Optim, lm, glm, and htest.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. `set.seed` / `.Random.seed` reproducibility + special math & extreme log-tail d/p/q/r accuracy
set.seed(2026L)
saved_seed <- .Random.seed
r1 <- c(rnorm(2L), rgamma(2L, shape = 2.5), rpois(2L, lambda = 4.0), rbinom(2L, size = 10L, prob = 0.3))
.Random.seed <- saved_seed
r2 <- c(rnorm(2L), rgamma(2L, shape = 2.5), rpois(2L, lambda = 4.0), rbinom(2L, size = 10L, prob = 0.3))
lp_tail <- pnorm(8.0, lower.tail = FALSE, log.p = TRUE)
q_inv <- qnorm(lp_tail, lower.tail = FALSE, log.p = TRUE)
dist_ok <- all(is.finite(c(
  dunif(0.5), dexp(1.0), dchisq(2.0, df = 3.0), dt(0.5, df = 5.0),
  df(1.2, df1 = 3.0, df2 = 5.0), dbeta(0.4, 2.0, 3.0), dlnorm(1.5),
  dweibull(1.0, shape = 2.0), dcauchy(0.0), dlogis(0.0),
  dgeom(2L, prob = 0.4), dnbinom(3L, size = 5.0, prob = 0.5),
  dhyper(2L, m = 5L, n = 5L, k = 4L), dwilcox(3.0, m = 4L, n = 4L),
  dsignrank(3.0, n = 4L), lgamma(5.0), digamma(2.0), beta(2.0, 3.0)
)))
print(identical(r1, r2) && abs(q_inv - 8.0) < 1e-8 && dist_ok)
# CHECK: [1] TRUE

# 2. `fft`, `integrate`, `uniroot`, and `optim`
sig <- c(1.0, 2.0, 3.0, 4.0)
inv_sig <- Re(fft(fft(sig), inverse = TRUE)) / length(sig)
quad <- integrate(function(x) x * x, lower = 0.0, upper = 3.0)
root <- uniroot(function(x) x * x - 2.0, interval = c(0.0, 2.0))
opt <- optim(c(0.0, 0.0), function(p) (p[1L] - 3.0)^2 + (p[2L] + 2.0)^2, method = "BFGS")
print(
  max(abs(inv_sig - sig)) < 1e-10 &&
    abs(quad$value - 9.0) < 1e-6 &&
    abs(root$root - sqrt(2.0)) < 1e-6 &&
    max(abs(opt$par - c(3.0, -2.0))) < 1e-4
)
# CHECK-NEXT: [1] TRUE

# 3. `lm`, `glm` (binomial IRLS), `t.test`, and `chisq.test`
df_m <- data.frame(x = c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0), y = c(3.1, 4.9, 7.0, 9.1, 10.9, 13.0), bin = c(0L, 0L, 0L, 1L, 1L, 1L))
fit_lm <- lm(y ~ x, data = df_m)
fit_glm <- suppressWarnings(glm(bin ~ x, family = binomial(), data = df_m))
tt <- t.test(c(10.0, 11.0, 12.0, 13.0), c(1.0, 2.0, 3.0, 4.0))
ct <- chisq.test(matrix(c(30L, 10L, 10L, 30L), nrow = 2L))
print(
  abs(unname(coef(fit_lm)[2L]) - 2.0) < 0.05 &&
    unname(coef(fit_glm)[2L]) > 0.0 &&
    tt$p.value < 0.01 &&
    ct$p.value < 0.01
)
# CHECK-NEXT: [1] TRUE
