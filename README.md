# Rook

[![License](https://img.shields.io/badge/license-Apache--2.0%20WITH%20LLVM--exception-blue.svg)](LICENSE)
[![Rust Edition](https://img.shields.io/badge/rust-2024%20edition-orange.svg)](Cargo.toml)
[![Coverage Target](https://img.shields.io/badge/coverage-100%25%20fn%2Fline%2Fregion%2Fbranch-brightgreen.svg)](crates/tools/rook-cov-check/src/lib.rs)
[![Doc Coverage](https://img.shields.io/badge/docs-100%25%20SPDX%20%26%20AST%20verified-brightgreen.svg)](crates/tools/rook-doc-check/src/lib.rs)
[![CI & Release](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml/badge.svg)](https://github.com/SamuelMarks/rook/actions/workflows/ci.yml)

**`rook`** is a clean-room **R 4.x compiler, optimizer, runtime, and CLI toolchain** written in Rust (Edition 2024). Its multi-stage IR architecture takes direct inspiration from **LLVM Flang (`f18`)**, adapting Flang's lossless prescanner/unparser, semantic analysis, `HLFIR`, `FIR`, MLIR/LLVM lowering, and runtime layering to R's 1-based column-major vectors, Copy-On-Modify (COW) value semantics, lazy promises, and Non-Standard Evaluation (NSE).

Every line of code, test fixture, and specification in `rook` is built under a strict **clean-room legal firewall** and licensed under **`Apache-2.0 WITH LLVM-exception`**.

---

## Table of Contents

- [Design Pillars & Engineering Mandates](#design-pillars--engineering-mandates)
- [Compiler Pipeline at a Glance](#compiler-pipeline-at-a-glance)
- [Workspace Crate Map](#workspace-crate-map)
- [Implemented Highlights](#implemented-highlights)
- [Quick Start](#quick-start)
- [Conformance & Verification Suites](#conformance--verification-suites)
- [CI/CD & Tagged Releases](#cicd--tagged-releases)
- [Documentation Index](#documentation-index)
- [License & Clean-Room Provenance](#license--clean-room-provenance)

---

## Design Pillars & Engineering Mandates

Every crate, tool, and integration test in `rook` is mechanically gated by non-negotiable engineering standards enforced by [`Cargo.toml`](Cargo.toml), [`clippy.toml`](clippy.toml), [`deny.toml`](deny.toml), and [`rook-quality`](crates/tools/rook-quality/src/lib.rs):

1. **Flang-Style Multi-Stage IR Architecture**: Separating lossless CST/AST unparsing (`rook-unparser`), semantic analysis (`rook-sema`), whole-vector value-typed `HLRIR` (`rook-hlrir`), and planned explicit-memory `RIR` + MLIR/LLVM lets high-level R optimizations (elemental fusion, promise unboxing, COW elision) happen cleanly before bufferization.
2. **Strict Clean-Room Licensing Firewall**: Licensed exclusively under `Apache-2.0 WITH LLVM-exception`. Zero code, comments, or tests may be copied or adapted from GPL/LGPL/AGPL/GFDL codebases. `cargo-deny` enforces a permissive dependency allowlist, `rook-doc-check` enforces line-1 SPDX headers across all `.rs`, `.toml`, `.R`, `.hlrir`, `.rir`, `.spec`, `.wit`, `.wat`, `.mjs`, and `.d.ts` files, and `rook-cran-harvest` rejects any GPL or dual-licensed upstream expressions while recording MIT/BSD/Apache provenance in [`third_party/NOTICE`](third_party/NOTICE).
3. **100.00% Documentation Coverage**: Every `.rs` file requires `//!` crate/file docs; every module, struct, enum, variant, field, trait, constant, static, type alias, function, and method requires `///` docs; every parameterized callable requires an `# Arguments` section naming each parameter in backticks; every non-test fallible function returning `RookResult` / `Result` requires `# Returns` and `# Errors` sections; and `.wit`, `.wat`, `.mjs`, and `.d.ts` files are verified at 100% WIT/WAT/JSDoc/TSDoc coverage by `rook-doc-check` + `tsc --noEmit --strict` + `RUSTDOCFLAGS="-D warnings"`.
4. **100.00% Function, Line, Region, & Branch Test Coverage**: Enforced across the entire 23-crate Rust workspace (including doctests) via nightly `cargo +nightly llvm-cov --workspace --doctests --branch --json` parsed by `rook-cov-check` requiring exact integer equality `covered == count` on all four metrics, plus **100.00% V8 function and block/branch range coverage** across [`share/wasm/rook.mjs`](share/wasm/rook.mjs) and [`share/wasm/rook_worker.mjs`](share/wasm/rook_worker.mjs).
5. **Zero `unwrap`, Zero Panics, Zero Unchecked Indexing**: Workspace Clippy lints deny `unwrap_used`, `expect_used`, `panic`, `panic_in_result_fn`, `unwrap_in_result`, `unreachable`, `todo`, `unimplemented`, `indexing_slicing`, `as_conversions`, lossy numeric casts, `arithmetic_side_effects`, `wildcard_enum_match_arm`, and `clippy::{all, pedantic, nursery, cargo}` — even inside test targets.
6. **Single Unified Error Enum (`RookError`)**: `anyhow`, `thiserror`, `eyre`, `color-eyre`, `snafu`, and `failure` are banned via [`deny.toml`](deny.toml). Every crate uses `RookError` (powered by `derive_more`) and `RookResult<T>` from `rook-error`, complete with diagnostic codes `E0001`–`E0910` and a pure-Rust multi-span snippet renderer.
7. **Strong Typing & Compile-Time Typestates**: All entity IDs are distinct 1-based `NonZeroU32` newtypes (`FileId`, `SymbolId`, `ExprId`, `ScopeId`, `SsaValId`, `BlockId`, etc.), R scalar domains model exact R semantics (`NA_real_` payload `1954`, `RInteger` `i32::MIN`, Kleene 3-valued `RLogical`), and `StageTagged<T, Stage>` enforces `Unresolved<AstModule> -> Resolved<SemaModule> -> Unverified<HlModule> -> Verified<HlModule>` at compile time.

---

## Compiler Pipeline at a Glance

```mermaid
flowchart LR
    Src["R 4.x Source (UTF-8)"] --> SM["rook-source (SourceMap, LineIndex, SymbolInterner)"]
    SM --> Lex["rook-lexer (Context-Sensitive Lossless Tokens)"]
    Lex --> Parse["rook-parser (18-Tier Pratt Parser)"]
    Parse --> Ast["rook-ast (Flat AstArena)"]

    Ast --> Unparse["rook-unparser (Canonical & Lossless Round-Trip)"]
    Ast --> Sema["rook-sema (Scopes, Purity, Promises, 5-Axis Lattice)"]
    Sema --> Hlrir["rook-hlrir (Whole-Vector SSA + 4 Verified Passes)"]

    subgraph Backend["Mid-Level IR, Native & WebAssembly SIMD128 Backends, & Runtime"]
        direction LR
        Rir["rook-rir (Explicit Buffers & Fast/Slow Loops)"]
        Cg["rook-codegen (MLIR -> LLVM AOT/JIT & Pure-Rust WASM SIMD128)"]
        Rt["rook-rt & rook-eval (C-ABI Sexp, COW, NA_real_, S3/S4, Linalg, SIMD128)"]
        Drv["rook-driver (rook, rook-fc1, WASI Preview 1/2) & rook-wasm (Zero-Copy ESM SDK)"]
        Rir --> Cg
        Cg --> Rt
        Rt --> Drv
    end

    Hlrir -->|"Phase 7 Bufferization"| Rir
```

For deep crate dependency DAGs, typestate/COW state machines, HLRIR arena diagrams, and planned fast/slow loop-versioning designs, see [`ARCHITECTURE.md`](ARCHITECTURE.md).

---

## Workspace Crate Map

The workspace comprises **23 crates**: **15 compiler, runtime, WebAssembly bridge, & driver crates** and **8 verification, conformance, & benchmarking tooling crates**.

### Compiler, Runtime, & Driver Crates (`crates/`)

| Crate | Path | Responsibility | Key Types & Entrypoints |
|---|---|---|---|
| **`rook-error`** | [`crates/rook-error`](crates/rook-error) | Unified `RookError` enum (`derive_more`), `E0001`–`E0805` codes, span coordinates, & multi-span snippet renderer | `RookError`, `RookResult<T>`, `DiagnosticCode`, `Span`, `SpanLabel`, `SourceProvider`, `render_diagnostic` |
| **`rook-source`** | [`crates/rook-source`](crates/rook-source) | Virtual/disk `SourceMap`, `O(log N)` UTF-8 `LineIndex`, & deterministic FNV-1a `SymbolInterner` | `SourceMap`, `SourceFile`, `LineIndex`, `SymbolInterner`, `SymbolId` |
| **`rook-core`** | [`crates/rook-core`](crates/rook-core) | 14 `NonZeroU32` entity IDs, `Rank`/`DimExtent`, clean-room R scalars, pipeline typestates, & COW state machine | `RLogical`, `RInteger`, `RDouble`, `RComplex`, `RRaw`, `InternedStr`, `StageTagged`, `RefState` |
| **`rook-lexer`** | [`crates/rook-lexer`](crates/rook-lexer) | Lossless trivia-preserving R 4.x prescanner with delimiter-stack newline & nested `]]]` handling | `lex_source`, `Token`, `TokenKind`, `reconstruct_lossless`, `format_token_stream` |
| **`rook-ast`** | [`crates/rook-ast`](crates/rook-ast) | Flat `Vec`-backed `AstArena` (zero `Box<Expr>` recursion), 18-tier op tables, & structural equivalence | `AstModule`, `AstArena`, `ExprKind`, `format_ast_sexp`, `modules_structurally_eq` |
| **`rook-parser`** | [`crates/rook-parser`](crates/rook-parser) | 18-tier Pratt & recursive-descent R 4.x parser, dangling-`else`, `|>`/`_` validation, & error recovery | `parse_source`, `parse_source_recovering`, `ParseOutcome` |
| **`rook-unparser`** | [`crates/rook-unparser`](crates/rook-unparser) | Flang-inspired minimal-parenthesis canonical emitter & byte-exact lossless round-trip verifier | `unparse_canonical`, `unparse_lossless`, `verify_ast_roundtrip`, `verify_lossless_roundtrip` |
| **`rook-sema`** | [`crates/rook-sema`](crates/rook-sema) | Lexical `ScopeGraph` (`Variable` vs `Callable`), `ScopePurity`, 12 primitive guards, promise strictness, 5-axis lattice, & replacement canonicalization | `analyze_module`, `resolve_ast_with_imports`, `SemaModule`, `RTypeLattice`, `CanonicalReplacement` |
| **`rook-hlrir`** | [`crates/rook-hlrir`](crates/rook-hlrir) | High-Level R IR (29 SSA ops), typestate `HlVerifier`, `.hlrir` assembly printer/parser, lowering, & 4 passes | `lower_sema_module`, `optimize_hlrir`, `verify_hlrir`, `print_hlrir`, `parse_hlrir` |
| **`rook-rir`** | [`crates/rook-rir`](crates/rook-rir) | Mid/Low-Level R IR (`RIR`), bufferization, fast/slow `no_na` loop versioning, `.rir` printer/parser, & verifier | `lower_hlrir_to_rir`, `optimize_rir`, `verify_rir`, `print_rir`, `parse_rir` |
| **`rook-rt`** | [`crates/rook-rt`](crates/rook-rt) | Clean-room C-ABI runtime (`Sexp`, saturating COW, `CompactSeqDesc`, promises, environments, S3/S4, dense linalg) | `RtContext`, `Sexp`, `CompactSeqDesc`, `DenseMatrix`, `linalg` |
| **`rook-eval`** | [`crates/rook-eval`](crates/rook-eval) | Full clean-room R 4.x evaluator (Domains 03–11: promises, NSE, conditions/restarts, S3/S4, arrays, linalg) | `RSession`, `Vm`, `RVal`, `EvalOutput` |
| **`rook-codegen`** | [`crates/rook-codegen`](crates/rook-codegen) | MLIR (`linalg`/`scf`/`vector`), LLVM IR (`O0`–`O3` SIMD), pure-Rust `.wasm`/`.wat` `SIMD128`/`Relaxed-SIMD` emitter, native & WASI AOT linking, & JIT engine | `emit_mlir`, `emit_llvm_ir`, `lower_mlir_to_wasm`, `compile_aot_executable`, `JitEngine` |
| **`rook-driver`** | [`crates/rook-driver`](crates/rook-driver) | User-facing `rook` CLI (`build`, `run`, `exec-bundle`, `check`, `fmt`, `repl`) & developer frontend `rook-fc1` (`--emit-wat`, `--emit-wasm`) | `run_rook_cli`, `run_fc1_cli` |
| **`rook-wasm`** | [`crates/rook-wasm`](crates/rook-wasm) | Freestanding WebAssembly generational-handle C-ABI, zero-copy `Float64Array`/`Int32Array` bridge, `MemoryVfs`, & ESM/TypeScript SDK ([`share/wasm/`](share/wasm)) | `GenerationalArena`, `MemoryVfs`, `WasmStatusCode`, `rook_wasm_eval_utf8`, `rook_wasm_bind_f64_vec` |

### Tooling & Verification Crates (`crates/tools/`)

| Crate | Path | Targets | Responsibility |
|---|---|---|---|
| **`rook-quality`** | [`crates/tools/rook-quality`](crates/tools/rook-quality) | **Bin** (`rook-quality`) + Lib | Single-command 6-gate local/CI quality runner (`check-all`, `check-v8-cov`) |
| **`rook-doc-check`** | [`crates/tools/rook-doc-check`](crates/tools/rook-doc-check) | Lib | Multi-language SPDX line-1 & 100% Rust/WIT/WAT/JSDoc/TSDoc verifier |
| **`rook-cov-check`** | [`crates/tools/rook-cov-check`](crates/tools/rook-cov-check) | Lib | `llvm-cov --branch --json` & `NODE_V8_COVERAGE` parser enforcing exact 100.00% coverage |
| **`rook-lit`** | [`crates/tools/rook-lit`](crates/tools/rook-lit) | Lib | Pure-Rust LLVM `lit` & `FileCheck` harness with `rayon` / threadless WASM sandboxing |
| **`rook-cran-harvest`** | [`crates/tools/rook-cran-harvest`](crates/tools/rook-cran-harvest) | Lib | SPDX-verified permissive (`MIT`/`Apache-2.0`/`BSD`/`CC0`) test harvester & `NOTICE` recorder |
| **`rook-oracle`** | [`crates/tools/rook-oracle`](crates/tools/rook-oracle) | Lib | Clean-room `SplitMix64` R expression synthesizer & offline black-box `Rscript` golden test freezer |
| **`rook-spec-gen`** | [`crates/tools/rook-spec-gen`](crates/tools/rook-spec-gen) | Lib | Room-1 behavioral `.spec` card validator & deterministic `rook-lit` test generator |
| **`rook-bench`** | [`crates/tools/rook-bench`](crates/tools/rook-bench) | **Bin** (`rook-bench`) + Lib | Clean-room R benchmark harness (`run-all` `-O3` IR/SIMD audit, `compare` differential `hyperfine` runner vs. GNU R `4.x`, & `release-run` / `release-report` 7-platform Native + Wasmtime + V8 GitHub Releases matrix) |

---

## Implemented Highlights

- **Exact R 4.x Lexical & Syntactic Fidelity**: Supports R 4.0+ balanced raw strings (`r"---(...)---"`), hexadecimal floats (`0x1.fp-3`), octal/hex/Unicode escapes, backtick identifiers, `%infix%` operators, nested `]]]` splitting (`a[[b[1]]]`), 18 precedence tiers (with non-associative relational checks), `brace_depth`-aware dangling-`else` resolution, R 4.1+ `\(x) ...` lambdas, native pipes `|>` with `_` placeholder rules, and multi-error statement-boundary recovery.
- **Mechanically Verified Round-Trip Unparsing**: Both byte-exact lossless unparsing and minimal-parenthesis canonical unparsing (`parse(unparse(ast)) == ast`) are verified across 103 valid `.R` conformance files (`tree-sitter-r`, `posit-dev/air`, and Domain 02) plus a deterministic **10,000-AST property fuzzer**.
- **R-Faithful Static Semantics (`rook-sema`)**: Implements R's dual `Variable` vs. `Callable` symbol lookup (`c <- 42L; c(1L, 2L)` skips non-callable `c` and resolves `base::c`), classifies scopes into `ClosedWellBehaved`, `ReadsFrameOnly`, or `DynamicNseEscape`, tracks 12 `GuardedPrimitive`s for base shadowing, computes promise `DemandClass` & `EffectSummary` to prove safe `PromiseBox` bypass, propagates a 5-axis monotone `RTypeLattice`, and canonicalizes nested LHS replacements (`attr(x, "k")$m[[2]] <- v`) without leaking `*tmp*` into `ls()`.
- **High-Level Vector & Promise Optimizer (`rook-hlrir`)**: Arena-backed SSA IR with compile-time verified `Verified<HlModule>` passes:
  1. **Constant Folding & Fact Propagation** (`fold_constants_and_propagate_facts`) — folds scalars preserving `NA_real_` (`1954`) and checked `i32` overflow, eliminates constant `scf.if`, refines shapes and `GuaranteedNoNa`.
  2. **Promise Inlining & Unboxing** (`inline_and_elide_promises`) — converts pure/strict `!hlrir.promise<T>` parameters into direct eager SSA values while preserving `sym="..."` metadata for `substitute()`.
  3. **Elemental Loop Fusion** (`fuse_elementals`) — merges producer-consumer `hlrir.elemental` regions (`a + b * c`, `sqrt(x * x + y * y)`) into a single kernel with zero intermediate vector allocation.
  4. **Functional-to-InPlace COW Elision** (`elide_cow_copies`) — preserves `UniqueOwned` provenance across straight-line code and `hlrir.scf.for` `iter_args`, rewriting `hlrir.subassign` (`in_place=true`) and `hlrir.elemental` (`in_place=K`).
- **Bit-Exact Clean-Room R Scalar Domains (`rook-core`)**: Distinguishes `NA_real_` (`0x7ff8_0000_0000_07a2`, payload `1954`) from quiet `NaN` identically across `x86_64` and `aarch64`, reserves `i32::MIN` as `NA_integer_` with overflow detection and floor `%/%`/`%%`, implements Kleene 3-valued logic on `RLogical`, and keeps `NA_character_` distinct from `"NA"`.

---

## Quick Start

### Prerequisites

- **Rust `stable`** toolchain with `rustfmt`, `clippy`, and `llvm-tools-preview` (automatically selected by [`rust-toolchain.toml`](rust-toolchain.toml)).
- **For the full `rook-quality` coverage gate**:
  - Rust `nightly` toolchain with `llvm-tools-preview`: `rustup toolchain install nightly --component llvm-tools-preview`
  - `cargo-deny`: `cargo install --locked cargo-deny`
  - `cargo-llvm-cov`: `cargo install --locked cargo-llvm-cov`

### Build, Test, & Verify Quality Gates

```sh
# 1. Run all unit, integration, conformance, and HLRIR FileCheck tests
cargo test --workspace --all-targets --all-features --locked

# 2. Run all documentation tests
cargo test --workspace --doc --all-features --locked

# 3. Run the complete 6-step quality gate (doc-check, fmt, cargo-deny, clippy, rustdoc, 100% branch llvm-cov)
cargo run --locked -p rook-quality -- check-all
```

### Minimal Rust Embedding Example

```rust
use rook_core::{FileId, Unresolved};
use rook_error::RookResult;
use rook_hlrir::{lower_sema_module, optimize_hlrir, print_hlrir};
use rook_parser::parse_source;
use rook_sema::analyze_module;
use rook_source::SymbolInterner;

fn compile_r_to_hlrir(src: &str) -> RookResult<String> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let resolved = analyze_module(Unresolved::new(ast), &mut interner)?;
    let lowered = lower_sema_module(&resolved, &mut interner)?;
    let optimized = optimize_hlrir(lowered)?;
    print_hlrir(optimized.inner(), &interner)
}
```

See [`USAGE.md`](USAGE.md) for complete Rust embedding recipes, `.hlrir` assembly reference, `rook-quality` troubleshooting, `rook-lit` / `rook-spec-gen` / `rook-cran-harvest` / `rook-oracle` guides, and `rook` / `rook-fc1` / `rook-bench` CLI usage.

---

## Conformance & Verification Suites

| Suite | Location | Contents | Verification Mechanism |
|---|---|---|---|
| **Crate Unit & Integration Tests** | `crates/*/tests/*.rs` & `crates/tools/*/tests/*.rs` | 61 compiler tests + 24 tool tests (85 total, all panic-free returning `RookResult<()>`) | `cargo test` + 100.00% fn/line/region/branch `rook-cov-check` |
| **Domain 01: Lexer Conformance** | [`tests/conformance/01_lexer/`](tests/conformance/01_lexer) | 5 `.R` suites (whitespace/UTF-8, context-sensitive newlines, numeric literals, strings/raw strings, identifiers/keywords/ops) | Lossless byte-exact round-trip + `rook-lit` `FileCheck` |
| **Domain 02: Parser & Unparser** | [`tests/conformance/02_parser/`](tests/conformance/02_parser) | 148 `.R` suites: 4 hand-authored (`18`-tier precedence, dangling `else`, lambdas/pipes, replacements), 55 `tree-sitter-r` (MIT), 44 `posit-dev/air` (MIT), 45 negative syntax rejections | `FileCheck` S-exp AST + canonical & lossless round-trip + 10,000-AST fuzzer |
| **Domains 03–11: Runtime & Language Conformance** | [`tests/conformance/`](tests/conformance) | Scalars/`NA` payloads, COW/compact vectors, indexing/replacement, arrays/linalg, closures/promises, environments, NSE, S3/S4 OOP, & conditions/restarts | End-to-end `rook run` / `RSession` `rook-lit` `FileCheck` |
| **Domain 12: Multi-Level IR `lit` Suites** | [`tests/lit/`](tests/lit) | `.hlrir`, `.rir`, `.mlir`, `.ll`, and `.wat` `FileCheck` suites verifying fusion, unboxing, COW elision, fast/slow loop versioning, and `<4 x double>` / `<2 x double>` / `v128` SIMD emission | `rook-fc1` & in-process IR `FileCheck` |
| **Domain 13: WebAssembly & `SIMD128` Suites** | [`tests/conformance/13_wasm/`](tests/conformance/13_wasm), [`share/wasm/tests/`](share/wasm/tests) | `NA_real_` (`1954`) NaN-canonicalization immunity (`wasmtime -W nan-canonicalization=y`), `SIMD128` `f64x2`/`i32x4` elemental & `4x4` `DGEMM`, zero-Asyncify `tryCatch`/recursion, & zero-copy `Float64Array`/`Int32Array` ESM/Worker SDK | `rook-lit`, `wasmtime`, & Node/V8 (`100.00%` V8 block coverage) |
| **Numerical & Statistical Benchmarks** | [`benches/`](benches) & [`BENCHMARKS.md`](BENCHMARKS.md) | 7 clean-room R benchmarks (Mandelbrot, N-body, dense matrix ops, Monte Carlo, bootstrap, grouped reductions, S3 dispatch) | Verified via `cargo run -p rook-bench -- run-all` and compared head-to-head against GNU R `4.x` via `./benches/run_benchmarks.sh` or `.\benches\run_benchmarks.ps1` |
| **Room-1 Spec Cards** | [`specs/`](specs) | Clean-room behavioral specification cards (e.g., [`specs/domain_03/na_real_payload.spec`](specs/domain_03/na_real_payload.spec)) | Validated & compiled via `rook-spec-gen` |

---

## CI/CD & Tagged Releases

GitHub Actions ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) runs automatically on pushes/PRs to `main`/`master` and on version tags matching `v*`:

- **`lint`**: Runs `rustfmt`, `cargo-deny` (`advisories licenses bans sources`), `clippy -- -D warnings` across host + `wasm32-unknown-unknown` + `wasm32-wasip1`, `wasm32-wasip2` & `aarch64-pc-windows-msvc` target checks, `RUSTDOCFLAGS="-D warnings" cargo doc`, `rook-doc-check` across Rust/WIT/WAT/ESM/TS, and `tsc --noEmit --strict` across `ubuntu-latest` and `windows-latest`.
- **`test` & `test-wasm`**: Runs the **entire 23-crate workspace + doctests + all 220+ `rook-lit` conformance & IR suites with zero exclusions** across `ubuntu-latest`, `macos-latest`, `windows-latest` (`x86_64-pc-windows-msvc`), and `windows-11-arm` (`aarch64-pc-windows-msvc`), plus dedicated `wasmtime` (`-W nan-canonicalization=y`), Binaryen `wasm-opt`, `wasm-tools validate`, and Node.js V8 ESM SDK (`100.00%` V8 coverage) verification.
- **`coverage`**: End-to-end `cargo run --locked -p rook-quality -- check-all` enforcing exact **100.00% fn/line/region/branch coverage** across all 23 Rust crates on both `ubuntu-latest` and `windows-latest` (`x86_64-pc-windows-msvc`).
- **`build-release` & `release`** *(triggered on tags starting with `v`, gated on `lint`, `test`, `test-wasm`, and `coverage`)*: Executes 2-stage LLVM PGO + Fat-LTO (`--profile dist`) and Binaryen `wasm-opt --converge` (`--profile wasm-dist` / `wasm-size`) builds across **9 release targets** (`x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, `wasm32-wasip1`, `wasm32-wasip2`, and `wasm32-unknown-unknown`), stages `rook_driver.dll` / `librook_driver.{so,dylib}`, `share/wit/rook.wit`, and the 3-variant zero-copy browser ESM/TS SDK (`rook_wasm_{simd128,relaxed_simd,size}.wasm` + `rook.mjs` + `rook.d.ts`), runs out-of-tree native, `wasmtime`, and V8 smoke tests + binary size budget checks, benchmarks **all 7 release platforms** (`5` native OS+arch + `WASM32 WASI SIMD128` + `WASM32 Browser/ESM V8`) via `rook-bench release-run` & `release-report`, verifies `SHA256SUMS.txt`, signs SLSA build provenance attestations, and publishes all archives + benchmark tables onto GitHub Releases.

---

## Documentation Index

| Document | Purpose |
|---|---|
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | Deep architectural blueprint, 8 Mermaid diagrams, crate dependency DAG, data structures, 18-tier precedence table, 5-axis lattice, HLRIR/RIR ops & passes, and MLIR/LLVM backend design |
| [`USAGE.md`](USAGE.md) | Hands-on guide for building, testing, running `rook-quality`, embedding all compiler & tool crates in Rust, writing `.hlrir` / `rook-lit` / `.spec` files, diagnostic codes, and `rook` / `rook-fc1` / `rook-bench` CLIs |
| [`BENCHMARKS.md`](BENCHMARKS.md) | Reproducible differential benchmarks (`rook -O2/-O3` vs. official GNU R `4.x` `compiler::cmpfile`), root-cause bottleneck analysis, and `P0`–`P4` optimization roadmap |
| [`third_party/NOTICE`](third_party/NOTICE) | Provenance and MIT license attributions for harvested conformance corpora (`tree-sitter-r`, `posit-dev/air`) |
| [`LICENSE`](LICENSE) | Full `Apache-2.0 WITH LLVM-exception` license text |

---

## License & Clean-Room Provenance

`rook` is licensed under the **Apache License, Version 2.0 with LLVM Exceptions** (`Apache-2.0 WITH LLVM-exception`). See [`LICENSE`](LICENSE) for full terms and [`third_party/NOTICE`](third_party/NOTICE) for upstream permissive test suite attributions.

> **Clean-Room Policy**: Contributors must never consult, copy, translate, or port code, comments, or tests from GPL/LGPL/AGPL/GFDL R implementations or documentation. All contributions must pass `cargo run --locked -p rook-quality -- check-all` with 100% doc coverage, 100% branch coverage, and zero Clippy or `cargo-deny` violations.
