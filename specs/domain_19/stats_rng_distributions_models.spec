# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for PRNGs, Probability Distributions, and Statistical Models.

id = DOM19-STATS-001
domain = 19
title = Deterministic RNG streams, 20 d/p/q/r probability distributions, fft, optim, uniroot, integrate, lm, glm, and htest
contract = Deterministic PRNG engines reproduce exact .Random.seed trajectories; d/p/q/r distributions preserve log and upper-tail accuracy; and fft, uniroot, integrate, optim, lm, glm, t.test, and chisq.test satisfy statistical convergence invariants.

case = rng_seed_reproducibility | { set.seed(123L); a <- rnorm(3L); set.seed(123L); identical(a, rnorm(3L)) } => [1] TRUE
case = normal_quantile_tail_inversion | abs(qnorm(pnorm(-6.0, log.p = TRUE), log.p = TRUE) - (-6.0)) < 1e-9 => [1] TRUE
case = ols_exact_slope | round(unname(coef(lm(y ~ x, data = data.frame(x = 1:4, y = c(3, 5, 7, 9))))[2L]), 6L) => [1] 2
