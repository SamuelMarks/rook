# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 02: Symplectic 3-body gravitational integrator (energy conservation & zero-copy COW).
# RUN: %rook run -O3 %s

total_energy <- function(px, py, pz, vx, vy, vz, mass) {
  ke <- 0.5 * sum(mass * (vx * vx + vy * vy + vz * vz))
  pe <- 0.0
  n <- length(mass)
  for (i in 1L:(n - 1L)) {
    for (j in (i + 1L):n) {
      dx <- px[i] - px[j]
      dy <- py[i] - py[j]
      dz <- pz[i] - pz[j]
      dist <- sqrt(dx * dx + dy * dy + dz * dz)
      pe <- pe - (mass[i] * mass[j]) / dist
    }
  }
  ke + pe
}

run_nbody <- function(steps, dt) {
  mass <- c(1.0, 0.1, 0.05)
  px <- c(0.0, 1.0, -1.5)
  py <- c(0.0, 0.0, 0.5)
  pz <- c(0.0, 0.2, -0.2)
  vx <- c(0.0, 0.0, -0.1)
  vy <- c(-0.08, 0.9, -0.2)
  vz <- c(0.0, 0.05, -0.1)
  e0 <- total_energy(px, py, pz, vx, vy, vz, mass)
  c0 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L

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

  c1 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  e1 <- total_energy(px, py, pz, vx, vy, vz, mass)
  list(drift = abs(e1 - e0), copies = as.integer(c1 - c0))
}

res <- run_nbody(64L, 0.001)
print(res$drift < 1e-3)
print(res$copies == 0L)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
