<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->

# Rook

[![License](https://img.shields.io/badge/license-Apache--2.0%20WITH%20LLVM--exception-blue.svg)](LICENSE)
[![Rust Edition](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](Cargo.toml)
[![Coverage](https://img.shields.io/badge/coverage-100%25%20fn%2Fline%2Fregion%2Fbranch-brightgreen.svg)](crates/tools/rook-cov-check/src/lib.rs)
[![Docs](https://img.shields.io/badge/docs-100%25%20SPDX%20%26%20AST%20verified-brightgreen.svg)](crates/tools/rook-doc-check/src/lib.rs)
[![CI & Release](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml/badge.svg)](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml)

**Rook** (`rook`) is a clean-room ahead-of-time (AOT) and just-in-time (JIT) compiler, static analyzer, register VM, and developer toolchain for the **R programming language, targeting R 4.0 through R 4.6**. Rather than wrapping GNU R or linking against GPL C internals, Rook ships with a **new, pure-Rust standard library targeting R 4.0–4.6** that implements all 11 core R packages (`base`, `methods`, `stats`, `utils`, `grDevices`, `graphics`, `grid`, `datasets`, `parallel`, `tools`, and `compiler`—1,191 callables, 41 special forms, and built-in datasets). Alongside **Linux** and **macOS**, Rook features first-class **Windows `MSVC`** compilation (`x64`, `ARM64`, and `ARM64EC` PE/COFF binaries with automatic Visual Studio and Windows SDK discovery—no `vcvarsall.bat` shell required) and **WebAssembly (`WASM`)** targets spanning `WASI` Preview 1 & 2 (`wasmtime`) and freestanding browser/Node.js `SIMD128` execution with a zero-copy JavaScript/TypeScript SDK.

Architecturally, Rook is modeled on [LLVM Flang (`f18`)](https://flang.llvm.org/). R and Fortran share a numerical core of 1-based, column-major arrays and whole-vector arithmetic, onto which R adds Copy-On-Modify (COW) value semantics, lazy call-by-need promises, S3/S4/S7 dispatch, and Non-Standard Evaluation (NSE). By lowering R through a lossless frontend, static scope/purity analysis, a high-level whole-vector SSA IR (`HLRIR`), and a bufferized mid-level IR (`RIR`) before emitting MLIR/LLVM or WebAssembly, Rook fuses vector expressions and unboxes scalars without sacrificing dynamic R compatibility. Every crate, runtime routine, C23 header, and test suite is written from scratch under **`Apache-2.0 WITH LLVM-exception`**.

---

## Table of Contents

- [Quick Start](#quick-start)
- [Language Support (R 4.0–4.6) & Clean-Room Standard Library](#language-support-r-4046--clean-room-standard-library)
- [Compilation Targets: Windows MSVC, WebAssembly, Linux, & macOS](#compilation-targets-windows-msvc-webassembly-linux--macos)
- [Performance vs. GNU R 4.x](#performance-vs-gnu-r-4x)
- [How the Compiler Works](#how-the-compiler-works)
- [Workspace Crates](#workspace-crates)
- [Engineering & Quality Standards](#engineering--quality-standards)
- [Verification & Conformance Suites](#verification--conformance-suites)
- [Documentation](#documentation)
- [License & Clean-Room Policy](#license--clean-room-policy)

---

## Quick Start

### Prerequisites

- **Rust `stable`** (Edition 2024): [`rust-toolchain.toml`](rust-toolchain.toml) automatically installs `rustfmt`, `clippy`, `llvm-tools-preview`, and the `wasm32-unknown-unknown`, `wasm32-wasip1`, and `wasm32-wasip2` targets via `rustup`.
- **Optional (for the 100% branch-coverage quality gate)**:
  ```sh
  rustup toolchain install nightly --component llvm-tools-preview
  cargo install --locked cargo-deny cargo-llvm-cov
  ```

### Running, Compiling, & Checking R Code

```sh
# Run an R script directly at -O3, or launch the multi-line interactive REPL:
cargo run --release -p rook-driver --bin rook -- run -O3 benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- repl -O3

# Run static type/shape checks (with optional R 4.6 best-practice lints) or format R source:
cargo run --release -p rook-driver --bin rook -- check --strict-r46 benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- fmt --check benches/01_mandelbrot.R

# Compile a native AOT executable, or a 1-4 KiB OS/CPU-independent .rookb bytecode bundle:
cargo run --release -p rook-driver --bin rook -- build -O3 benches/01_mandelbrot.R -o mandelbrot
cargo run --release -p rook-driver --bin rook -- build -O3 --portable benches/01_mandelbrot.R -o mandelbrot.rookb

# Package management (.rookpkg), C23 shared libraries (rook_ext.h), .Rd docs, and LSP server:
cargo run --release -p rook-driver --bin rook -- pkg check ./my_r_pkg
cargo run --release -p rook-driver --bin rook -- build-shlib src/kernel.c -o kernel.so
cargo run --release -p rook-driver --bin rook -- doc ./my_r_pkg
cargo run --release -p rook-driver --bin rook -- lsp --strict-r46
```

### Targeting Windows `MSVC` & WebAssembly

```powershell
# Windows MSVC x64 (AVX2/FMA, static /MT CRT) and ARM64 (Snapdragon X) from plain PowerShell:
rook.exe build -O3 --target x86_64-pc-windows-msvc --target-cpu x86-64-v3 --msvc-crt mt app.R -o app.exe
rook.exe build -O3 --target aarch64-pc-windows-msvc --target-cpu oryon-1 app.R -o app_arm64.exe
```

```sh
# Emit pure-Rust WebAssembly SIMD128 (.wat text or standalone .wasm—no external C/LLVM linker needed):
cargo run --release -p rook-driver --bin rook-fc1 -- \
  --emit-wat -O3 --target wasm32-unknown-unknown --wasm-features relaxed-simd benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- \
  build -O3 --target wasm32-unknown-unknown --wasm-features simd128 benches/01_mandelbrot.R -o kernel.wasm
```

### Embedding in Rust & Browser/Node.js (`Float64Array` Zero-Copy)

```rust
use rook_core::FileId;
use rook_error::RookResult;
use rook_eval::RSession;

fn run_r_snippet() -> RookResult<String> {
    let mut session = RSession::with_in_memory_io(Vec::new());
    let _ = session.eval_source(
        FileId::MIN,
        "df <- data.frame(x = 1:5, y = c(3, 5, 7, 9, 11))\nprint(round(coef(lm(y ~ x, data = df)), 4L))",
    )?;
    Ok(session.take_stdout())
}
```

```js
import { RookWasm, detectWasmCapabilities, selectOptimalWasmVariant } from "./share/wasm/rook.mjs";

const wasmUrl = new URL(selectOptimalWasmVariant(detectWasmCapabilities()), import.meta.url);
const rook = await RookWasm.instantiate(fetch(wasmUrl));

using session = rook.createSession();
session.bindFloat64Vector("x", new Float64Array([1.0, 2.0, 3.0, 4.0]));
const out = session.eval("x |> (\\(v) v * 2.5 + 0.5)()");
console.log(Array.from(session.getFloat64View(out.valueId))); // [3.0, 5.5, 8.0, 10.5] (live WASM memory view)
```

---

## Language Support (R 4.0–4.6) & Clean-Room Standard Library

### Targeted R Language Versions (`R 4.0`–`4.6`)

Rook targets the modern **R 4.x series (`R 4.0` through `R 4.6`)** and is differentially tested against GNU R 4.x (up to R 4.6.2) for output, `dput()`, and diagnostic parity. Pre-4.0 R 3.x behaviors (such as `stringsAsFactors = TRUE`, single-class matrices without `"array"`, or vector coercion inside `&&`/`||`) are intentionally excluded.

| Version | Language & Runtime Semantics Supported |
| :--- | :--- |
| **R 4.0** | Balanced raw strings (`r"(...)"`, `R"--[...]--"`), hex floats (`0x1.fp-3`), reference-counted Copy-On-Modify (`COW`), `stringsAsFactors = FALSE` by default, and `c("matrix", "array")` inheritance on matrices. |
| **R 4.1** | Anonymous lambda shorthand (`\(x, y = 1L) x + y`) and the native forward pipe (`lhs \|> rhs(...)`). |
| **R 4.2** | Named-argument pipe placeholder `_` (`x \|> f(1L, a = _)`) and strict scalar `logical(1)` conditions in `if` and `while` (length `0` and length `> 1` raise errors). |
| **R 4.3–4.6** | Strict `logical(1)` operands in `&&` and `\|\|`, pipe extraction chains (`x \|> _$col \|> _[[1L]]`), null-coalescing `%\|%`, constant-stack `Tailcall(fn, ...)`, static/runtime `declare()` type and shape contracts, `sort_by()`, `grepv()`, scoped `use(pkg, include.only = ...)`, S7 `@` property access, the `penguins` dataset, and `rook check --strict-r46` static lints. |

### New Clean-Room R 4.0–4.6 Standard Library (`11` Core Packages)

Rook's standard library is implemented natively in Rust across [`rook-rt`](crates/rook-rt) and [`rook-eval`](crates/rook-eval), providing **1,191 callables, 41 special forms, and built-in datasets** across all 11 standard packages expected by R 4.0–4.6 scripts:

| Package | What It Includes in Rook |
| :--- | :--- |
| **`base`** | All 41 special forms (`if`, `for`, `function`, `<-`, `<<-`, `%\|%`, `quote`, `substitute`, `bquote`, `on.exit`, `tryCatch`, `withCallingHandlers`, `withRestarts`, `declare`, `Tailcall`, …); vectorized Kleene logic & checked arithmetic; `O(1)` `CompactSeq` ranges, extensible `ALTREP`, active/locked bindings, weakrefs/finalizers, and 64-bit long vectors; LSD radix `sort`/`order` and Fibonacci-hashed `match`/`unique`/`duplicated`; COW `data.frame` with `O(1)` compact row names and hash/radix `merge`; proleptic Gregorian `Date`, `POSIXct`, `POSIXlt`, and `difftime` (immune to 32-bit Y2038 overflow); fixed, POSIX-ERE, and PCRE regexes (`grep`, `grepv`, `regmatches`, `gsub`), `iconv`, and Unicode collation; real/complex/pivoted `BLAS`/`LAPACK` (`solve`, `chol`, `qr`, `eigen`, `svd`); virtualized `connection`s (`file`, `gzfile`, `bzfile`, `xzfile`, `unz`, `textConnection`, `rawConnection`, `socketConnection`) and `RDS` v2/v3 serialization (`saveRDS`/`readRDS`). |
| **`methods`** | Full S4 Meta-Object Protocol (`setClass`, `setGeneric`, `setMethod`, `new`, `@`, `slot`, `validObject`, `setValidity`, `setIs`, `setAs`/`as()`, `callNextMethod`, C3 multiple-inheritance dispatch caching), `ReferenceClasses` (`setRefClass`, `$methods()`), and S7 `@` property hooks. |
| **`stats`** | Deterministic PRNGs (`Mersenne-Twister`, `L'Ecuyer-CMRG`, `Xoshiro256++`); all 20 `d/p/q/r` probability distribution families (`norm`, `unif`, `binom`, `pois`, `exp`, `gamma`, `beta`, `chisq`, `t`, `f`, `lnorm`, `weibull`, `cauchy`, `geom`, `hyper`, `nbinom`, `logis`, `wilcox`, `signrank`, `tukey`) with `log.p` and `lower.tail` precision; `fft`/`mvfft`; `uniroot`, Gauss-Kronrod `integrate`, splines, and `optim` (`Nelder-Mead`, `BFGS`, `L-BFGS-B`); Wilkinson-Rogers formulas (`~`), `model.matrix`, `lm`, IRLS `glm` (`gaussian`, `binomial`, `poisson`, `Gamma`), `"htest"` suite (`t.test`, `wilcox.test`, `chisq.test`, `fisher.test`, `cor.test`, `ks.test`, `shapiro.test`), and `kmeans`. |
| **`utils`** | Streaming RFC-4180 `read.table`/`read.csv`/`write.csv`, `str`, `head`/`tail`, `sessionInfo`, `object.size`, `capture.output`, `combn`, `modifyList`, `stack`/`unstack`, `person`/`bibentry`, `.Rd` help (`?`, `??`, `help`, `help.search`, `apropos`, `example`), and `Rprof`/`summaryRprof`/`Rprofmem`. |
| **`grDevices`**, **`graphics`**, **`grid`** | Display-list scene graph, palettes/color ramps (`rgb`, `hcl.colors`, `adjustcolor`), Base plotting (`plot`, `lines`, `points`, `hist`, `boxplot`, `barplot`, `image`, `contour`, `legend`, `par`, `layout`), `grid` viewports/grobs/units, and deterministic vector & raster devices (`svg()`, `pdf()`, pure-Rust `png()`, and `wasmCanvasDevice()`). |
| **`parallel`** | Multi-core `mclapply`, `mcmapply`, `makeCluster`/`parLapply`/`parSapply`/`clusterExport`/`clusterEvalQ`/`stopCluster` backed by a hexagonal worker pool, plus reproducible per-task `L'Ecuyer-CMRG` `nextRNGStream` splitting. |
| **`datasets`** | Clean-room deterministic synthetic equivalents of standard R 4.0–4.6 teaching and benchmark datasets (`iris`, `mtcars`, `penguins`, `airquality`, `faithful`, `ToothGrowth`, `PlantGrowth`, `CO2`, `ChickWeight`, `USArrests`, `pressure`, `cars`, `BOD`, `letters`, `month.name`, …). |
| **`tools`** & **`compiler`** | `.Rd` parser and `Rd2txt`/`Rd2HTML` renderers, MD5/SHA-256 checksums, `file_ext`/`file_path_sans_ext`, sparse `dgCMatrix`/`lgCMatrix` linear algebra (`sparseMatrix`, SpMV, sparse Cholesky), and `cmpfun`/`enableJIT` hooks wired into Rook's register bytecode & native JIT compiler. |

For native C23, C++, Rust, and Fortran extensions, Rook also provides a generational handle-table ABI ([`share/include/rook_ext.h`](share/include/rook_ext.h), [`share/include/rook_compat_api.h`](share/include/rook_compat_api.h), and the safe Rust wrapper crate [`rook-ext-sdk`](crates/rook-ext-sdk)) loaded via `rook build-shlib` and `dyn.load()`, eliminating raw `SEXP` pointer pinning Hazards and C `longjmp` unwinding across FFI frames.

---

## Compilation Targets: Windows MSVC, WebAssembly, Linux, & macOS

[`rook-codegen`](crates/rook-codegen) models binary formats, calling conventions (`Win64Msvc`, `Aapcs64`, `SysVAmd64`, `WasmBasicCAbi`), pointer widths (`32`-bit vs `64`-bit), CRT linkage, and SIMD widths explicitly across **11 target triples**:

| Platform | Target Triple (`--target`) | Binary & Calling Convention | SIMD / CPU Tiers | Highlights |
| :--- | :--- | :--- | :--- | :--- |
| **Windows `MSVC` (x64)** | `x86_64-pc-windows-msvc` | `PE`/`COFF` (`.exe`/`.dll`), `Win64Msvc` | `x86-64-v2` (`SSE4.2`), `x86-64-v3` (`AVX2`+`FMA`), `x86-64-v4` (`AVX-512`) | Zero-`vcvarsall.bat` `vswhere.exe` + Windows 10/11 SDK discovery; `clang-cl`+`lld-link` or `cl.exe`+`link.exe`; `/MD` or `/MT`; `.pdb` + [`rook.natvis`](share/natvis/rook.natvis). |
| **Windows `MSVC` (ARM64)** | `aarch64-pc-windows-msvc` | `PE`/`COFF`, `Aapcs64` + SEH | `generic` (`NEON`), `oryon-1` | Native Windows 11 ARM64 CI & releases; L1/L2 cache-blocked `4x4` `DGEMM`. |
| **Windows `MSVC` (ARM64EC)** | `arm64ec-pc-windows-msvc` | `PE`/`COFF`, `Win64Msvc` | `generic` (`NEON`) | x64/ARM64 emulation-compatible ABI lowering. |
| **WebAssembly (`WASI` P1)** | `wasm32-wasip1` | `.wasm`, `WasmBasicCAbi` (32-bit) | `mvp`, `simd128` (`v128`), `relaxed-simd` + `return_call`, `threads` | Standalone `rook.wasm` (`575 KiB` gzip) and `wasi-sdk` AOT modules; verified in `wasmtime`. |
| **WebAssembly (`WASI` P2)** | `wasm32-wasip2` | `.wasm` Component (32-bit) | `mvp`, `simd128`, `relaxed-simd`, `threads` | WIT Component Model ([`share/wit/rook.wit`](share/wit/rook.wit), `rook:runtime@0.1.0`), validated with `wasm-tools`. |
| **WebAssembly (Browser / JS)** | `wasm32-unknown-unknown` | `.wasm` / `.wat` (freestanding) | `mvp`, `simd128`, `relaxed-simd`, `threads` (`SharedArrayBuffer`) | Pure-Rust `.wasm`/`.wat` emitter, in-browser shared-memory SIMD JIT, and zero-copy `Float64Array`/`Int32Array` ESM/Web Worker SDK ([`share/wasm/`](share/wasm)). |
| **WebAssembly (`Memory64`)** | `wasm64-unknown-unknown` | `.wasm` / `.wat` (64-bit) | `mvp`, `simd128`, `relaxed-simd`, `threads` | 64-bit linear memory sharing fixed-width `u64` runtime headers. |
| **Linux (`x86_64` & `aarch64`)** | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | `ELF`, `SysVAmd64` / `Aapcs64` | `x86-64-v2`/`v3`/`v4`, `generic` (`NEON`) | 2-stage LLVM PGO + Fat-LTO builds; cache-blocked `DGEMM` + optional `OpenBLAS`/`oneMKL`. |
| **macOS (Apple Silicon & Intel)** | `aarch64-apple-darwin`, `x86_64-apple-darwin` | `Mach-O`, `Aapcs64` / `SysVAmd64` | `apple-m1` (`NEON`), `x86-64-v3` (`AVX2`) | 2-stage LLVM PGO + Fat-LTO builds; hardware Apple `Accelerate` `CBLAS` & `CLAPACK`. |

Two cross-platform details are worth highlighting:
- **Zero-`vcvarsall.bat` Windows `MSVC` Experience**: Rook probes Visual Studio 2022/2026 and the Windows 10/11 SDK directly, links reproducible `/BREPRO` `/CETCOMPAT` executables, runs AOT bundles in-process through `LoadLibraryExW(rook_driver.dll)`, and ships Visual Studio/WinDbg visualizers ([`share/natvis/rook.natvis`](share/natvis/rook.natvis)) that display `NA_real_` vs `NaN` directly in debugger watch windows.
- **NaN-Canonicalization-Safe WebAssembly**: The W3C WebAssembly spec allows `f64.add` and `f64x2.add` to canonicalize quiet NaN payloads, which would normally destroy R's `NA_real_` (`1954` payload) distinction. Rook inspects raw `u64` payload bits (`0x7ff8_0000_0000_07a2`) before floating-point ops and routes `no_na`-proven vectors through unguarded `f64x2` SIMD loops—tested continuously under `wasmtime -W nan-canonicalization=y`.

---

## Performance vs. GNU R 4.x

Rook includes **22 clean-room R benchmark workloads** (`7` short-running CLI/batch scripts in [`benches/`](benches) and `15` sustained numerical and full-stack R 4.6 workloads in [`benches/sustained/`](benches/sustained)), verified for exact output parity against **GNU R `4.6.2`** (`compiler::cmpfile(..., optimize = 3L)` with `R_ENABLE_JIT=3`):

| Category | Rook (`-O3`) vs. GNU R 4.6.2 | Why It Is Faster |
| :--- | :--- | :--- |
| **CLI & Batch Scripts (`01`–`07`)** | **`10.0x`–`18.5x` faster** (`12.7x`–`14.8x` total) | `~11–15 ms` native startup vs. `~195 ms` `Rscript` `.rdb` package bootstrap. |
| **Sustained Numerical Compute (`08`–`15`)** | **`8.8x`–`9.0x` faster** across the 8-workload suite | Unboxed `f64`/`i32` registers (`12.8x` N-body), compact `QR`/`LAPACK` (`11.3x`), zero-heap `FastExecStack` recursion (`10.3x` `fib(28L)`), `DGEMM` (`9.1x`), fused SIMD Mandelbrot (`7.6x`–`8.7x`), LSD radix/hash (`6.9x`), and `O(1)` `CompactSeq` coercion (`35.6x`–`44.9x`). |
| **Memory Footprint (`Peak RSS`)** | **`2.7x`–`14.2x` less RAM** (`6.5–35.1 MiB` vs. `67.1–135.0 MiB`) | Unboxed register slots, `O(1)` ranges, single-owner in-place COW mutation, and `EnvArena` mark-sweep GC. |
| **Artifact & WASM Footprint** | **`.rookb` `7.6x`–`9.5x` smaller** (`1.1–4.0 KiB`); **`594 KiB` gzip `.wasm`** | String-pooled `ULEB128` `ROOKAOT\x02` bundles and pure-Rust `Result` unwinding (zero Emscripten `Asyncify` bloat). |

Full `hyperfine` tables, full-stack R 4.6 workloads (`16`–`22`: `1M`-row `data.frame` grouped hash join, `500k` CSV/RDS v3 round-trip, `1M` `rnorm` + IRLS `glm`, `250k` regex extraction, `50k x 50k` sparse `dgCMatrix` Cholesky, 4-worker `mclapply` bootstrap, and `100k`-point `pdf()`/`svg()` scatter), and an honest discussion of where GNU R currently leads (binary compatibility with legacy CRAN `Rinternals.h` C/C++ packages and interactive desktop X11/Quartz/GDI+ plot windows) live in [`BENCHMARKS.md`](BENCHMARKS.md).

---

## How the Compiler Works

```mermaid
flowchart LR
    Src["R 4.0-4.6 Source (UTF-8)"] --> Front["rook-source + rook-lexer + rook-parser + rook-ast"]
    Front --> Unparse["rook-unparser (Lossless & Minimal-Paren Round-Trip)"]
    Front --> Sema["rook-sema (Dual Lookup, Purity, Escape/Recursion, 5-Axis Lattice)"]
    Sema --> Hlrir["rook-hlrir (Whole-Vector SSA + Fusion, Promise Unboxing, SROA, COW Elision)"]
    Hlrir --> Rir["rook-rir (Bufferization, Fast/Slow no_na Loop Versioning, RC Elision)"]
    Rir --> Cg["rook-codegen (MLIR/LLVM AOT & JIT, MSVC Linker, Pure-Rust .wasm/.wat SIMD128)"]
    Cg --> Rt["rook-rt + rook-ext-sdk + rook-eval (11 R 4.6 Std Packages, FastExecStack VM, C23 FFI)"]
    Rt --> Out["rook CLI / REPL / LSP / .rookb / rook-wasm Browser SDK"]
```

Key compiler and runtime techniques:
- **Lossless Prescanning & Round-Trip Unparsing (`rook-lexer`, `rook-parser`, `rook-unparser`)**: Context-sensitive newline handling, 18-tier Pratt expression parsing, and a Flang-style canonical unparser proven to satisfy `parse(unparse(ast)) == ast` across 103 conformance files and a 10,000-AST fuzzer.
- **Mode-Aware Scope, Escape, & Strictness Analysis (`rook-sema`)**: Models R's separate variable vs. callable lookup (`c <- 42L; c(1L, 2L)` still resolves `base::c`), tracks 13 guarded base primitives (`+`, `-`, `*`, `/`, `[`, `[[`, `:`, `for`, `if`, `c`, `sum`, `length`, `%|%`), proves when closures never escape their stack frame (`FastExecStack`), bypasses heap `PromiseBox` thunks for strict/pure arguments, and propagates a 5-axis lattice (`(DataType, Shape, NaState, ObjectState, CowState)`).
- **Whole-Vector SSA Optimization (`rook-hlrir`) & Multi-Versioned Bufferization (`rook-rir`)**: Fuses producer-consumer vector loops (`a + b * c`), promotes scalar loop accumulators, scalarizes small temporary vectors (SROA), upgrades single-owner functional updates (`x[i] <- v`) to in-place mutations, and emits fast `no_na` SIMD loops guarded by a cheap header check with full R fallback (`NA_real_` `1954`, integer overflow to `NA_integer_`, recycling warnings, and S3/S4 dispatch).

See [`ARCHITECTURE.md`](ARCHITECTURE.md) for the full technical design, arena diagrams, and ABI tables.

---

## Workspace Crates

The Cargo workspace contains **24 crates**: 16 compiler, runtime, extension SDK, WebAssembly, and CLI crates under `crates/`, plus 8 verification and benchmarking crates under `crates/tools/`.

### Compiler, Runtime, SDK, & Driver Crates (`crates/`)

| Crate | Purpose |
| :--- | :--- |
| [`rook-error`](crates/rook-error) | Unified `RookError` enum (`derive_more`), 78 stable diagnostic codes (`E0001`–`E1604`), spans, and careted multi-span renderer. |
| [`rook-source`](crates/rook-source) | Virtual/disk `SourceMap`, `O(log N)` UTF-8 `LineIndex`, and deterministic 64-bit FNV-1a `SymbolInterner`. |
| [`rook-core`](crates/rook-core) | 30 `NonZeroU32` & generational entity IDs, R scalars (`RDouble` `1954` payload, `RInteger`, Kleene `RLogical`), temporal/encoding/probability types, typestates (`StageTagged`), and COW `RefState`. |
| [`rook-lexer`](crates/rook-lexer) | Lossless trivia-preserving R 4.0–4.6 scanner (raw strings, hex floats, delimiter-aware newlines, `]]]` splitting). |
| [`rook-ast`](crates/rook-ast) | Flat `Vec`-backed `AstArena` (zero recursive `Box<Expr>`), 18-tier precedence table, and cross-interner structural equality. |
| [`rook-parser`](crates/rook-parser) | 18-tier Pratt & recursive-descent R 4.0–4.6 parser, dangling-`else`, pipe `_` / `_$col` & replacement validators, and error recovery. |
| [`rook-unparser`](crates/rook-unparser) | Byte-exact lossless unparser and minimal-parenthesis canonical R formatter. |
| [`rook-sema`](crates/rook-sema) | Lexical `ScopeGraph` (`908` base symbols), purity/escape/recursion analysis, 13 primitive guards, `declare()`, `--strict-r46` linter, promise strictness, 5-axis lattice, and `%rtmpN` replacement desugaring. |
| [`rook-hlrir`](crates/rook-hlrir) | High-Level R IR (29 SSA ops), typestate dominance verifier (`HlVerifier`), `.hlrir` assembly, and high-level vector/promise/SROA/COW passes. |
| [`rook-rir`](crates/rook-rir) | Bufferized mid-level `RIR`, speculative `no_na` fast/slow loop versioning, loop-invariant length hoisting, and retain/release elision. |
| [`rook-rt`](crates/rook-rt) | Clean-room `#[repr(C)]` runtime: COW heap, `ALTREP`, radix/hash kernels, RNG & 20 distributions, regex/encoding/UCA, connections/CSV/RDS v3, real/complex/pivoted `LAPACK`, sparse `dgCMatrix`, `SVG`/`PDF`/`PNG`/`Canvas` devices, and `rook_ext.h` FFI. |
| [`rook-ext-sdk`](crates/rook-ext-sdk) | Safe Rust wrapper and embedded C23 headers (`ExtContext`, `DllRoutineBuilder`, `run_ext_kernel`, `ROOK_EXT_H_SOURCE`) for native `.Call`/`.C`/`.Fortran`/`.External` packages. |
| [`rook-eval`](crates/rook-eval) | Register VM (`FastExecStack`, 4-way S3 PICs, `EnvArena` GC + weakrefs/finalizers), all 11 R 4.6 standard packages, S4 MOP & `ReferenceClasses`, `parallel`, `browser()` debugger, `Rprof` profiler, `.Rd` help engine, and `.rookb`/`.rookpkg` codecs. |
| [`rook-codegen`](crates/rook-codegen) | MLIR/LLVM IR lowering (`-O0`..`-O3`), `@ROOK_NATIVE_KERNELS` dispatch, zero-`vcvarsall` Windows `MSVC` linker driver, pure-Rust `.wasm`/`.wat` `SIMD128` emitter, and live `JitEngine`. |
| [`rook-driver`](crates/rook-driver) | User-facing `rook` CLI (`build`, `run`, `exec-bundle`, `check`, `fmt`, `repl`, `pkg`, `build-shlib`, `lsp`, `doc`) and developer `rook-fc1` stage driver. |
| [`rook-wasm`](crates/rook-wasm) | Generational handle C-ABI, zero-copy `Float64Array`/`Int32Array` linear-memory views, `MemoryVfs`, and browser/Node.js ESM/TypeScript SDK ([`share/wasm/`](share/wasm)). |

### Quality, Conformance, & Benchmarking Crates (`crates/tools/`)

| Crate | Purpose |
| :--- | :--- |
| [`rook-quality`](crates/tools/rook-quality) | Fail-fast 6-gate workspace verifier CLI (`check-all` and `check-v8-cov`). |
| [`rook-doc-check`](crates/tools/rook-doc-check) | Verifies line-1 SPDX headers and 100% documentation coverage across all 623 Rust, C23 `.h`, `.Rd`, bundled `.R`, `.wit`, `.wat`, `.mjs`, and `.d.ts` files. |
| [`rook-cov-check`](crates/tools/rook-cov-check) | Enforces exact `100.00%` function, line, region, and branch coverage from `cargo llvm-cov --branch --json` and `NODE_V8_COVERAGE`. |
| [`rook-lit`](crates/tools/rook-lit) | Pure-Rust cross-platform LLVM `lit` and `FileCheck` runner (`[[VAR:regex]]` captures, `rayon` parallel sandboxes, zero `/bin/sh` dependency). |
| [`rook-cran-harvest`](crates/tools/rook-cran-harvest) | Harvests permissive (`MIT`/`Apache-2.0`/`BSD`/`CC0`) test corpora while hard-blocking GPL/LGPL/AGPL/GFDL or dual-licensed packages. |
| [`rook-oracle`](crates/tools/rook-oracle) | `SplitMix64` R expression synthesizer for freezing offline black-box golden snapshots. |
| [`rook-spec-gen`](crates/tools/rook-spec-gen) | Validates Room-1 `.spec` behavioral cards (`37` cards across Domains `03`–`26`) and compiles them into `rook-lit` `.R` tests. |
| [`rook-bench`](crates/tools/rook-bench) | Runs the 22-workload benchmark & `-O3` optimization audit (`run-all`), LLVM PGO training (`pgo-train`), GNU R `hyperfine` comparisons (`compare`), and 7-platform GitHub Release matrices. |

---

## Engineering & Quality Standards

Every commit is checked by `cargo run --locked -p rook-quality -- check-all`, which runs six gates in order:

1. **100% Documentation & SPDX Verification (`rook-doc-check` + `rustdoc`)**: Every file carries a line-1 `Apache-2.0 WITH LLVM-exception` header; every Rust module, type, field, variant, constant, and function (including private items) is documented with `# Arguments`, `# Returns`, and `# Errors`; and C headers, `.Rd` manuals, bundled `.R` packages, `.wit`, `.wat`, `.mjs`, and `.d.ts` files are doc-checked alongside `RUSTDOCFLAGS="-D warnings"`.
2. **Formatting (`cargo fmt --all -- --check`)** and **Supply-Chain & License Audit (`cargo deny check licenses bans sources`)**: Only minimal permissive crates are allowed; `anyhow`, `thiserror`, `eyre`, `snafu`, and `failure` are banned in favor of the single unified `RookError` enum.
3. **Maximum Clippy Lints (`cargo clippy --workspace --all-targets --all-features -- -D warnings`)**: `unwrap()`, `expect()`, `panic!()`, `todo!()`, unchecked slice indexing (`slice[i]`), `as` casts, arithmetic side effects, and wildcard enum match arms are denied across both library and test code.
4. **100.00% Test Coverage (`rook-cov-check`)**: Enforces zero missed functions, lines, regions, or branches across all 24 Rust crates (`12,052/12,052` functions and `25,638/25,638` branches) as well as `100.00%` V8 function and range coverage across [`share/wasm/*.mjs`](share/wasm).

---

## Verification & Conformance Suites

All tests run 100% offline—GNU `Rscript` is never required to build or test Rook:

```sh
cargo test --workspace --all-targets --all-features --locked
cargo test --workspace --doc --all-features --locked
cargo run --locked -p rook-quality -- check-all
```

| Suite | Scope |
| :--- | :--- |
| **Rust Unit & Integration Suites** | `368` panic-free `RookResult<()>` tests across `70` test files (`crates/*/tests` and `crates/tools/*/tests`) + workspace doctests. |
| **Domains 01–02: Lexer, Parser, & Unparser** | `153` `.R` fixtures in [`tests/conformance/01_lexer/`](tests/conformance/01_lexer) and [`02_parser/`](tests/conformance/02_parser) (including `55` MIT `tree-sitter-r`, `44` MIT `posit-dev/air`, and `45` negative syntax rejection tests). |
| **Domains 03–11: Core R Runtime & OOP** | `99` `.R` `FileCheck` suites covering `NA_real_` (`1954`) vs `NaN`, Kleene logic, COW vectors, 7-mode indexing, `BLAS`/`LAPACK`, lexical closures/promises, NSE, conditions/restarts, and S3/S4 dispatch. |
| **Domain 12: Multi-Level IR (`tests/lit/`)** | `13` `.hlrir`, `.rir`, `.mlir`, `.ll`, and `.R`/`.wat` `FileCheck` tests verifying loop fusion, promise unboxing, COW elision, fast/slow loop versioning, and SIMD codegen. |
| **Domain 13: WebAssembly & `SIMD128`** | `4` `.R` WASM parity suites (`wasmtime -W nan-canonicalization=y`, `f64x2` `DGEMM`) + Node/V8 zero-copy `Float64Array`/Web Worker tests in [`share/wasm/tests/`](share/wasm/tests). |
| **Domains 14–26: Full R 4.6 Stdlib & Tooling** | `13` end-to-end R 4.6 suites covering `_$col` pipes/`Tailcall`/`declare`/S7, lexical JIT & S3 PICs, `data.frame`/`merge`, `Date`/`POSIXt`, regex/`iconv`, PRNG/20 distributions/`lm`/`glm`, connections/CSV/RDS v3, `NAMESPACE`/`use()`, C23 `rook_ext.h` & `dyn.load`, `ALTREP`/weakrefs/long vectors, S4 MOP/`ReferenceClasses`, `parallel`/CMRG/sparse `dgCMatrix`, and `SVG`/`PDF`/`PNG` graphics + debugger/profiler/`.Rd` help. |
| **Room-1 `.spec` Cards & Benchmarks** | `37` behavioral `.spec` cards in [`specs/`](specs) and `22` comparative R workloads in [`benches/`](benches) & [`benches/sustained/`](benches/sustained). |

On GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)), the full workspace and all 282 `rook-lit` suites run on Linux, macOS, Windows `MSVC` (`x64` and `ARM64`), `wasmtime`, and Node/V8; version tags (`v*`) build 2-stage PGO + Fat-LTO native binaries and `wasm-opt` WebAssembly artifacts across 9 release targets, run 7-platform release benchmarks, and publish SLSA-attested archives.

---

## Documentation

| Guide | Contents |
| :--- | :--- |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Complete compiler, IR (`HLRIR`/`RIR`), 78-code `RookError` table, 5-axis lattice, `FastExecStack` VM, `rook-rt`/`rook-ext-sdk` runtime, and `MSVC`/`WASM` backend architecture. |
| [`USAGE.md`](USAGE.md) | Building, testing, running `rook-quality`, embedding Rook crates & `rook-ext-sdk` in Rust, Windows `MSVC` (`.pdb`, `.natvis`) & WebAssembly (`Wasmtime`, zero-copy ESM/Worker SDK) workflows, and all `rook` / `rook-fc1` / `rook-bench` flags. |
| [`BENCHMARKS.md`](BENCHMARKS.md) | Reproducible 22-workload differential benchmarks against GNU R `4.6.2`, WASM binary size & latency budgets, trade-offs, and reproduction scripts. |
| [`third_party/NOTICE`](third_party/NOTICE) | Attributions for permissively licensed (`MIT`) conformance test corpora (`tree-sitter-r`, `posit-dev/air`, `vctrs`, `rlang`, `ark`). |
| [`LICENSE`](LICENSE) | Full `Apache-2.0 WITH LLVM-exception` license text. |

---

## License & Clean-Room Policy

Rook is licensed under the **Apache License, Version 2.0 with LLVM Exceptions** (`Apache-2.0 WITH LLVM-exception`). See [`LICENSE`](LICENSE) and [`third_party/NOTICE`](third_party/NOTICE).

> **Clean-Room Policy**: Contributors must never copy, translate, or adapt code, comments, or tests from GPL/LGPL/AGPL/GFDL R implementations or packages. Every contribution must pass `cargo run --locked -p rook-quality -- check-all`.
