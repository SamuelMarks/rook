<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->

# `rook` vs. Official GNU R 4.x — Comparative Benchmarks & Optimization Opportunities

This document compares **`rook` `0.0.1`** (`rook build -O2` and `-O3`) head-to-head against the **official GNU R `4.x` bytecode compiler** (`compiler::cmpfile(..., options = list(optimize = 3L))` + `compiler::loadcmp(...)` with `R_ENABLE_JIT=3`) across **15 clean-room R workloads**:

- **7 short-running CLI, batch, & embedded workloads** ([`benches/`](benches/)), where startup latency, compile time, and resident memory (`Peak RSS`) dominate.
- **8 sustained compute-bound & algorithmic workloads** ([`benches/sustained/`](benches/sustained/)), scaled large enough to amortize `Rscript --vanilla`'s `~195 ms` session bootstrap floor and expose raw kernel, `LAPACK`, recursion, and table-lookup throughput.

Every row reports **which toolchain is faster and by how many times (`Nx faster`)**.

---

## Executive Summary: Toolchain Dimension Matrix

| Dimension | Faster / Better Today | Multiplier | Why |
| :--- | :--- | ---: | :--- |
| **CLI / Batch Script Execution** (`01`–`07`) | **`rook`** | **`14.8x`–`22.6x` faster** (`18.9x` suite total) | In-process `ROOKAOT\x01` bundle execution (`~8.5 ms` floor) vs. `Rscript --vanilla` `.rdb` namespace bootstrap (`~195 ms` floor) |
| **Coerced Sequence Reductions** (`08`) | **`rook`** | **`64.6x` faster** | `as.numeric(1L:N)` stays a zero-allocation `CompactSeq(Double)` with `O(1)` closed-form `sum`/`mean`; GNU R materializes `8N`-byte `REALSXP` vectors |
| **Warm AOT Compilation Latency** | **`rook`** | **`3.1x`–`3.2x` faster** | Single-pass Rust frontend + single-invocation `clang` link (`~65–80 ms`) vs. spawning `Rscript` + `compiler::cmpfile` (`~195–255 ms`) |
| **Sustained `S3` Polymorphic Dispatch** (`10`) | **`rook`** | **`2.9x` faster** | `S3DispatchEpoch`-guarded `S3MethodCache` + zero-promise `VarSlot::Eager` actuals + indexed `FastRegOp` method plans |
| **Resident Memory (`Peak RSS`, non-recursive)** | **`rook`** | **`3.8x`–`13.6x` lower RAM** | `6.6–33.5 MiB` vs. `67.1–134.9 MiB` in GNU R's full `SEXPREC` + base-package image |
| **Sustained Scalar + `[<-` Loops** (`11`) | **Official GNU R** | **`1.35x` faster** (`~3.3x` pure compute) | GNU R's C `bcEval` threaded bytecode VM avoids `FastRegOp`'s per-step `Rc<VecBox>` `c(...)` boxing and `RVal` tag dispatch |
| **Large Vectorized Arithmetic Loops** (`12`) | **Official GNU R** | **`1.32x` faster** (`~2.6x` pure compute) | `rook build` currently runs `PreloweredBundle` via `rook-eval::arith` (`RDouble` `1954`-payload loop) rather than calling emitted `<4 x double>` LLVM SIMD `@rook_fn_*` kernels |
| **Dense `LAPACK` Factorizations** (`13`) | **Official GNU R** | **`1.98x` faster** (`~8.2x` pure compute) | GNU R calls vendor `LAPACK` (`dgesv`, `dgeqrf`, `dgesdd`); `rook-rt::linalg` currently uses clean-room unblocked `O(n^3)` Rust factorizations |
| **Deep Recursive Closures & Frame GC** (`14`) | **Official GNU R** | **`2.42x` faster** & **`13.2x` lower RAM** | GNU R uses C stack bytecode frames + generational GC (`80 MiB`); `rook-eval` allocates `EnvSlot` call frames without GC (`1,055 MiB` on `1M` calls) |
| **Large `sort`, `order`, & `match`** (`15`) | **Official GNU R** | **`3.12x` faster** (`~16.6x` pure compute) | GNU R uses C radix sort (`radixsort`) and open-addressed integer hash tables; `rook-eval` uses comparison sort and `BTreeMap`/keyed lookup |
| **Portable Artifact Size & CRAN Ecosystem** | **Official GNU R** | **`2.2x`–`3.7x` smaller** (`.Rc`) | `3–35 KiB` platform-independent `.Rc` bytecode + full CRAN `SEXP` C/C++/Fortran ABI vs. `33 KiB` native executable + `librook_driver` |

---

## Table 1: Short-Running CLI, Batch, & Embedded Workloads ([`benches/`](benches/))

Each script is pre-compiled ahead of timing (`compiler::cmpfile(..., optimize = 3L)` vs. `rook build -O2` / `-O3`), verified for byte-exact `stdout` and `FileCheck` parity, and timed over `5` measured runs (`2` warmups) with `hyperfine --shell=none`.

<!-- BENCHMARK_TABLE_START -->

| Benchmark | `R 4.6.2` (`cmpfile -O3`) Run | `rook -O2` Run (vs `R`) | `rook -O3` Run (vs `R`) | Compile Warm (`R` / `-O2` / `-O3`) | Peak RSS (`R` / `-O2` / `-O3`) | Artifact Size (`.Rc` / `-O2` / `-O3`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `01_mandelbrot` | 195.93 ms ± 28.75 ms | 8.86 ms ± 0.52 ms (**rook 22.11x faster**) | 8.67 ms ± 0.23 ms (**rook 22.60x faster**) | 201.26 ms / 67.77 ms / 67.77 ms | 68.7 MiB / 6.9 MiB / 6.9 MiB | 9 KiB / 33 KiB / 33 KiB |
| `02_nbody` | 204.83 ms ± 15.16 ms | 9.23 ms ± 3.02 ms (**rook 22.19x faster**) | 9.48 ms ± 0.51 ms (**rook 21.61x faster**) | 227.03 ms / 70.95 ms / 71.74 ms | 67.3 MiB / 7.0 MiB / 7.0 MiB | 35 KiB / 33 KiB / 33 KiB |
| `03_dense_matrix_ops` | 184.16 ms ± 35.05 ms | 8.54 ms ± 0.74 ms (**rook 21.56x faster**) | 8.62 ms ± 0.93 ms (**rook 21.36x faster**) | 218.19 ms / 69.91 ms / 71.31 ms | 67.9 MiB / 6.8 MiB / 6.9 MiB | 11 KiB / 33 KiB / 33 KiB |
| `04_monte_carlo_pi` | 179.27 ms ± 4.31 ms | 8.72 ms ± 0.29 ms (**rook 20.56x faster**) | 9.66 ms ± 0.76 ms (**rook 18.56x faster**) | 195.47 ms / 64.61 ms / 66.67 ms | 67.8 MiB / 6.7 MiB / 6.8 MiB | 11 KiB / 33 KiB / 33 KiB |
| `05_bootstrap_resampling` | 182.75 ms ± 4.00 ms | 11.90 ms ± 0.38 ms (**rook 15.36x faster**) | 12.34 ms ± 0.17 ms (**rook 14.81x faster**) | 212.98 ms / 70.08 ms / 67.17 ms | 69.3 MiB / 6.8 MiB / 6.8 MiB | 15 KiB / 33 KiB / 33 KiB |
| `06_grouped_reductions` | 232.38 ms ± 4.38 ms | 13.49 ms ± 1.56 ms (**rook 17.23x faster**) | 13.22 ms ± 1.63 ms (**rook 17.58x faster**) | 255.77 ms / 80.88 ms / 77.34 ms | 67.2 MiB / 6.8 MiB / 6.7 MiB | 13 KiB / 33 KiB / 33 KiB |
| `07_s3_dispatch_microbench` | 229.49 ms ± 4.83 ms | 14.05 ms ± 0.98 ms (**rook 16.33x faster**) | 12.72 ms ± 0.74 ms (**rook 18.04x faster**) | 243.86 ms / 78.36 ms / 77.91 ms | 67.8 MiB / 7.0 MiB / 7.0 MiB | 14 KiB / 33 KiB / 33 KiB |
| **TOTAL / MAX-RSS / AVG-SIZE** | **1408.80 ms** | **74.79 ms (rook 18.84x faster)** | **74.70 ms (rook 18.86x faster)** | **1554.56 ms / 502.55 ms / 499.91 ms** | **69.3 MiB / 7.0 MiB / 7.0 MiB** | **15 KiB / 33 KiB / 33 KiB** |

<!-- BENCHMARK_TABLE_END -->

---

## Table 2: Sustained Compute-Bound & Algorithmic Workloads ([`benches/sustained/`](benches/sustained/))

Scaling problem sizes into the `100–900 ms` range separates fixed process startup (`~195 ms` for `Rscript --vanilla` vs. `~8.5 ms` for `rook`) from steady-state execution speed:

| Benchmark | Workload Scale | `R 4.6.2` (`cmpfile -O3`) | `rook -O2` | `rook -O3` | End-to-End Winner (`-O3` vs `R`) | Peak RSS (`R` / `rook -O3`) |
| :--- | :--- | ---: | ---: | ---: | :--- | ---: |
| [`08_compact_seq_coercion`](benches/sustained/08_compact_seq_coercion.R) | `10×` `sum` + `mean` over `as.numeric(1L:25000000L)` | 705.64 ms ± 17.09 ms | 14.94 ms ± 0.98 ms | 10.93 ms ± 1.28 ms | **`rook` `64.56x` faster** | 67.1 MiB / **6.6 MiB** (`10.2x` less) |
| [`09_blas_gemm_512`](benches/sustained/09_blas_gemm_512.R) | `512 × 512` `crossprod` + `%*%` (`CBLAS` `dgemm`) | 215.31 ms ± 12.12 ms | 18.44 ms ± 1.06 ms | 23.31 ms ± 1.67 ms | **`rook` `9.24x` faster** (`11.68x` at `-O2`) | 78.2 MiB / **20.7 MiB** (`3.8x` less) |
| [`10_sustained_s3_dispatch`](benches/sustained/10_sustained_s3_dispatch.R) | `20,000` `UseMethod("norm_l2")` + `Ops.scaled_vec` iterations | 310.53 ms ± 4.81 ms | 107.38 ms ± 3.34 ms | 108.89 ms ± 2.88 ms | **`rook` `2.85x` faster** | 83.5 MiB / **7.2 MiB** (`11.6x` less) |
| [`11_scalar_nbody_60k`](benches/sustained/11_scalar_nbody_60k.R) | `60,000` symplectic 3-body timesteps + `[<-` subassignments | 325.91 ms ± 7.27 ms | 433.60 ms ± 1.77 ms | 438.79 ms ± 9.74 ms | **Official `R` `1.35x` faster** | 95.3 MiB / **7.0 MiB** (`13.6x` less) |
| [`12_vector_mandelbrot_600`](benches/sustained/12_vector_mandelbrot_600.R) | `600 × 600 × 120` vectorized complex escape kernel (`43.2M` steps) | 391.66 ms ± 19.70 ms | 527.00 ms ± 11.21 ms | 516.15 ms ± 5.67 ms | **Official `R` `1.32x` faster** | 134.9 MiB / **31.8 MiB** (`4.2x` less) |
| [`13_lapack_qr_svd_240`](benches/sustained/13_lapack_qr_svd_240.R) | `240 × 240` `solve` + Householder `qr` + `svd` | 256.15 ms ± 8.23 ms | 508.36 ms ± 12.28 ms | 507.19 ms ± 5.47 ms | **Official `R` `1.98x` faster** | 82.5 MiB / **12.0 MiB** (`6.9x` less) |
| [`14_recursive_closures_fib28`](benches/sustained/14_recursive_closures_fib28.R) | `fib(28L)` (`1,028,457` recursive closure calls) | 354.06 ms ± 17.67 ms | 979.74 ms ± 234.45 ms | 857.16 ms ± 17.78 ms | **Official `R` `2.42x` faster** | **80.0 MiB** / 1055.2 MiB (`R` `13.2x` less) |
| [`15_radix_sort_match_400k`](benches/sustained/15_radix_sort_match_400k.R) | `sort` + `order` + `match` over `400,000` values | 239.37 ms ± 14.71 ms | 750.36 ms ± 8.09 ms | 745.65 ms ± 4.72 ms | **Official `R` `3.12x` faster** | 93.4 MiB / **33.5 MiB** (`2.8x` less) |

---

## What `rook` Currently Excels At

1. **Instant Native Startup & Low Memory Footprint (`15x`–`23x` faster CLI runs, `~10x` lower RAM)**
   - [`crates/rook-eval/src/bundle.rs`](crates/rook-eval/src/bundle.rs) serializes pre-lowered `ROOKAOT\x01` program bundles at `rook build` time, and [`crates/rook-codegen/src/aot.rs`](crates/rook-codegen/src/aot.rs) calls `rook_driver_exec_bundle_c` directly in-process via `librook_driver` (`~6.7–7.0 MiB` `Peak RSS`, zero `.rdb` lazy-load package bootstrap).
2. **Coercion-Preserving Compact Sequences & `O(1)` Closed-Form Reductions (`64.6x` faster on `08_compact_seq_coercion`)**
   - While GNU R `4.x` uses `ALTREP` for raw integer `1L:N` ranges, calling `as.numeric(1L:N)` in GNU R allocates and fills an `8N`-byte `REALSXP` vector. [`crates/rook-eval/src/coerce.rs`](crates/rook-eval/src/coerce.rs) (`CompactSeqMode::Double`) preserves `RVal::CompactSeq` across numeric coercions with `0` heap allocations and evaluates `sum`, `mean`, `min`, and `max` in `O(1)` closed form ([`crates/rook-rt/src/seq.rs`](crates/rook-rt/src/seq.rs)).
3. **Cached `S3` Polymorphic & Group-Generic Dispatch (`2.85x` faster on `10_sustained_s3_dispatch`)**
   - [`crates/rook-eval/src/oop.rs`](crates/rook-eval/src/oop.rs) caches `UseMethod` and `Ops`/`Math`/`Summary` resolutions in `S3MethodCache` stamped with `S3DispatchEpoch(u64)`, binds pure arguments directly to `VarSlot::Eager` without transient `PromiseEntry` allocations, and executes eligible method bodies via flat `FastRegOp` register plans ([`crates/rook-eval/src/fast_plan.rs`](crates/rook-eval/src/fast_plan.rs)).
4. **Fast Warm Compile + Link (`~3.1x` faster than `compiler::cmpfile`) & Direct `CBLAS` `DGEMM` (`9.2x`–`11.7x` faster on `09_blas_gemm_512`)**
   - `rook build` lowers R to LLVM IR and links in a single `clang` / `lld-link` invocation (`~65–80 ms`), and [`crates/rook-rt/src/linalg.rs`](crates/rook-rt/src/linalg.rs) dispatches finite `%*%`, `crossprod`, and `tcrossprod` directly to Apple `Accelerate` `cblas_dgemm` (with a clean-room `96 × 256 × 128` `4 × 4` `FMA` microkernel fallback on hosts without external `CBLAS`).

---

## Where the Official GNU R 4.x Toolchain Is Currently Better

1. **Large-Vector `sort`, `order`, & `match` (`R` is `3.12x` faster end-to-end; `~16.6x` faster excluding startup)**
   - GNU R dispatches numeric `sort`/`order` to a C radix sort (`radixsort`) and `match`/`%in%` to open-addressed C integer/pointer hash tables. `rook-eval` currently converts `RVal` buffers and uses `O(n log n)` comparison sorting plus `BTreeMap`/keyed lookups.
2. **Deep / Recursive Closure Calls & Frame Garbage Collection (`R` is `2.42x` faster and uses `13.2x` less RAM on `fib(28L)`)**
   - GNU R's `BCODESXP` VM executes recursive calls on a contiguous C evaluation stack and reclaims ephemeral call environments via generational GC (`80.0 MiB` `Peak RSS`). `rook-eval` falls back to full `CallFrame` pushes on recursion and appends lexical frames onto `Vm::envs: Vec<EnvSlot>` without frame reclamation (`1,055.2 MiB` `Peak RSS` across `1,028,457` calls).
3. **Dense `LAPACK` Matrix Decompositions (`R` is `1.98x` faster end-to-end on `240 × 240` `solve` + `qr` + `svd`; `~8.2x` faster excluding startup)**
   - GNU R delegates `solve`, `qr`, `chol`, `eigen`, and `svd` to blocked Fortran/vendor `LAPACK` (`dgesv`, `dgeqrf`, `dpotrf`, `dsyevd`, `dgesdd`), whereas [`crates/rook-rt/src/linalg.rs`](crates/rook-rt/src/linalg.rs) currently executes unblocked clean-room Rust `O(n^3)` factorizations.
4. **Sustained Large-Vector Arithmetic & Scalar Tight Loops (`R` is `1.32x`–`1.35x` faster end-to-end; `~2.6x`–`3.3x` faster excluding startup)**
   - Although `rook-codegen` lowers `HLRIR` and `RIR` into fused `<4 x double>` LLVM SIMD `@rook_fn_*` functions, `rook build` currently internalizes those IR functions and executes `@ROOK_BUNDLE` through `rook-eval` (`FastRegOp` + `rook-eval::arith`), which checks `NA_real_` (`1954`) bit payloads element-by-element in Rust and boxes small `c(...)` vectors per loop iteration. GNU R's C vector primitives and `bcEval` loop run directly over raw `double*` arrays with hardware IEEE-754 `NaN` propagation.
5. **Bytecode Artifact Size & CRAN Native Package Ecosystem**
   - `.Rc` bytecode files average `9–15 KiB` and are OS/CPU-independent, whereas `rook build` outputs `33 KiB` target-specific executables linked against `librook_driver`. Official GNU R also provides the full `Rinternals.h` `SEXP` C/C++/Fortran ABI required by compiled CRAN packages.

---

## Opportunities for Future Optimizations in `rook`

Each workload where official GNU R currently leads maps directly to a concrete compiler or runtime optimization in `rook`:

| Priority | Target Bottleneck | Planned Optimization | Subsystem(s) | Expected Impact |
| :--- | :--- | :--- | :--- | :--- |
| **1** | `14_recursive_closures_fib28` (`2.42x` slower, `1,055 MiB` RSS) | **Escape-analyzed stack frames, direct self-recursion in `FastRegOp`, & `EnvSlot` reclamation**: keep non-escaping closure call frames out of `Vm::envs`, add a `FastRegOp::SelfCall` register transfer fast path, and sweep unreachable `EnvSlot`s | [`crates/rook-eval/src/fast_plan.rs`](crates/rook-eval/src/fast_plan.rs), [`crates/rook-eval/src/vm.rs`](crates/rook-eval/src/vm.rs), [`crates/rook-sema/`](crates/rook-sema/) | Eliminate `> 1 GiB` recursive RSS growth and surpass `BCODESXP` call throughput |
| **2** | `12_vector_mandelbrot_600` (`1.32x` slower) | **Direct AOT & `FastRegOp` dispatch into compiled MLIR/LLVM SIMD `@rook_fn_*` kernels**: wire `@main` and hot closure calls directly to `rook-codegen`'s fused `<4 x double>` / `<8 x double>` `no_na` versioned machine-code loops instead of `rook-eval::arith` `Vec<RDouble>` passes | [`crates/rook-codegen/src/aot.rs`](crates/rook-codegen/src/aot.rs), [`crates/rook-codegen/src/llvm_ir.rs`](crates/rook-codegen/src/llvm_ir.rs), [`crates/rook-driver/src/pipeline.rs`](crates/rook-driver/src/pipeline.rs) | Eliminate intermediate loop-body vector allocations and per-element `1954` `NA` bit checks (`3x`–`6x` kernel speedup) |
| **3** | `15_radix_sort_match_400k` (`3.12x` slower) | **IEEE-754 `u64` radix sort & open-addressed primitive hash tables**: implement `NA`/`NaN`-partitioned radix `sort`/`order` for `integer` and `double` vectors and flat unboxed hash tables for `match` / `%in%` / `unique` / `duplicated` | [`crates/rook-eval/src/builtins_ext.rs`](crates/rook-eval/src/builtins_ext.rs), [`crates/rook-rt/`](crates/rook-rt/) | `5x`–`15x` speedup on large tabular sorting, ranking, and join keys |
| **4** | `13_lapack_qr_svd_240` (`1.98x` slower) | **Platform `LAPACK` bindings & blocked `WY` Householder panels**: bind `Accelerate` / `OpenBLAS` / `oneMKL` `dgesv`, `dgeqrf`, `dorgqr`, `dpotrf`, `dsyevd`, and `dgesdd` alongside `cblas_dgemm`, plus blocked `DGEMM`-backed fallback panels | [`crates/rook-rt/src/linalg.rs`](crates/rook-rt/src/linalg.rs) | `5x`–`10x` speedup on `N >= 150` `solve`, `qr`, `chol`, `eigen`, and `svd` |
| **5** | `11_scalar_nbody_60k` (`1.35x` slower) | **Typed unboxed `f64`/`i32` virtual registers & small-vector scalar replacement (SROA)**: avoid `RVal` enum tagging on proven-scalar `FastRegOp` slots and unbox non-escaping fixed-length `c(0.0, 0.0, 0.0)` accumulators into stack scalars | [`crates/rook-hlrir/src/passes.rs`](crates/rook-hlrir/src/passes.rs), [`crates/rook-eval/src/fast_plan.rs`](crates/rook-eval/src/fast_plan.rs) | Remove per-timestep `Rc<VecBox>` heap churn and `RVal` branch dispatch (`2x`–`4x` loop speedup) |

---

## Reproducing the Benchmarks

Re-running the benchmarks requires official GNU R `4.x` (`Rscript` on `PATH`) and [`hyperfine`](https://github.com/sharkdp/hyperfine) (`>= 1.18`, `2.0+` recommended for `Peak RSS` telemetry):

```sh
# 1. Run the 7-workload CLI/batch suite (`benches/*.R`) and surgically update Table 1 above
#    (between `<!-- BENCHMARK_TABLE_START -->` and `<!-- BENCHMARK_TABLE_END -->`):
./benches/run_benchmarks.sh --warmup 2 --runs 5

# On Windows PowerShell:
.\benches\run_benchmarks.ps1 --warmup 2 --runs 5

# 2. Run the 8-workload sustained compute suite (`benches/sustained/*.R`):
cargo run --release --locked -p rook-bench -- compare \
  --rook-bin target/release/rook \
  --suite-dir benches/sustained \
  --markdown-out target/benchmarks-work/sustained_results.md \
  --work-dir target/benchmarks-work/sustained \
  --warmup 2 --runs 5

# 3. Run the self-contained + optional GNU R 4.x GitHub Release benchmark shard & matrix renderer:
cargo run --release --locked -p rook-bench -- release-run \
  --target aarch64-apple-darwin \
  --rook-bin target/release/rook \
  --json-out target/benchmarks-work/rook-v0.0.1-aarch64-apple-darwin-benchmarks.json \
  --markdown-out target/benchmarks-work/rook-v0.0.1-aarch64-apple-darwin-benchmarks.md
cargo run --release --locked -p rook-bench -- release-report \
  --tag v0.0.1 \
  --json-dir target/benchmarks-work \
  --allow-partial \
  --markdown-out target/benchmarks-work/rook-v0.0.1-benchmarks.md
```

> [!NOTE]
> Every benchmark run first executes a pre-timing parity gate (`RookError::BenchmarkParityMismatch`, `E0706`): any non-zero exit status, `rook-lit` `# CHECK:` failure, or byte-level `stdout` mismatch between GNU R (`cmpfile` + `loadcmp`), `rook build -O2`, and `rook build -O3` aborts measurement immediately.
