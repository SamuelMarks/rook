# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 18: 1,000,000 rnorm/qnorm draws + logistic glm IRLS model fit.
# RUN: %rook run -O3 %s

run_rng_glm_irls <- function(n_draws, n_glm) {
  set.seed(202618L)
  z <- rnorm(n_draws)
  p <- (seq_len(4096L) - 0.5) / 4096.0
  q <- qnorm(p)

  x1 <- z[seq_len(n_glm)]
  x2 <- z[seq.int(n_glm + 1L, 2L * n_glm)]
  eta <- -0.25 + 1.2 * x1 - 0.8 * x2
  prob <- 1.0 / (1.0 + exp(-eta))
  y <- as.integer(runif(n_glm) < prob)
  fit <- glm(y ~ x1 + x2, family = binomial())
  cf <- unname(coef(fit))

  length(z) == n_draws && length(q) == 4096L && cf[2L] > 0.5 && cf[3L] < -0.3
}

n_draws <- as.integer(Sys.getenv("ROOK_BENCH_DRAWS_18", unset = "1000000"))
print(run_rng_glm_irls(n_draws, 4000L))
# CHECK: [1] TRUE
