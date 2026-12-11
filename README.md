# Rook

[![License](https://img.shields.io/badge/license-Apache--2.0%20WITH%20LLVM--exception-blue.svg)](LICENSE)
[![Rust Edition](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](Cargo.toml)
[![Coverage Target](https://img.shields.io/badge/coverage-100%25%20fn%2Fline%2Fregion%2Fbranch-brightgreen.svg)](crates/tools/rook-cov-check/src/lib.rs)
[![Doc Coverage](https://img.shields.io/badge/docs-100%25%20SPDX%20%26%20AST%20verified-brightgreen.svg)](crates/tools/rook-doc-check/src/lib.rs)
[![CI & Release](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml/badge.svg)](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml)

**`rook`** is a clean-room **R 4.x (`R 4.0`–`4.6`) AOT/JIT compiler, high-level SSA optimizer, register VM, runtime, and CLI toolchain** written in Rust (Edition 2024), paired with a **new clean-room R standard library** ([`rook-rt`](crates/rook-rt) and [`rook-eval`](crates/rook-eval), implementing **314** built-in primitives and special forms targeting **R `4.0`–`4.6` `base` and `methods`** semantics) and first-class compilation and execution across **Linux**, **macOS**, **Windows `MSVC`** (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, and `arm64ec-pc-windows-msvc` PE/COFF with zero-`vcvarsall.bat` toolchain discovery), and **WebAssembly (`WASM`)** (`wasm32-wasip1`, `wasm32-wasip2` WIT Component Model, freestanding `wasm32-unknown-unknown` with a zero-copy `SIMD128`/`Relaxed-SIMD` ESM/TypeScript SDK, and `wasm64-unknown-unknown`). Its multi-stage IR architecture takes direct inspiration from **LLVM Flang (`f18`)**, adapting Flang's lossless prescanner/unparser, semantic analysis, `HLFIR`, `FIR`, MLIR/LLVM lowering, and `flang-rt` runtime layering to R `4.0`–`4.6` (R 4.0 raw strings and `c("matrix", "array")` class inheritance, R 4.1 `\(x)` lambdas and `|>` native pipes, R 4.2 `_` named pipe placeholders and length-1 `if`/`while` guards, and R 4.3+ strict `logical(1)` `&&`/`||` short-circuiting), 1-based column-major vectors, Copy-On-Modify (COW) value semantics, lazy call-by-need promises, and Non-Standard Evaluation (NSE).

Every line of code, standard-library primitive, test fixture, and specification in `rook` is built under a strict **clean-room legal firewall** and licensed under **`Apache-2.0 WITH LLVM-exception`**.

---

## Table of Contents

- [Target Language Versions & Clean-Room Standard Library](#target-language-versions--clean-room-standard-library)
- [Supported Compilation Targets (`MSVC`, `WASM`, Linux, & macOS)](#supported-compilation-targets-msvc-wasm-linux--macos)
- [Design Pillars & Engineering Mandates](#design-pillars--engineering-mandates)
- [Compiler Pipeline at a Glance](#compiler-pipeline-at-a-glance)
- [Workspace Crate Map](#workspace-crate-map)
- [Implemented Highlights](#implemented-highlights)
- [Performance Snapshot vs. Official GNU R 4.x](#performance-snapshot-vs-official-gnu-r-4x)
- [Quick Start & CLI / SDK Usage](#quick-start--cli--sdk-usage)
- [Conformance & Verification Suites](#conformance--verification-suites)
- [CI/CD & Tagged Releases](#cicd--tagged-releases)
- [Documentation Index](#documentation-index)
- [License & Clean-Room Provenance](#license--clean-room-provenance)

---

## Target Language Versions & Clean-Room Standard Library

### Targeted R Language Versions (`R 4.0`–`4.6`)

`rook` targets the **R 4.x language family (`R 4.0` through `R 4.6`)** and is differentially verified for byte-exact `stdout`, `dput()`, and diagnostic parity against official GNU R `4.x` (benchmarked up to `R 4.6.2`; legacy `R 3.x` runtimes and pre-4.0 quirks are intentionally rejected):

| R Milestone | Language & Semantic Rules Implemented in `rook` |
|---|---|
| **`R 4.0+`** | Balanced raw string literals (`r"(...)"`, `R"---[...]---"`, `r'{...}'`), hexadecimal floats (`0x1.fp-3`), reference-counted Copy-On-Modify (`COW`) value semantics, and 2-element `c("matrix", "array")` implicit class inheritance on matrices. |
| **`R 4.1+`** | Shorthand anonymous lambdas (`\(x, y = 1L) x + y`) and native forward pipe operator (`lhs \|> rhs(...)`) at precedence tier `12` requiring an unparenthesized RHS call. |
| **`R 4.2+`** | Named-argument native pipe placeholder `_` (`x \|> f(1L, a = _)`, `g("k" = _)`, enforcing at most one top-level named `_` and rejecting unconsumed `_` tokens) and strict scalar `logical(1)` conditions in `if` and `while` (`length == 0` and `length > 1` raise runtime errors). |
| **`R 4.3`–`4.6`** | Strict `logical(1)` operand coercion in short-circuit `&&` and `\|\|` (`'length(x) = 0 or > 1' in coercion to 'logical(1)'`) with lazy RHS short-circuiting and Kleene 3-valued `NA` semantics. |

### New Clean-Room Standard Library (`base` & `methods`, Targeting `R 4.0`–`4.6`)

Rather than bundling or wrapping GPL R packages or `Rinternals.h` C routines, `rook` implements a **new, pure-Rust clean-room standard library** across [`rook-rt`](crates/rook-rt) and [`rook-eval`](crates/rook-eval) (**314** distinct callables — **278** `baseenv()` built-in primitives and **37** special forms, with `expression` exposed in both) targeting **R `4.0`–`4.6` `base::` and `methods::`** behavioral contracts:

- **Control Flow, Operators, & Homoiconic NSE Special Forms (`37`)**: `{`, `(`, `if`, `while`, `repeat`, `for` (zero-allocation `O(1)` `CompactSeq` loop iteration), `break`, `next`, `return`, `function`, `<-`, `:=`, `=`, `<<-`, `&&`, `||`, `~` (formulas capturing `.Environment`), `::` / `:::` (`base::` and `methods::` resolution), `$`, `@`, `quote`, `expression`, `substitute`, `bquote`, `missing`, `on.exit` (LIFO/FIFO), `switch`, `tryCatch`, `withCallingHandlers`, `withRestarts`, `suppressWarnings`, `suppressMessages`, `evalq`, `local`, `withVisible`, and `delayedAssign`.
- **Vectorized Arithmetic, Kleene Logic, Math, & Reductions**: `+`, `-`, `*`, `/`, `^`, `%%`, `%/%`, `:`, `%*%`, `%o%`, `%x%`, `%in%`, `!`, `&`, `|`, `xor`, `<`..`!=`, `sqrt`, `abs`, `sign`, trig/hyperbolic/exponential/logarithmic intrinsics (`sin`..`atan`, `exp`, `expm1`, `log`, `log1p`, `log2`, `log10`), `floor`, `ceiling`, `trunc`, IEEE-754 half-to-even `round` & `signif`, complex `Re`/`Im`/`Mod`/`Arg`/`Conj`, `sum`, `prod`, `min`, `max`, `range`, `mean`, `any`, `all`, `cumsum`/`cumprod`/`cummin`/`cummax`, and `pmin`/`pmax`.
- **Types, Coercions, Attributes, & Structural Equality**: `c`, `list`, `pairlist`, `unlist`, `length`, `typeof`, `mode`, `storage.mode`, complete `is.*` predicates and `as.*` constructors across all atomic/language/environment/S4 domains, `isTRUE`/`isFALSE`, `names`/`dim`/`nrow`/`ncol`/`dimnames`/`rownames`/`colnames`/`attr`/`attributes`/`structure`/`factor`/`levels` (and replacement setters), `identical` (distinguishing `NA_real_` vs `NaN` and `-0.0` vs `+0.0`), and tolerance-aware `all.equal`.
- **Subsetting, Compact Sequences, Radix `sort`/`order`, & Hash `match`**: All 7 single-bracket `[` indexing modes, `[[`, `$`, `@`, single-owner in-place `[<-` / `[[<-` / `$<-` / `@<-`, `seq`/`seq.int`/`seq_len`/`seq_along` (preserving `O(1)` `CompactSeqDesc` across `as.numeric(1L:N)`), `rep`/`rep.int`/`rep_len`, `rev`, `head`, `tail`, `NA`/`NaN`-partitioned IEEE-754 `u64` LSD radix `sort` & `order`, and Fibonacci-hashed open-addressed `match`, `%in%`, `unique`, `duplicated`, `anyDuplicated`, `tabulate`, `which`, `which.min`, `which.max`, and `ifelse`.
- **Matrices, N-D Arrays, Functional Apply, & `BLAS`/`LAPACK` Decompositions**: `matrix`, `array`, `cbind`, `rbind`, `t`, `aperm`, `drop`, `crossprod`, `tcrossprod`, `outer`, `kronecker`, `rowSums`/`colSums`/`rowMeans`/`colMeans`, `diag`/`diag<-`, `upper.tri`/`lower.tri`, `sweep`, `apply`/`lapply`/`sapply`/`vapply`, `solve`, `det`, `backsolve`, `chol`, lazy compact `qr`/`qr.Q`/`qr.R`, `eigen`, and `svd` (via Apple `Accelerate` `CLAPACK`, pluggable `OpenBLAS`/`oneMKL`, and pure-Rust `NB = 64` `DGEMM`-blocked LU, Cholesky, Compact-`WY` QR, and Golub-Kahan SVD panels).
- **Strings/Regex, Formatting, Environments, Conditions, `S3`/`S4` OOP, & Foreign C-ABI**: `paste`/`paste0`, `sprintf`, `nchar`, `substr`/`substring`, `toupper`/`tolower`/`trimws`, `grep`/`grepl`/`sub`/`gsub`/`strsplit`, R-exact `print`/`print.default`/`show`/`cat`/`format`/`deparse`/`dput`/`str`/`invisible`, `call`/`eval`/`do.call`/`match.call`/`Recall`/`sys.*`/`parent.frame`/`...length`/`...elt`/`...names`, `new.env`/`emptyenv`/`baseenv`/`globalenv`/`environment`/`ls`/`get`/`exists`/`rm`/`formals`/`trace`, structured conditions/restarts (`stop`/`warning`/`message`/`simple*`/`conditionMessage`/`invokeRestart`/`globalCallingHandlers`), S3 (`class`/`oldClass`/`unclass`/`inherits`/`is.object`/`UseMethod`/`NextMethod`/`registerS3method` + `Math`/`Ops`/`Summary`/`Complex` group generics), `methods::` S4 (`setClass`/`setGeneric`/`standardGeneric`/`signature`/`setMethod`/`new`/`slot`/`slot<-`/`isS4`/`is`), `writeBin`, `commandArgs`, and the clean-room `longjmp`-free `.RookCall` C extension interface.

---

## Supported Compilation Targets (`MSVC`, `WASM`, Linux, & macOS)

`rook-codegen` models container formats (`MachO`, `Elf`, `PeCoff`, `Wasm`), calling conventions (`SysVAmd64`, `Win64Msvc`, `Aapcs64`, `WasmBasicCAbi`), pointer widths (`32`-bit vs `64`-bit), CRT linkage (`/MD` vs `/MT`), and SIMD ISAs cleanly with zero host-locked `#[cfg]` dead branches across **11 target triples**:

| Platform Family | Target Triple (`--target`) | Container & C-ABI | SIMD / CPU Tiers (`--target-cpu` / `--wasm-features`) | Toolchain & Runtime Notes |
|---|---|---|---|---|
| **Windows `MSVC` (x64)** | `x86_64-pc-windows-msvc` | `PE`/`COFF` (`.exe`/`.dll`), `Win64Msvc` (`sret` 16 B) | `x86-64-v2` (`SSE4.2`), `x86-64-v3` (`AVX2`+`FMA`, default), `x86-64-v4` (`AVX-512`) | Zero-`vcvarsall.bat` `vswhere.exe` + Windows 10/11 SDK probe; `clang`/`clang-cl` + `lld-link` or `cl.exe` + `link.exe`; `/MD` or `/MT`; PGO + `.pdb` + [`rook.natvis`](share/natvis/rook.natvis) |
| **Windows `MSVC` (ARM64)** | `aarch64-pc-windows-msvc` | `PE`/`COFF` (`.exe`/`.dll`), `Aapcs64` (`X0`+`X1`, SEH) | `generic` (`NEON`), `oryon-1` (Snapdragon X) | Native Windows 11 ARM64 CI & releases; `/MD` or `/MT`; cache-blocked `4x4` `DGEMM` |
| **Windows `MSVC` (ARM64EC)** | `arm64ec-pc-windows-msvc` | `PE`/`COFF`, `Win64Msvc` emulation-compatible ABI | `generic` (`NEON`) | Interoperable x64/ARM64 Windows ABI lowering & SDK resolution |
| **WebAssembly (`WASI` P1)** | `wasm32-wasip1` *(alias `wasm32-wasi`)* | `.wasm`, `WasmBasicCAbi` (`sret` `>= 8 B` structs, 32-bit) | `mvp`, `simd128` (`v128` `f64x2`/`i32x4`, default), `relaxed-simd` (`f64x2.relaxed_madd` + `return_call`), `threads` | Standalone `rook.wasm` (`1.41 MiB` raw / `575 KiB` gzip) & `wasi-sdk` + `wasm-ld` + Binaryen `wasm-opt` AOT executables; verified in `wasmtime` |
| **WebAssembly (`WASI` P2)** | `wasm32-wasip2` | `.wasm` Component, `WasmBasicCAbi` (32-bit) | `mvp`, `simd128`, `relaxed-simd`, `threads` | WASI Preview 2 WIT contract ([`share/wit/rook.wit`](share/wit/rook.wit), `rook:runtime@0.1.0`), validated with `wasm-tools` |
| **WebAssembly (Browser / Edge)** | `wasm32-unknown-unknown` | `.wasm` / `.wat`, `WasmBasicCAbi` (32-bit freestanding) | `mvp`, `simd128`, `relaxed-simd`, `threads` (`SharedArrayBuffer` tile queue) | Pure-Rust zero-Clang `.wasm`/`.wat` kernel emitter, in-browser shared-memory SIMD JIT, & zero-copy `Float64Array`/`Int32Array` ESM/Worker SDK ([`crates/rook-wasm`](crates/rook-wasm), [`share/wasm/`](share/wasm)) |
| **WebAssembly (`Memory64`)** | `wasm64-unknown-unknown` | `.wasm` / `.wat`, `WasmBasicCAbi` (64-bit pointers) | `mvp`, `simd128`, `relaxed-simd`, `threads` | 64-bit linear-memory addressing (`p:64:64`) sharing fixed-offset `u64` runtime headers |
| **Linux (x86\_64 & ARM64)** | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | `ELF`, `SysVAmd64` / `Aapcs64` | `x86-64-v2`/`v3`/`v4` (`AVX2`/`AVX-512`), `generic` (`NEON`) | 2-stage LLVM PGO + Fat-LTO releases; cache-blocked `DGEMM` + optional `OpenBLAS`/`oneMKL` |
| **macOS (Apple Silicon & Intel)** | `aarch64-apple-darwin`, `x86_64-apple-darwin` | `Mach-O`, `Aapcs64` / `SysVAmd64` | `apple-m1` (`NEON`), `x86-64-v3` (`AVX2`+`FMA`) | 2-stage LLVM PGO + Fat-LTO releases; hardware Apple `Accelerate` `CBLAS` & `CLAPACK` |

- **Windows `MSVC` Highlights**: `rook-codegen::msvc` discovers Visual Studio 2022/2026 and Windows 10/11 SDK (`ucrt`, `um`, `shared`) automatically from plain PowerShell/`cmd.exe` without `vcvarsall.bat`, supports `/BREPRO` deterministic PE linking and `/CETCOMPAT` Control-Flow Enforcement, executes AOT binaries in-process via zero-spawn `LoadLibraryExW(rook_driver.dll)` (with chunked pipe fallback), and ships `.pdb` symbol archives plus embedded [`rook.natvis`](share/natvis/rook.natvis) visualizers for `NA_real_`, `Sexp`, and `VecHeader`.
- **WebAssembly Highlights**: Fixed-width `u64` fields in `VecHeader` and `NativeKernelDescriptor` preserve identical ABI offsets across 32-bit `wasm32` and 64-bit targets; bit-domain `NA_real_` (`0x7ff8_0000_0000_07a2`) inspection guarantees 100% immunity to W3C hardware NaN canonicalization (`wasmtime -W nan-canonicalization=y`); contracted `f64x2` multiply-add and `+relaxed-simd` `f64x2.relaxed_madd` avoid software `libm::fma` scalarization in `4x4` `DGEMM` and Mandelbrot kernels; and pure-Rust `Result` unwinding + heap-backed `FastExecStack` eliminate Emscripten `Asyncify` / `longjmp` bloat (`rook_wasm_size.wasm` is `594 KiB` gzipped).

---

## Design Pillars & Engineering Mandates

Every crate, tool, and integration test in `rook` is mechanically gated by non-negotiable engineering standards enforced by [`Cargo.toml`](Cargo.toml), [`clippy.toml`](clippy.toml), [`deny.toml`](deny.toml), and [`rook-quality`](crates/tools/rook-quality/src/lib.rs):

1. **Flang-Style Multi-Stage IR Architecture**: Separating lossless CST/AST unparsing (`rook-unparser`), semantic analysis (`rook-sema`), whole-vector value-typed `HLRIR` (`rook-hlrir`), bufferized explicit-memory `RIR` (`rook-rir`), and MLIR/LLVM + pure-Rust WebAssembly `SIMD128` codegen (`rook-codegen`) lets high-level R optimizations (elemental fusion, promise unboxing, small-vector SROA, COW elision) happen cleanly before bufferization and fast/slow loop versioning.
2. **Strict Clean-Room Licensing Firewall**: Licensed exclusively under `Apache-2.0 WITH LLVM-exception`. Zero code, comments, or tests may be copied or adapted from GPL/LGPL/AGPL/GFDL codebases. `cargo-deny` enforces a permissive dependency allowlist, `rook-doc-check` enforces line-1 SPDX headers across all `.rs`, `.toml`, `.R`, `.hlrir`, `.rir`, `.spec`, `.wit`, `.wat`, `.mjs`, and `.d.ts` files, and `rook-cran-harvest` rejects any GPL or dual-licensed upstream expressions while recording MIT/BSD/Apache provenance in [`third_party/NOTICE`](third_party/NOTICE).
3. **100.00% Documentation Coverage**: Every `.rs` file requires `//!` crate/file docs; every module, struct, enum, variant, field, trait, constant, static, type alias, function, and method requires `///` docs; every parameterized callable requires an `# Arguments` section naming each parameter in backticks; every non-test fallible function returning `RookResult` / `Result` requires `# Returns` and `# Errors` sections; and `.wit`, `.wat`, `.mjs`, and `.d.ts` files are verified at 100% WIT/WAT/JSDoc/TSDoc coverage by `rook-doc-check` + `tsc --noEmit --strict` + `RUSTDOCFLAGS="-D warnings"`.
4. **100.00% Function, Line, Region, & Branch Test Coverage**: Enforced across the entire 23-crate Rust workspace (including doctests) via nightly `cargo +nightly llvm-cov --workspace --doctests --branch --json` parsed by `rook-cov-check` requiring exact integer equality `covered == count` on all four metrics on both Linux and Windows `MSVC`, plus **100.00% V8 function and block/branch range coverage** across [`share/wasm/rook.mjs`](share/wasm/rook.mjs) and [`share/wasm/rook_worker.mjs`](share/wasm/rook_worker.mjs).
5. **Zero `unwrap`, Zero Panics, Zero Unchecked Indexing**: Workspace Clippy lints deny `unwrap_used`, `expect_used`, `panic`, `panic_in_result_fn`, `unwrap_in_result`, `unreachable`, `todo`, `unimplemented`, `indexing_slicing`, `as_conversions`, lossy numeric casts, `arithmetic_side_effects`, `wildcard_enum_match_arm`, and `clippy::{all, pedantic, nursery, cargo}` — even inside test targets.
6. **Single Unified Error Enum (`RookError`)**: `anyhow`, `thiserror`, `eyre`, `color-eyre`, `miette`, `snafu`, and `failure` are banned via [`deny.toml`](deny.toml). Every crate uses `RookError` (powered by `derive_more`) and `RookResult<T>` from `rook-error`, complete with diagnostic codes `E0001`–`E0910` and a pure-Rust multi-span snippet renderer.
7. **Strong Typing & Compile-Time Typestates**: All entity IDs are distinct 1-based `NonZeroU32` newtypes (`FileId`, `SymbolId`, `ExprId`, `ScopeId`, `SsaValId`, `BlockId`, generational `WasmSessionId`/`WasmValueId`, etc.), R scalar domains model exact R semantics (`NA_real_` payload `1954`, `RInteger` `i32::MIN`, Kleene 3-valued `RLogical`), and `StageTagged<T, Stage>` enforces `Unresolved<AstModule> -> Resolved<SemaModule> -> Unverified<HlModule> -> Verified<HlModule>` (and `TypedWasmModule<Unvalidated> -> TypedWasmModule<Validated>`) at compile time.

---

## Compiler Pipeline at a Glance

```mermaid
flowchart LR
    Src["R 4.0-4.6 Source (UTF-8)"] --> SM["rook-source (SourceMap, LineIndex, SymbolInterner)"]
    SM --> Lex["rook-lexer (Context-Sensitive Lossless Tokens)"]
    Lex --> Parse["rook-parser (18-Tier Pratt Parser)"]
    Parse --> Ast["rook-ast (Flat AstArena)"]

    Ast --> Unparse["rook-unparser (Canonical & Lossless Round-Trip)"]
    Ast --> Sema["rook-sema (Scopes, Purity, Escape/Recursion, Promises, 5-Axis Lattice)"]
    Sema --> Hlrir["rook-hlrir (Whole-Vector SSA + 6 Verified Passes)"]

    subgraph Backend["Mid-Level IR, Native (ELF/Mach-O/MSVC PE) & WebAssembly SIMD128 Backends, & Clean-Room Stdlib"]
        direction LR
        Rir["rook-rir (Bufferization, Fast/Slow no_na Loops, & RC Elision)"]
        Cg["rook-codegen (MLIR -> LLVM AOT/JIT, MSVC Toolchain, & Pure-Rust WASM SIMD128)"]
        Rt["rook-rt & rook-eval (314 R 4.0-4.6 Stdlib Builtins/Specials, FastExecStack, Radix/Hash, LAPACK)"]
        Drv["rook-driver (rook, rook-fc1, .rookb, WASI P1/P2) & rook-wasm (Zero-Copy ESM SDK)"]
        Rir --> Cg
        Cg --> Rt
        Rt --> Drv
    end

    Hlrir -->|"Bufferization"| Rir
```

For deep crate dependency DAGs, typestate/COW state machines, HLRIR/RIR arena diagrams, `CallingConvAbi` (`Win64Msvc`, `Aapcs64`, `SysVAmd64`, `WasmBasicCAbi`) tables, and fast/slow loop-versioning internals, see [`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## Workspace Crate Map

The workspace comprises **23 crates**: **15 compiler, standard-library/runtime, WebAssembly bridge, & driver crates** and **8 verification, conformance, & benchmarking tooling crates**.

### Compiler, Runtime, & Driver Crates (`crates/`)

| Crate | Path | Responsibility | Key Types & Entrypoints |
|---|---|---|---|
| **`rook-error`** | [`crates/rook-error`](crates/rook-error) | Unified `RookError` enum (`derive_more`), `E0001`–`E0910` codes (including `E0801`–`E0805` MSVC/PGO & `E0901`–`E0910` WASM/WIT), spans, & multi-span renderer | `RookError`, `RookResult<T>`, `DiagnosticCode`, `Span`, `SpanLabel`, `SourceProvider`, `render_diagnostic` |
| **`rook-source`** | [`crates/rook-source`](crates/rook-source) | Virtual/disk `SourceMap`, `O(log N)` UTF-8 `LineIndex`, & deterministic FNV-1a `SymbolInterner` | `SourceMap`, `SourceFile`, `LineIndex`, `SymbolInterner`, `SymbolId` |
| **`rook-core`** | [`crates/rook-core`](crates/rook-core) | 14 `NonZeroU32` entity IDs, `PointerWidth` (`Bits32`/`Bits64`), `Rank`/`DimExtent`, clean-room R scalars, typestates, & COW `RefState` | `RLogical`, `RInteger`, `RDouble`, `RComplex`, `RRaw`, `PointerWidth`, `StageTagged`, `RefState` |
| **`rook-lexer`** | [`crates/rook-lexer`](crates/rook-lexer) | Lossless trivia-preserving R 4.0–4.6 prescanner with raw strings, hex floats, delimiter-stack newlines, & nested `]]]` handling | `lex_source`, `Token`, `TokenKind`, `reconstruct_lossless`, `format_token_stream` |
| **`rook-ast`** | [`crates/rook-ast`](crates/rook-ast) | Flat `Vec`-backed `AstArena` (zero `Box<Expr>` recursion), 18-tier op tables, & structural equivalence | `AstModule`, `AstArena`, `ExprKind`, `format_ast_sexp`, `modules_structurally_eq` |
| **`rook-parser`** | [`crates/rook-parser`](crates/rook-parser) | 18-tier Pratt & recursive-descent R 4.0–4.6 parser, dangling-`else`, R 4.1+ `\(x)`/`\|>` & R 4.2+ `_` validation, & error recovery | `parse_source`, `parse_source_recovering`, `ParseOutcome` |
| **`rook-unparser`** | [`crates/rook-unparser`](crates/rook-unparser) | Flang-inspired minimal-parenthesis canonical emitter & byte-exact lossless round-trip verifier | `unparse_canonical`, `unparse_lossless`, `verify_ast_roundtrip`, `verify_lossless_roundtrip` |
| **`rook-sema`** | [`crates/rook-sema`](crates/rook-sema) | Lexical `ScopeGraph` (`Variable` vs `Callable`), `ScopePurity`, `FrameEscapeClass`, `RecursionSummary`, 12 primitive guards, promise strictness, 5-axis lattice, & replacement canonicalization | `analyze_module`, `resolve_ast_with_imports`, `SemaModule`, `RTypeLattice`, `CanonicalReplacement` |
| **`rook-hlrir`** | [`crates/rook-hlrir`](crates/rook-hlrir) | High-Level R IR (29 SSA ops), typestate `HlVerifier`, `.hlrir` assembly printer/parser, lowering, & 6 verified passes (including SROA) | `lower_sema_module`, `optimize_hlrir`, `scalarize_small_vectors`, `verify_hlrir`, `print_hlrir`, `parse_hlrir` |
| **`rook-rir`** | [`crates/rook-rir`](crates/rook-rir) | Mid/Low-Level R IR (`RIR`), bufferization, speculative `no_na` fast/slow loop versioning, LICM length hoisting, RC elision, & `.rir` assembly | `bufferize_hlrir`, `optimize_rir`, `elide_redundant_rc`, `verify_rir`, `print_rir`, `parse_rir` |
| **`rook-rt`** | [`crates/rook-rt`](crates/rook-rt) | Clean-room `#[repr(C)]` runtime & low-level R 4.0–4.6 stdlib kernels (`Sexp`, COW heap, `CompactSeqDesc`, LSD radix `sort`/`order`, open-addressed hash `match`, `S3`/`S4`, `LapackBackend`, `DGEMM`, `Simd128Kernels`, `.RookCall` FFI) | `Sexp`, `VecHeader`, `CompactSeqDesc`, `DenseMatrix`, `LapackBackend`, `Simd128Kernels`, `ForeignCallable` |
| **`rook-eval`** | [`crates/rook-eval`](crates/rook-eval) | Register VM (`FastExecStack`, unboxed `f64`/`i32` SROA, `EnvArena` mark-sweep GC), 314 R 4.0–4.6 `base`/`methods` stdlib callables, & `ROOKAOT\x02` `.rookb` bundles | `RSession`, `Vm`, `RVal`, `EvalOutput`, `PreloweredBundle` |
| **`rook-codegen`** | [`crates/rook-codegen`](crates/rook-codegen) | MLIR (`linalg`/`scf`/`vector`), LLVM IR (`O0`–`O3` SIMD), zero-`vcvarsall` Windows `MSVC` PE driver, pure-Rust `.wasm`/`.wat` `SIMD128`/`Relaxed-SIMD` emitter, WASI linker, & JIT | `emit_mlir`, `emit_llvm_ir`, `lower_mlir_to_wasm`, `compile_aot_executable`, `TargetConfig`, `JitEngine` |
| **`rook-driver`** | [`crates/rook-driver`](crates/rook-driver) | User-facing `rook` CLI (`build`, `build --portable`, `run`, `exec-bundle`, `check`, `fmt`, `repl`) & developer `rook-fc1` (`--emit-wat`, `--emit-wasm`, `--emit-llvm`, etc.) | `run_rook_cli`, `run_fc1_cli` |
| **`rook-wasm`** | [`crates/rook-wasm`](crates/rook-wasm) | Freestanding WebAssembly generational-handle C-ABI, zero-copy `Float64Array`/`Int32Array` bridge, `MemoryVfs`, & ESM/TypeScript SDK ([`share/wasm/`](share/wasm)) | `GenerationalArena`, `MemoryVfs`, `WasmStatusCode`, `rook_wasm_eval_utf8`, `rook_wasm_bind_f64_vec` |

### Tooling & Verification Crates (`crates/tools/`)

| Crate | Path | Targets | Responsibility |
|---|---|---|---|
| **`rook-quality`** | [`crates/tools/rook-quality`](crates/tools/rook-quality) | **Bin** (`rook-quality`) + Lib | Single-command 6-gate local/CI quality runner (`check-all`, `check-v8-cov`) |
| **`rook-doc-check`** | [`crates/tools/rook-doc-check`](crates/tools/rook-doc-check) | Lib | Multi-language SPDX line-1 & 100% Rust/WIT/WAT/JSDoc/TSDoc verifier |
| **`rook-cov-check`** | [`crates/tools/rook-cov-check`](crates/tools/rook-cov-check) | Lib | `llvm-cov --branch --json` & `NODE_V8_COVERAGE` parser enforcing exact 100.00% coverage |
| **`rook-lit`** | [`crates/tools/rook-lit`](crates/tools/rook-lit) | Lib | Pure-Rust cross-platform LLVM `lit` & `FileCheck` harness with `rayon` / threadless WASM sandboxing |
| **`rook-cran-harvest`** | [`crates/tools/rook-cran-harvest`](crates/tools/rook-cran-harvest) | Lib | SPDX-verified permissive (`MIT`/`Apache-2.0`/`BSD`/`CC0`) test harvester & `NOTICE` recorder |
| **`rook-oracle`** | [`crates/tools/rook-oracle`](crates/tools/rook-oracle) | Lib | Clean-room `SplitMix64` R expression synthesizer & offline black-box `Rscript` golden test freezer |
| **`rook-spec-gen`** | [`crates/tools/rook-spec-gen`](crates/tools/rook-spec-gen) | Lib | Room-1 behavioral `.spec` card validator & deterministic `rook-lit` test generator |
| **`rook-bench`** | [`crates/tools/rook-bench`](crates/tools/rook-bench) | **Bin** (`rook-bench`) + Lib | Clean-room 15-workload R benchmark & PGO harness (`run-all`, `pgo-train`, `compare` vs. GNU R `4.x`, & `release-run` / `release-report` 7-platform Native + Wasmtime + V8 GitHub Releases matrix) |

---

## Implemented Highlights

- **Exact R `4.0`–`4.6` Lexical & Syntactic Fidelity**: Supports R 4.0+ balanced raw strings (`r"---(...)---"`), hexadecimal floats (`0x1.fp-3`), octal/hex/Unicode escapes, backtick identifiers, `%infix%` operators, nested `]]]` splitting (`a[[b[1]]]`), 18 precedence tiers (with non-associative relational checks), `brace_depth`-aware dangling-`else` resolution, R 4.1+ `\(x) ...` lambdas and `|>` native pipes, R 4.2+ named `_` pipe placeholders, and multi-error statement-boundary recovery.
- **Mechanically Verified Round-Trip Unparsing**: Both byte-exact lossless unparsing and minimal-parenthesis canonical unparsing (`parse(unparse(ast)) == ast`) are verified across 103 valid `.R` conformance files (`tree-sitter-r`, `posit-dev/air`, and Domain 02) plus a deterministic **10,000-AST property fuzzer**.
- **R-Faithful Static Semantics, Escape Analysis, & Recursion Summaries (`rook-sema`)**: Implements R's dual `Variable` vs. `Callable` symbol lookup (`c <- 42L; c(1L, 2L)` skips non-callable `c` and resolves `base::c`), classifies scopes into `ClosedWellBehaved`, `ReadsFrameOnly`, or `DynamicNseEscape` alongside `FrameEscapeClass::StackDisciplined` and `RecursionSummary` (direct/tail self-recursion), tracks 12 `GuardedPrimitive`s for `base` shadowing, computes promise `DemandClass` & `EffectSummary` to prove safe `PromiseBox` bypass, propagates a 5-axis monotone `RTypeLattice`, and canonicalizes nested LHS replacements (`attr(x, "k")$m[[2]] <- v`) without leaking `*tmp*` into `ls()`.
- **High-Level Vector, Promise, & SROA Optimizer (`rook-hlrir`)**: Arena-backed SSA IR with compile-time verified `Verified<HlModule>` passes:
  1. **Constant Folding & Fact Propagation** (`fold_constants_and_propagate_facts`) — folds scalars preserving `NA_real_` (`1954`) and checked `i32` overflow, eliminates constant `scf.if`, and refines shapes and `GuaranteedNoNa`.
  2. **Promise Inlining & Unboxing** (`inline_and_elide_promises`) — converts pure/strict `!hlrir.promise<T>` parameters into direct eager SSA values while preserving `sym="..."` metadata for `substitute()`.
  3. **Elemental & Coupled-Recurrence Loop Fusion** (`fuse_elementals`) — merges multi-op producer-consumer `hlrir.elemental` DAGs (`a + b * c`, `sqrt(x * x + y * y)`) and coupled Mandelbrot recurrences into zero-intermediate-allocation kernels.
  4. **Functional-to-InPlace COW Elision** (`elide_cow_copies`) — preserves `UniqueOwned` provenance across straight-line code and `hlrir.scf.for` `iter_args`, rewriting `hlrir.subassign` (`in_place=true`) and `hlrir.elemental` (`in_place=K`).
  5. **Scalar Loop Accumulator Promotion & Small-Vector SROA** (`promote_scalar_loop_accumulators`, `scalarize_small_vectors`) — lifts loop-carried scalar accumulators and replaces fixed-length `c(...)` + `[`/`[<-` chains with unboxed scalar SSA registers.
- **Escape-Analyzed Register VM, Portable `.rookb` Bundles, & Algorithmic Stdlib Kernels (`rook-eval`, `rook-rt`)**: Executes stack-disciplined closures on pooled `FastExecStack` slabs (`SelfCall`, `TailSelfCall`, `UnboxedI32SelfProgram` — running `1,028,457` `fib(28L)` calls in `6.5 MiB` RSS with zero heap frame allocations), reclaims dynamic frames via generational `EnvArena`/`PromiseArena` mark-sweep GC, serializes pre-compiled `ROOKAOT\x02` `.rookb` portable bytecode bundles (`1.1–4.0 KiB`), and accelerates `base::` primitives with `O(1)` coercion-preserving `CompactSeq` ranges, LSD radix `sort`/`order`, open-addressed hash `match`, and `Accelerate` / blocked-`WY` `LAPACK`.
- **Native (`ELF` / `Mach-O` / Windows `MSVC` `PE`) & WebAssembly `SIMD128` Codegen (`rook-rir`, `rook-codegen`, `rook-wasm`)**: Bufferizes value tensors into `!rir.vec_box` with `no_na` speculative fast/slow loop versioning, lowers to MLIR and LLVM IR (`AVX2`, `AVX-512`, `NEON`, and `WasmBasicCAbi` `v128`) with `@ROOK_NATIVE_KERNELS` machine-code dispatch, links fused Windows `MSVC` executables without `vcvarsall.bat`, and emits standalone `.wasm`/`.wat` `SIMD128`/`Relaxed-SIMD` modules directly in pure Rust for WASI (`wasmtime`) and zero-copy browser/Web Worker `Float64Array` execution.
- **Bit-Exact Clean-Room R Scalar Domains (`rook-core`)**: Distinguishes `NA_real_` (`0x7ff8_0000_0000_07a2`, payload `1954`) from quiet `NaN` identically across `x86_64`, `aarch64`, and NaN-canonicalizing `wasm32`/`wasm64` hosts, reserves `i32::MIN` as `NA_integer_` with overflow detection and floor `%/%`/`%%`, implements Kleene 3-valued logic on `RLogical`, and keeps `NA_character_` distinct from `"NA"`.

---

## Performance Snapshot vs. Official GNU R 4.x

Across **15 clean-room R benchmarks** (`7` CLI/batch scripts in [`benches/`](benches) and `8` sustained compute/algorithmic suites in [`benches/sustained/`](benches/sustained)) verified for byte-exact output parity against official **GNU R `4.6.2`** (`compiler::cmpfile(..., optimize = 3L)` + `R_ENABLE_JIT=3`), `rook` delivers:

| Workload Category | `rook` Advantage vs. GNU R `4.6.2` | Key Architectural Driver |
|---|---|---|
| **CLI & Batch Script Execution (`01`–`07`)** | **`10.0x`–`18.5x` faster** (`12.7x`–`14.8x` suite total) | In-process `ROOKAOT\x02` + `@ROOK_NATIVE_KERNELS` startup (`~11–15 ms`) vs. `Rscript` `.rdb` package bootstrap (`~195 ms`) |
| **Sustained Compute Suite (`08`–`15` total)** | **`8.8x`–`9.0x` faster** across all 8 sustained suites | Unboxed `f64`/`i32` SROA (`12.8x` N-body), `LAPACK`/compact `QR` (`11.3x`), `FastExecStack` recursion (`10.3x`), `CBLAS` `DGEMM` (`9.1x`), fused SIMD Mandelbrot (`7.6x`–`8.7x`), LSD radix/hash (`6.9x`), `CompactSeq` coercion (`35.6x`–`44.9x`) |
| **Resident Memory (`Peak RSS`, all 15 suites)** | **`2.7x`–`14.2x` lower RAM** (`6.5–35.1 MiB` vs. `67.1–135.0 MiB`) | Arena-allocated unboxed registers, `O(1)` `CompactSeq`, single-owner COW elision, and `EnvArena` mark-sweep GC |
| **Portable `.rookb` & WebAssembly `SIMD128`** | **`.rookb` `7.6x`–`9.5x` smaller** (`1.1–4.0 KiB`); **`594–836 KiB` gzip `.wasm`** | `ULEB128` string-pooled `ROOKAOT\x02` bundles, `405 B` pure-Rust WASM SIMD128 kernels, zero Emscripten `Asyncify` overhead |

See [`BENCHMARKS.md`](BENCHMARKS.md) for full `hyperfine` tables, methodology, where official GNU R currently leads (legacy `Rinternals.h` CRAN C/Fortran ABI and breadth of bundled statistical packages), and reproduction commands.

---

## Quick Start & CLI / SDK Usage

### Prerequisites

- **Rust `stable`** toolchain with `rustfmt`, `clippy`, `llvm-tools-preview`, and WebAssembly targets `wasm32-unknown-unknown`, `wasm32-wasip1`, and `wasm32-wasip2` (automatically provisioned by [`rust-toolchain.toml`](rust-toolchain.toml)).
- **For the full `rook-quality` 100% branch-coverage gate**:
  - Rust `nightly` toolchain with `llvm-tools-preview`: `rustup toolchain install nightly --component llvm-tools-preview`
  - `cargo-deny` & `cargo-llvm-cov`: `cargo install --locked cargo-deny cargo-llvm-cov`

### Build, Test, & Verify Quality Gates

```sh
# 1. Run all unit, integration, conformance, and multi-level IR FileCheck tests
cargo test --workspace --all-targets --all-features --locked

# 2. Run all documentation tests
cargo test --workspace --doc --all-features --locked

# 3. Run the complete 6-step quality gate (doc-check, fmt, cargo-deny, clippy, rustdoc, 100% branch llvm-cov)
cargo run --locked -p rook-quality -- check-all
```

### Compiling & Running R Programs (Native, Portable `.rookb`, Windows `MSVC`, & `WASM`)

```sh
# Execute, statically check, canonical-format, or bundle an R 4.x script:
cargo run --release -p rook-driver --bin rook -- run -O3 benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- check benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- build -O3 --portable benches/01_mandelbrot.R -o mandelbrot.rookb

# Compile a native AOT executable (host ELF / Mach-O / Windows MSVC PE):
cargo run --release -p rook-driver --bin rook -- build -O3 benches/01_mandelbrot.R -o mandelbrot

# Windows MSVC x64 (AVX2/AVX-512, /MD or static /MT) & ARM64 (zero vcvarsall.bat required):
rook.exe build -O3 --target x86_64-pc-windows-msvc --target-cpu x86-64-v3 --msvc-crt mt app.R -o app.exe
rook.exe build -O3 --target aarch64-pc-windows-msvc --target-cpu oryon-1 app.R -o app_arm64.exe

# Pure-Rust WebAssembly SIMD128 / Relaxed-SIMD (.wat text & zero-Clang standalone .wasm):
cargo run --release -p rook-driver --bin rook-fc1 -- \
  --emit-wat -O3 --target wasm32-unknown-unknown --wasm-features relaxed-simd benches/01_mandelbrot.R
cargo run --release -p rook-driver --bin rook -- \
  build -O3 --target wasm32-unknown-unknown --wasm-features simd128 benches/01_mandelbrot.R -o kernel.wasm
```

### Minimal Rust & Browser/Node.js Zero-Copy WebAssembly Embedding

```rust
use rook_core::{FileId, Unresolved};
use rook_error::RookResult;
use rook_eval::RSession;
use rook_hlrir::{lower_sema_module, optimize_hlrir, print_hlrir};
use rook_parser::parse_source;
use rook_sema::analyze_module;
use rook_source::SymbolInterner;

fn eval_and_inspect_hlrir(src: &str) -> RookResult<(String, String)> {
    let mut session = RSession::default();
    let _ = session.eval_source(FileId::MIN, src)?;

    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let resolved = analyze_module(Unresolved::new(ast), &mut interner)?;
    let optimized = optimize_hlrir(lower_sema_module(&resolved, &mut interner)?)?;
    Ok((session.vm.stdout, print_hlrir(optimized.inner(), &interner)?))
}
```

```js
import { RookWasm, detectWasmCapabilities, selectOptimalWasmVariant } from "./share/wasm/rook.mjs";

const rook = await RookWasm.instantiate(fetch(new URL(selectOptimalWasmVariant(detectWasmCapabilities()), import.meta.url)));
using session = rook.createSession();
session.bindFloat64Vector("x", new Float64Array([1.0, 2.0, 3.0, 4.0]));
const out = session.eval("x |> (\\(v) v * 2.5 + 0.5)()");
console.log(Array.from(session.getFloat64View(out.valueId))); // [3.0, 5.5, 8.0, 10.5] (zero-copy view)
```

See [`USAGE.md`](USAGE.md) for complete Rust embedding recipes, `.hlrir`/`.rir` assembly references, Windows `MSVC` & WebAssembly (`Wasmtime`, WASI Preview 1/2, Web Worker) guides, `rook-quality` troubleshooting, and `rook` / `rook-fc1` / `rook-bench` CLI flags.

---

## Conformance & Verification Suites

| Suite | Location | Contents | Verification Mechanism |
|---|---|---|---|
| **Crate Unit & Integration Tests** | `crates/*/tests/*.rs` & `crates/tools/*/tests/*.rs` | 163 compiler/runtime/WASM tests (`26` suites) + 64 tool tests (`11` suites) = **227** panic-free `RookResult<()>` tests + workspace doctests | `cargo test` + 100.00% fn/line/region/branch `rook-cov-check` on Linux & Windows `MSVC` |
| **Domain 01: Lexer Conformance** | [`tests/conformance/01_lexer/`](tests/conformance/01_lexer) | 5 `.R` suites (whitespace/UTF-8, context-sensitive newlines, numeric literals, strings/R 4.0+ raw strings, identifiers/keywords/ops) | Lossless byte-exact round-trip + `rook-lit` `FileCheck` |
| **Domain 02: Parser & Unparser** | [`tests/conformance/02_parser/`](tests/conformance/02_parser) | 148 `.R` suites: 4 hand-authored (`18`-tier precedence, dangling `else`, R 4.1+ lambdas/pipes & R 4.2+ `_`, replacements), 55 `tree-sitter-r` (MIT), 44 `posit-dev/air` (MIT), 45 negative syntax rejections | `FileCheck` S-exp AST + canonical & lossless round-trip + 10,000-AST fuzzer |
| **Domains 03–11: Stdlib, Runtime, & Language Conformance** | [`tests/conformance/`](tests/conformance) | 99 `.R` suites covering scalars/`NA` payloads, COW/compact vectors, 7-mode indexing/replacement, arrays/`LAPACK`, closures/promises, environments, NSE, S3/S4 OOP, conditions/restarts, & MIT `vctrs`/`rlang`/`ark` fixtures | End-to-end `rook run` / `RSession` `rook-lit` `FileCheck` (zero GNU R required in CI) |
| **Domain 12: Multi-Level IR `lit` Suites** | [`tests/lit/`](tests/lit) | 13 `.hlrir`, `.rir`, `.mlir`, `.ll`, and `.R`/`.wat` `FileCheck` suites verifying fusion, unboxing, COW elision, scalar accumulator promotion, LICM, fast/slow loop versioning, and `<4 x double>` / `<2 x double>` / `v128` SIMD emission | `rook-fc1` & in-process IR `FileCheck` |
| **Domain 13: WebAssembly & `SIMD128` Suites** | [`tests/conformance/13_wasm/`](tests/conformance/13_wasm), [`share/wasm/tests/`](share/wasm/tests) | 4 `.R` WASM conformance suites (`NA_real_` `1954` NaN-canonicalization immunity under `wasmtime -W nan-canonicalization=y`, `SIMD128` `f64x2`/`i32x4` elemental & `4x4` `DGEMM`, zero-Asyncify `tryCatch`/recursion) + zero-copy `Float64Array`/`Int32Array` ESM/Worker SDK tests | `rook-lit`, `wasmtime`, & Node/V8 (`100.00%` V8 block coverage) |
| **Numerical & Statistical Benchmarks** | [`benches/`](benches), [`benches/sustained/`](benches/sustained), & [`BENCHMARKS.md`](BENCHMARKS.md) | **15** clean-room R benchmarks: 7 CLI/batch suites (Mandelbrot, N-body, dense matrix, Monte Carlo, bootstrap, grouped reductions, S3) + 8 sustained suites (`CompactSeq`, `512x512` `DGEMM`, sustained S3, 60k scalar N-body, `600x600` Mandelbrot, `240x240` `LAPACK` QR/SVD, `fib(28L)` recursion, `400k` radix `sort`/`match`) | Verified via `cargo run -p rook-bench -- run-all` and compared head-to-head against GNU R `4.x` via `./benches/run_benchmarks.sh` or `.\benches\run_benchmarks.ps1` |
| **Room-1 Spec Cards** | [`specs/`](specs) | **24** clean-room behavioral specification cards across Domains 03–11 (e.g., [`specs/domain_03/na_real_payload.spec`](specs/domain_03/na_real_payload.spec)) | Validated & compiled via `rook-spec-gen` |

---

## CI/CD & Tagged Releases

GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs automatically on pushes/PRs to `main`/`master` and on version tags matching `v*`:

- **`lint`**: Runs `rustfmt`, `cargo-deny` (`advisories licenses bans sources`), `clippy -- -D warnings` across host + `wasm32-unknown-unknown` + `wasm32-wasip1`, `wasm32-wasip2` & `aarch64-pc-windows-msvc` target checks, `RUSTDOCFLAGS="-D warnings" cargo doc`, `rook-doc-check` across Rust/WIT/WAT/ESM/TS, and `tsc --noEmit --strict` across `ubuntu-latest` and `windows-latest`.
- **`test` & `test-wasm`**: Runs the **entire 23-crate workspace + doctests + all 269 `rook-lit` conformance & IR suites with zero exclusions** across `ubuntu-latest`, `macos-latest`, `windows-latest` (`x86_64-pc-windows-msvc`), and `windows-11-arm` (`aarch64-pc-windows-msvc`), plus dedicated `wasmtime` (`-W nan-canonicalization=y`), Binaryen `wasm-opt`, `wasm-tools validate`, and Node.js V8 ESM SDK (`100.00%` V8 coverage) verification.
- **`coverage`**: End-to-end `cargo run --locked -p rook-quality -- check-all` enforcing exact **100.00% fn/line/region/branch coverage** across all 23 Rust crates on both `ubuntu-latest` and `windows-latest` (`x86_64-pc-windows-msvc`).
- **`build-release` & `release`** *(triggered on tags starting with `v`, gated on `lint`, `test`, `test-wasm`, and `coverage`)*: Executes 2-stage LLVM PGO + Fat-LTO (`--profile dist`) and Binaryen `wasm-opt --converge` (`--profile wasm-dist` / `wasm-size`) builds across **9 release targets** (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `wasm32-wasip1`, `wasm32-wasip2`, and `wasm32-unknown-unknown`), stages `rook_driver.dll` / `librook_driver.{so,dylib}` (+ Windows `.pdb` archives), `share/wit/rook.wit`, and the 3-variant zero-copy browser ESM/TS SDK (`rook_wasm_{simd128,relaxed_simd,size}.wasm` + `rook.mjs` + `rook.d.ts`), runs out-of-tree native, `wasmtime`, and V8 smoke tests + binary size budget checks, benchmarks **all 7 release platforms** (`5` native OS+arch + `WASM32 WASI SIMD128` + `WASM32 Browser/ESM V8`) via `rook-bench release-run` & `release-report`, verifies `SHA256SUMS.txt`, signs SLSA build provenance attestations, and publishes all archives + benchmark tables onto GitHub Releases.

---

## Documentation Index

| Document | Purpose |
|---|---|
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Deep architectural blueprint, 8 Mermaid diagrams, crate dependency DAG, data structures, 18-tier precedence table, 5-axis lattice, HLRIR/RIR ops & passes, clean-room stdlib/runtime (`FastExecStack`, radix/hash, `LAPACK`), and MLIR/LLVM/`MSVC`/`WASM` backend design |
| [`USAGE.md`](USAGE.md) | Hands-on guide for building, testing, running `rook-quality`, embedding all compiler & tool crates in Rust, Windows `MSVC` (`x64`/`ARM64`, `.pdb`, `.natvis`) & WebAssembly (`WASI` P1/P2, `Wasmtime`, zero-copy ESM/Worker SDK) workflows, and `rook` / `rook-fc1` / `rook-bench` CLIs |
| [`BENCHMARKS.md`](BENCHMARKS.md) | Reproducible 15-workload differential benchmarks (`rook -O2/-O3` vs. official GNU R `4.6.2` `compiler::cmpfile`), WASM binary size & latency budgets, root-cause analysis, and optimization roadmap |
| [`third_party/NOTICE`](third_party/NOTICE) | Provenance and MIT license attributions for harvested conformance corpora (`r-lib/tree-sitter-r`, `posit-dev/air`, `r-lib/vctrs`, `r-lib/rlang`, `posit-dev/ark`) |
| [`LICENSE`](LICENSE) | Full `Apache-2.0 WITH LLVM-exception` license text |

---

## License & Clean-Room Provenance

`rook` is licensed under the **Apache License, Version 2.0 with LLVM Exceptions** (`Apache-2.0 WITH LLVM-exception`). See [`LICENSE`](LICENSE) for full terms and [`third_party/NOTICE`](third_party/NOTICE) for upstream permissive test suite attributions.

> **Clean-Room Policy**: Contributors must never consult, copy, translate, or port code, comments, or tests from GPL/LGPL/AGPL/GFDL R implementations or documentation. All contributions must pass `cargo run --locked -p rook-quality -- check-all` with 100% doc coverage, 100% branch coverage, and zero Clippy or `cargo-deny` violations.
