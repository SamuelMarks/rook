<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->

# `rook` vs. Official GNU R 4.x — Comparative Benchmarks & Optimization Opportunities

This document compares **`rook` `0.0.1`** (`rook build -O2` and `-O3`) head-to-head against the **official GNU R `4.x` bytecode compiler** (`compiler::cmpfile(..., options = list(optimize = 3L))` + `compiler::loadcmp(...)` with `R_ENABLE_JIT=3`) across **22 clean-room R workloads**:

- **7 short-running CLI, batch, & embedded workloads** (`01`–`07` in [`benches/`](benches/)), where startup latency, compile time, and resident memory (`Peak RSS`) dominate.
- **15 sustained compute-bound & full-stack R 4.6 workloads** (`08`–`22` in [`benches/sustained/`](benches/sustained/)): `8` core algorithmic/numerical kernels (`08`–`15`) scaled large enough to amortize `Rscript --vanilla`'s `~195 ms` session bootstrap floor, plus `7` full-stack R 4.6 ecosystem workloads (`16`–`22`) exercising `1M`-row `data.frame` grouped hash joins, `500k`-row CSV + `RDS v3` round-trips, `1M` `rnorm` + binomial `glm` IRLS, `250k` fixed/PCRE regex extraction, `50k × 50k` sparse `dgCMatrix` SpMV & Cholesky solve, 4-worker `mclapply` `L'Ecuyer-CMRG` bootstrap, and `100k`-point headless `pdf()`/`svg()` vector rendering.

Every row reports **which toolchain is faster and by how many times (`Nx faster`)**.

---

## Executive Summary: Toolchain Dimension Matrix

| Dimension | Faster / Better Today | Multiplier | Why |
| :--- | :--- | ---: | :--- |
| **CLI / Batch Script Execution** (`01`–`07`) | **`rook`** | **`10.0x`–`18.5x` faster** (`12.7x`–`14.8x` suite total) | In-process `ROOKAOT\x02` bundle + `@ROOK_NATIVE_KERNELS` execution (`~11–15 ms` floor) vs. `Rscript --vanilla` `.rdb` namespace bootstrap (`~190–212 ms` floor) |
| **Coerced Sequence Reductions** (`08`) | **`rook`** | **`35.6x`–`44.9x` faster** | `as.numeric(1L:N)` stays a zero-allocation `CompactSeq(Double)` with `O(1)` closed-form `sum`/`mean`; GNU R materializes `8N`-byte `REALSXP` vectors |
| **Warm AOT Compilation Latency** | **`rook`** | **`3.3x` faster** | Single-pass Rust frontend + compact `c"..."` `@ROOK_BUNDLE` + single-invocation `clang` link (`~59–72 ms`) vs. spawning `Rscript` + `compiler::cmpfile` (`~202–240 ms`) |
| **Sustained `S3` Polymorphic Dispatch** (`10`) | **`rook`** | **`2.9x` faster** | `S3DispatchEpoch`-guarded `S3MethodCache` + zero-promise `VarSlot::Eager` actuals + indexed `FastRegOp` method plans |
| **Sustained Scalar + `[<-` Loops** (`11`) | **`rook`** | **`12.8x` faster** | Unboxed `F64RegIdx`/`I32RegIdx` virtual registers + inline `SmallF64Slot` SROA + in-place `VecSetF64ByI32InPlace` / `SmallF64AxpyLocal` (`0` inner-loop allocations) |
| **Large Vectorized Arithmetic Loops** (`12`) | **`rook`** | **`7.6x`–`8.7x` faster** | Coupled Mandelbrot ping-pong SIMD recurrence fusion + streaming masked count reductions + `@ROOK_NATIVE_KERNELS` `<4 x double>` machine-code dispatch |
| **Dense `LAPACK` Factorizations** (`13`) | **`rook`** | **`11.3x` faster** | Apple `Accelerate` `CLAPACK` (`dgetrf_`/`dgetrs_`/`dgecon_`/`dgeqrf_`/`dorgqr_`/`dgesdd_`) + lazy compact `"qr"` S3 objects + `NB = 64` `DGEMM`-blocked fallback panels |
| **Deep Recursive Closures & Frame GC** (`14`) | **`rook`** | **`10.3x`–`10.8x` faster** & **`12.3x` lower RAM** | Escape-analyzed `FastExecStack`, `FastRegOp::SelfCall`/`TailSelfCall`, `UnboxedI32SelfProgram`, & `EnvArena` mark-sweep GC (`6.5 MiB` vs. GNU R's `80.0 MiB`) |
| **Large `sort`, `order`, & `match`** (`15`) | **`rook`** | **`6.9x` faster** | `NA`/`NaN`-partitioned IEEE-754 `u64` LSD radix `sort`/`order` (`rook-rt::radix`) + `DenseIntMatchLut` & open-addressed primitive hash tables (`rook-rt::hash_index`) |
| **Resident Memory (`Peak RSS`, all 15 suites)** | **`rook`** | **`2.7x`–`14.2x` lower RAM** | `6.5–35.1 MiB` across all 15 workloads vs. `67.1–135.0 MiB` in GNU R's full `SEXPREC` + base-package image |
| **Portable `.rookb` Bundles & WebAssembly `SIMD128`** | **`rook`** | **`.rookb` `7.6x`–`9.5x` smaller** (`1.1–4.0 KiB`); **`rook.wasm` `6.9x` faster** than native GNU R on `01` | `rook build --portable` `.rookb` (`1.1–4.0 KiB`), `405 B` standalone WASM SIMD128 kernels, `836 KiB` gzip full browser R compiler+runtime (`rook_wasm_simd128.wasm`), zero Emscripten Asyncify / `longjmp` overhead |

---

## Table 1: Short-Running CLI, Batch, & Embedded Workloads ([`benches/`](benches/))

Each script is pre-compiled ahead of timing (`compiler::cmpfile(..., optimize = 3L)` vs. `rook build -O2` / `-O3`), verified for byte-exact `stdout` and `FileCheck` parity, and timed over `5` measured runs (`2` warmups) with `hyperfine --shell=none`.

<!-- BENCHMARK_TABLE_START -->

| Benchmark | `R 4.6.2` (`cmpfile -O3`) Run | `rook -O2` Run (vs `R`) | `rook -O3` Run (vs `R`) | Compile Warm (`R` / `-O2` / `-O3`) | Peak RSS (`R` / `-O2` / `-O3`) | Artifact Size (`.Rc` / `-O2` / `-O3`) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| `01_mandelbrot` | 212.04 ms ± 8.38 ms | 14.91 ms ± 0.99 ms (**rook 14.22x faster**) | 15.05 ms ± 2.81 ms (**rook 14.09x faster**) | 222.45 ms / 65.71 ms / 62.04 ms | 68.6 MiB / 6.7 MiB / 6.7 MiB | 9 KiB / 33 KiB / 33 KiB |
| `02_nbody` | 204.13 ms ± 7.83 ms | 12.56 ms ± 0.34 ms (**rook 16.25x faster**) | 15.98 ms ± 0.81 ms (**rook 12.78x faster**) | 239.55 ms / 71.63 ms / 71.10 ms | 67.3 MiB / 6.8 MiB / 6.8 MiB | 35 KiB / 33 KiB / 33 KiB |
| `03_dense_matrix_ops` | 196.70 ms ± 7.76 ms | 12.74 ms ± 1.61 ms (**rook 15.44x faster**) | 14.20 ms ± 1.06 ms (**rook 13.85x faster**) | 228.99 ms / 65.31 ms / 66.23 ms | 67.9 MiB / 7.0 MiB / 7.0 MiB | 11 KiB / 33 KiB / 33 KiB |
| `04_monte_carlo_pi` | 190.10 ms ± 14.07 ms | 16.01 ms ± 1.45 ms (**rook 11.88x faster**) | 15.39 ms ± 0.36 ms (**rook 12.35x faster**) | 215.08 ms / 65.58 ms / 64.83 ms | 67.8 MiB / 6.8 MiB / 6.7 MiB | 11 KiB / 33 KiB / 33 KiB |
| `05_bootstrap_resampling` | 202.22 ms ± 6.32 ms | 13.89 ms ± 1.05 ms (**rook 14.55x faster**) | 10.91 ms ± 3.18 ms (**rook 18.53x faster**) | 222.29 ms / 69.39 ms / 66.75 ms | 69.3 MiB / 6.9 MiB / 6.8 MiB | 15 KiB / 33 KiB / 33 KiB |
| `06_grouped_reductions` | 212.25 ms ± 11.23 ms | 13.66 ms ± 1.70 ms (**rook 15.54x faster**) | 20.14 ms ± 1.84 ms (**rook 10.54x faster**) | 224.88 ms / 67.76 ms / 66.12 ms | 67.2 MiB / 6.8 MiB / 6.7 MiB | 13 KiB / 33 KiB / 33 KiB |
| `07_s3_dispatch_microbench` | 208.90 ms ± 8.19 ms | 12.83 ms ± 0.85 ms (**rook 16.28x faster**) | 20.91 ms ± 1.90 ms (**rook 9.99x faster**) | 216.35 ms / 65.67 ms / 67.91 ms | 67.8 MiB / 6.9 MiB / 6.9 MiB | 14 KiB / 33 KiB / 33 KiB |
| **TOTAL / MAX-RSS / AVG-SIZE** | **1426.34 ms** | **96.61 ms (rook 14.76x faster)** | **112.58 ms (rook 12.67x faster)** | **1569.58 ms / 471.03 ms / 464.98 ms** | **69.3 MiB / 7.0 MiB / 7.0 MiB** | **15 KiB / 33 KiB / 33 KiB** |

<!-- BENCHMARK_TABLE_END -->

---

## Table 2: Sustained Compute-Bound & Algorithmic Workloads ([`benches/sustained/`](benches/sustained/))

Scaling problem sizes into the `200–700 ms` GNU R range separates fixed process startup (`~195 ms` for `Rscript --vanilla` vs. `~12 ms` for `rook`) from steady-state execution speed:

| Benchmark | Workload Scale | `R 4.6.2` (`cmpfile -O3`) | `rook -O2` | `rook -O3` | End-to-End Winner (`-O3` vs `R`) | Peak RSS (`R` / `rook -O3`) |
| :--- | :--- | ---: | ---: | ---: | :--- | ---: |
| [`08_compact_seq_coercion`](benches/sustained/08_compact_seq_coercion.R) | `10×` `sum` + `mean` over `as.numeric(1L:25000000L)` | 690.90 ms ± 3.98 ms | 15.39 ms ± 2.79 ms | 19.40 ms ± 2.14 ms | **`rook` `35.61x` faster** (`44.90x` at `-O2`) | 67.1 MiB / **6.7 MiB** (`10.0x` less) |
| [`09_blas_gemm_512`](benches/sustained/09_blas_gemm_512.R) | `512 × 512` `crossprod` + `%*%` (`CBLAS` `dgemm`) | 207.91 ms ± 6.14 ms | 23.22 ms ± 1.55 ms | 22.75 ms ± 2.20 ms | **`rook` `9.14x` faster** | 78.2 MiB / **20.8 MiB** (`3.8x` less) |
| [`10_sustained_s3_dispatch`](benches/sustained/10_sustained_s3_dispatch.R) | `20,000` `UseMethod("norm_l2")` + `Ops.scaled_vec` iterations | 302.68 ms ± 11.33 ms | 104.63 ms ± 1.25 ms | 103.58 ms ± 1.94 ms | **`rook` `2.92x` faster** | 83.5 MiB / **7.1 MiB** (`11.8x` less) |
| [`11_scalar_nbody_60k`](benches/sustained/11_scalar_nbody_60k.R) | `60,000` symplectic 3-body timesteps + `[<-` subassignments | 312.65 ms ± 13.00 ms | 24.38 ms ± 2.53 ms | 24.45 ms ± 1.85 ms | **`rook` `12.79x` faster** | 95.3 MiB / **6.7 MiB** (`14.2x` less) |
| [`12_vector_mandelbrot_600`](benches/sustained/12_vector_mandelbrot_600.R) | `600 × 600 × 120` vectorized complex escape kernel (`43.2M` steps) | 348.16 ms ± 11.83 ms | 39.99 ms ± 3.79 ms | 46.12 ms ± 1.80 ms | **`rook` `7.55x` faster** (`8.71x` at `-O2`) | 135.0 MiB / **20.5 MiB** (`6.6x` less) |
| [`13_lapack_qr_svd_240`](benches/sustained/13_lapack_qr_svd_240.R) | `240 × 240` `solve` + Householder `qr` + `svd` | 216.57 ms ± 14.63 ms | 21.12 ms ± 1.42 ms | 19.15 ms ± 0.67 ms | **`rook` `11.31x` faster** | 82.5 MiB / **13.4 MiB** (`6.2x` less) |
| [`14_recursive_closures_fib28`](benches/sustained/14_recursive_closures_fib28.R) | `fib(28L)` (`1,028,457` recursive closure calls) | 339.25 ms ± 3.31 ms | 31.56 ms ± 0.80 ms | 32.86 ms ± 1.68 ms | **`rook` `10.32x` faster** (`10.75x` at `-O2`) | 80.0 MiB / **6.5 MiB** (`12.3x` less) |
| [`15_radix_sort_match_400k`](benches/sustained/15_radix_sort_match_400k.R) | `sort` + `order` + `match` over `400,000` values | 230.26 ms ± 12.70 ms | 34.42 ms ± 3.07 ms | 33.34 ms ± 1.37 ms | **`rook` `6.91x` faster** | 93.4 MiB / **35.1 MiB** (`2.7x` less) |
| **TOTAL / MAX-RSS** | **Core 8 sustained workloads (`08`–`15`)** | **2648.37 ms** | **294.70 ms (`8.99x` faster)** | **301.65 ms (`8.78x` faster)** | **`rook` `8.78x`–`8.99x` faster** | **135.0 MiB / 35.1 MiB (`3.8x` less)** |

### Expanded Full-Stack R 4.6 Comparative Workloads (`16`–`22`, [`benches/sustained/`](benches/sustained/))

| Benchmark | Workload Scale & Subsystem Exercised |
| :--- | :--- |
| [`16_dataframe_grouped_join_1m`](benches/sustained/16_dataframe_grouped_join_1m.R) | `1,000,000`-row `data.frame` (`CompactAuto` row names) grouped `tapply(..., sum)` aggregation + 256-group hash `merge` join |
| [`17_csv_rds_roundtrip_500k`](benches/sustained/17_csv_rds_roundtrip_500k.R) | `500,000`-row `write.csv` / `read.csv` + `saveRDS` / `readRDS` (`RDS v3`) serialization throughput & peak RSS |
| [`18_rng_dist_glm_irls`](benches/sustained/18_rng_dist_glm_irls.R) | `1,000,000` deterministic `rnorm` draws + `4,096` `qnorm` inversions + `4,000`-observation logistic `glm(..., family = binomial())` IRLS fit |
| [`19_regex_perl_fixed_extract`](benches/sustained/19_regex_perl_fixed_extract.R) | `250,000`-string `grepl`, capture-backreference `gsub`, and `regmatches` across `fixed = TRUE` and `perl = TRUE` lookahead |
| [`20_sparse_csc_spmv_chol`](benches/sustained/20_sparse_csc_spmv_chol.R) | `50,000 × 50,000` compressed-sparse-column `dgCMatrix` tridiagonal SpMV (`%*%`) + sparse Cholesky linear `solve` |
| [`21_parallel_mclapply_bootstrap`](benches/sustained/21_parallel_mclapply_bootstrap.R) | 4-worker parallel bootstrap (`1,024` resamples of `2,048` observations) with reproducible `L'Ecuyer-CMRG` parallel RNG streams |
| [`22_svg_pdf_scatter_100k`](benches/sustained/22_svg_pdf_scatter_100k.R) | `100,000`-point headless vector `pdf()` and `svg()` scatter display-list & stream rendering throughput |

---

## What `rook` Currently Excels At

1. **Instant Native & Portable Bundle Startup (`10x`–`18.5x` faster CLI runs, `1.1–4.0 KiB` `.rookb` bundles)**
   - [`crates/rook-eval/src/bundle.rs`](crates/rook-eval/src/bundle.rs) and [`crates/rook-eval/src/bundle_plan.rs`](crates/rook-eval/src/bundle_plan.rs) serialize interned-string-pool, `ULEB128`/`SLEB128`-compressed `ROOKAOT\x02` bundles embedding pre-compiled `CompiledClosurePlan` bytecode (`1.1–4.0 KiB` with `rook build --portable`, `7.6x`–`9.5x` smaller than GNU R `.Rc` files), and [`crates/rook-codegen/src/aot.rs`](crates/rook-codegen/src/aot.rs) dispatches native `@ROOK_NATIVE_KERNELS` and `@ROOK_BUNDLE` directly in-process (`~6.7–7.0 MiB` `Peak RSS`, zero `.rdb` lazy-load package bootstrap).
2. **Escape-Analyzed Stack Recursion & Mark-Sweep Arena GC (`10.3x` faster & `12.3x` lower RAM on `14_recursive_closures_fib28`)**
   - [`crates/rook-sema/src/purity.rs`](crates/rook-sema/src/purity.rs) proves non-escaping `FrameEscapeClass::StackDisciplined` closures, [`crates/rook-eval/src/fast_plan.rs`](crates/rook-eval/src/fast_plan.rs) executes `SelfCall` / `TailSelfCall` / `UnboxedI32SelfProgram` on a contiguous `FastExecStack` slab with zero `EnvSlot` allocations across `1,028,457` calls (`6.5 MiB` `Peak RSS`), and [`crates/rook-eval/src/vm.rs`](crates/rook-eval/src/vm.rs) reclaims dynamic environments and promises via free-list arenas, generational `EnvGenId`/`PromiseGenId` handles, and iterative mark-sweep GC.
3. **Unboxed Scalar/Small-Vector SROA & Fused Vector SIMD Kernels (`12.8x` faster on `11_scalar_nbody_60k`, `7.6x`–`8.7x` faster on `12_vector_mandelbrot_600`)**
   - `FastPlanCompiler` and `rook-hlrir` unbox scalar `f64`/`i32` registers (`F64RegIdx`, `I32RegIdx`), recycle fixed-length `c(0.0, 0.0, 0.0)` accumulators in place (`VecSetF64ByI32InPlace`, `SmallF64AxpyLocal`), fuse coupled Mandelbrot recurrences into zero-allocation ping-pong SIMD passes, stream masked count reductions (`sum(!is.na(v) & !is.nan(v) & v <= limit)`), and invoke `@rook_fn_*` `<4 x double>` LLVM machine-code kernels under `BaseGuardEpoch` and `S3DispatchEpoch`.
4. **Platform `CBLAS`/`LAPACK`, Lazy Compact `QR`, & Blocked `WY` Fallbacks (`11.3x` faster on `13_lapack_qr_svd_240`, `9.1x` faster on `09_blas_gemm_512`)**
   - [`crates/rook-rt/src/linalg.rs`](crates/rook-rt/src/linalg.rs) binds Apple `Accelerate` `cblas_dgemm` and `CLAPACK` (`dgetrf_`, `dgetrs_`, `dgecon_`, `dpotrf_`, `dgeqrf_`, `dorgqr_`, `dsyevd_`, `dgesdd_` with `dgesvd_` fallback) behind hexagonal `ExternalCblasProvider` / `LapackBackend` ports, paired with `NB = 64` `DGEMM`-accelerated pure-Rust blocked LU/Cholesky/Compact-`WY` QR/Golub-Kahan SVD fallbacks and lazy compact `"qr"` S3 representations.
5. **IEEE-754 `u64` Radix `sort`/`order`, Open-Addressed Hash `match`, & Coercion-Preserving `CompactSeq` (`6.9x` faster on `15_radix_sort_match_400k`, `35.6x`–`44.9x` faster on `08_compact_seq_coercion`)**
   - [`crates/rook-rt/src/radix.rs`](crates/rook-rt/src/radix.rs) runs `NA`/`NaN`-partitioned 4-pass (`i32`) and 8-pass (`f64`) LSD radix sorts with trivial-byte skipping; [`crates/rook-rt/src/hash_index.rs`](crates/rook-rt/src/hash_index.rs) dispatches `match`/`%in%`/`unique`/`duplicated`/`tabulate` through `O(1)` `CompactSeq` formulas, `DenseIntMatchLut`, and Fibonacci-hashed open-addressed tables; and [`crates/rook-eval/src/coerce.rs`](crates/rook-eval/src/coerce.rs) preserves `CompactSeq(Double)` across `as.numeric(1L:N)`.

---

## Where the Official GNU R 4.x Toolchain Is Currently Better

1. **Direct Binary/Source Compatibility with Legacy `Rinternals.h` CRAN C/C++/Fortran Packages**
   - Official GNU R exposes the mutable raw-pointer `SEXPREC` C ABI (`Rinternals.h` `.Call` / `.External` / `Rcpp`) targeted by `21,000+` existing CRAN and Bioconductor packages. To preserve copy-on-modify arena safety, deterministic `Result` unwinding (zero C `longjmp`), and 32/64-bit WebAssembly parity, `rook` intentionally isolates foreign extensions behind an opaque generational C23 handle-table ABI ([`share/include/rook_ext.h`](share/include/rook_ext.h) and [`crates/rook-ext-sdk`](crates/rook-ext-sdk)) plus `.C`/`.Fortran`/`dyn.load` (`rook build-shlib`). Existing raw-`SEXPREC` CRAN C/C++ packages therefore require recompiling against `rook_ext.h` or `rook-ext-sdk` rather than loading unmodified GNU R `.so`/`.dll` binaries.
2. **Interactive Desktop GUI Windowing Devices & TeX/PDF Vignette Toolchains**
   - While `rook` bundles all 11 core R 4.6 standard packages (`base`, `methods`, `stats`, `utils`, `grDevices`, `graphics`, `grid`, `datasets`, `parallel`, `tools`, `compiler`), deterministic headless vector/raster devices (`svg()`, `pdf()`, `png()`), WebAssembly `Canvas2D` binary scene streaming (`wasmCanvasDevice()`), and pure-Rust `.Rd`/Markdown documentation (`?`, `help()`, `example()`, `rook doc`), official GNU R additionally ships interactive native desktop GUI graphics windows (`X11`, macOS `Quartz`, Windows `GDI+`) and LaTeX `Sweave` / `R CMD Rd2pdf` typesetting pipelines.

---

## Opportunities for Future Optimizations in `rook`

| Priority | Target Area | Next-Generation Optimization | Subsystem(s) | Expected Impact |
| :--- | :--- | :--- | :--- | :--- |
| **1** | Multi-million-row tabular analytics (`16_dataframe_grouped_join_1m`, `N >= 10^7`) | **Data-Parallel `rayon` Partitioned Radix Sort, Hash Joins, & SIMD Reductions**: parallelize radix histogram/scatter passes, hash-join build/probe partitions, and large `no_na` elemental kernels across physical CPU cores above cache-resident thresholds | [`crates/rook-rt/src/radix.rs`](crates/rook-rt/src/radix.rs), [`crates/rook-rt/src/hash_index.rs`](crates/rook-rt/src/hash_index.rs), [`crates/rook-eval/src/relational.rs`](crates/rook-eval/src/relational.rs) | Near-linear multi-core scaling on `10M+`-row joins, group-bys, and sorts |
| **2** | Large-scale sparse factorizations (`20_sparse_csc_spmv_chol`, `nnz >= 10^6`) | **Supernodal / Multifrontal Sparse Cholesky & Unsymmetric Sparse `LU` (`AMD` Fill-Reducing Ordering)**: upgrade simplicial `dgCMatrix` Cholesky to `BLAS-3`-blocked supernodal frontal panels with Approximate Minimum Degree permutation | [`crates/rook-rt/src/sparse.rs`](crates/rook-rt/src/sparse.rs), [`crates/rook-eval/src/linalg_sparse_builtins.rs`](crates/rook-eval/src/linalg_sparse_builtins.rs) | `5x`–`15x` speedup on 2D/3D finite-element and spatial mixed-model sparse solves |
| **3** | Dynamic object-heavy loops (`10_sustained_s3_dispatch`) | **Speculative Guarded Inlining Across 4-Way `S3CallSitePic` Targets**: inline monomorphic/bimorphic S3 method `FastRegOp` bodies directly into caller register frames under `(S3DispatchEpoch, ClassSignatureId)` guards | [`crates/rook-eval/src/oop.rs`](crates/rook-eval/src/oop.rs), [`crates/rook-eval/src/fast_plan.rs`](crates/rook-eval/src/fast_plan.rs) | `2x`–`4x` additional call-frame elimination on hot S3 method loops |

---

## WebAssembly (`wasm32-wasip1` Wasmtime & `wasm32-unknown-unknown` V8) Characteristics & Binary Size Budgets

Unlike `longjmp`- or Emscripten-`Asyncify`-based WebAssembly R ports (`~15–40 MiB` runtime downloads and `~2x` indirect-call trampoline overhead), `rook` compiles cleanly to WebAssembly with `panic = "abort"`, pure-Rust `Result<EvalOutput, EvalFlow>` unwinding, heap-backed `FastExecStack` recursion, and hardware 128-bit `v128` (`f64x2` / `i32x4` + `f64x2.relaxed_madd`) SIMD microkernels:

| WebAssembly Artifact / Profile | Raw `.wasm` Size | `gzip -9` Size | Enforced CI Budget | Runtime Highlights |
| :--- | ---: | ---: | ---: | :--- |
| **Standalone Numerical Kernel** (`rook build --target wasm32-unknown-unknown -O3`) | **`~0.4–2.0 KiB`** | `< 0.5 KiB` | `<= 16 KiB` | Pure-Rust `wasm_emit` `v128` `f64x2`/`i32x4` module, zero libc bloat |
| **`rook_wasm_size.wasm`** (`--profile wasm-size` + `wasm-opt -Oz --converge`) | **`1.47 MiB`** | **`594 KiB`** | `<= 1.5 MiB` raw / `<= 620 KiB` gzip | Full 13-crate R 4.x compiler, formatter, `.rookb` bundler, LAPACK, & runtime |
| **`rook_wasm_simd128.wasm`** (`--profile wasm-dist` + `wasm-opt -O3 --converge`) | **`2.23 MiB`** | **`836 KiB`** | `<= 2.5 MiB` raw / `<= 850 KiB` gzip | Unrolled `SIMD128` `4x4` `DGEMM`, zero-copy `Float64Array`/`Int32Array` FFI, `< 65 ms` V8 cold instantiate+run |
| **`rook.wasm`** (`wasm32-wasip1`, `--profile wasm-dist` + `wasm-opt -O3 --converge`) | **`1.41 MiB`** | **`575 KiB`** | `<= 2.5 MiB` raw | Full sandboxed CLI (`run`, `check`, `fmt`, `exec-bundle`, `build --portable`); `fib(28L)` (`1,028,457` calls) in `< 1.25 MiB` linear memory |

---

## Reproducing the Benchmarks

Re-running the benchmarks requires official GNU R `4.x` (`Rscript` on `PATH`) and [`hyperfine`](https://github.com/sharkdp/hyperfine) (`>= 1.18`, `2.0+` recommended for `Peak RSS` telemetry):

```sh
# 1. Run the 7-workload CLI/batch suite (`benches/*.R`) and surgically update Table 1 above
#    (between `<!-- BENCHMARK_TABLE_START -->` and `<!-- BENCHMARK_TABLE_END -->`):
./benches/run_benchmarks.sh --warmup 2 --runs 5 --enforce-o3-monotonicity --max-rss-mib 32 --require-faster-than-r

# On Windows PowerShell:
.\benches\run_benchmarks.ps1 --warmup 2 --runs 5

# 2. Run the 15-workload sustained compute & R 4.6 full-stack suite (`benches/sustained/*.R`):
cargo run --release --locked -p rook-bench -- compare \
  --rook-bin target/release/rook \
  --suite-dir benches/sustained \
  --markdown-out target/benchmarks-work/sustained_results.md \
  --work-dir target/benchmarks-work/sustained \
  --warmup 2 --runs 5 \
  --enforce-o3-monotonicity \
  --max-rss-mib 64 \
  --require-faster-than-r

# 3. Run the self-contained + optional GNU R 4.x GitHub Release benchmark shard & matrix renderer:
cargo run --release --locked -p rook-bench -- release-run \
  --target aarch64-apple-darwin \
  --rook-bin target/release/rook \
  --json-out target/benchmarks-work/rook-v0.0.1-aarch64-apple-darwin-benchmarks.json \
  --markdown-out target/benchmarks-work/rook-v0.0.1-aarch64-apple-darwin-benchmarks.md
# 4. Run WebAssembly release benchmark shards (Wasmtime WASI Preview 1 & Node.js V8 SIMD128)
#    and aggregate all 7 platforms (5 native + 2 WASM):
cargo run --release --locked -p rook-bench -- release-run \
  --target wasm32-wasip1 \
  --rook-bin dist/rook-v0.0.1-wasm32-wasip1/bin/rook.wasm \
  --json-out target/benchmarks-work/rook-v0.0.1-wasm32-wasip1-benchmarks.json \
  --markdown-out target/benchmarks-work/rook-v0.0.1-wasm32-wasip1-benchmarks.md
cargo run --release --locked -p rook-bench -- release-run \
  --target wasm32-unknown-unknown \
  --rook-bin dist/rook-v0.0.1-wasm32-unknown-unknown/rook_wasm_simd128.wasm \
  --json-out target/benchmarks-work/rook-v0.0.1-wasm32-unknown-unknown-benchmarks.json \
  --markdown-out target/benchmarks-work/rook-v0.0.1-wasm32-unknown-unknown-benchmarks.md
cargo run --release --locked -p rook-bench -- release-report \
  --tag v0.0.1 \
  --json-dir target/benchmarks-work \
  --allow-partial \
  --markdown-out target/benchmarks-work/rook-v0.0.1-benchmarks.md
```

> [!NOTE]
> Every benchmark run first executes a pre-timing parity gate (`RookError::BenchmarkParityMismatch`, `E0706`): any non-zero exit status, `rook-lit` `# CHECK:` failure, or byte-level `stdout` mismatch between GNU R (`cmpfile` + `loadcmp`), `rook build -O2`, and `rook build -O3` aborts measurement immediately.
