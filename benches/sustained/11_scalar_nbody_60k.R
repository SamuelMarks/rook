# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 11: Sustained 60,000-step 3-body scalar & small-vector subassignment loop.
# RUN: %rook run -O3 %s

run_nbody_long <- function(steps, dt) {
  mass <- c(1.0, 0.1, 0.05)
  px <- c(0.0, 1.0, -1.5)
  py <- c(0.0, 0.0, 0.5)
  pz <- c(0.0, 0.2, -0.2)
  vx <- c(0.0, 0.0, -0.1)
  vy <- c(-0.08, 0.9, -0.2)
  vz <- c(0.0, 0.05, -0.1)
  for (s in 1L:steps) {
    ax <- c(0.0, 0.0, 0.0)
    ay <- c(0.0, 0.0, 0.0)
    az <- c(0.0, 0.0, 0.0)
    for (i in 1L:2L) {
      for (j in (i + 1L):3L) {
        dx <- px[j] - px[i]
        dy <- py[j] - py[i]
        dz <- pz[j] - pz[i]
        r2 <- dx * dx + dy * dy + dz * dz + 1e-9
        inv_r3 <- 1.0 / (r2 * sqrt(r2))
        ax[i] <- ax[i] + mass[j] * dx * inv_r3
        ay[i] <- ay[i] + mass[j] * dy * inv_r3
        az[i] <- az[i] + mass[j] * dz * inv_r3
        ax[j] <- ax[j] - mass[i] * dx * inv_r3
        ay[j] <- ay[j] - mass[i] * dy * inv_r3
        az[j] <- az[j] - mass[i] * dz * inv_r3
      }
    }
    vx <- vx + dt * ax
    vy <- vy + dt * ay
    vz <- vz + dt * az
    px <- px + dt * vx
    py <- py + dt * vy
    pz <- pz + dt * vz
  }
  sum(px * px + py * py + pz * pz) > 0.1
}

print(run_nbody_long(60000L, 0.0001))
# CHECK: [1] TRUE
