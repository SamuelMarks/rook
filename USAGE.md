<!-- SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception -->
# Rook Usage Guide

This guide covers everything you can build, run, embed, test, package, and verify with **Rook** (`rook`)—from the user-facing `rook` & developer `rook-fc1` compiler CLIs (`rook-driver`), the 6-gate `rook-quality` verifier, and `rook-bench` to the Rust compiler/runtime/SDK library APIs (`rook-lexer` through `rook-codegen`, `rook-eval`, `rook-ext-sdk`, and `rook-wasm`) and clean-room test harnesses (`rook-lit`, `rook-spec-gen`, `rook-cran-harvest`, `rook-oracle`).

---

## Table of Contents

1. [Prerequisites & Environment Setup](#1-prerequisites--environment-setup)
2. [Building & Testing the Workspace](#2-building--testing-the-workspace)
3. [Running the `rook-quality` CLI & Individual Quality Gates](#3-running-the-rook-quality-cli--individual-quality-gates)
4. [Embedding Rook Compiler & Runtime Libraries in Rust](#4-embedding-rook-compiler--runtime-libraries-in-rust)
   - [4.1 Source Management & Multi-Span Diagnostics (`rook-source`, `rook-error`)](#41-source-management--multi-span-diagnostics-rook-source-rook-error)
   - [4.2 Lossless Tokenization (`rook-lexer`)](#42-lossless-tokenization-rook-lexer)
   - [4.3 Strict & Recovering Parsing + Structural Equivalence (`rook-parser`, `rook-ast`)](#43-strict--recovering-parsing--structural-equivalence-rook-parser-rook-ast)
   - [4.4 Lossless & Canonical Unparsing (`rook-unparser`)](#44-lossless--canonical-unparsing-rook-unparser)
   - [4.5 Semantic Analysis: Scopes, Purity, Guards, Strictness, & Lattice (`rook-sema`)](#45-semantic-analysis-scopes-purity-guards-strictness--lattice-rook-sema)
   - [4.6 HLRIR Lowering, Verification, Optimization, & `.hlrir` Assembly (`rook-hlrir`)](#46-hlrir-lowering-verification-optimization--hlrir-assembly-rook-hlrir)
   - [4.7 Clean-Room R Scalars, Typed IDs, Typestates, & COW (`rook-core`)](#47-clean-room-r-scalars-typed-ids-typestates--cow-rook-core)
   - [4.8 Runtime Embedding, Virtual I/O, & Safe Native Extensions (`rook-eval`, `rook-ext-sdk`)](#48-runtime-embedding-virtual-io--safe-native-extensions-rook-eval-rook-ext-sdk)
5. [Using the Clean-Room Verification & Tooling Libraries](#5-using-the-clean-room-verification--tooling-libraries)
   - [5.1 `rook-lit`: Directives, `FileCheck` Captures, & Parallel Runner](#51-rook-lit-directives-filecheck-captures--parallel-runner)
   - [5.2 `rook-doc-check`: SPDX & 100% AST Doc Enforcement](#52-rook-doc-check-spdx--100-ast-doc-enforcement)
   - [5.3 `rook-cov-check`: Exact 100.00% Branch Coverage Enforcement](#53-rook-cov-check-exact-10000-branch-coverage-enforcement)
   - [5.4 `rook-cran-harvest`: Permissive Corpus Extraction & `NOTICE` Tracking](#54-rook-cran-harvest-permissive-corpus-extraction--notice-tracking)
   - [5.5 `rook-oracle`: Deterministic Clean-Room Fuzzing & Golden Snapshots](#55-rook-oracle-deterministic-clean-room-fuzzing--golden-snapshots)
   - [5.6 `rook-spec-gen`: Room-1 `.spec` Behavioral Specification Cards](#56-rook-spec-gen-room-1-spec-behavioral-specification-cards)
6. [Working with Conformance & Lit Test Suites](#6-working-with-conformance--lit-test-suites)
7. [Contributor Compliance Checklist & Troubleshooting](#7-contributor-compliance-checklist--troubleshooting)
8. [User-Facing & Developer CLIs (`rook`, `rook-fc1`, & `rook-bench`)](#8-user-facing--developer-clis-rook-rook-fc1--rook-bench)
9. [Windows & MSVC Guide (`x64` & `ARM64`, PGO, `.pdb`, & `.natvis`)](#9-windows--msvc-guide-x64--arm64-pgo-pdb--natvis)
10. [WebAssembly Guide (`WASI` Preview 1/2, `Wasmtime`, `.wat`/`.wasm`, & Browser/Node.js Zero-Copy ESM SDK)](#10-webassembly-guide-wasi-preview-12-wasmtime-watwasm--browsernodejs-zero-copy-esm-sdk)

---

## 1. Prerequisites & Environment Setup

### Required Toolchains

1. **Rust `stable` toolchain** (Edition 2024): Automatically provisioned by `rustup` from [`rust-toolchain.toml`](rust-toolchain.toml) with components `rustfmt`, `clippy`, and `llvm-tools-preview`.
2. **Rust `nightly` toolchain** with `llvm-tools-preview` (required solely for `--branch` LLVM coverage instrumentation in `rook-quality`):
   ```sh
   rustup toolchain install nightly --component llvm-tools-preview
   ```
3. **Required Cargo subcommands** (for full quality gate verification):
   ```sh
   cargo install cargo-deny cargo-llvm-cov
   ```

### Optional Tools & Platform Notes

- **GNU `Rscript` is NOT required** to build Rook or run `cargo test --workspace`—all conformance, lit, oracle, and unit tests execute 100% offline. External `Rscript --vanilla` is only needed if you explicitly instantiate `rook_oracle::RscriptOracle` offline to freeze new clean-room golden snapshots.
- **Supported Test & Build Platforms**: Linux (`x86_64`, `aarch64`), macOS (`aarch64`, `x86_64`), Windows `MSVC` (`x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`), and WebAssembly (`wasm32-wasip1`, `wasm32-wasip2`, `wasm32-unknown-unknown`). All **24 workspace crates** and all **282 `rook-lit` conformance & IR suites** execute natively on Windows, Linux, and macOS with zero excluded crates and zero `/bin/sh` requirements.
- **Git Hooks**: [`.pre-commit-config.yaml`](.pre-commit-config.yaml) configures `pre-commit` hooks only (`default_install_hook_types: [pre-commit]`, with no `pre-push` hooks). Never push automatically from tooling scripts.

---

## 2. Building & Testing the Workspace

### Build Commands

```sh
# Fast check across all 24 workspace crates (libs, bins, tests)
cargo check --workspace --all-targets

# Build debug artifacts (including `rook`, `rook-fc1`, `rook-quality`, and `rook-bench`)
cargo build --workspace --all-targets

# Build optimized release artifacts with locked Cargo.lock
cargo build --workspace --bins --release --locked
```

### Running Tests

```sh
# Run every integration and unit test across all 24 crates (368 #[test] functions across 70 suites)
cargo test --workspace

# Run doctests across all workspace libraries
cargo test --workspace --doc

# Run a specific compiler, runtime, SDK, WASM, or driver crate
cargo test -p rook-error
cargo test -p rook-source
cargo test -p rook-core
cargo test -p rook-lexer       # Includes Domain 01 FileCheck + lossless round-trip suites
cargo test -p rook-ast
cargo test -p rook-parser      # Includes Domain 02 FileCheck + 45 negative_syntax rejection suites
cargo test -p rook-unparser    # Includes 103 valid corpus round-trips + 10,000-AST property fuzzer
cargo test -p rook-sema        # Semilattice laws, dual lookup, 13 guards, declare(), --strict-r46
cargo test -p rook-hlrir       # Includes .hlrir FileCheck optimization & SROA suites
cargo test -p rook-rir         # Includes .rir bufferization, fast/slow loop versioning, & COW elision
cargo test -p rook-rt          # COW, radix/hash, LAPACK/sparse, ALTREP, connections, graphics, FFI
cargo test -p rook-ext-sdk     # Safe C23/Rust RookHandle, RAII pin scopes, Box<T> extptr/ALTREP SDK
cargo test -p rook-codegen     # MLIR/LLVM IR, MSVC PE/COFF, @ROOK_NATIVE_KERNELS, & pure-Rust WASM
cargo test -p rook-eval        # R 4.6 VM, 11 bundled std packages, S4 MOP, debugger, profiler, .Rd
cargo test -p rook-wasm        # Generational handle arena, zero-copy TypedArray & MemoryVfs bridge
cargo test -p rook-driver      # End-to-end rook CLI, rook-fc1, pkg, build-shlib, lsp, doc, & Domains 01-26

# Run verification & benchmarking tooling crates individually
cargo test -p rook-doc-check   # Includes live full-workspace SPDX + 100% doc check (623 files)
cargo test -p rook-cov-check   # LLVM JSON + Node/V8 coverage verifiers
cargo test -p rook-quality
cargo test -p rook-lit
cargo test -p rook-cran-harvest
cargo test -p rook-oracle
cargo test -p rook-spec-gen    # Validates all 37 Room-1 .spec cards across Domains 03-26
cargo test -p rook-bench       # Offline -O0 vs -O3 audit, PGO, & 22-workload benchmark harness
```

---

## 3. Running the `rook-quality` CLI & Individual Quality Gates

The workspace builds four CLI binaries: `rook` and `rook-fc1` (in [`rook-driver`](crates/rook-driver)), [`rook-bench`](crates/tools/rook-bench), and [`rook-quality`](crates/tools/rook-quality). `rook-quality` executes all six workspace quality mandates in strict fail-fast order (plus Node/V8 coverage verification for WebAssembly host ESM modules).

### CLI Syntax

```sh
# Check the current directory (defaults to `.`)
cargo run -p rook-quality -- check-all

# Check an explicit workspace root path
cargo run -p rook-quality -- check-all /path/to/rook

# Verify exact 100.00% Node/V8 function and block/branch coverage across `share/wasm/*.mjs`
cargo run -p rook-quality -- check-v8-cov /path/to/v8_cov_dir
```

- **Subcommands**:
  - `check-all [workspace_root]`: Runs Gates 1–6 sequentially across the Rust workspace (`623` doc-checked files; `100.00%` function, line, region, and branch coverage).
  - `check-v8-cov <v8_cov_dir>`: Verifies exact `100.00%` function and block/branch range coverage across `NODE_V8_COVERAGE` JSON profiles emitted for [`share/wasm/rook.mjs`](share/wasm/rook.mjs) and [`share/wasm/rook_worker.mjs`](share/wasm/rook_worker.mjs).
  - Any missing or unrecognized subcommand prints a `RookError::ToolQualityGate` usage diagnostic (`usage: rook-quality <check-all [workspace_root] | check-v8-cov <v8_cov_dir>>`) to `stderr` and exits with code `1`.
- **Success output (`stdout`, exit code `0`)**:
  ```text
  rook-quality ok: <N> files doc-checked; functions <C>/<T>, lines <C>/<T>, regions <C>/<T>, branches <C>/<T>
  ```
- **Failure output (`stderr`, exit code `1`)**: Formatted `RookError` identifying the failing gate and diagnostic message.

### The 6 Sequential Quality Gates

| Order | Gate | Exact Execution | Can Run Standalone? |
| :---: | :--- | :--- | :--- |
| **1** | `rook-doc-check` | In-process `rook_doc_check::check_directory(root)` | `cargo test -p rook-doc-check` |
| **2** | `rustfmt` | `cargo fmt --all -- --check` | `cargo fmt --all -- --check` (fix with `cargo fmt --all`) |
| **3** | `cargo-deny` | `cargo deny check licenses bans sources` | `cargo deny check licenses bans sources` |
| **4** | `clippy` | `cargo clippy --workspace --all-targets --all-features -- -D warnings` | Same command |
| **5** | `rustdoc` | `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --quiet` | Same command |
| **6** | `llvm-cov` + `rook-cov-check` | `cargo +nightly llvm-cov --workspace --all-features --doctests --branch --json` piped into `rook_cov_check::verify_json_str` | See [Section 5.3](#53-rook-cov-check-exact-10000-branch-coverage-enforcement) |

### Programmatic Invocation of `rook-quality`

```rust
use rook_error::RookResult;
use rook_quality::{OsStepExecutor, run_check_all};
use std::path::Path;

fn run_gates() -> RookResult<()> {
    let report = run_check_all(Path::new("."), &OsStepExecutor)?;
    println!(
        "Verified {} files; branches {}/{}",
        report.checked_files, report.coverage.branches.covered, report.coverage.branches.count
    );
    Ok(())
}
```

---

## 4. Embedding Rook Compiler & Runtime Libraries in Rust

All 16 compiler, runtime, extension SDK, WebAssembly, and driver crates under `crates/` (`rook-error` through `rook-driver`) are registered in root `[workspace.dependencies]` (so workspace members inherit via `<crate>.workspace = true`) and expose panic-free Rust APIs returning `RookResult<T>`.

### 4.1 Source Management & Multi-Span Diagnostics (`rook-source`, `rook-error`)

`SourceMap` implements `rook_error::SourceProvider`, allowing any `RookError` to render careted multi-span source snippets, stable error codes (`E0001`–`E1604`), and actionable remediation hints.

```rust
use rook_error::RookResult;
use rook_parser::parse_source;
use rook_source::{SourceMap, SymbolInterner};

fn parse_with_pretty_diagnostics(src: &str) -> RookResult<()> {
    let mut sources = SourceMap::new();
    let file_id = sources.add_virtual_file("script.R", src)?;
    // Or load from disk:
    // let file_id = sources.load_disk_file(std::path::Path::new("script.R"))?;

    let mut interner = SymbolInterner::new();
    match parse_source(file_id, src, &mut interner) {
        Ok(_ast) => Ok(()),
        Err(err) => {
            eprintln!("Code: {}", err.code());
            eprintln!("{}", err.render(&sources));
            if let Some(hint) = err.hint() {
                eprintln!("Hint: {hint}");
            }
            Err(err)
        }
    }
}
```

### 4.2 Lossless Tokenization (`rook-lexer`)

`lex_source` performs context-sensitive newline resolution (respecting delimiter nesting and trailing line-continuation operators) while preserving all trivia (BOM, spaces, comments, absorbed newlines) for byte-exact reconstruction.

```rust
use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_lexer::{format_token_stream, lex_source, reconstruct_lossless};
use rook_source::SymbolInterner;

fn lex_demo(code: &str) -> RookResult<String> {
    let mut interner = SymbolInterner::new();
    let tokens = lex_source(FileId::MIN, code, &mut interner)?;

    // Byte-for-byte lossless reconstruction (includes BOM, CRLF/LF, comments, whitespace)
    let reconstructed = reconstruct_lossless(code, &tokens);
    ensure(reconstructed == code, "lossless reconstruction must match input")?;

    // Human-readable token dump (used in Domain 01 FileCheck suites)
    Ok(format_token_stream(&interner, &tokens))
}
```

### 4.3 Strict & Recovering Parsing + Structural Equivalence (`rook-parser`, `rook-ast`)

Use `parse_source` for fail-fast compilation or `parse_source_recovering` for IDE/batch diagnostics that collect multiple syntax errors across statement boundaries.

```rust
use rook_ast::{format_ast_sexp, modules_structurally_eq};
use rook_error::RookResult;
use rook_parser::{parse_source, parse_source_recovering};
use rook_source::{SourceMap, SymbolInterner};

fn parse_and_compare(code_a: &str, code_b: &str) -> RookResult<bool> {
    let mut sources = SourceMap::new();
    let file_a = sources.add_virtual_file("a.R", code_a)?;
    let file_b = sources.add_virtual_file("b.R", code_b)?;

    // Recovering parse: reports all syntax errors across statement boundaries
    let mut int_rec = SymbolInterner::new();
    let outcome = parse_source_recovering(file_a, code_a, &mut int_rec)?;
    for err in &outcome.errors {
        eprintln!("{}", err.render(&sources));
    }

    // Strict parses into independent SymbolInterners
    let mut interner_a = SymbolInterner::new();
    let ast_a = parse_source(file_a, code_a, &mut interner_a)?;
    let _sexp = format_ast_sexp(&ast_a, &interner_a)?;

    let mut interner_b = SymbolInterner::new();
    let ast_b = parse_source(file_b, code_b, &mut interner_b)?;

    // Span-independent structural equality across distinct interners
    modules_structurally_eq(&ast_a, &interner_a, &ast_b, &interner_b)
}
```

### 4.4 Lossless & Canonical Unparsing (`rook-unparser`)

```rust
use rook_core::FileId;
use rook_error::{RookResult, ensure};
use rook_parser::parse_source;
use rook_source::SymbolInterner;
use rook_unparser::{
    unparse_canonical, unparse_lossless, verify_ast_roundtrip, verify_lossless_roundtrip,
};

fn format_and_verify(src: &str) -> RookResult<String> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;

    // 1. Byte-exact lossless unparse & verification
    let _exact = unparse_lossless(src, &ast);
    let _verified_exact = verify_lossless_roundtrip(src, &ast)?;

    // 2. Minimal-parenthesis 2-space-indented canonical unparse
    let canonical = unparse_canonical(&ast, &interner)?;

    // 3. Flang round-trip oracle: asserts parse(unparse_canonical(ast)) == ast
    let verified_canonical = verify_ast_roundtrip(&ast, &interner)?;
    ensure(
        canonical == verified_canonical,
        "canonical unparse output must match round-trip verified text",
    )?;
    Ok(verified_canonical)
}
```

### 4.5 Semantic Analysis: Scopes, Purity, Guards, Strictness, & Lattice (`rook-sema`)

`analyze_module` consumes `Unresolved<AstModule>` and returns `Resolved<SemaModule>` via typestate transition. You can also pass explicit package imports via `resolve_ast_with_imports`.

```rust
use rook_core::{FileId, Unresolved};
use rook_error::RookResult;
use rook_parser::parse_source;
use rook_sema::{
    GuardedPrimitive, analyze_module, format_sema_summary, resolve_ast_with_imports,
};
use rook_source::SymbolInterner;

fn inspect_semantics(src: &str) -> RookResult<String> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;

    // Typestate-checked semantic resolution
    let resolved = analyze_module(Unresolved::new(ast), &mut interner)?;
    let sema = resolved.inner();

    // Check whether `+` is proven unshadowed in .GlobalEnv
    let global = sema.scopes.global_scope();
    let _add_guard = sema.primitive_guard(global, GuardedPrimitive::Add, &interner)?;

    // Inspect the type, effect, and scope of the first top-level statement
    if let Some(&first_stmt_id) = sema.ast.top_stmts.first() {
        let stmt = sema.ast.arena.stmt(first_stmt_id)?;
        let (_ty, _eff) = sema.expr_type_and_effect(stmt.expr)?;
        let _scope_id = sema.expr_scope(stmt.expr)?;
    }

    // Deterministic textual summary (scopes, purity, guards, demands, types, replacements)
    format_sema_summary(sema, &interner)
}

fn analyze_with_packages(src: &str) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let _sema = resolve_ast_with_imports(
        ast,
        &mut interner,
        &[("stats", &["rnorm", "lm"]), ("utils", &["head"])],
    )?;
    Ok(())
}
```

### 4.6 HLRIR Lowering, Verification, Optimization, & `.hlrir` Assembly (`rook-hlrir`)

Every lowering and optimization entrypoint in `rook-hlrir` enforces the `Verified<HlModule>` typestate by running `HlVerifier::verify` before returning.

```rust
use rook_core::{FileId, Unresolved};
use rook_error::RookResult;
use rook_hlrir::{
    elide_cow_copies, fold_constants_and_propagate_facts, fuse_elementals,
    inline_and_elide_promises, lower_sema_module, optimize_hlrir, parse_hlrir, print_hlrir,
    verify_hlrir,
};
use rook_parser::parse_source;
use rook_sema::analyze_module;
use rook_source::SymbolInterner;

fn compile_and_optimize(src: &str) -> RookResult<String> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, src, &mut interner)?;
    let resolved = analyze_module(Unresolved::new(ast), &mut interner)?;

    // 1. Lower Resolved<SemaModule> -> Verified<HlModule>
    let lowered = lower_sema_module(&resolved, &mut interner)?;

    // 2. Run standard 4-pass pipeline:
    //    fold -> inline_promises -> fuse_elementals -> fold -> elide_cow -> verify
    let optimized = optimize_hlrir(lowered)?;

    // 3. Emit deterministic `.hlrir` SSA assembly
    let text = print_hlrir(optimized.inner(), &interner)?;

    // 4. Round-trip textual `.hlrir` back into Verified<HlModule>
    let reparsed = verify_hlrir(parse_hlrir(&text, &mut interner)?)?;

    // Or compose individual passes explicitly:
    let custom = fold_constants_and_propagate_facts(reparsed)?;
    let custom = inline_and_elide_promises(custom)?;
    let custom = fuse_elementals(custom)?;
    let _custom = elide_cow_copies(custom)?;

    Ok(text)
}
```

### 4.7 Clean-Room R Scalars, Typed IDs, Typestates, & COW (`rook-core`)

```rust
use rook_core::{
    DimExtent, IntegerOverflow, RDouble, RInteger, RLogical, Rank, RefState, ReleaseOutcome,
};
use rook_error::{RookResult, ensure};

fn core_primitives_demo() -> RookResult<()> {
    // Kleene 3-valued logic
    ensure(
        RLogical::False.kleene_and(RLogical::Na) == RLogical::False,
        "FALSE & NA == FALSE",
    )?;
    ensure(
        RLogical::True.kleene_or(RLogical::Na) == RLogical::True,
        "TRUE | NA == TRUE",
    )?;

    // Checked R integer arithmetic (i32::MIN == NA_integer_)
    ensure(
        RInteger::MAX_FINITE.checked_r_add(RInteger::ONE)
            == (RInteger::NA, IntegerOverflow::OverflowToNa),
        "signed overflow yields NA_integer_",
    )?;
    ensure(
        RInteger::from_raw_abi(-7).r_mod_floor(RInteger::from_raw_abi(3))
            == RInteger::from_raw_abi(2),
        "R %% matches divisor sign",
    )?;

    // Cross-arch bit-exact NA_real_ (payload 1954) vs quiet NaN
    ensure(
        RDouble::NA.is_na_real() && !RDouble::NA.is_nan_not_na(),
        "NA_real_ != NaN",
    )?;
    ensure(
        RDouble::NAN.r_add(RDouble::NA) == RDouble::NA,
        "NA_real_ takes precedence over NaN",
    )?;

    // Strongly-typed rank & 64-bit long-vector extents
    let _mat_rank = Rank::try_new(2)?;
    let _total = DimExtent::checked_product(&[DimExtent::new(100), DimExtent::new(200)]);

    // Saturating COW ownership state machine
    let shared = RefState::Unique.retain();
    ensure(
        shared.release() == ReleaseOutcome::Retained(RefState::Unique),
        "2 -> 1 returns to Unique",
    )?;
    ensure(
        RefState::Unique.release() == ReleaseOutcome::Deallocate,
        "releasing Unique deallocates",
    )
}
```

### 4.8 Runtime Embedding, Virtual I/O, & Safe Native Extensions (`rook-eval`, `rook-ext-sdk`)

Embedders can evaluate R 4.6 scripts inside a sandboxed in-memory `RSession` (`HostIoBundle::in_memory`—zero host filesystem, clock, or socket leakage) and author unwind-free C23/Rust `.Call` native extensions with `rook-ext-sdk`:

```rust
use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use rook_ext_sdk::{DllRoutineBuilder, ExtContext, run_ext_kernel};
use rook_rt::{RookContext, RookDllRegistrar, RookHandle};

// 1. Evaluate R 4.6 code inside a deterministic in-memory virtualized session:
fn eval_sandboxed_r46() -> RookResult<String> {
    let mut session = RSession::with_in_memory_io(Vec::new());
    let _ = session.eval_source(
        FileId::MIN,
        r#"
        df <- data.frame(g = c("a", "a", "b"), v = c(10, 20, 30))
        fit <- lm(y ~ x, data = data.frame(x = 1:5, y = c(3, 5, 7, 9, 11)))
        print(df |> _$v |> sum())
        print(round(coef(fit)[["x"]], 4L))
        "#,
    )?;
    Ok(session.take_stdout())
}

// 2. Write a safe, unwind-free `.Call` kernel using `rook-ext-sdk` generational handles:
unsafe extern "C" fn double_vec_call(
    raw_ctx: *mut RookContext,
    argc: usize,
    argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded directly from the `RookHandleKernelFn` C-ABI caller.
    unsafe {
        run_ext_kernel(raw_ctx, argc, argv, &mut |ctx: &mut ExtContext<'_>, args| {
            let x = args.first().copied().ok_or_else(|| RookError::Runtime {
                message: "expected 1 numeric vector argument".to_owned(),
                span: None,
            })?;
            let doubled: Vec<f64> = ctx.ro_dbl_slice(x)?.iter().map(|&v| v * 2.0).collect();
            let (out_h, out_slice) = ctx.alloc_dbl_slice(doubled.len())?;
            out_slice.copy_from_slice(&doubled);
            Ok(out_h)
        })
    }
}

/// Exported `Rook_init_mypkg` entrypoint registered on `dyn.load("mypkg.{so,dylib,dll}")`.
///
/// # Safety
/// `dll` must be a valid mutable [`RookDllRegistrar`] pointer supplied by `rook`.
pub unsafe extern "C" fn register_mypkg(dll: *mut RookDllRegistrar) {
    let builder = DllRoutineBuilder::new()
        .add_call("c_double_vec", double_vec_call, 1)
        .with_symbol_policy(false, true);
    // SAFETY: `dll` validity is guaranteed by the `Rook_init_<pkg>` loader protocol.
    let _ = unsafe { builder.apply(dll) };
}
```

---

## 5. Using the Clean-Room Verification & Tooling Libraries

Six crates under `crates/tools/` are pure libraries, while [`rook-quality`](crates/tools/rook-quality) and [`rook-bench`](crates/tools/rook-bench) expose both standalone CLI binaries and library APIs.

### 5.1 `rook-lit`: Directives, `FileCheck` Captures, & Parallel Runner

`rook-lit` supports comment lines prefixed with `#` (`.R`, `.hlrir`, `.rir`) or `//` (`.mlir`, `.rs`).

#### Supported Directives

| Directive | Semantics |
| :--- | :--- |
| `RUN: <cmd>` | Required (≥ 1 per file). Executed sequentially via `<shell_bin> -c <cmd>` inside an isolated sandbox; stdout and stderr are concatenated. |
| `XFAIL: <reason>` | Marks the test as expected failure (`XFailed` if failing; `UnexpectedPass` / failure if it unexpectedly passes). |
| `CHECK: <pat>` | Forward leftmost substring match from current cursor; flushes buffered `CHECK-NOT` patterns over `[cursor, match_start)`; advances cursor to `match_end`. |
| `CHECK-LABEL: <pat>` | Anchors a section label forward from cursor (flushing pending `CHECK-NOT`s). |
| `CHECK-NEXT: <pat>` | Must follow a prior positive match; matches strictly on `cursor.line + 1`. |
| `CHECK-SAME: <pat>` | Must follow a prior positive match; matches strictly on `cursor.line` at or after `cursor.col`. |
| `CHECK-NOT: <pat>` | Asserts `<pat>` does NOT appear between the previous positive match and the next positive match (or EOF). |
| `CHECK-DAG: <pat>` | Consecutive `CHECK-DAG:` directives form an unordered match group starting from the same `base_cursor`; cursor advances to the farthest match end. |

#### Captures & Command Substitutions

- **Regex Capture**: `[[VAR:regex]]` matches `regex` and binds `VAR` (identifier `[A-Za-z_][A-Za-z0-9_]*`).
- **Backreference**: `[[VAR]]` matches the exact literal string previously bound to `VAR`.
- **Command Substitutions** (expanded in exact order):
  1. `%rook_fc1` → `config.rook_fc1_bin`
  2. `%rook` → `config.rook_bin`
  3. `%s` → test source file path
  4. `%t` → per-test temporary prefix (`<sandbox_dir>/tmp`)

#### Rust API Examples

```rust
use rook_error::RookResult;
use rook_hlrir::{optimize_hlrir, parse_hlrir, print_hlrir, verify_hlrir};
use rook_lit::{LitConfig, parse_lit_directives, run_lit_suite, verify_filecheck};
use rook_source::SymbolInterner;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

// Mode A: In-process FileCheck (used by rook-lexer, rook-parser, rook-hlrir tests)
fn run_in_process_hlrir_lit(path: &Path) -> RookResult<()> {
    let src = fs::read_to_string(path)?;
    let spec = parse_lit_directives(path, &src)?;

    let mut interner = SymbolInterner::new();
    let verified = verify_hlrir(parse_hlrir(&src, &mut interner)?)?;
    let optimized = optimize_hlrir(verified)?;
    let emitted = print_hlrir(optimized.inner(), &interner)?;

    verify_filecheck(path, &spec.checks, &emitted)
}

// Mode B: Parallel sandboxed subprocess suite via rayon
fn run_subprocess_lit(files: &[PathBuf]) -> RookResult<()> {
    let cfg = LitConfig::new(
        PathBuf::from("/path/to/rook"),
        PathBuf::from("/path/to/rook-fc1"),
        std::env::temp_dir().join("rook_lit_sandboxes"),
        Duration::from_secs(10),
    );
    let report = run_lit_suite(files, &cfg)?;
    println!("passed={}, xfailed={}", report.passed, report.xfailed);
    Ok(())
}
```

### 5.2 `rook-doc-check`: SPDX & 100% AST Doc Enforcement

```rust
use rook_doc_check::check_directory;
use rook_error::RookResult;
use std::path::Path;

fn verify_workspace_docs() -> RookResult<usize> {
    // Walks directory skipping `.git` and `target`, enforcing line-1 SPDX headers on
    // `.rs`, `.toml`, `.R`, `.Rd`, `.h`, `.hlrir`, `.rir`, `.spec`, `.wit`, `.wat`, `.mjs`, `.d.ts`,
    // plus full syn AST doc rules on `.rs`, Doxygen `@param`/`@return` on `.h`, `\arguments`/`\value`
    // on `.Rd`, and `#'` docblocks on bundled `.R` sources (623 workspace files).
    check_directory(Path::new("."))
}
```

### 5.3 `rook-cov-check`: Exact 100.00% Branch Coverage Enforcement

Generate a nightly branch-coverage JSON export and validate exact `100.00%` (`covered == count`) across functions, lines, regions, and branches (or use `rook_cov_check::verify_v8_coverage_dir` for `NODE_V8_COVERAGE` profiles):

```sh
cargo +nightly llvm-cov --workspace --all-features --doctests --branch --json > coverage.json
```

```rust
use rook_cov_check::verify_json_file;
use rook_error::RookResult;
use std::path::Path;

fn verify_coverage() -> RookResult<()> {
    let summary = verify_json_file(Path::new("coverage.json"))?;
    println!(
        "100% covered: fn={}/{}, lines={}/{}, regions={}/{}, branches={}/{}",
        summary.functions.covered,
        summary.functions.count,
        summary.lines.covered,
        summary.lines.count,
        summary.regions.covered,
        summary.regions.count,
        summary.branches.covered,
        summary.branches.count,
    );
    Ok(())
}
```

*(Delete `coverage.json` afterward—it is ignored by `.gitignore`.)*

### 5.4 `rook-cran-harvest`: Permissive Corpus Extraction & `NOTICE` Tracking

`rook-cran-harvest` hard-blocks any license mentioning `GPL` (including `LGPL`, `AGPL`), `GFDL`, or `|` (dual-licensed packages). Only `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, and `CC0-1.0` are accepted.

```rust
use rook_cran_harvest::{
    extract_testthat_assertions, extract_tree_sitter_corpus, record_notice_attribution,
    render_lit_test, verify_cran_description,
};
use rook_error::RookResult;
use std::path::Path;

fn harvest_permissive_suite(
    description_txt: &str,
    corpus_txt: &str,
    testthat_r: &str,
) -> RookResult<Vec<String>> {
    // 1. Validate CRAN DESCRIPTION license firewall
    let meta = verify_cran_description(description_txt)?;

    // 2. Extract syntax corpora and self-contained base-R testthat assertions
    let mut rendered = Vec::new();
    for case in extract_tree_sitter_corpus(corpus_txt)
        .into_iter()
        .chain(extract_testthat_assertions(testthat_r))
    {
        rendered.push(render_lit_test(&case, &meta));
    }

    // 3. Idempotently append attribution to third_party/NOTICE
    let _newly_recorded = record_notice_attribution(Path::new("third_party/NOTICE"), &meta)?;
    Ok(rendered)
}
```

### 5.5 `rook-oracle`: Deterministic Clean-Room Fuzzing & Golden Snapshots

`rook-oracle` synthesizes clean-room R expressions via `SplitMix64`, queries an external `Rscript --vanilla` strictly out-of-process during offline test authoring, and freezes standalone `Apache-2.0 WITH LLVM-exception` `.R` lit files (`oracle_0000.R`, …) that never invoke GNU R again.

```rust
use rook_error::RookResult;
use rook_oracle::{RscriptOracle, generate_golden_batch};
use std::path::{Path, PathBuf};

fn freeze_golden_suite() -> RookResult<Vec<PathBuf>> {
    let oracle = RscriptOracle::new(PathBuf::from("Rscript"));
    // Generates oracle_0000.R .. oracle_0049.R with seed=42 and nesting max_depth=2
    generate_golden_batch(42, 50, 2, &oracle, Path::new("tests/conformance/oracle"))
}
```

### 5.6 `rook-spec-gen`: Room-1 `.spec` Behavioral Specification Cards

All **37** Room-1 specification cards under [`specs/`](specs/) (`domain` in `1..=26`, spanning [`specs/domain_03/`](specs/domain_03) through [`specs/domain_26/`](specs/domain_26)) use a strict line-based format validated by `parse_spec_card`:

```text
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card

id = DOM03-SCALAR-001
domain = 3
title = NA_real_ vs NaN classification and arithmetic propagation
contract = IEEE-754 quiet NaN with payload 1954 represents NA_real_ (is.na TRUE, is.nan FALSE), whereas 0/0 produces quiet NaN (is.na TRUE, is.nan TRUE).

case = na_real_is_na | is.na(NA_real_) => [1] TRUE
case = na_real_not_nan | is.nan(NA_real_) => [1] FALSE
case = zero_div_zero_is_nan | is.nan(0.0 / 0.0) => [1] TRUE
case = na_real_plus_finite | is.na(NA_real_ + 42.0) => [1] TRUE
```

Compile any `.spec` card into a `rook-lit` `.R` file:

```rust
use rook_error::RookResult;
use rook_spec_gen::compile_spec_file;
use std::path::Path;

fn compile_spec() -> RookResult<()> {
    let card = compile_spec_file(
        Path::new("specs/domain_03/na_real_payload.spec"),
        Path::new("tests/conformance/03_scalars/na_real_payload.R"),
    )?;
    println!("Compiled {} ({} cases)", card.id, card.cases.len());
    Ok(())
}
```

---

## 6. Working with Conformance & Lit Test Suites

Rook maintains **282 conformance and `lit` test files** under [`tests/`](tests/) (`269` clean-room R 4.6 conformance `.R` files across Domains `01`–`26` + `13` multi-level IR `FileCheck` suites under [`tests/lit/`](tests/lit)):

| Directory | Files | Executed By | Verification Performed |
| :--- | :---: | :--- | :--- |
| [`tests/conformance/01_lexer/`](tests/conformance/01_lexer) | 5 `.R` | `rook-lexer` & `rook-driver` | Byte-exact lossless reconstruction + `rook-lit` `FileCheck` against `format_token_stream`. |
| [`tests/conformance/02_parser/`](tests/conformance/02_parser) (top-level) | 4 `.R` | `rook-parser` & `rook-unparser` | `FileCheck` against `format_ast_sexp` + lossless & canonical AST round-trip. |
| [`tests/conformance/02_parser/tree_sitter_r/`](tests/conformance/02_parser/tree_sitter_r) | 55 `.R` | `rook-unparser/tests/unparser_tests.rs` | Lossless byte-exact & canonical `parse(unparse(ast)) == ast` round-trip. |
| [`tests/conformance/02_parser/posit_air/`](tests/conformance/02_parser/posit_air) | 44 `.R` | `rook-unparser/tests/unparser_tests.rs` | Lossless byte-exact & canonical `parse(unparse(ast)) == ast` round-trip. |
| [`tests/conformance/02_parser/negative_syntax/`](tests/conformance/02_parser/negative_syntax) | 45 `.R` | `rook-parser/tests/parser_tests.rs` | Asserts `parse_source(...).is_err()` for every invalid R fixture. |
| [`tests/conformance/03_scalars/`](tests/conformance/03_scalars)–[`11_cow_memory/`](tests/conformance/11_cow_memory) | 99 `.R` | `rook-eval` & `rook-driver` | End-to-end R 4.6 execution + `rook-lit` `FileCheck` across scalars, vectors (`50`), subsetting, arrays/LAPACK, closures/promises, NSE, conditions, S3/S4 OOP, and COW/compact ranges. |
| [`tests/conformance/13_wasm/`](tests/conformance/13_wasm) | 4 `.R` | `rook-wasm` & `rook-driver` | `NA_real_` (`1954`) NaN-canonicalization immunity, `SIMD128` elementals/reductions/`DGEMM`/`LAPACK`, and COW recursion parity. |
| [`tests/conformance/14_r46_modern/`](tests/conformance/14_r46_modern)–[`26_graphics_repl_debug_rd/`](tests/conformance/26_graphics_repl_debug_rd) | 13 `.R` | `rook-eval` & `rook-driver` | R 4.6 pipes/`Tailcall`/`declare`/S7 (`14`), lexical JIT & 4-way S3 PIC (`15`), `data.frame` & `merge` (`16`), `Date`/`POSIXt` (`17`), regex/`iconv` (`18`), PRNG/distributions/`lm`/`glm` (`19`), connections/CSV/RDS v3 (`20`), `NAMESPACE`/`use()` (`21`), C23 `rook_ext.h` & `dyn.load` (`22`), `ALTREP`/weakrefs/longvec (`23`), S4 MOP & `ReferenceClasses` (`24`), `parallel`/CMRG/complex/sparse `dgCMatrix` (`25`), and graphics/`Rprof`/`.Rd` help (`26`). |
| [`tests/lit/hlrir/`](tests/lit/hlrir) | 4 `.hlrir` | `rook-hlrir` & `rook-driver` | Elemental fusion, promise strictness unboxing, COW `iter_args` elision, and scalar loop accumulator promotion. |
| [`tests/lit/rir/`](tests/lit/rir) | 3 `.rir` | `rook-rir` & `rook-driver` | Fast/slow multi-versioned loops, COW unique/borrow elision, and loop-invariant `vec_len` hoisting. |
| [`tests/lit/mlir/`](tests/lit/mlir) | 3 `.mlir`/`.ll` | `rook-codegen` & `rook-driver` | `linalg.matmul`, `<4 x double>` SIMD vectorization, and `BLAS` + balanced reference-count drops. |
| [`tests/lit/wasm/`](tests/lit/wasm) | 3 `.R`/`.mlir`/`.ll` | `rook-codegen` & `rook-driver` | Pure-Rust `.wat` `f64x2` `SIMD128` loop emission and `wasm32` `sret` + `<2 x double>` LLVM IR verification. |

### Template for Adding a New `.hlrir` Lit Test

Place new files in `tests/lit/hlrir/` with the mandatory SPDX header on line 1 (automatically picked up by `domain_12_hlrir_lit_suites_pass_filecheck` in `crates/rook-hlrir/tests/hlrir_tests.rs`):

```text
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --opt-hlrir %s | FileCheck %s

# CHECK-LABEL: hlrir.func #fn1 "my_pass_test"
# CHECK: hlrir.return

hlrir.module {
  hlrir.func #fn1 "my_pass_test" -> !hlrir.tensor<int, scalar, no_na, unclassed, unique> purity=closed_well_behaved {
  ^bb1():
    %v1 : !hlrir.tensor<int, scalar, no_na, unclassed, unique> = hlrir.const_scalar int 42L
    hlrir.return %v1
  }
}
```

---

## 7. Contributor Compliance Checklist & Troubleshooting

Before committing any code change, make sure every item below holds—or run `cargo run -p rook-quality -- check-all` to verify mechanically:

### Mandatory Rust File Template

```rust
// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Short summary of this file's purpose, architectural layer, and invariants.

use rook_error::{RookError, RookResult};

/// Computes the sum of two unsigned offsets without overflow.
///
/// # Arguments
/// * `lhs` - Left operand offset.
/// * `rhs` - Right operand offset.
///
/// # Returns
/// Checked sum `lhs + rhs`.
///
/// # Errors
/// Returns [`RookError::Ir`] if addition overflows `u32::MAX`.
pub fn checked_add_offset(lhs: u32, rhs: u32) -> RookResult<u32> {
    lhs.checked_add(rhs).ok_or_else(|| RookError::Ir {
        stage: "example",
        message: "offset overflow".to_owned(),
        span: None,
    })
}
```

### Common Gate Failures & How to Fix Them

| Failing Gate | Typical Cause | Resolution |
| :--- | :--- | :--- |
| **`rook-doc-check`** | Missing line-1 SPDX header, missing `//!` file doc, undocumented private field/variant/const, missing `# Arguments` or backticked `` `param` ``, or missing `# Returns`/`# Errors` on a `RookResult` function. | Add exact SPDX line 1 and document every item/parameter/return/error. Note `#[test]` functions do not require `# Returns`/`# Errors`, though they still require `///` docs. |
| **`clippy` (`unwrap_used` / `indexing_slicing` / `as_conversions` / `arithmetic_side_effects`)** | Calling `.unwrap()`, `.expect()`, `slice[i]`, `x as u32`, or `a + b` directly. | Use `.ok_or(...)`, `.get(i)`, `u32::try_from(x)`, and `.checked_add()` / `.saturating_add()` / `.wrapping_add()`. In tests, return `RookResult<()>` and use `rook_error::ensure(...)` + `?`. |
| **`clippy` (`doc_markdown`)** | Technical identifier in doc comments flagged as needing backticks. | Wrap identifiers in backticks or add established domain acronyms to `doc-valid-idents` in [`clippy.toml`](clippy.toml). |
| **`cargo-deny`** | Adding an unapproved license, wildcard version, or banned error crate (`anyhow`, `thiserror`, `eyre`, `snafu`, `failure`). | Use `RookError` + `derive_more` and strictly permissive crates from `crates.io`. |
| **`rook-cov-check`** | Coverage < 100.00% on any function, line, region, or branch (often defensive unreachable branches or untested error arms). | Remove unreachable branches by encoding invariants in types, or write targeted unit/integration tests exercising every `if`/`match`/`?` branch. Run `cargo +nightly llvm-cov --workspace --doctests --branch --html` to inspect missed branches visually. |

---

## 8. User-Facing & Developer CLIs (`rook`, `rook-fc1`, & `rook-bench`)

`rook-driver` provides two Flang-style compiler binaries (`rook` and `rook-fc1`), and `rook-bench` runs the clean-room R benchmark and `-O3` optimization verification suite:

### User CLI (`rook`)

| Command | Purpose |
| :--- | :--- |
| `rook build <file.R> -o <bin> [-O0..-O3] [--target <triple>] [--target-cpu <cpu>] [--msvc-crt <md\|mt>]` | AOT compile R source through MLIR/LLVM into a native executable (with `@ROOK_NATIVE_KERNELS` SIMD dispatch + embedded `ROOKAOT\x02` bundle). |
| `rook build --portable <file.R> -o <out.rookb> [-O0..-O3]` | Emit an OS/CPU-independent `ROOKAOT\x02` `.rookb` portable bytecode bundle (`1–4 KiB`, with interned string pool & pre-compiled `CompiledClosurePlan`s; also auto-selected when `-o` ends in `.rookb`). |
| `rook run <file.R\|file.rookb> [-O0..-O3] [--target <triple>] [--target-cpu <cpu>] [-- args...]` | Execute R source or a pre-compiled `.rookb` portable bundle in-process (`FastExecStack`, unboxed `f64`/`i32` SROA, `EnvArena` GC, radix `sort`/`order`, open-addressed hash `match`, and `LapackBackend`). |
| `rook exec-bundle <file.rookb> [-- args...]` | Execute a standalone `ROOKAOT\x01`/`\x02` `.rookb` bundle directly with `FNV-1a64` integrity verification. |
| `rook check [--strict-r46] <file.R>` | Fast static syntax, lexical scope, purity, frame-escape, 5-axis type/shape lattice, and optional R 4.6 best-practice (`E1003`) diagnostics. |
| `rook fmt [--write\|--check] <file.R>` | Canonical minimal-parenthesis R source formatting powered by `rook-unparser`. |
| `rook repl [-O0..-O3] [--vanilla] [--no-init-file] [--no-environ]` | Multi-line parser-aware interactive shell supporting `+ ` continuation, `.Renviron`/`.Rprofile`/`.First`/`.Last`/`.Last.value`, `.rook_history`, `Ctrl-R` search, and context-sensitive `Tab` completion. |
| `rook pkg <build\|install\|check\|lock> ...` | Clean-room R 4.6 package manager compiling `.rookpkg` (`ROOKPKG\x01`) archives, installing into `.libPaths()`, running static+runtime QA checks, and emitting `rook.lock` manifests. |
| `rook build-shlib <src.c\|cpp\|f90> [...] [-o <out.{so,dylib,dll}>]` | Cross-platform shared-object compiler (`R CMD SHLIB` counterpart) linking foreign extensions against `share/include/rook_ext.h`. |
| `rook lsp [--strict-r46]` | `Content-Length`-framed `JSON-RPC` 2.0 Language Server over `stdio` providing diagnostics, formatting, 5-axis lattice hover, go-to-definition, completion, and signature help. |
| `rook doc <pkg_or_file.R> [-o <dir>]` | Generates SPDX-verified `.Rd` manual pages and `GitHub`-Flavored Markdown API docs from `#'` docblocks while enforcing 100% `@param` and `@returns` coverage. |
| `rook --version` / `rook -V` | Print compiler version, host triple, and active SIMD vector lane configuration. |

#### Clean-Room Foreign Kernel C-ABI (`.RookCall`)

Rust embeddings and native extensions can register clean-room `#[repr(C)]` C functions (`rook_rt::ffi_bridge`, zero GPL `Rinternals.h` dependency, structured `rook_ffi_set_error` instead of C `longjmp`) on `RSession::vm` and invoke them from R via `.RookCall("kernel_name", ...)`:

```rust
use rook_eval::RSession;
use rook_rt::{ForeignCallable, RookFfiCallContext, Sexp, rook_ffi_alloc_dbl, rook_ffi_dbl_ptr, rook_ffi_len};

unsafe extern "C" fn scale2_kernel(
    ctx: *mut RookFfiCallContext,
    args: *const Sexp,
    nargs: usize,
) -> Sexp {
    if nargs < 1 || args.is_null() {
        return Sexp::null();
    }
    // SAFETY: `args` has at least `1` element and `ctx` is a valid call context.
    unsafe {
        let x = *args;
        let n = rook_ffi_len(ctx, x);
        let src = rook_ffi_dbl_ptr(ctx, x);
        let mut out_ptr = core::ptr::null_mut();
        let out = rook_ffi_alloc_dbl(ctx, n, &raw mut out_ptr);
        if !src.is_null() && !out_ptr.is_null() {
            for i in 0..n {
                *out_ptr.add(i) = (*src.add(i)) * 2.0;
            }
        }
        out
    }
}

fn register_demo(session: &mut RSession) {
    // SAFETY: `scale2_kernel` obeys the `RookForeignKernelFn` C-ABI contract.
    let callable = unsafe { ForeignCallable::new("scale2", scale2_kernel, Some(1)) };
    session.vm.register_foreign_callable(callable);
}
```

#### Packaging, C23 Shared Libraries (`rook_ext.h`), Docs, LSP, & R 4.6 Introspection

```sh
# 1. Compile a C23/C++/Fortran extension against `share/include/rook_ext.h` and load via `dyn.load()`:
rook build-shlib src/fast_kern.c -o src/fast_kern.dylib

# 2. Build, QA-check, lock, and install a clean-room `.rookpkg` (`ROOKPKG\x01`) R 4.6 package:
rook pkg check ./my_r46_pkg
rook pkg build ./my_r46_pkg -o ./dist/my_r46_pkg_0.1.0.rookpkg
rook pkg install ./dist/my_r46_pkg_0.1.0.rookpkg --lib ./.rook_lib
rook pkg lock ./my_r46_pkg -o ./my_r46_pkg/rook.lock

# 3. Generate verified `.Rd` manual pages & GitHub-Flavored Markdown API docs from `#'` docblocks:
rook doc ./my_r46_pkg -o ./my_r46_pkg/man

# 4. Launch the JSON-RPC 2.0 Language Server over stdio (with optional `--strict-r46` diagnostics):
rook lsp --strict-r46
```

Inside `rook repl` or any R 4.6 script, interactive debugging, profiling, and `.Rd` help work out of the box without external tools:
- **Step Debugger**: `browser()`, `debug(fn)`, `debugonce(fn)`, `undebug(fn)`, `trace(fn, tracer)`, `traceback()`, and `options(error = recover)` (`Browse[n]>` commands: `n`, `s`, `f`, `c`, `Q`, `where`, or arbitrary R expressions).
- **CPU, Memory & COW Copy Profiler**: `Rprof("prof.out")`, `summaryRprof("prof.out")` (`$by.self`, `$by.total`), `Rprofmem("mem.out")`, and `tracemem(x)` / `untracemem(x)`.
- **Offline `.Rd` Help & Examples**: `?lm`, `help("glm", package = "stats")`, `??regression`, `apropos("^qr")`, `args(optim)`, and `example("lm")`.

### Developer Frontend Driver (`rook-fc1`)

| Flag | Pipeline Output |
| :--- | :--- |
| `--emit-tokens` | Lossless token stream (`rook-lexer::format_token_stream`) |
| `--emit-ast` | Deterministic S-expression AST (`rook-ast::format_ast_sexp`) |
| `--unparse [--lossless]` | Canonical minimal-parenthesis R output (`unparse_canonical`), or trivia-preserving byte-exact output (`--lossless`) |
| `--emit-sema` | Scope graph, purity, 13 primitive guards, strictness, `declare()`, & lattice summary (`rook-sema::format_sema_summary`) |
| `--emit-hlrir` / `--opt-hlrir` | Textual `.hlrir` SSA assembly before/after `optimize_hlrir` (`rook-hlrir::print_hlrir`) |
| `--emit-rir` / `--opt-rir` | Bufferized and fast/slow loop-versioned low-level `.rir` IR before/after COW retain/release elision (`rook-rir::print_rir`) |
| `--emit-mlir` / `--emit-llvm` / `--emit-asm` | Lowered MLIR, target-configured LLVM IR (`.ll`), and native assembly (`.s`/`.asm`) (`rook-codegen`) |
| `--emit-wat` / `--emit-wasm [-o <out.wasm>]` | Pure-Rust WebAssembly Text Format (`.wat`) or validated W3C binary module (`.wasm`) (`rook-codegen::wasm_emit`) |

### Clean-Room & Differential Benchmark Runner (`rook-bench`)

```sh
# Offline RSession evaluation + -O0 vs -O3 fusion, compact-range, COW, & SIMD audit:
cargo run --locked -p rook-bench -- run-all

# Differential compile/run/RSS/size comparison against official GNU R 4.x (`compiler::cmpfile`)
# via `hyperfine`, surgically updating the live table in `BENCHMARKS.md`:
./benches/run_benchmarks.sh [--warmup <N>] [--runs <N>] [--filter <substr>]
# On Windows PowerShell:
.\benches\run_benchmarks.ps1 [--warmup <N>] [--runs <N>] [--filter <substr>]

# Multi-stage LLVM Profile-Guided Optimization (PGO) corpus training & profile merge:
cargo run --release --locked -p rook-bench -- pgo-train \
  --rook-bin target/x86_64-pc-windows-msvc/dist/rook.exe \
  --rook-fc1-bin target/x86_64-pc-windows-msvc/dist/rook-fc1.exe \
  --profraw-dir target/pgo-profiles \
  --merged-out target/pgo-profiles/merged.profdata

# Or invoke `rook-bench compare` directly with explicit paths and regression gates:
cargo run --release --locked -p rook-bench -- compare \
  --suite-dir benches \
  --markdown-out BENCHMARKS.md \
  --work-dir target/benchmarks-work \
  --warmup 2 --runs 5 \
  --enforce-o3-monotonicity \
  --max-rss-mib 32 \
  --require-faster-than-r

# Per-target hybrid GitHub Release benchmark shard (`Windows x86_64`, `Windows ARM64`,
# `macOS aarch64`, `Linux x86_64`, `Linux aarch64`):
cargo run --release --locked -p rook-bench -- release-run \
  --target aarch64-apple-darwin \
  --rook-bin target/release/rook \
  --suite-dir benches \
  --suite-dir benches/sustained \
  --json-out target/release-bench/rook-v0.0.2-aarch64-apple-darwin-benchmarks.json \
  --markdown-out target/release-bench/rook-v0.0.2-aarch64-apple-darwin-benchmarks.md \
  --warmup 1 --runs 3

# Aggregate all 5 OS+arch JSON shards into the unified GitHub Releases Markdown matrix:
cargo run --release --locked -p rook-bench -- release-report \
  --tag v0.0.2 \
  --json-dir target/release-bench \
  --require-all-targets \
  --markdown-out target/release-bench/rook-v0.0.2-benchmarks.md \
  --release-body-out target/release-bench/release-body.md
```

`run-all` executes all 7 short-running `.R` suites in [`benches/`](benches) via `rook-lit` `FileCheck` and verifies `-O0` vs `-O3` elemental kernel fusion, zero-allocation `CompactSeqDesc` ranges, zero-copy single-owner COW updates, and `<4 x double>` SIMD LLVM vectorization. `compare` (wrapped by [`benches/run_benchmarks.sh`](benches/run_benchmarks.sh) and [`benches/run_benchmarks.ps1`](benches/run_benchmarks.ps1)) verifies byte-exact `stdout` parity across official GNU R `4.x` (`compiler::cmpfile(..., options = list(optimize = 3L))` + `compiler::loadcmp(...)`), `rook build -O2`, and `rook build -O3` across all **22 clean-room workloads** (`01`–`07` in [`benches/`](benches) + `08`–`22` sustained workloads in [`benches/sustained/`](benches/sustained)) before measuring warm compile/run latencies and Peak `RSS` via `hyperfine` into [`BENCHMARKS.md`](BENCHMARKS.md). On tagged GitHub Releases (`v*`), `release-run` measures all **22** clean-room workloads across all **7 release benchmark platforms** (`5` PGO+Fat-LTO native OS+arch targets plus `wasm32-wasip1` Wasmtime and `wasm32-unknown-unknown` V8, comparing against native GNU R `4.x` where silicon-matched builds exist), and `release-report` renders the unified multi-platform Markdown comparison matrix and collapsible per-platform tables directly into the GitHub Release notes.

---

## 9. Windows & MSVC Guide (`x64` & `ARM64`, PGO, `.pdb`, & `.natvis`)

### Installing from GitHub Releases (PowerShell)

```powershell
$Tag = "v0.0.2"
$Target = "x86_64-pc-windows-msvc" # or "aarch64-pc-windows-msvc"
Invoke-WebRequest -Uri "https://github.com/SamuelMarks/rook/releases/download/$Tag/rook-$Tag-$Target.zip" -OutFile "rook.zip"
Invoke-WebRequest -Uri "https://github.com/SamuelMarks/rook/releases/download/$Tag/SHA256SUMS.txt" -OutFile "SHA256SUMS.txt"

# Verify SHA-256 checksum and cryptographic SLSA build provenance
Get-FileHash -Algorithm SHA256 .\rook.zip
gh attestation verify .\rook.zip --repo SamuelMarks/rook

Expand-Archive -Path .\rook.zip -DestinationPath C:\Tools\rook
$env:PATH = "C:\Tools\rook\rook-$Tag-$Target\bin;$env:PATH"
rook.exe --version
```

### Visual Studio, LLVM/`clang-cl`/`lld-link`, & Target/CRT Selection

- **Zero-`vcvarsall.bat` Discovery**: `rook-codegen::msvc` automatically queries `vswhere.exe` and scans Visual Studio 2022/2026 (`VC\Tools\MSVC` + bundled `VC\Tools\Llvm\{x64,ARM64}\bin`), standalone `C:\Program Files\LLVM\bin`, and `Windows Kits\10` (`ucrt`, `um`, `shared`), synthesizing `INCLUDE` and `LIB` automatically from any plain PowerShell or `cmd.exe` terminal. Override the C/IR compiler driver explicitly with `ROOK_CC=clang-cl` or `ROOK_CC=C:\Path\To\clang.exe`.
- **Microarchitecture & CRT Flags**:
  ```powershell
  # Emit AVX2 + FMA 4-lane f64 SIMD (x86-64-v3) with dynamic UCRT (/MD, default):
  rook.exe build -O3 --target x86_64-pc-windows-msvc --target-cpu x86-64-v3 app.R -o app.exe

  # Emit AVX-512 8-lane f64 SIMD (x86-64-v4) with static CRT (/MT):
  rook.exe build -O3 --target x86_64-pc-windows-msvc --target-cpu x86-64-v4 --msvc-crt mt app.R -o app_static.exe

  # Target Windows 11 on ARM (Snapdragon X / Oryon NEON):
  rook.exe build -O3 --target aarch64-pc-windows-msvc --target-cpu oryon-1 app.R -o app_arm64.exe
  ```
- **Visual Studio & WinDbg Debugging (`.pdb` + `rook.natvis`)**: Extract `rook-<tag>-<target>-pdb.zip` alongside `bin\rook.exe` and `bin\rook_driver.dll`. Both embedded `#![debugger_visualizer]` directives and [`share/natvis/rook.natvis`](share/natvis/rook.natvis) render `RDouble` (`NA_real_` vs `NaN` vs `f64`), `RInteger` (`NA_integer_`), `RLogical`, `Sexp`, `VecHeader`, `RefCountWord`, and `Span` directly in Visual Studio Watch windows and WinDbg (`dx`).

---

## 10. WebAssembly Guide (`WASI` Preview 1/2, `Wasmtime`, `.wat`/`.wasm`, & Browser/Node.js Zero-Copy ESM SDK)

### Compiling R Scripts Directly to `.wat` and Standalone `.wasm` (`rook` & `rook-fc1`)

```sh
# 1. Inspect pure-Rust WebAssembly Text Format (.wat) with SIMD128 or Relaxed-SIMD + Tail-Call:
cargo run --release -p rook-driver --bin rook-fc1 -- \
  --emit-wat -O3 --target wasm32-unknown-unknown --wasm-features relaxed-simd script.R

# 2. Emit a standalone < 16 KiB `.wasm` numerical module (zero external C/LLVM linker required!):
cargo run --release -p rook-driver --bin rook -- \
  build -O3 --target wasm32-unknown-unknown --wasm-features simd128 --wasm-opt auto \
  script.R -o script_kernel.wasm

# 3. Emit a standalone WASI Preview 1 AOT executable (when `wasi-sdk` / `ROOK_WASI_SDK` is installed):
ROOK_WASI_SDK=/opt/wasi-sdk cargo run --release -p rook-driver --bin rook -- \
  build -O3 --target wasm32-wasip1 --wasm-opt O3 script.R -o script_wasi.wasm
```

### Running `rook.wasm` Inside `Wasmtime` (`wasm32-wasip1` & `wasm32-wasip2`)

```sh
# Build the sandboxed WASI CLI (`rook.wasm` & `rook-fc1.wasm`):
RUSTFLAGS="-C target-feature=+simd128,+bulk-memory,+mutable-globals,+sign-ext,+nontrapping-fptoint" \
  cargo build -p rook-driver --bins --target wasm32-wasip1 --profile wasm-dist --locked

# Execute R scripts, static checks, formatting, or pre-lowered `.rookb` bundles inside Wasmtime:
wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. \
  target/wasm32-wasip1/wasm-dist/rook.wasm run -O3 benches/01_mandelbrot.R

# Verify 100% NA_real_ (payload 1954) immunity under forced hardware NaN canonicalization:
wasmtime run -W nan-canonicalization=y --dir=. \
  target/wasm32-wasip1/wasm-dist/rook.wasm run tests/conformance/13_wasm/01_na_real_vs_nan_bit_parity.R
```

The WASI Preview 2 Component Model contract is defined in [`share/wit/rook.wit`](share/wit/rook.wit) (`package rook:runtime@0.1.0;`, `world rook-runtime`) and builds cleanly via `cargo build -p rook-wasm -p rook-driver --target wasm32-wasip2 --profile wasm-dist --locked`.

### Browser, Web Worker, & Node.js Zero-Copy `Float64Array` Embedding ([`share/wasm/`](share/wasm))

```js
import { RookWasm, detectWasmCapabilities, selectOptimalWasmVariant } from "./share/wasm/rook.mjs";
import { RookWorkerClient } from "./share/wasm/rook_worker.mjs";

// 1. Streaming browser instantiation with automatic Relaxed-SIMD vs SIMD128 variant selection:
const wasmFile = selectOptimalWasmVariant(detectWasmCapabilities());
const rook = await RookWasm.instantiate(fetch(new URL(wasmFile, import.meta.url)));

// 2. Zero-copy Float64Array / Int32Array binding & live linear-memory subarray views:
{
  using session = rook.createSession();
  session.vfsWrite("utils.R", "scale_shift <- function(v) v * 2.5 + 0.5");
  session.bindFloat64Vector("samples", new Float64Array([1.0, 2.0, 3.0, 4.0]));

  const out = session.eval('source("utils.R")\nscale_shift(samples)');
  const view = session.getFloat64View(out.valueId); // Zero-copy Float64Array over WebAssembly.Memory!
  console.log(Array.from(view)); // [3.0, 5.5, 8.0, 10.5]
  session.freeValue(out.valueId);
}

// 3. Off-main-thread Web Worker RPC with zero-copy ArrayBuffer transfer:
// const workerClient = new RookWorkerClient(new Worker(new URL("./worker_entry.mjs", import.meta.url), { type: "module" }));
// await workerClient.bindFloat64Vector("x", new Float64Array(1_000_000), /* transferBuffer = */ true);
// const summary = await workerClient.eval("sum(x)");
```
