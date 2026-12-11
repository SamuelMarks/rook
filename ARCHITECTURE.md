# Rook Compiler & Toolchain Architecture

This document provides the comprehensive architectural blueprint for **Rook** (`rook`): its multi-stage compilation philosophy, 23-crate workspace dependency graph, foundational data structures, clean-room R scalar domains, frontend prescanner/parser/unparser internals, static semantic analyzer (including static frame-escape & self-recursion analysis), High-Level R IR (`HLRIR`) and optimization passes (including small-vector SROA), mid-level bufferized `RIR`, clean-room `rook-rt` runtime (radix `sort`/`order`, open-addressed hash `match`, `LapackBackend` + blocked `WY` factorizations, WebAssembly `SIMD128` `v128` microkernels, and `.RookCall` foreign C-ABI), `rook-eval` register VM (`FastExecStack`, unboxed `f64`/`i32` registers, `EnvArena`/`PromiseArena` mark-sweep GC, and portable `ROOKAOT\x02` `.rookb` bytecode bundles), MLIR/LLVM/WASM `rook-codegen` (`wasm_emit`, `wasm_lower`, `wasm_toolchain`, and `@ROOK_NATIVE_KERNELS` AOT dispatch), `rook-wasm` zero-copy browser/ESM C-ABI bridge, and `rook-driver` CLIs.

Rook is a clean-room **R 4.x AOT/JIT compiler, static analyzer, high-level optimizer, register VM, and runtime** written in Rust (Edition 2024) under the **`Apache-2.0 WITH LLVM-exception`** license, taking direct architectural inspiration from [LLVM Flang (`f18`)](https://flang.llvm.org/).

---

## Table of Contents

1. [Architectural Philosophy & LLVM Flang Comparison](#1-architectural-philosophy--llvm-flang-comparison)
2. [End-to-End Compilation Pipeline](#2-end-to-end-compilation-pipeline)
3. [Workspace Crate Dependency Graph](#3-workspace-crate-dependency-graph)
4. [Foundational Layer (`rook-error`, `rook-source`, `rook-core`)](#4-foundational-layer-rook-error-rook-source-rook-core)
   - [4.1 `rook-error`: Unified Error Enum (`E0001`–`E0702`) & Multi-Span Renderer](#41-rook-error-unified-error-enum-e0001e0702--multi-span-renderer)
   - [4.2 `rook-source`: Deterministic FNV-1a Interning & `O(log N)` Line Indexing](#42-rook-source-deterministic-fnv-1a-interning--olog-n-line-indexing)
   - [4.3 `rook-core`: Typed IDs, Clean-Room R Scalars, Pipeline Typestates, & COW `RefState`](#43-rook-core-typed-ids-clean-room-r-scalars-pipeline-typestates--cow-refstate)
5. [Frontend Layer (`rook-lexer`, `rook-ast`, `rook-parser`, `rook-unparser`)](#5-frontend-layer-rook-lexer-rook-ast-rook-parser-rook-unparser)
   - [5.1 `rook-lexer`: Lossless Context-Sensitive Prescanner](#51-rook-lexer-lossless-context-sensitive-prescanner)
   - [5.2 `rook-ast`: Flat Arena AST & Structural Equivalence](#52-rook-ast-flat-arena-ast--structural-equivalence)
   - [5.3 `rook-parser`: 18-Tier Pratt Engine, Contextual Grammar Rules, & Recovery](#53-rook-parser-18-tier-pratt-engine-contextual-grammar-rules--recovery)
   - [5.4 `rook-unparser`: Flang-Inspired Dual Lossless & Canonical Unparser](#54-rook-unparser-flang-inspired-dual-lossless--canonical-unparser)
6. [Flat Arena Object Model Across Compiler Stages](#6-flat-arena-object-model-across-compiler-stages)
7. [Semantic Analysis Layer (`rook-sema`)](#7-semantic-analysis-layer-rook-sema)
   - [7.1 `ScopeGraph` & R's Dual Variable/Callable Lookup](#71-scopegraph--rs-dual-variablecallable-lookup)
   - [7.2 `ScopePurity` Classification & 12 `GuardedPrimitive`s](#72-scopepurity-classification--12-guardedprimitives)
   - [7.3 Promise Strictness Analysis & `decide_promise_eval` Matrix](#73-promise-strictness-analysis--decide_promise_eval-matrix)
   - [7.4 5-Axis Monotone `RTypeLattice` & Alias-Sensitive COW Tracking](#74-5-axis-monotone-rtypelattice--alias-sensitive-cow-tracking)
   - [7.5 Zero-Leak `%rtmpN` Replacement Canonicalization](#75-zero-leak-rtmpn-replacement-canonicalization)
8. [High-Level R IR Layer (`rook-hlrir`)](#8-high-level-r-ir-layer-rook-hlrir)
   - [8.1 SSA Arena Structure, Value Types, & Complete 29-Operation Instruction Set](#81-ssa-arena-structure-value-types--complete-29-operation-instruction-set)
   - [8.2 Typestate Dominance & Contract Verifier (`HlVerifier`)](#82-typestate-dominance--contract-verifier-hlverifier)
   - [8.3 Semantic Lowering (`lower_sema_module`)](#83-semantic-lowering-lower_sema_module)
   - [8.4 High-Level Optimization Pipeline (`optimize_hlrir`) & Transformation Mechanics](#84-high-level-optimization-pipeline-optimize_hlrir--transformation-mechanics)
   - [8.5 Deterministic `.hlrir` Textual Assembly & Two-Pass Parser](#85-deterministic-hlrir-textual-assembly--two-pass-parser)
9. [Clean-Room Verification & Quality Tooling (`crates/tools/*`)](#9-clean-room-verification--quality-tooling-cratestools)
10. [Downstream Architecture: Bufferization, Runtime, Codegen, & Driver (Phases 7–10)](#10-downstream-architecture-bufferization-runtime-codegen--driver-phases-710)
11. [Cross-Cutting Invariants & Safety Guarantees](#11-cross-cutting-invariants--safety-guarantees)

---

## 1. Architectural Philosophy & LLVM Flang Comparison

Fortran and R share deep structural similarities as scientific computing languages: both center on **1-based, column-major vectors and N-dimensional arrays**, whole-vector elemental expressions, value semantics on array operations, statistical/numerical reductions, and dense BLAS/LAPACK linear algebra. R layers onto that numerical core a dynamic runtime model featuring **Copy-On-Modify (COW)** value semantics, **lazy call-by-need promises**, **Non-Standard Evaluation (NSE)**, **dual variable/callable lexical lookup**, **S3/S4 object dispatch**, and **IEEE-754 `NA_real_` payload (`1954`) distinction**.

Attempting to lower R ASTs directly into low-level LLVM IR mixes high-level semantic invariants (vector fusion, promise strictness, COW uniqueness) with low-level pointer/refcount mechanics, making optimization fragile. Rook therefore adopts LLVM Flang's strictly layered IR architecture:

| LLVM Flang (`f18`) Component | Rook Equivalent | Purpose & Key Design in Rook | Current Status |
| :--- | :--- | :--- | :--- |
| `AllSources` + `Prescanner` | [`rook-source`](crates/rook-source) + [`rook-lexer`](crates/rook-lexer) | Virtual/disk `SourceMap`, `O(log N)` `LineIndex`, deterministic FNV-1a interner, delimiter-stack context-sensitive scanner, lossless trivia | **Implemented (Workspace)** |
| `Parser` + Parse Tree | [`rook-ast`](crates/rook-ast) + [`rook-parser`](crates/rook-parser) | Flat `AstArena` (zero recursive `Box<Expr>`), 18-tier Pratt parser, `brace_depth` dangling-`else`, R 4.1+ `\|>`/`_` & replacement validators, statement recovery | **Implemented (Workspace)** |
| `Unparser` (`unparse.cpp`) | [`rook-unparser`](crates/rook-unparser) | Byte-exact lossless reconstruction & minimal-parenthesis canonical formatter proving `parse(unparse(ast)) == ast` | **Implemented (Workspace)** |
| `Semantics` | [`rook-sema`](crates/rook-sema) | `ScopeGraph`, dual `Variable`/`Callable` lookup, `ScopePurity`, `FrameEscapeClass` & `RecursionSummary`, 12 primitive guards, `DemandWalker` strictness, 5-axis `RTypeLattice`, `%rtmpN` replacement desugaring | **Implemented (Workspace)** |
| `HLFIR` (High-Level FIR) | [`rook-hlrir`](crates/rook-hlrir) | Value-typed whole-vector SSA IR (29 ops), typestate `HlVerifier`, `.hlrir` round-trip assembly, elemental fusion, promise unboxing, small-vector SROA, COW elision, constant/fact folding | **Implemented (Workspace)** |
| `FIR` (Fortran IR) | [`rook-rir`](crates/rook-rir) | Explicit `!rir.vec_box` / `!rir.sexp` / `!rir.seq_box` descriptors, bufferization, fast/slow loop versioning, retain/release elision | **Implemented (Workspace)** |
| `flang-rt` | [`rook-rt`](crates/rook-rt) + [`rook-eval`](crates/rook-eval) | `#[repr(C)]` COW runtime, `FastExecStack` + unboxed `f64`/`i32` `FastRegOp` SROA, `EnvArena` mark-sweep GC (`EnvGenId`/`PromiseGenId`), IEEE-754 `u64` radix `sort`/`order`, open-addressed hash `match`, `LapackBackend` + blocked `WY` panels, `.RookCall` C-ABI | **Implemented (Workspace)** |
| MLIR + LLVM Lowering | [`rook-codegen`](crates/rook-codegen) | Safe MLIR lowering (`linalg`, `scf`, `arith`, `math`, `vector`, `llvm`), `@ROOK_NATIVE_KERNELS` AOT `@rook_fn_*` SIMD dispatch, compact `c"..."` `@ROOK_BUNDLE` emission | **Implemented (Workspace)** |
| `flang` / `flang -fc1` | [`rook-driver`](crates/rook-driver) | User-facing `rook` CLI (`build`, `build --portable` `.rookb`, `run`, `exec-bundle`, `check`, `fmt`, `repl`) and developer `rook-fc1` stage emitter | **Implemented (Workspace)** |
| `lit` + `FileCheck` | [`rook-lit`](crates/tools/rook-lit) | Pure-Rust directive parser, `[[VAR:regex]]` capture engine, and `rayon` parallel sandboxed runner | **Implemented (Workspace)** |

> **Workspace Boundary Note:** Root [`Cargo.toml`](Cargo.toml) defines **23 active workspace members** (15 compiler, runtime, evaluator, codegen, WebAssembly bridge, and driver crates under `crates/`, plus 8 verification, conformance, and differential benchmarking crates under `crates/tools/`).

---

## 2. End-to-End Compilation Pipeline

The diagram below traces R 4.x UTF-8 source text from ingestion through the implemented frontend, semantic analyzer, and high-level SSA optimizer (Phases 1–6), and onward into the downstream bufferization, codegen, and runtime stages (Phases 7–10).

```mermaid
flowchart TD
    SourceInput["R 4.x UTF-8 Source Text"] --> SourceLayer

    subgraph ImplementedFrontend["Implemented Frontend & High-Level Optimizer (Phases 1-6)"]
        SourceLayer["rook-source: SourceMap + O(log N) LineIndex + FNV-1a SymbolInterner"]
        LexerLayer["rook-lexer: Context-Sensitive Scanner + Delimiter Stack + Lossless Trivia"]
        ParserLayer["rook-parser: 18-Tier Pratt Parser + Pipe/Target Validators + Recovery"]
        AstLayer["rook-ast: Flat AstArena (28 ExprKinds, NonZeroU32 IDs)"]
        UnparserLayer["rook-unparser: Lossless & Minimal-Paren Canonical Unparser"]
        SemaLayer["rook-sema: ScopeGraph + ScopePurity + DemandWalker + 5-Axis RTypeLattice"]
        HlrirLower["rook-hlrir::lower: Resolved SemaModule -> Unverified HlModule -> HlVerifier"]
        HlrirOpt["rook-hlrir::passes: Fold -> Promise Inline -> Elemental Fusion -> Fold -> COW Elision"]
        HlrirAsm["rook-hlrir::{printer, parser}: Deterministic .hlrir Textual Round-Trip"]

        SourceLayer --> LexerLayer
        LexerLayer --> ParserLayer
        ParserLayer --> AstLayer
        AstLayer --> UnparserLayer
        UnparserLayer -.->|"Round-trip oracle: parse(unparse(ast)) == ast"| ParserLayer
        AstLayer --> SemaLayer
        SemaLayer --> HlrirLower
        HlrirLower --> HlrirOpt
        HlrirOpt <--> HlrirAsm
    end

    ErrorCore["rook-error: Unified RookError (24 Variants, E0001-E0702) + Multi-Span Renderer"]
    CoreTypes["rook-core: 14 Typed IDs + Clean-Room R Scalars + StageTagged + COW RefState"]

    ErrorCore -.->|"Uniform RookResult across all stages"| ImplementedFrontend
    CoreTypes -.->|"Shared domain types across all stages"| ImplementedFrontend

    subgraph DownstreamBackend["Downstream Backend, Runtime & Driver (Phases 7-10)"]
        RirLayer["rook-rir (Phase 7): Bufferization + !rir.vec_box + Fast/Slow Loop Versioning"]
        CodegenLayer["rook-codegen (Phase 9): MLIR (linalg/scf/arith/math/vector/llvm) -> LLVM AOT & ORC JIT"]
        RuntimeLayer["rook-rt (Phase 8): #[repr(C)] Sexp/VecHeader + COW Refcounting + Unwind-Safe Conditions + BLAS"]
        DriverLayer["rook-driver (Phase 10): rook CLI (build/run/check/fmt/repl) & rook-fc1"]

        RirLayer --> CodegenLayer
        CodegenLayer --> RuntimeLayer
        DriverLayer -.->|"Orchestrates full pipeline"| RirLayer
    end

    HlrirOpt -.->|"Phase 7 bufferization"| RirLayer
```

---

## 3. Workspace Crate Dependency Graph

Rook maintains a minimal, strictly acyclic dependency graph audited by [`deny.toml`](deny.toml):

1. **Near-Zero External Footprint in Compiler Crates**: Across all 9 compiler crates (`rook-error` through `rook-hlrir`), the **only** external crate dependency is `derive_more` (with `default-features = false`, `features = ["std", "display", "error", "from"]`) inside `rook-error`. Every crate from `rook-source` upward relies strictly on lower workspace crates and Rust `std`.
2. **Parser Decoupling for Middle-End Crates**: Neither `rook-sema` nor `rook-hlrir` depends on `rook-parser` in `[dependencies]`; both operate directly on `rook-ast` (`AstModule` / `AstArena`), allowing programmatic AST builders, deserializers, or alternative frontends to feed semantics and IR lowering directly. (`rook-parser` appears only in `[dev-dependencies]` for integration tests.)
3. **Permissive-Only Tooling Dependencies**: Tooling crates use only audited permissive crates (`syn`, `serde_json`, `rayon`, `regex`)—all restricted to `default-features = false` with minimal feature sets.

```mermaid
flowchart LR
    subgraph External["Permissive External Crates (deny.toml Allowlist)"]
        DeriveMore["derive_more (std, display, error, from)"]
        Syn["syn (full, parsing)"]
        SerdeJson["serde_json (std)"]
        Rayon["rayon"]
        Regex["regex (std, perf)"]
    end

    subgraph Compiler["Workspace Compiler Crates (crates/)"]
        RookError["rook-error"]
        RookSource["rook-source"]
        RookCore["rook-core"]
        RookLexer["rook-lexer"]
        RookAst["rook-ast"]
        RookParser["rook-parser"]
        RookUnparser["rook-unparser"]
        RookSema["rook-sema"]
        RookHlrir["rook-hlrir"]
    end

    subgraph Tooling["Verification & Tooling Crates (crates/tools/)"]
        DocCheck["rook-doc-check"]
        CovCheck["rook-cov-check"]
        Quality["rook-quality (bin + lib)"]
        Lit["rook-lit"]
        Harvest["rook-cran-harvest"]
        Oracle["rook-oracle"]
        SpecGen["rook-spec-gen"]
    end

    DeriveMore --> RookError
    RookError --> RookSource
    RookSource --> RookCore
    RookCore --> RookLexer
    RookLexer --> RookAst
    RookAst --> RookParser
    RookParser --> RookUnparser
    RookAst --> RookSema
    RookSema --> RookHlrir

    RookError --> DocCheck
    Syn --> DocCheck
    RookError --> CovCheck
    SerdeJson --> CovCheck
    DocCheck --> Quality
    CovCheck --> Quality
    RookError --> Quality
    RookError --> Lit
    Rayon --> Lit
    Regex --> Lit
    RookError --> Harvest
    RookError --> Oracle
    RookError --> SpecGen
```

*(Direct transitive edges to lower layers—such as `rook-hlrir` importing `rook-ast`, `rook-core`, `rook-source`, and `rook-error`—are omitted for diagram readability; all edges strictly point upward along the topological order.)*

---

## 4. Foundational Layer (`rook-error`, `rook-source`, `rook-core`)

### 4.1 `rook-error`: Unified Error Enum (`E0001`–`E0702`) & Multi-Span Renderer

Rook bans `anyhow`, `thiserror`, `eyre`, `color-eyre`, `snafu`, and `failure` workspace-wide in [`deny.toml`](deny.toml). Every library, tool, and test returns `pub type RookResult<T> = core::result::Result<T, RookError>;`.

- **Coordinate Primitives (`crates/rook-error/src/span_types.rs`)**:
  - `FileId(NonZeroU32)`, `LineNumber(NonZeroU32)`, `ColumnNumber(NonZeroU32)` make `0` unrepresentable at the type level (1-based coordinates with 4-byte `Option<T>` niche optimization).
  - `BytePos(u32)` provides checked arithmetic (`checked_add`, `try_from_usize`).
  - `Span { file: FileId, start: BytePos, end: BytePos }` keeps fields private and enforces `start <= end` on construction (`Span::try_new`), rejecting cross-file merges (`Span::merge`) with `RookError::SpanFileMismatch`.
  - `SpanLabel { span, message, is_primary }` encodes primary (`^`) and secondary (`~`) diagnostic underlines.
  - Housing coordinate primitives in `rook-error` (re-exported by `rook-source` and `rook-core`) eliminates circular dependencies between error payloads and `SourceMap`.

- **Complete 24-Variant `RookError` & `DiagnosticCode` Taxonomy (`code.rs`, `lib.rs`)**:

| Code | `DiagnosticCode` | `RookError` Variant | Subsystem | Labels / Remediation Hint |
| :---: | :--- | :--- | :--- | :--- |
| `E0001` | `InvalidSpanBounds` | `InvalidSpanBounds { file, start, end }` | Source / Span | — |
| `E0002` | `SpanFileMismatch` | `SpanFileMismatch { left, right }` | Source / Span | — |
| `E0003` | `SourceOffsetOutOfBounds` | `SourceOffsetOutOfBounds { file, offset, len }` | Source / Span | — |
| `E0004` | `SourceNotCharBoundary` | `SourceNotCharBoundary { file, offset }` | Source / Span | — |
| `E0005` | `SourceFileTooLarge` | `SourceFileTooLarge { name, size, max_bytes }` | Source / Span | — |
| `E0006` | `SourceMapCapacityExceeded` | `SourceMapCapacityExceeded { name, max_files }` | Source / Span | — |
| `E0007` | `UnknownFileId` | `UnknownFileId { file }` | Source / Span | — |
| `E0008` | `UnknownSymbolId` | `UnknownSymbolId { raw_id }` | Interner | — |
| `E0009` | `SymbolTableCapacityExceeded` | `SymbolTableCapacityExceeded { max_symbols }` | Interner | — |
| `E0010` | `IoFailure` | `Io(IoFailure)` (`#[from]`, wraps `std::io::Error` + `Option<PathBuf>`) | I/O | Preserves `Error::source()` |
| `E0100` | `LexerUnexpectedCharacter` | `LexerUnexpectedCharacter { ch, span }` | Lexer | Primary `"here"` |
| `E0101` | `LexerUnterminatedLiteral` | `LexerUnterminatedLiteral { kind, span }` | Lexer | Primary `"unclosed {kind} starts here"` + Hint |
| `E0102` | `LexerMalformedLiteral` | `LexerMalformedLiteral { reason, span }` | Lexer | Primary `"here"` |
| `E0200` | `ParserUnexpectedToken` | `ParserUnexpectedToken { found, expected, span }` | Parser | Primary `"here"` |
| `E0201` | `ParserMismatchedDelimiter` | `ParserMismatchedDelimiter { opening, open_span, expected, close_span }` | Parser | Secondary `open_span` + Primary `close_span` + Hint |
| `E0202` | `ParserInvalidAssignmentTarget` | `ParserInvalidAssignmentTarget { reason, span }` | Parser | Primary `"here"` + Hint |
| `E0250` | `UnparserRoundTripMismatch` | `UnparserRoundTripMismatch { detail, span }` | Unparser | Primary `"here"` |
| `E0300` | `SemaResolutionError` | `Sema { message, span }` | Semantics | Primary `"here"` |
| `E0400` | `IrVerificationFailed` | `Ir { stage, message, span }` | IR (`HLRIR`/`RIR`) | Optional Primary `"originated here"` |
| `E0500` | `CodegenError` | `Codegen { message }` | Codegen | — |
| `E0600` | `RuntimeError` | `Runtime { message, span }` | Runtime | Optional Primary `"originated here"` |
| `E0700` | `ToolQualityGateFailed` | `ToolQualityGate { tool, message }` | Tooling | — |
| `E0701` | `LitDirectiveError` | `LitDirective { path, line, message }` | `rook-lit` | — |
| `E0702` | `LitCheckFailed` | `LitCheckFailure { path, message }` | `rook-lit` | — |
| `E0801` | `MsvcToolchainNotFound` | `MsvcToolchainNotFound { searched_locations, reason }` | Windows / MSVC | Actionable VS Build Tools / `--clang-bin` hint |
| `E0802` | `WindowsSdkIncomplete` | `WindowsSdkIncomplete { component, detail }` | Windows SDK / UCRT | Actionable Windows 10/11 SDK installer hint |
| `E0803` | `UnsupportedTargetSpec` | `UnsupportedTargetSpec { flag, value, supported }` | Target / CLI | Lists supported triples, CPUs, and CRT modes |
| `E0804` | `PeLinkerFailed` | `PeLinkerFailed { linker, exit_code, stderr }` | PE/COFF Linker | Actionable `lld-link` / `link.exe` remediation |
| `E0805` | `PgoWorkflowFailed` | `PgoWorkflowFailed { stage, detail }` | LLVM PGO | `llvm-tools-preview` / `.profraw` hint |

- **Pure-Rust Multi-Span Renderer (`render.rs`)**: `RookError::render(&dyn SourceProvider)` formats `error[E0XXX]: <message>`, resolves every `SpanLabel` through `SourceProvider::resolve_line(file, start)`, computes UTF-8 character underline width clamped to the line end (`^` for primary, `~` for secondary, minimum width 1), appends `= help: <hint>` when present, and degrades cleanly to `--> file#<id>:start..end (<msg>)` when using `EmptySourceProvider`.
- **Panic-Free Assertion Helper**: `rook_error::ensure(condition, message)` returns `Err(RookError::ToolQualityGate { tool: "ensure", .. })` when false, letting tests and invariants stay 100% panic-free.

### 4.2 `rook-source`: Deterministic FNV-1a Interning & `O(log N)` Line Indexing

- **`SymbolInterner` (`interner.rs`)**: Stores interned strings in `strings: Vec<String>` addressed by 1-based `SymbolId(NonZeroU32)` (`strings[id - 1]`), indexed by power-of-two chaining buckets (`buckets: Vec<Vec<SymbolId>>`, initial size 16, doubling when `strings.len() >= buckets.len()`). Hashing uses fixed-seed **64-bit FNV-1a** (`offset_basis = 0xcbf2_9ce4_8422_2325`, `prime = 0x0100_0000_01b3`) rather than randomized `HashMap` seeds, guaranteeing reproducible `SymbolId` numbering across machines, OSes, and runs.
- **`LineIndex` (`line_index.rs`)**: Performs a single pass over raw bytes recording `idx + 1` after every `0x0A` (`LF`) into `line_starts: Vec<BytePos>` (always seeded with `BytePos::ZERO`). `line_col` validates bounds and UTF-8 scalar boundaries, binary-searches `line_starts` in `O(log N)`, and counts UTF-8 characters from line start to compute 1-based `ColumnNumber`. `line_span` trims trailing `LF` and `CR` cleanly for both Unix and Windows line endings.
- **`SourceMap` & `SourceFile` (`source_map.rs`)**: Manages virtual (`SourceOrigin::Virtual`) and disk-backed (`SourceOrigin::Disk(PathBuf)`) files under configurable `max_files` and `max_file_bytes` limits (`u32::MAX - 1` / `u32::MAX` by default), validates `SourceFile::slice(Span)` against file ID, byte length, and UTF-8 boundaries, and implements `rook_error::SourceProvider` directly.

### 4.3 `rook-core`: Typed IDs, Clean-Room R Scalars, Pipeline Typestates, & COW `RefState`

#### 14 Strongly-Typed Entity IDs & Array Geometry (`ids.rs`)
Eliminating primitive obsession, `define_entity_id!` generates 14 distinct `NonZeroU32` newtypes with uniform `MIN`, `from_raw`, `from_zero_index`, `zero_index`, `raw`, and `Display`:

- **AST Handles**: `ExprId` (`expr#N`), `StmtId` (`stmt#N`), `PatId` (`pat#N`), `ParamId` (`param#N`), `ArgId` (`arg#N`)
- **Semantic Handles**: `ScopeId` (`scope#N`), `BindingId` (`bind#N`)
- **IR Handles**: `SsaValId` (`val#N`), `InstId` (`inst#N`), `BlockId` (`bb#N`), `RegionId` (`reg#N`), `FuncId` (`fn#N`)
- **Runtime Handles**: `EnvId` (`env#N`), `PromiseId` (`prom#N`)
- **Array Dimensions**: `Rank(u8)` validated against `MAX_ARRAY_RANK = 64` (`SCALAR = 0`, `VECTOR = 1`, `MATRIX = 2`) and `DimExtent(u64)` supporting R's 64-bit long vectors with overflow-checked `checked_product`.

#### Clean-Room R Scalar Domains (`scalars.rs`)

1. **`RLogical`** (`enum { False, True, Na }`): Implements exact Kleene three-valued logic:
   - `kleene_and`: `False` absorbs `Na` (`False & Na == False`, `Na & False == False`); `True & Na == Na`.
   - `kleene_or`: `True` absorbs `Na` (`True | Na == True`, `Na | True == True`); `False | Na == Na`.
   - `kleene_xor`: yields `Na` whenever either operand is `Na`.
   - `kleene_not`: `True <-> False`, `Na -> Na`.
2. **`RInteger(i32)`**:
   - Reserves `i32::MIN` exclusively for `NA_integer_`; finite values occupy the symmetric range `[-2_147_483_647, 2_147_483_647]`.
   - `checked_r_add`, `checked_r_sub`, and `checked_r_mul` compute in `i64` and narrow via `i32::try_from`, returning `(RInteger::NA, IntegerOverflow::OverflowToNa)` on signed overflow (or `(RInteger::NA, IntegerOverflow::Exact)` when propagating an existing `NA_integer_`).
   - `r_div_floor` (`%/%`) and `r_mod_floor` (`%%`) adjust truncated `i64` division whenever `r_trunc != 0 && (a < 0) != (b < 0)`, matching R's divisor-sign modulo and returning `NA_integer_` on divide-by-zero.
3. **`RDouble(u64)`** — **Cross-Architecture Bit-Exact `NA_real_` vs `NaN`**:
   - Stores raw IEEE-754 `u64` bit patterns instead of bare `f64`:
     - `NA_REAL_BITS = 0x7ff8_0000_0000_07a2` (exponent `0x7ff`, quiet bit set, low 32-bit payload `1954 = 0x7a2`).
     - `CANONICAL_NAN_BITS = 0x7ff8_0000_0000_0000`.
   - `is_na_real()` checks `is_nan() && (bits & 0xffff_ffff) == 1954`; `is_nan_not_na()` checks `is_nan() && (bits & 0xffff_ffff) != 1954`.
   - Because `aarch64` and `x86_64` differ in hardware quiet-NaN operand selection, every binary arithmetic operation (`r_add`, `r_sub`, `r_mul`, `r_div`) runs `propagate_na_or_nan` first: if either operand `is_na_real()`, it deterministically returns `RDouble::NA`; else if either `is_nan_not_na()`, it returns `RDouble::NAN`; else it executes IEEE-754 arithmetic and normalizes via `from_f64`.
4. **`RComplex { re: RDouble, im: RDouble }`**: Tracks component-wise `NA_real_` (`is_na()` if either component is `NA_real_` or `NaN`; formats as `NA_complex_` when both are `NA_real_`).
5. **`RRaw(u8)`**: Raw byte with bitwise `not`/`and`/`or`/`xor` and 2-digit lowercase hex display.
6. **`InternedStr`** (`enum { Na, Present(SymbolId) }`): Structurally distinguishes `NA_character_` from the 2-character literal `"NA"`.

#### Compile-Time Typestates & Saturating COW State Machine (`typestate.rs`)

`StageTagged<T, Stage>` uses `PhantomData<fn() -> Stage>` to enforce pipeline ordering statically (`Unresolved<AstModule>` -> `Resolved<SemaModule>` -> `Unverified<HlModule>` -> `Verified<HlModule>`). `RefState` models R's saturating Copy-On-Modify ownership machine.

```mermaid
stateDiagram-v2
    state "Compile-Time Pipeline Typestates (StageTagged)" as Pipeline {
        [*] --> UnresolvedAst: parse_source -> Unresolved::new(ast)
        UnresolvedAst --> ResolvedAst: rook_sema::analyze_module
        ResolvedAst --> UnverifiedIr: rook_hlrir::lower_sema_module (pre-verify)
        UnverifiedIr --> VerifiedIr: HlVerifier::verify / verify_hlrir
        VerifiedIr --> VerifiedIr: optimize_hlrir (each pass re-verifies)
    }

    state "Runtime / Static COW Ownership Machine (RefState)" as CowMachine {
        [*] --> Unique: fresh allocation (count = 1)
        Unique --> Deallocate: release() -> ReleaseOutcome::Deallocate
        Unique --> Shared: retain() -> Shared(2)
        Shared --> Shared: retain() while count below u32::MAX - 1
        Shared --> Shared: release() while count above 2
        Shared --> Unique: release() when count == 2
        Shared --> Immutable: retain() saturates at u32::MAX - 1
        Immutable --> Immutable: retain() or release() (immortal)
        Deallocate --> [*]
    }
```

---

## 5. Frontend Layer (`rook-lexer`, `rook-ast`, `rook-parser`, `rook-unparser`)

```mermaid
flowchart TD
    Src["SourceFile (&str, FileId)"] --> Lexer["rook-lexer::lex_source"]

    subgraph LexerDetail["Context-Sensitive Prescanning (rook-lexer)"]
        DelimStack["Delimiter Stack: Paren / Bracket / DoubleBracket / Brace"]
        ContFlag["prev_forces_continuation Flag"]
        RawEsc["Raw Strings r'(...)' + Escapes + Hex Floats (0x1.fp-3)"]
        Trivia["LeadingTrivia & TrailingTrivia (BOM, WS, Comments, Absorbed LFs)"]
        TripleBracket["Nested triple-bracket splitter: Bracket on top yields single then double close"]
    end

    Lexer --> LexerDetail
    LexerDetail --> Tokens["Token Stream (56 TokenKind Variants, Terminated by Eof)"]
    Tokens --> Parser["rook-parser (Pratt + Recursive Descent)"]

    subgraph ParserDetail["Syntax & Structural Validation (rook-parser)"]
        Pratt["18-Tier Pratt Expression Engine (lbp = 2*tier)"]
        DanglingElse["brace_depth Dangling-else Rule"]
        PipeVal["R 4.1+ Native Pipe and Named Placeholder Validator"]
        TargetVal["Recursive Replacement LHS Target Validator"]
        Recovery["Delimiter-Balanced Statement Error Recovery"]
    end

    Parser --> ParserDetail
    ParserDetail --> AstArena["AstModule (Flat AstArena: exprs, stmts, params, args + tokens)"]

    AstArena --> Lossless["rook-unparser::unparse_lossless (Byte-Exact Reconstruction)"]
    AstArena --> Canonical["rook-unparser::unparse_canonical (Minimal-Paren Formatter)"]
    Canonical --> ReParse["Re-parse Canonical Output"]
    ReParse --> Equiv["rook-ast::modules_structurally_eq (Cross-Interner Structural Equality)"]
    AstArena --> Equiv
```

### 5.1 `rook-lexer`: Lossless Context-Sensitive Prescanner

`rook-lexer` tokenizes R 4.x into **56 `TokenKind` variants** terminated by `TokenKind::Eof` while upholding a strict **100% lossless byte round-trip invariant**: `reconstruct_lossless(source, &tokens) == source`.

- **Trivia Attachment (`token.rs`)**: Every `Token` carries `leading_trivia: Vec<TriviaPiece>` and `trailing_trivia: Vec<TriviaPiece>` (`Bom`, `Whitespace`, `Comment`, absorbed `Newline`). Horizontal whitespace spans `0x20`, `\t` (`0x09`), `\v` (`0x0B`), `\f` (`0x0C`); a UTF-8 BOM (`0xEF 0xBB 0xBF`) at offset `0` is preserved as `TriviaKind::Bom`.
- **Context-Sensitive Newline Classification (`scanner.rs`)**:
  - `Scanner` tracks `delims: Vec<DelimiterKind>` (`Paren`, `Bracket`, `DoubleBracket`, `Brace`) and `prev_forces_continuation: bool` (initialized `true`).
  - Inside `collect_leading_trivia`, a line break (`CRLF`, `LF`, or `CR`) is absorbed as `TriviaKind::Newline` whenever `prev_forces_continuation || delims.last().is_some_and(DelimiterKind::absorbs_newlines)` (`true` for `Paren`/`Bracket`/`DoubleBracket`, `false` for `Brace`). Otherwise, a significant `TokenKind::Newline` is emitted (setting `prev_forces_continuation = true` so consecutive blank lines are absorbed).
  - `TokenKind::forces_line_continuation()` is `true` for `Else`, `Repeat`, `Function`, `In`, `SpecialInfix`, opening delimiters (`(`, `[`, `[[`, `{`), `,`, `;`, `Newline`, and all prefix/infix/assignment operators (`+`, `-`, `*`, `/`, `^`, `:`, `::`, `:::`, `$`, `@`, `~`, `?`, `\`, `!`, `!=`, `=`, `==`, `<`, `<=`, `>`, `>=`, `&`, `&&`, `|`, `||`, `|>`, `<-`, `<<-`, `->`, `->>`).
- **Nested `]]]` Disambiguation**: On encountering `]]`, if `DelimiterKind::Bracket` sits atop `delims` (as in `x[[y[1]]]`), the scanner emits a single `TokenKind::RBracket` and pops `Bracket`, leaving the remaining `]]` to close `DoubleBracket`. Unmatched closing delimiters are never rejected by the lexer so `rook-parser` can emit multi-span `ParserMismatchedDelimiter` diagnostics.
- **Literals, Raw Strings, Escapes, & Operators (`escape.rs`, `number.rs`)**:
  - R 4.0+ balanced raw strings (`r"(...)"`, `R"---[...]---"`, `r'{...}'`) match arbitrary dash counts.
  - String and backtick escapes decode `\n`, `\r`, `\t`, `\b`, `\a`, `\f`, `\v`, `\ `, `\\`, `\'`, `\"`, `` \` ``, `\<LF>`, octal (`1..=3` digits), hex (`\x` `1..=2` digits), and Unicode (`\u` / `\u{...}` / `\U` / `\U{...}`), rejecting embedded NUL (`0x00`), surrogates, and empty backticks `` `` ``.
  - Decimal and hex floats (`0x1.fp-3`, requiring `p`/`P` exponent when a hex radix point is present), `i` imaginary literals, and `L` integer suffix (converting exact non-negative `f64` to `i32` via pure IEEE-754 bit extraction in `exact_non_neg_f64_to_i32` with zero `as` casts, and falling back to `Double` for fractional or out-of-range `L` literals per R semantics).
  - `**` tokenizes as `Caret`; `:=` tokenizes as `LeftAssign` (later distinguished by inspecting the leading `':'` byte in `rook-parser`); standalone `_` yields `Placeholder` while `_foo` errors with `LexerMalformedLiteral`; `%...%` rejects embedded line breaks.

### 5.2 `rook-ast`: Flat Arena AST & Structural Equivalence

- **Contiguous Arena (`arena.rs`)**: `AstArena` stores `exprs`, `stmts`, `params`, and `args` in four flat `Vec`s addressed by 1-based `ExprId`, `StmtId`, `ParamId`, and `ArgId`, bounded by `max_nodes` (`u32::MAX - 1` via `AstArena::new()`). Grouping parentheses `(e)` allocate zero wrapper nodes—`AstArena::widen_expr_bounds` expands the inner `ExprNode`'s `span`, `first_token`, and `last_token`.
  > **Invariant Note:** `AstArena::default()` derives `max_nodes = 0` and will reject allocations; always initialize arenas via `AstArena::new()` or `AstArena::with_max_nodes(n)`.
- **28 `ExprKind` Variants**: 14 leaf variants (`Null`, `Logical`, `Integer`, `Double`, `ComplexImag`, `NaComplex`, `NaCharacter`, `String`, `Ident`, `Ellipsis`, `DotDotN`, `Placeholder`, `Break`, `Next`) and 14 compound variants (`Unary`, `Binary`, `Pipe`, `Assign`, `Namespace`, `Member`, `Call`, `Subset`, `Lambda`, `Block`, `If`, `While`, `Repeat`, `For`). For `Assign`, `lhs`/`rhs` store syntactic left/right operands (for `->`/`->>`, `lhs` is the value and `rhs` is the target).
- **Structural Equivalence (`equiv.rs`)**: `modules_structurally_eq` compares canonical S-expressions from `format_ast_sexp` across independent `SymbolInterner`s. It ignores spans, token indices, trivia, `SymbolId` numbering, and `backticked` flags, while preserving exact IEEE-754 double bit patterns (`(dbl {v} {:#018x})`), `LambdaFlavor`, `SubsetKind`, `ArgLabel` kinds, and empty/missing argument slots.

### 5.3 `rook-parser`: 18-Tier Pratt Engine, Contextual Grammar Rules, & Recovery

Both `rook-parser` and `rook-unparser` share the single authoritative **18-tier R 4.x operator precedence table** in `rook-ast::ops` (`lbp = 2 * tier`; left-assoc `rbp = 2 * tier + 1`; right-assoc `rbp = 2 * tier`; prefix unary `rbp = 2 * tier + 1`):

| Tier | Operators | Kind / Associativity | `lbp` | `rbp` | Grammar & Semantic Notes |
| :---: | :--- | :--- | :---: | :---: | :--- |
| **18** | `::`, `:::` | Atom-level namespace | — | — | Parsed in `parse_atom_or_namespace` (`Ident`/`String`/`...`/`..N`) |
| **17** | `$`, `@` | Postfix / Left | `34` | — | Member / S4 slot access via `parse_member_field` |
| **16** | `(...)`, `[...]`, `[[...]]` | Postfix / Left | `32` | — | Preserves empty/missing argument slots (`f(1, , 3)`, `x[1, ]`) |
| **15** | `^`, `**` | Binary / **Right** | `30` | `30` | `2^3^2 == 2^(3^2)` |
| **14** | unary `+`, unary `-` | Prefix | — | `29` | Lower than `^` (`lbp 30`), so `-2^2 == -(2^2)` |
| **13** | `:` | Binary / Left | `26` | `27` | Compact arithmetic sequence operator |
| **12** | `%...%`, `\|>` | Binary / Left | `24` | `25` | `\|>` disables `allow_eq_assign` on RHS and runs `validate_pipe_rhs` |
| **11** | `*`, `/` | Binary / Left | `22` | `23` | Multiplicative |
| **10** | `+`, `-` | Binary / Left | `20` | `21` | Additive |
| **9** | `<`, `<=`, `>`, `>=`, `==`, `!=` | Binary / **Non-Assoc** | `18` | `19` | Rejects unparenthesized chaining (`1 < 2 < 3`) via `ParsedExpr::unparen_nonassoc` |
| **8** | unary `!` | Prefix | — | `17` | Lower than relational ops (`!a == b` parses as `!(a == b)`) |
| **7** | `&`, `&&` | Binary / Left | `14` | `15` | Elementwise & short-circuit scalar logical AND |
| **6** | `\|`, `\|\|` | Binary / Left | `12` | `13` | Elementwise & short-circuit scalar logical OR |
| **5** | unary `~`, binary `~` | Prefix / Binary Left | `10` | `11` | Model formula operator |
| **4** | `->`, `->>` | Assign / Left | `8` | `9` | Rightward assignment; validated target is `rhs.id` |
| **3** | `<-`, `:=`, `<<-` | Assign / **Right** | `6` | `6` | `:=` distinguished from `<-` via source byte `':'`; `:=` allows arbitrary NSE LHS |
| **2** | `=` | Assign / **Right** | `4` | `4` | Gated by `allow_eq_assign` (enabled at statement/block/paren/body roots; disabled in `if`/`while`/`for` headers, call args, defaults, and `\|>` RHS) |
| **1** | unary `?`, binary `?` | Prefix / Binary Left | `2` | `3` | Help operator; propagates `allow_eq_assign` |

- **Block-Aware Dangling-`else` Rule (`cursor.rs`, `expr.rs`)**: `parse_block_expr` tracks `brace_depth`. After parsing an `if` `then_branch`, `has_else_ahead()` accepts an immediate `else`, rejects across newlines when `brace_depth == 0` (matching R's top-level statement termination), and skips contiguous `TokenKind::Newline` tokens (never `;`) when `brace_depth > 0`.
- **Native Pipe (`|>`) & `_` Placeholder Validation (`validate.rs`)**: `validate_pipe_rhs` enforces: (1) RHS is unparenthesized, (2) RHS is `ExprKind::Call`, (3) any `_` appears only as a direct argument with an `Ident` or `String` label (never unnamed `f(_)`), and (4) at most one `_` occurs per pipe RHS. Valid placeholder `ExprId`s are registered in `valid_placeholders`; after every statement, `check_unconsumed_placeholders` rejects any stray or nested `_` (e.g., `x |> f(a = _ + 1)`).
- **Recursive Replacement Target Validation (`validate.rs`)**: Standard assignments verify `is_valid_replacement_target` recursively across `Ident`, `String`, `Namespace`, `Ellipsis`, `DotDotN`, `Member` (`$`/`@`), `Subset` (`[`/`[[`), and `Call` whose callee is in `{Ident, String, Namespace, Member}` and whose first argument is present and recursively a valid target (e.g., `names(x)[1] <- "a"`). `:=` bypasses target restriction for `data.table`/`rlang` NSE.
- **Strict vs. Recovering Parse Modes (`lib.rs`, `cursor.rs`)**: `parse_source` returns the first `RookError`; `parse_source_recovering` records per-statement errors and calls `synchronize_top_level()` (advancing across balanced delimiters to the next depth-0 `;`, `Newline`, or `Eof` and resetting `brace_depth = 0`) to collect all diagnostics in `ParseOutcome { module, errors }`.

### 5.4 `rook-unparser`: Flang-Inspired Dual Lossless & Canonical Unparser

Mirroring `flang/lib/Parser/unparse.cpp`, `rook-unparser` implements two modes:

1. **Lossless Mode (`unparse_lossless`, `verify_lossless_roundtrip`)**: Delegates to `rook_lexer::reconstruct_lossless(source, &module.tokens)` for byte-exact source reproduction.
2. **Canonical Minimal-Parenthesis Mode (`unparse_canonical`, `verify_ast_roundtrip`)**:
   - Propagates `UnparseCtx { min_tier, allow_eq, has_right_sibling, indent }` with intrinsic tiers (`19` for atoms/`Block`/`Break`/`Next`, `18` `Namespace`, `17` `Member`, `16` `Call`/`Subset`, `op.tier()` for operators, `12` `Pipe`, `0` for `Lambda`/`If`/`While`/`Repeat`/`For`).
   - Computes child precedence floors from associativity (`Left => (t, t+1)`, `Right => (t+1, t)`, `NonAssoc => (t+1, t+1)`), permits unparenthesized rightward control/lambda RHS on leftward assignments (`f <- function(x) x + 1`), and checks `ends_with_unclosed_if` along the right spine of an `if-else` `then_branch` to parenthesize inner `if`s so `else` is never stolen.
   - `quote.rs` validates syntactic identifiers (`is_syntactic_r_ident`), escapes non-syntactic names in backticks and control chars as `\u{XXXX}`, and prints exact `NA_real_`/`NaN`/`Inf`/`-Inf` or shortest Ryū decimal floats.
   - Mechanically verified across 103 valid conformance files (`tree-sitter-r`, `posit-dev/air`, Domain 02) and a deterministic **10,000-AST property fuzzer** asserting `parse(unparse_canonical(ast)) == ast`.

---

## 6. Flat Arena Object Model Across Compiler Stages

Across `rook-ast`, `rook-sema`, and `rook-hlrir`, Rook completely avoids pointer-heavy recursive `Box<T>` / `Rc<RefCell<T>>` graphs. Every stage stores entities in contiguous `Vec` arenas indexed by distinct 1-based `NonZeroU32` handles, yielding cache locality, zero reference cycles, trivial serialization, and safe `.get()` bounds checks with zero `unsafe`.

```mermaid
classDiagram
    class AstModule {
        +FileId file
        +AstArena arena
        +Vec~StmtId~ top_stmts
        +Vec~Token~ tokens
    }
    class AstArena {
        -Vec~ExprNode~ exprs
        -Vec~StmtNode~ stmts
        -Vec~ParamNode~ params
        -Vec~ArgNode~ args
        -usize max_nodes
    }
    class SemaModule {
        +AstModule ast
        +ScopeGraph scopes
        +BTreeMap~ExprId, SymbolResolution~ symbol_resolutions
        +BTreeMap~ExprId, CanonicalReplacement~ replacements
        +BTreeMap~ParamId, DemandClass~ param_demands
        +BTreeMap~ArgId, PromiseEvalMode~ call_arg_modes
        -BTreeMap~ExprId, RTypeLattice~ expr_types
    }
    class ScopeGraph {
        -Vec~ScopeNode~ scopes
        -Vec~BindingNode~ bindings
        -ScopeId base_scope
        -ScopeId global_scope
    }
    class HlModule {
        -Vec~HlFunc~ funcs
        -Vec~HlRegion~ regions
        -Vec~HlBlock~ blocks
        -Vec~HlInst~ insts
        -u32 next_val_raw
    }
    class HlFunc {
        +FuncId id
        +SymbolId name
        +HlType return_type
        +ScopePurity purity
        +RegionId body
    }
    class HlRegion {
        +RegionId id
        +Vec~BlockId~ blocks
    }
    class HlBlock {
        +BlockId id
        +Vec~HlBlockParam~ params
        +Vec~InstId~ insts
    }
    class HlInst {
        +InstId id
        +Vec~ValId_HlType~ results
        +HlOp op
        +Option~Span~ span
    }

    AstModule *-- AstArena
    SemaModule *-- AstModule
    SemaModule *-- ScopeGraph
    HlModule *-- HlFunc
    HlModule *-- HlRegion
    HlModule *-- HlBlock
    HlModule *-- HlInst
    HlFunc --> HlRegion : body RegionId
    HlRegion --> HlBlock : blocks Vec of BlockId
    HlBlock --> HlInst : insts Vec of InstId
    HlInst ..> HlRegion : nested child regions
```

---

## 7. Semantic Analysis Layer (`rook-sema`)

`rook-sema` consumes `Unresolved<AstModule>` and produces `Resolved<SemaModule>` via `analyze_module` (or `resolve_ast` / `resolve_ast_with_imports`). Its core job is proving which parts of an R program obey closed lexical/strict/unclassed/unique invariants suitable for high-performance SSA compilation versus where R's dynamic runtime fallback must be preserved.

```mermaid
flowchart TD
    Unresolved["Unresolved AstModule"] --> Builder["SemaBuilder (rook-sema)"]

    subgraph ScopeAnalysis["1. Lexical Scope Graph & Dual Lookup"]
        BasePkg["BasePackage Scope (164 base builtins)"]
        PkgImports["PackageImport Scopes (optional imports)"]
        GlobalEnv["GlobalEnv Scope"]
        FnBlock["Function / Block / ForLoop Scopes"]
        DualLookup["SymbolLookup::Variable vs SymbolLookup::Callable"]
        SuperAssign["SuperAssignTarget (<<- / ->> upvalue or GlobalEnv creation)"]

        BasePkg --> PkgImports --> GlobalEnv --> FnBlock
        FnBlock --> DualLookup
        FnBlock --> SuperAssign
    end

    subgraph PurityAndGuards["2. Scope Purity & Primitive Shadowing Guards"]
        Purity["ScopePurity Lattice: ClosedWellBehaved -> ReadsFrameOnly -> DynamicNseEscape"]
        Guards["12 GuardedPrimitives: ProvenUnshadowed / RequiresRuntimeEpochGuard / StaticallyShadowed"]
    end

    subgraph Strictness["3. Promise Strictness & Effects"]
        DemandWalker["Iterative LIFO Worklist DemandWalker -> 5 DemandClasses"]
        Effects["EffectSummary: PureNoError .. ArbitrarySideEffect"]
        PromiseDecision["decide_promise_eval -> BypassToEagerSsa vs LazyPromiseRequired"]

        DemandWalker --> PromiseDecision
        Effects --> PromiseDecision
        Purity --> PromiseDecision
    end

    subgraph LatticeAndDesugar["4. 5-Axis Product Lattice & Replacement Canonicalizer"]
        Lattice["RTypeLattice: (RDataType, ShapeState, NaState, ObjectState, CowState)"]
        AliasCow["Flow-Sensitive Alias Degradation (b <- a marks both MaybeShared)"]
        Replace["CanonicalReplacement: Nested LHS -> Ordered Getter/Setter Steps (%rtmpN)"]
    end

    Builder --> ScopeAnalysis
    Builder --> PurityAndGuards
    Builder --> Strictness
    Builder --> LatticeAndDesugar

    ScopeAnalysis --> Resolved["Resolved SemaModule"]
    PurityAndGuards --> Resolved
    Strictness --> Resolved
    LatticeAndDesugar --> Resolved
```

### 7.1 `ScopeGraph` & R's Dual Variable/Callable Lookup

R uses **mode-aware lookup** in call position: after `c <- 42L`, calling `c(1L, 2L)` skips the non-function integer binding `c` and resolves `base::c`. `rook-sema::scope` models this natively:

- **Scope Chain**: `BasePackage` (pre-populated with **164** `DEFAULT_BASE_SYMBOLS` as `BindingCategory::CallableKnown`) → optional `PackageImport { package }` scopes → `GlobalEnv` → `Function { expr }` / `Block { expr, frame_scope }` / `ForLoop { expr, frame_scope, loop_var }`. `Block` and `ForLoop` share variable storage with their `owning_frame` (`GlobalEnv` or enclosing `Function`), matching R's function-scoped variable semantics.
- **Dual Lookup (`resolve_symbol`)**:
  - `SymbolLookup::Variable`: stops at the first matching binding (`SymbolResolution::Exact(BindingId)`).
  - `SymbolLookup::Callable`: skips `BindingCategory::NonCallableKnown` bindings, returning `Exact`, `CallableAfterSkipping { callable, skipped_non_functions }`, `DynamicCallableWithFallback { dynamic_candidate, outer_callable, skipped_non_functions }`, or `UnboundDynamic(SymbolId)`.
- **Closures & Super-Assignment (`<<-`, `->>`)**: Crossing `ScopeKind::Function` boundaries marks non-builtin bindings `is_captured = true` and populates `captured_upvalues`. `resolve_super_assign` starts at the parent of `owning_frame_of(from_scope)` (skipping `BasePackage`/`PackageImport`), mutating the nearest enclosing binding (`is_mutated_by_super_assign = true`, clearing `known_lambda_scope`) or creating a `GlobalVar` in `GlobalEnv` (`created_in_global = true`).

### 7.2 `ScopePurity` Classification & 12 `GuardedPrimitive`s

Every scope is classified on the monotone 3-level `ScopePurity` lattice (`purity.rs`):

| `ScopePurity` | `allows_ssa_locals()` | Trigger Conditions | Compilation Strategy |
| :--- | :---: | :--- | :--- |
| **`ClosedWellBehaved`** | `true` | No frame metadata reads or dynamic NSE calls | Local bindings promote directly to unboxed SSA values; zero heap `Env` frame needed. |
| **`ReadsFrameOnly`** | `true` | Calls `FrameMetadataReader` (`match.call`, `missing`, `sys.call`, `sys.nframe`) or `substitute(formal_param)` on a single formal parameter of the enclosing function | Local bindings stay in SSA while preserving read-only `expr_hint` promise metadata. |
| **`DynamicNseEscape`** | `false` | Calls `DynamicNse` builtins (`eval`, `evalq`, `assign`, `get`, `mget`, `rm`, `remove`, `attach`, `detach`, `environment`, `sys.frame`, `sys.frames`, `sys.parent`, `sys.function`, `parent.frame`, `local`, `do.call`, `bquote`), general `substitute(...)`, or unresolved/indirect dynamic calls (propagates outward from `Block`/`ForLoop` and direct calls to known lambdas) | Materializes a first-class heap `!hlrir.env` (`hlrir.env.alloc` / `load` / `store`). |

In parallel, `FrameEscapeClass` (`StackDisciplined`, `CapturedByInnerClosure`, `EscapesViaNseOrEnvReflect`) and `RecursionSummary` (`has_direct_self_call`, `has_tail_self_call`) in `purity.rs` / `analyzer.rs` identify closures whose lexical frames never escape via inner closures, `<<-`, `environment()`/`sys.frame()` reflection, or unevaluated returned promises—enabling zero-`EnvSlot` stack allocation (`FastExecStack` + `FastRegOp::SelfCall` / `TailSelfCall`) and direct recursive `HlOp::Call { callee: HlCallee::Direct(func_id) }` lowering.

`GuardedPrimitive::ALL` tracks **12 performance-critical base primitives** (`+`, `-`, `*`, `/`, `[`, `[[`, `:`, `for`, `if`, `c`, `sum`, `length`) with three guard states:
- `ProvenUnshadowed`: no callable/unknown shadowing binding and no enclosing `DynamicNseEscape` scope (non-callable bindings like `c <- 42L` are safely skipped!).
- `RequiresRuntimeEpochGuard`: an `UnknownDynamic` binding (e.g., a formal parameter named `+`) or enclosing `DynamicNseEscape` scope exists.
- `StaticallyShadowed(BindingId)`: shadowed by a statically known callable in a non-base scope.

### 7.3 Promise Strictness Analysis & `decide_promise_eval` Matrix

R passes function arguments lazily as promises, which naively requires heap-allocating a thunk per argument. `DemandWalker` (`analyzer.rs`) uses an **iterative LIFO worklist** (avoiding call-stack recursion overflow on deeply nested ASTs) to classify each formal parameter into one of 5 `DemandClass` values (`AlwaysForcedFirst`, `ConditionallyForced`, `NeverForced`, `CapturedBySubstitute`, `ForwardedViaDots`), accounting for R's left-to-right order, RHS-before-LHS assignments, local parameter shadowing, and short-circuiting `&&`/`||`.

Combining `DemandClass`, callee `ScopePurity`, and call-site argument `EffectSummary` (`PureNoError < PureMayWarnOrError < ReadsEnv < MutatesEnv < ArbitrarySideEffect`), `decide_promise_eval` (`strictness.rs`) determines whether heap `PromiseBox` allocation can be eliminated:

```mermaid
flowchart LR
    In["Call-Site Argument: (DemandClass, Callee ScopePurity, Arg EffectSummary)"] --> CheckNse{"Callee is DynamicNseEscape?"}
    CheckNse -->|"Yes"| Lazy1["LazyPromiseRequired"]
    CheckNse -->|"No (ClosedWellBehaved or ReadsFrameOnly)"| CheckDemand{"Parameter DemandClass?"}

    CheckDemand -->|"CapturedBySubstitute or ForwardedViaDots"| Lazy2["LazyPromiseRequired"]
    CheckDemand -->|"AlwaysForcedFirst"| Eager1["BypassToEagerSsa"]
    CheckDemand -->|"ConditionallyForced or NeverForced"| CheckPure{"ClosedWellBehaved AND EffectSummary == PureNoError?"}

    CheckPure -->|"Yes"| Eager2["BypassToEagerSsa"]
    CheckPure -->|"No"| Lazy3["LazyPromiseRequired"]
```

| `DemandClass` | `ClosedWellBehaved` + `PureNoError` | `ClosedWellBehaved` + Observable Effect | `ReadsFrameOnly` (Any Effect) | `DynamicNseEscape` |
| :--- | :---: | :---: | :---: | :---: |
| **`AlwaysForcedFirst`** | `BypassToEagerSsa` | `BypassToEagerSsa` | `BypassToEagerSsa` | `LazyPromiseRequired` |
| **`ConditionallyForced`** | `BypassToEagerSsa` | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` |
| **`NeverForced`** | `BypassToEagerSsa` | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` |
| **`CapturedBySubstitute`** | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` |
| **`ForwardedViaDots`** | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` | `LazyPromiseRequired` |

### 7.4 5-Axis Monotone `RTypeLattice` & Alias-Sensitive COW Tracking

Every expression and binding receives an `RTypeLattice` product element over five orthogonal join-semilattices (property-tested for idempotence, commutativity, and associativity in `crates/rook-sema/tests/sema_tests.rs`):

| Axis | Domain & Join Rules | Optimization Enabled |
| :--- | :--- | :--- |
| **`RDataType`** | `Bottom` (identity) < `{Null, Logical, Int, Double, Complex, Character, Raw, List, Closure}` < `AnySexp`. Implements `promote_concat` (`Null < Raw < Logical < Int < Double < Complex < Character < List`) and `promote_arithmetic` (`Logical`/`Int` → `Int`, `+ Double` → `Double`, `+ Complex` → `Complex`; `/` and `^` widen `Int` → `Double`). | Type specialization, coercion elimination, and scalar/vector unboxed lowering. |
| **`ShapeState`** | `Scalar`, `KnownLen(DimExtent)`, `KnownDims(ShapeDims)`, `DynamicRank(Rank)`, `UnknownShape`. `ShapeDims` stores ranks 1–4 inline on the stack (`Rank1`..`Rank4`) and spills ranks 5–64 to `Higher(Box<[DimExtent]>)`. `recycle_binary` enforces zero-length dominance (`0 + n -> 0`), scalar adoption, and `max(a, b)` length promotion. | Static length checks, constant-shape `matrix(data, nrow, ncol)` / `1L:10L` / `c(...)` inference, and loop-bound specialization. |
| **`NaState`** | Diamond: `GuaranteedNoNa` / `AlwaysNa` join to `MayContainNa`. | Unlocks branchless `no_na` SIMD loops downstream. |
| **`ObjectState`** | Diamond: `GuaranteedUnclassed` / `KnownClass(SymbolId)` join to `MayBeObject` (formulas `~` yield `KnownClass("formula")`). | Bypasses S3/S4 generic dispatch whenever `GuaranteedUnclassed`. |
| **`CowState`** | Diamond: `UniqueOwned` / `BorrowedReadOnly` join to `MaybeShared`. Assigning `b <- a` degrades **both** `a` and `b` to `MaybeShared`; captured/`<<-` bindings widen to `MaybeShared`; unaliased `x[i] <- rhs` preserves `UniqueOwned`. | Enables destructive zero-copy in-place mutation when `UniqueOwned`. |

### 7.5 Zero-Leak `%rtmpN` Replacement Canonicalization

Nested R replacement assignments such as `attr(x, "k")$m[[2L]] <- v` must evaluate outer-to-inner getters, evaluate the RHS, apply setters inner-to-outer (`[[<-`, `$<-`, `attr<-`), and store the final value back to `x`—without leaking `*tmp*` into user-visible `ls()`.

`rook-sema::replacement` lowers arbitrary nesting depths into `CanonicalReplacement` using compiler-private `ReplacementTempId` (`%rtmp1`, `%rtmp2`, …) handles that are **never** interned into `SymbolInterner` or `ScopeGraph`:

1. **Forward Getter Pass** (outermost → innermost):
   - Evaluate extra arguments once (`%rtmp1 = "k"`, `%rtmp2 = 2L`).
   - `%rtmp3 = attr(x, %rtmp1)` (extracts receiver for `$`)
   - `%rtmp4 = %rtmp3$m` (extracts receiver for `[[`)
2. **RHS Evaluation**:
   - `%rtmp5 = v`
3. **Reverse Setter Pass** (innermost → outermost):
   - `%rtmp6 = [[<-(%rtmp4, %rtmp2, %rtmp5)`
   - `%rtmp7 = $<-(%rtmp3, m, %rtmp6)`
   - `%rtmp8 = attr<-(x, %rtmp1, %rtmp7)`
4. **Final Base Binding Update**:
   - `x <- %rtmp8` (or super-assignment when `is_super == true`).

---

## 8. High-Level R IR Layer (`rook-hlrir`)

`rook-hlrir` is Rook's counterpart to LLVM Flang's `HLFIR`: a pure-Rust, arena-allocated SSA IR operating on **value-typed whole vectors** (`!hlrir.tensor<...>`) so high-level optimizations (elemental fusion, promise unboxing, COW elision, constant/shape/`NoNa` folding) run cleanly before bufferization commits to heap pointers.

```mermaid
flowchart LR
    Sema["Resolved SemaModule"] --> Lower["lower_sema_module"]
    Lower --> Unver1["Unverified HlModule"]
    Unver1 --> Ver1["HlVerifier::verify"]
    Ver1 --> Lowered["Verified HlModule"]

    subgraph OptPipeline["optimize_hlrir (6-Step Verified Pipeline)"]
        P1["1. fold_constants_and_propagate_facts"]
        P2["2. inline_and_elide_promises"]
        P3["3. fuse_elementals"]
        P4["4. fold_constants_and_propagate_facts (2nd pass)"]
        P5["5. elide_cow_copies"]
        P6["6. verify_hlrir"]

        P1 --> P2 --> P3 --> P4 --> P5 --> P6
    end

    Lowered --> P1
    P6 --> OptOut["Verified Optimized HlModule"]
    OptOut --> Printer["print_hlrir (.hlrir text)"]
    Printer --> Parser["parse_hlrir -> Unverified HlModule"]
    Parser --> Ver2["verify_hlrir -> Verified HlModule"]
```

### 8.1 SSA Arena Structure, Value Types, & Complete 29-Operation Instruction Set

- **Value Types (`HlType`)**:
  - `Tensor(RTypeLattice)` → `!hlrir.tensor<dt, shape, na, obj, cow>` (whole-vector or scalar R value carrying all 5 lattice facts)
  - `Promise(RTypeLattice)` → `!hlrir.promise<dt, shape, na, obj, cow>` (lazy call-by-need argument thunk)
  - `Index` → `!hlrir.index` (1-based loop induction / elemental coordinate index)
  - `Env` → `!hlrir.env` (first-class dynamic R environment handle for `DynamicNseEscape` scopes and `<<-`)
- **Complete 29 `HlOp` Operations (`crates/rook-hlrir/src/ir.rs`)**:

| # | `HlOp` Variant | Assembly Mnemonic | Results | Child Regions | Pure? | Purpose |
| :-: | :--- | :--- | :---: | :---: | :---: | :--- |
| 1 | `ConstScalar(HlScalar)` | `hlrir.const_scalar` | 1 `Tensor` | 0 | Yes | Scalar literal (`Null`, `Logical`, `Int`, `Double`, `Complex`, `Str`, `Raw`) |
| 2 | `ConstVec { elem_type, elements }` | `hlrir.const_vec` | 1 `Tensor` | 0 | Yes | Homogeneous constant vector literal (`c(1L, 2L, 3L)`) |
| 3 | `CompactSeq { start, end }` | `hlrir.compact_seq` | 1 `Tensor` | 0 | Yes | Compact arithmetic sequence (`start:end`, ALTREP-ready) |
| 4 | `ElemAt { base, index }` | `hlrir.elem_at` | 1 `Tensor` | 0 | Yes | 1-based scalar element read inside `elemental` or `scf.for` |
| 5 | `Arith { op, lhs, rhs }` | `hlrir.arith` | 1 `Tensor` | 0 | Yes | 15 scalar binary ops (`add`, `sub`, `mul`, `div`, `pow`, `int_div`, `modulo`, `eq`, `ne`, `lt`, `le`, `gt`, `ge`, `and`, `or`) |
| 6 | `Unary { op, input }` | `hlrir.unary` | 1 `Tensor` | 0 | Yes | 3 scalar unary ops (`plus`, `neg`, `not`) |
| 7 | `Math { op, input }` | `hlrir.math` | 1 `Tensor` | 0 | Yes | 9 math intrinsics (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `trunc`) |
| 8 | `Elemental { inputs, in_place_input, body }` | `hlrir.elemental` | 1 `Tensor` | 1 | Yes | Rank/length-polymorphic vectorized kernel (Flang `hlfir.elemental` equivalent) |
| 9 | `Reduce { kind, input, na_rm }` | `hlrir.reduce` | 1 `Tensor` | 0 | Yes | 6 reductions (`sum`, `prod`, `min`, `max`, `any`, `all`) with `na_rm` |
| 10 | `MatMul { lhs, rhs }` | `hlrir.matmul` | 1 `Tensor` | 0 | Yes | Matrix multiplication (`%*%`) |
| 11 | `Transpose { input }` | `hlrir.transpose` | 1 `Tensor` | 0 | Yes | Matrix transpose (`t(x)`) |
| 12 | `Subset { kind, base, indices }` | `hlrir.subset` | 1 `Tensor` | 0 | No | Vector/array extraction (`single` `[` or `double` `[[`) |
| 13 | `Subassign { kind, base, indices, value, in_place }` | `hlrir.subassign` | 1 `Tensor` | 0 | No | Functional or in-place (`in_place=true`) element update (`[<-`, `[[<-`) |
| 14 | `PromiseCreate { expr_hint, body }` | `hlrir.promise.create` | 1 `Promise` | 1 | No | Lazy thunk capturing optional `sym="..."` hint for `substitute` |
| 15 | `PromiseForce { promise }` | `hlrir.promise.force` | 1 `Tensor` | 0 | No | Forces and memoizes a `!hlrir.promise<...>` |
| 16 | `ClosureCreate { func, captures }` | `hlrir.closure.create` | 1 `Tensor` | 0 | Yes | Allocates closure referencing `#fnN` and captured SSA upvalues |
| 17 | `Call { callee, args }` | `hlrir.call` | 1 `Tensor` | 0 | No | `Direct(FuncId)`, `Builtin(SymbolId)`, or `Indirect(ValId)` call |
| 18 | `DispatchS3 { generic, args }` | `hlrir.dispatch_s3` | 1 `Tensor` | 0 | No | S3 generic dispatch for classed operands or `print` |
| 19 | `EnvAlloc` | `hlrir.env.alloc` | 1 `Env` | 0 | No | Materializes a dynamic R environment frame |
| 20 | `EnvLoad { env, sym }` | `hlrir.env.load` | 1 `Tensor` | 0 | No | Dynamic binding lookup from `!hlrir.env` |
| 21 | `EnvStore { env, sym, value, is_super }` | `hlrir.env.store` | 0 | 0 | No | Dynamic binding write (`<-` or `<<-`) into `!hlrir.env` |
| 22 | `ScfIf { cond, then_region, else_region }` | `hlrir.scf.if` | `N` | 2 | No | Structured `if`/`else` yielding mutated SSA values |
| 23 | `ScfFor { lower, upper, iter_args, body }` | `hlrir.scf.for` | `N` | 1 | No | Structured counted loop threading loop-carried `iter_args` |
| 24 | `ScfWhile { init_args, cond_region, body_region }` | `hlrir.scf.while` | `N` | 2 | No | Structured `while`/`repeat` loop with condition & body regions |
| 25 | `Return { value }` | `hlrir.return` | 0 | 0 | Term | Function-body terminator returning value |
| 26 | `Yield { values }` | `hlrir.yield` | 0 | 0 | Term | Structured region terminator yielding values to parent op |
| 27 | `Condition { cond, args }` | `hlrir.condition` | 0 | 0 | Term | `ScfWhile` condition-region terminator |
| 28 | `Br { target, args }` | `hlrir.br` | 0 | 0 | Term | Intra-region unconditional CFG branch with block arguments |
| 29 | `CondBr { cond, then_bb, then_args, else_bb, else_args }` | `hlrir.cond_br` | 0 | 0 | Term | Intra-region conditional CFG branch with block arguments |

### 8.2 Typestate Dominance & Contract Verifier (`HlVerifier`)

`HlVerifier::verify(Unverified<HlModule>) -> RookResult<Verified<HlModule>>` (`verify.rs`) runs after lowering, after every `.hlrir` parse, and after every optimization pass:

1. **Handle & Structure Validity**: Validates every `FuncId`, `RegionId`, `BlockId`, and `InstId`, ensures non-empty regions, forbids duplicate `BlockId`s inside a region, and checks every block is non-empty with exactly one terminator in final position.
2. **Function-Wide SSA Uniqueness**: Verifies every defined `ValId` (across block parameters and instruction results) is unique across the enclosing function.
3. **Full CFG + Lexical Dominance**: Runs a fixed-point dominator solver (`compute_dominators`) per region combined with outer lexical scope visibility, asserting every operand is strictly dominated by its definition.
4. **Region & Op Contracts (`RegionContract`)**:
   - `FunctionBody`: terminates in `Return` matching `HlFunc::return_type`.
   - `Elemental`: `in_place_input < inputs.len()`, body takes `(%idx: !hlrir.index)` and yields 1 `Tensor`.
   - `PromiseCreate`: body takes `()` and yields 1 `Tensor`.
   - `ScfIf`: both arms take `()` and yield types matching `ScfIf` results.
   - `ScfFor`: `iter_args` match `ScfFor` results; body takes `(!hlrir.index, iter_args...)` and yields `iter_args...`.
   - `ScfWhile`: `init_args` match `ScfWhile` results; `cond_region` takes `init_args` and ends in `Condition`; `body_region` takes `init_args` and yields `init_args`.
   - `Br`/`CondBr`: target block must belong to the same region with matching block-parameter arity and `ValueKindTag` (`Tensor`, `Promise`, `Index`, `Env`).

### 8.3 Semantic Lowering (`lower_sema_module`)

`lower_sema_module(&Resolved<SemaModule>, &mut SymbolInterner) -> RookResult<Verified<HlModule>>` (`lower.rs`):
- Pre-allocates `#fn1` (`"main"`) plus `"lambda_<scope_id>"` for every `ScopeKind::Function`.
- Lowers formal parameters whose `DemandClass` is `ConditionallyForced`, `NeverForced`, or `CapturedBySubstitute` to `!hlrir.promise<...>` (forced & memoized on first read via `hlrir.promise.force`), and `AlwaysForcedFirst` / `ForwardedViaDots` to eager `!hlrir.tensor<...>`; appends `captured_upvalues` as eager closure parameters.
- Eagerly allocates `!hlrir.env` (via `hlrir.env.alloc`) for `DynamicNseEscape` scopes and lazily prepends `env.alloc` on demand for `<<-` super-assignments or unbound dynamic lookups.
- Emits `hlrir.arith`/`unary`/`math` for scalar unclassed unshadowed ops and `hlrir.elemental` for vectors; lowers `:` -> `compact_seq`, `%*%` -> `matmul`, `t()` -> `transpose`, homogeneous `c(...)` -> `const_vec`, `sum`/`prod`/`min`/`max`/`any`/`all` -> `reduce`, `&&`/`||` -> `scf.if`, and classed ops/`print` -> `dispatch_s3`.
- Scans mutated eager bindings inside `if`, `for`, `while`, and `repeat` (`collect_mutated_ssa_bindings`) and threads them as structured SSA results / `iter_args` / `init_args`.
- Lowers `CanonicalReplacement` into forward getter + reverse setter instructions (`hlrir.subassign ... in_place=false` for `[<-`/`[[<-`, builtin calls for `$<-`/`@<-`/`<fn><-`).

### 8.4 High-Level Optimization Pipeline (`optimize_hlrir`) & Transformation Mechanics

`optimize_hlrir` executes 4 passes (with a second fold pass after promise inlining and elemental fusion) and re-verifies with `verify_hlrir`:

1. **Constant Folding & Fact Propagation (`fold_constants_and_propagate_facts`)**:
   - Folds scalar `Unary`, `Arith` (preserving checked `RInteger` overflow to `NA_integer_` and cross-arch `NA_real_` `1954` dominance over `NaN`), and `Math` ops.
   - Inlines single-block taken arms of constant-condition `hlrir.scf.if`.
   - Refines `CompactSeq` constant lengths (`|b - a| + 1` + `GuaranteedNoNa`), `Transpose` `Rank2([r, c]) -> Rank2([c, r])`, `MatMul` `[M, K] x [K, N] -> [M, N]`, and `Elemental` recycled shapes + `GuaranteedNoNa` (when inputs are `GuaranteedNoNa`, result is `GuaranteedUnclassed`, and body avoids `NA`/`NaN`-introducing ops like `Div`, `IntDiv`, `Modulo`, `Sqrt`, `Log`, `Sin`, `Cos`).
2. **Promise Inlining & Unboxing (`inline_and_elide_promises`)** *(verified by [`tests/lit/hlrir/02_promise_strictness_inlining.hlrir`](tests/lit/hlrir/02_promise_strictness_inlining.hlrir))*:
   - *Interprocedural*: For non-escaped functions (not referenced by `ClosureCreate`), if every `Call::Direct` passes a pure single-block `PromiseCreate` with `expr_hint == None` to a `!hlrir.promise<T>` parameter, rewrites the callee parameter to `!hlrir.tensor<T>`, eliminates `PromiseForce` in the callee, and splices the promise body directly before each call site.
   - *Intraprocedural*: Inlines local pure `PromiseCreate` directly into same-block `PromiseForce`.
   - *DCE*: Removes dead pure `PromiseCreate` ops with zero remaining uses while preserving `sym="..."` hints required for `substitute`.
3. **Elemental Loop Fusion (`fuse_elementals`)** *(verified by [`tests/lit/hlrir/01_elemental_fusion.hlrir`](tests/lit/hlrir/01_elemental_fusion.hlrir))*:
   - Fixed-point producer-consumer fusion within each block: whenever a single-block pure producer `hlrir.elemental` (`in_place_input: None`) is consumed exclusively via a consumer `hlrir.elemental`'s `inputs` and `hlrir.elem_at` at the consumer's loop index, clones and splices the producer's scalar body directly into the consumer, deduplicates merged inputs, and deletes the dead producer—eliminating intermediate heap vectors completely:

```mermaid
flowchart LR
    subgraph Before["Before fuse_elementals: a + b * c (2 Vector Allocations)"]
        B1["%v4 = hlrir.elemental (%v2, %v3)"]
        B1Body["Body: mul(elem_at(%v2, %i), elem_at(%v3, %i))"]
        B2["%v9 = hlrir.elemental (%v1, %v4)"]
        B2Body["Body: add(elem_at(%v1, %j), elem_at(%v4, %j))"]
        B1 --- B1Body
        B1 -->|"Intermediate heap vector %v4"| B2
        B2 --- B2Body
    end

    Before ==>|"fuse_elementals()"| After

    subgraph After["After fuse_elementals: Single Fused Kernel (Zero Intermediate Allocation)"]
        A1["%v9 = hlrir.elemental (%v1, %v2, %v3)"]
        A1Body["Fused Body: add(elem_at(%v1, %j), mul(elem_at(%v2, %j), elem_at(%v3, %j)))"]
        A1 --- A1Body
    end
```

4. **Functional-to-InPlace COW Elision (`elide_cow_copies`)** *(verified by [`tests/lit/hlrir/03_cow_iter_args_elision.hlrir`](tests/lit/hlrir/03_cow_iter_args_elision.hlrir))*:
   - Seeds `unique_vals` from `CowState::UniqueOwned` block parameters and instruction results and tracks function-wide SSA use counts:
     - `Subassign`: if `base` is in `unique_vals` with `use_count == 1`, upgrades to `in_place = true` and marks result `UniqueOwned`.
     - `Elemental`: if `in_place_input` is `None` and an input `inputs[k]` is in `unique_vals` with zero uses outside the elemental, sets `in_place_input = Some(k)` (enabling in-place buffer reuse) and marks result `UniqueOwned`.
     - `ScfFor`: if `iter_args[i]` is `UniqueOwned` with `use_count == 1`, promotes body loop-carried block parameter `i + 1` to `UniqueOwned`, recurses into the loop body (turning inner `subassign` into `in_place = true`), and promotes `ScfFor` result `i` to `UniqueOwned` when the yielded value remains `UniqueOwned`.

### 8.5 Deterministic `.hlrir` Textual Assembly & Two-Pass Parser

`print_hlrir` (`printer.rs`) emits human-readable, deterministic `.hlrir` IR—printing exact IEEE-754 bit patterns (`bits(0x...)`) alongside `NA_real_` and `NaN` for bit-exact float round-tripping. `parse_hlrir` (`parser.rs`) strips `#` comment lines (excluding `#fnN` function labels, allowing `rook-lit` `# RUN:` / `# CHECK:` directives directly inside `.hlrir` files), uses two-pass deferred patching (`PendingBranchPatch`, `PendingFuncPatch`) to resolve forward `^bbN` and `#fnN` targets, and returns `Unverified<HlModule>`.

---

## 9. Clean-Room Verification & Quality Tooling (`crates/tools/*`)

Rook enforces clean-room legality, 100% AST documentation coverage, 100% branch coverage, and LLVM-style `FileCheck` conformance mechanically via 7 pure-Rust crates under `crates/tools/`:

```mermaid
sequenceDiagram
    autonumber
    participant Dev as Developer / CI
    participant Qual as rook-quality (CLI)
    participant Doc as rook-doc-check (syn AST)
    participant Cargo as Cargo (fmt / deny / clippy / doc)
    participant Cov as llvm-cov + rook-cov-check
    participant Lit as rook-lit (FileCheck + rayon)
    participant CleanRoom as Clean-Room Producers (cran-harvest / spec-gen / oracle)

    Note over CleanRoom,Lit: Offline Test Synthesis & Permissive Ingestion (Zero GPL)
    CleanRoom->>Lit: Emit Apache-2.0 WITH LLVM-exception .R & .hlrir tests (+ third_party/NOTICE)

    Note over Dev,Cov: 6-Gate Local & CI Verification (cargo run -p rook-quality -- check-all)
    Dev->>Qual: Invoke check-all [workspace_root]
    Qual->>Doc: Gate 1: Verify line-1 SPDX & 100% AST doc coverage
    Doc-->>Qual: Checked file count (or ToolQualityGate violations)
    Qual->>Cargo: Gate 2: cargo fmt --all -- --check
    Qual->>Cargo: Gate 3: cargo deny check licenses bans sources
    Qual->>Cargo: Gate 4: cargo clippy --workspace --all-targets --all-features -- -D warnings
    Qual->>Cargo: Gate 5: RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --quiet
    Qual->>Cov: Gate 6: cargo +nightly llvm-cov --workspace --doctests --branch --json
    Cov->>Lit: Execute 85 crate tests, 153 conformance suites, & 3 .hlrir FileCheck suites
    Lit-->>Cov: All tests pass (100% offline, zero GNU R dependency)
    Cov-->>Qual: Assert covered == count (100.00% fn / line / region / branch)
    Qual-->>Dev: Exit 0 (rook-quality ok) or fail-fast RookError (Exit 1)
```

| Tool Crate | Targets | Internal Architecture & Guarantees |
| :--- | :---: | :--- |
| **`rook-quality`** | **Bin + Lib** | Fail-fast 6-gate runner using dependency-injected `StepExecutor` (`OsStepExecutor` in production, `StubExecutor` in tests), achieving 100% branch coverage even across `src/main.rs`. |
| **`rook-doc-check`** | Lib | Sorted recursive directory walk via hexagonal `DocFs` (`StdDocFs`) skipping `.git`/`target`; rejects leading UTF-8 BOMs (`\u{FEFF}`) and enforces line-1 SPDX headers on `.rs`, `.toml`, `.R`, `.hlrir`, `.rir`, `.spec`; parses `.rs` via `syn::parse_file` requiring `//!`, `///` on all modules/types/variants/fields/traits/consts/statics/callables, `# Arguments` with backticked parameter names, and `# Returns` + `# Errors` on non-`#[test]` `Result`/`RookResult` callables. |
| **`rook-cov-check`** | Lib | Parses `data[0].totals` from `cargo +nightly llvm-cov --workspace --all-features --doctests --branch --json`; rejects zero-function builds and enforces exact `covered == count` (`0` missed) on `functions`, `lines`, `regions`, and `branches`. |
| **`rook-lit`** | Lib | Pure-Rust cross-platform `InternalCrossPlatform` runner (`&&` chaining, quoted Windows paths with spaces & backslashes, token-level `%rook_fc1`/`%rook`/`%s`/`%t` expansion, built-ins, CRLF->LF normalization) + `ExternalShell` mode, `[[VAR:regex]]` captures, and `rayon` parallel sandboxing across Linux, macOS, and Windows MSVC. |
| **`rook-cran-harvest`** | Lib | Debian Control Format `DESCRIPTION` parser hard-blocking any license string containing `GPL` (including `LGPL`/`AGPL`), `GFDL`, or `\|` (dual-license expressions); accepts solely `MIT`, `Apache-2.0`, `BSD-2-Clause`, `BSD-3-Clause`, `CC0-1.0`; extracts `tree-sitter-r` corpora & base-R `testthat` assertions (filtering out `.Call`/`.C`/`.External`/`::`/`library`); idempotently updates [`third_party/NOTICE`](third_party/NOTICE). |
| **`rook-oracle`** | Lib | Deterministic `SplitMix64` R expression synthesizer + pluggable `OracleBackend` (`RscriptOracle` invokes `Rscript --vanilla -e ...` offline only during test authoring); freezes black-box `(typeof, dput)` or error observations into standalone `Apache-2.0 WITH LLVM-exception` `.R` `rook-lit` tests so CI never requires GNU R. |
| **`rook-spec-gen`** | Lib | Validates Room-1 `.spec` cards (`id`, `domain` in `1..=12`, `title`, `contract`, `case = name \| expr => expected`, e.g. [`specs/domain_03/na_real_payload.spec`](specs/domain_03/na_real_payload.spec)) and synthesizes deterministic `rook-lit` `.R` test files. |

---

## 10. Downstream Architecture: Bufferization, Runtime, Codegen, & Driver (Phases 7–10)

The diagram below depicts the downstream compilation and execution architecture extending `Verified<HlModule>` (`rook-hlrir`) through mid-level bufferization (`rook-rir`, Phase 7), clean-room runtime (`rook-rt`, Phase 8), MLIR/LLVM codegen (`rook-codegen`, Phase 9), and user/developer CLI drivers (`rook-driver`, Phase 10).

```mermaid
flowchart TD
    HlrirIn["Verified HlModule (rook-hlrir: !hlrir.tensor, hlrir.elemental, in_place=true)"] --> Bufferize

    subgraph Phase7["Phase 7: rook-rir (Flang FIR Equivalent)"]
        Bufferize["Bufferization: Value Tensors -> Explicit !rir.vec_box / !rir.seq_box / !rir.sexp"]
        VersionGuard["Multi-Version Loop Guard: unclassed and compatible length and no_na and unshadowed"]
        FastLoop["Fast Version: Unboxed Contiguous f64/i32 Loop (no_na invariant)"]
        SlowLoop["Slow Version: NA_real_ 1954 + NA_integer_ Overflow + Recycling Warnings + S3/S4 Dispatch"]
        CowOpt["Explicit rir.retain / rir.release / rir.ensure_unique + Borrow Elision"]

        Bufferize --> VersionGuard
        VersionGuard -->|"Guard True"| FastLoop
        VersionGuard -->|"Guard False"| SlowLoop
        FastLoop --> CowOpt
        SlowLoop --> CowOpt
    end

    subgraph Phase9["Phase 9: rook-codegen (Safe melior / MLIR + LLVM)"]
        MlirFast["MLIR Fast Dialects: linalg.generic / linalg.matmul / scf.for / arith / math / vector"]
        MlirSlow["MLIR Control & Runtime Dialects: scf.if / func.call / memref / llvm"]
        MlirOpt["MLIR Pipeline: Canonicalize -> CSE -> Linalg Fusion -> Tiling -> LICM -> Vectorize -> LLVM Dialect"]
        LlvmOut["LLVM Target Passes (-O0..-O3, NEON/AVX2): AOT .o/.s/Executable & ORC JIT Engine"]

        MlirFast --> MlirOpt
        MlirSlow --> MlirOpt
        MlirOpt --> LlvmOut
    end

    subgraph Phase8["Phase 8: rook-rt (Clean-Room #[repr(C)] Runtime)"]
        SexpAbi["#[repr(C)] Sexp & VecHeader + Saturating COW Refcount + Cycle Collector"]
        NaKernels["Cross-Arch NA_real_ (1954) & Checked i32 Kernels + Compact Ranges (1:n)"]
        DynRt["Environments, Promise Trampoline (Cycle Detection), Unwind-Safe Conditions, S3/S4"]
        Blas["Audited Platform BLAS/LAPACK (Accelerate / OpenBLAS)"]
    end

    CowOpt --> MlirFast
    CowOpt --> MlirSlow
    LlvmOut --> SexpAbi
    LlvmOut --> NaKernels
    LlvmOut --> DynRt
    LlvmOut --> Blas
```

### Downstream Phase Highlights

- **Phase 7 (`rook-rir`)** (`crates/rook-rir/`): Lowers whole-vector value-typed `HLRIR` (after `scalarize_small_vectors_in_module` SROA unrolls small constant-trip `hlrir.scf.for` loops and replaces non-escaping `c(...)` + `[` / `[<-` chains with scalar SSA values) into explicit memory descriptors (`!rir.vec_box<ElemTy, Rank>`, `!rir.sexp`, `!rir.seq_box`, `!rir.env_ref`, `!rir.promise_ref`, `!rir.closure_ref`), emits Flang-style contiguous-box **fast/slow loop versions** guarded by a single cheap loop-header check, and inserts/elides `rir.retain`, `rir.release`, and `rir.ensure_unique`.
- **Phase 8 (`rook-rt` & `rook-eval`)** (`crates/rook-rt/`, `crates/rook-eval/`):
  - **Escape-Analyzed `FastExecStack` & `EnvArena`/`PromiseArena` Mark-Sweep GC (`vm.rs`, `fast_plan.rs`)**: Non-escaping closures execute on a reusable contiguous slab (`FastExecStack`: `local_slots`, `virt_regs`, unboxed `f64_regs` / `i32_regs`, inline `SmallF64Slot`s, and `FastFrameRecord`s) via `FastRegOp::SelfCall`, `TailSelfCall`, and `UnboxedI32SelfProgram` (`fib(28L)` runs in `< 20 ms` and `< 10 MiB` RSS with zero `EnvSlot` allocations across `1M+` calls). Dynamic closures and promises use free-list arenas (`free_env_ids`, `free_promise_ids`), generational `ABA` handles (`EnvGenId`, `PromiseGenId`), `O(1)` ephemeral-frame recycling, and an iterative worklist mark-sweep collector (`Vm::collect_garbage`).
  - **Unboxed Scalar & Small-Vector `FastRegOp` SROA (`fast_plan.rs`)**: Typed `F64RegIdx(u16)` / `I32RegIdx(u16)` / `SmallVecSlotIdx(u16)` opcodes (`LoadConstF64`, `F64Arith`, `F64Fma`, `F64Math1`, `ForIntRange`, `ConstructSmallF64Vec`, `VecGetF64ByI32`, `VecSetF64ByI32InPlace`, `SmallF64AxpyLocal`), coupled Mandelbrot ping-pong SIMD recurrence fusion, and streaming masked count reductions (`sum(!is.na(v) & !is.nan(v) & v <= limit)`) eliminate per-iteration `RVal` tagging and `Rc<VecBox>` heap churn.
  - **IEEE-754 `u64` Radix `sort`/`order` & Open-Addressed Hash `match` (`rook-rt::radix`, `rook-rt::hash_index`)**: `NA`/`NaN`-partitioned 4-pass (`i32`) and 8-pass (`f64`) LSD radix sorting with trivial-byte pass skipping, `O(1)` `CompactSeq` `sort`/`order`/`match` formulas, `DenseIntMatchLut` range tables, and flat Fibonacci-hashed `IntFirstPosTable` / `DoubleFirstPosTable` / `StringFirstPosTable` (`match`, `%in%`, `unique`, `duplicated`, `anyDuplicated`, `tabulate`) preserving exact `NA_real_` (`1954`) vs `NaN` distinction.
  - **Hexagonal `LapackBackend` & Blocked `WY` Factorizations (`rook-rt::linalg`, `rook-eval::arrays`)**: Binds Apple `Accelerate` `CLAPACK` (`dgetrf_`, `dgetrs_`, `dgecon_`, `dpotrf_`, `dgeqrf_`, `dorgqr_`, `dsyevd_`, `dgesdd_` with automatic `dgesvd_` convergence fallback) and configurable `ExternalLapackProvider` (`OpenBLAS` / `oneMKL`), backed by `NB = 64` `DGEMM`-accelerated pure-Rust blocked LU, Cholesky, Compact-`WY` Householder `QR`, and Golub-Kahan `SVD` panels plus lazy compact `"qr"` S3 objects (`qr` only computes `dgeqrf` until `qr.Q` is requested).
  - **Portable `ROOKAOT\x02` `.rookb` Bundles & Clean-Room `.RookCall` C-ABI (`bundle.rs`, `bundle_plan.rs`, `ffi_bridge.rs`)**: String-pool-deduplicated, `ULEB128`/`SLEB128`-compressed bytecode bundles (`1.1–4.0 KiB`, embedding pre-compiled `CompiledClosurePlan`s and FNV-1a64 integrity hashes) alongside a clean-room `#[repr(C)]` foreign extension bridge (`rook_ffi_len`, `rook_ffi_dbl_ptr`, `rook_ffi_int_ptr`, `rook_ffi_alloc_dbl`, `rook_ffi_alloc_int`, `rook_ffi_set_error` — zero C `longjmp`).
- **Phase 9 (`rook-codegen`)** (`crates/rook-codegen/`): Lowers fast paths to MLIR (`linalg`/`scf`/`arith`/`math`/`vector`) and LLVM IR (`-O0`..`-O3`) with `no_na`-versioned `<4 x double>` / `<8 x double>` SIMD loops, compact `c"..."` `@ROOK_BUNDLE` string literals, and a `#[repr(C)]` `@ROOK_NATIVE_KERNELS` table (`NativeKernelDescriptor`, `KernelId`, `NativeKernelSig`) wired into `rook_driver_exec_bundle_with_kernels_c` so compiled `@rook_fn_*` machine-code kernels execute directly when `BaseGuardEpoch` and `S3DispatchEpoch` hold.
- **Phase 10 (`rook-driver` & `rook-bench`)**: Exposes the user-facing `rook` CLI (`build`, `build --portable <in.R> -o <out.rookb>`, `run <in.R|in.rookb>`, `exec-bundle`, `check`, `fmt`, `repl`, `--target`, `--target-cpu`, `--msvc-crt`, `--version`), developer `rook-fc1` stage emitter, and `rook-bench compare` (with `--enforce-o3-monotonicity`, `--max-rss-mib`, and `--require-faster-than-r` regression gates).

### 10.1 Windows `MSVC` Backend, `CallingConvAbi` Matrix, Fused `rook_driver.dll` AOT, & Cache-Blocked `DGEMM`

Rook provides first-class, zero-`vcvarsall.bat` native compilation and optimization on `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc`, and `arm64ec-pc-windows-msvc`:

| `CallingConvAbi` | Target Triples | `Sexp` / `F64KernelResult` (16 B) Return & Params | `AbiReleaseResult` / `CheckedI32Result` (8 B) | Vector & Unwind Conventions |
| :--- | :--- | :--- | :--- | :--- |
| **`Win64Msvc`** | `x86_64-pc-windows-msvc`, `arm64ec-pc-windows-msvc` | Hidden `sret(%rook.sexp)` pointer in `RCX`; 16 B params passed indirectly via `ptr align 8` | Single 64-bit integer register (`RAX`) | `XMM6`–`XMM15` non-volatile; 32 B shadow space; mandatory `uwtable` (`.pdata`/`.xdata` SEH) |
| **`Aapcs64`** | `aarch64-pc-windows-msvc`, `aarch64-apple-darwin`, `aarch64-unknown-linux-gnu` | Direct two-register aggregate in `X0`+`X1` (`X8` indirect result reg) | Single 64-bit register (`X0`) | 128-bit `NEON` (`v8`–`v15` low 64 bits callee-saved); `.pdata`/`.xdata` SEH on PE/COFF |
| **`SysVAmd64`** | `x86_64-unknown-linux-gnu`, `x86_64-apple-darwin` | Direct two-register aggregate in `RAX`+`RDX` | Single 64-bit register (`RAX`) | `XMM0`–`XMM15`/`YMM` volatile; `x86-64-v2`/`v3`/`v4` (`2`/`4`/`8`-lane `f64` SIMD) |
| **`WasmBasicCAbi`** | `wasm32-unknown-unknown`, `wasm32-wasip1`, `wasm32-wasip2`, `wasm64-unknown-unknown` | Hidden `sret(%rook.sexp)` linear-memory pointer; multi-field `>= 8 B` structs passed indirectly | Indirect `ptr` unless single-primitive `#[repr(transparent)]` | 128-bit `v128` (`f64x2`/`i32x4` + `f64x2.relaxed_madd`); zero-Asyncify `Result` unwinding; `return_call` tail recursion |

```mermaid
flowchart LR
    Probe["MsvcProbePort\n(vswhere.exe JSON + Env + Registry-Free FS)"] --> Sdk["MsvcSdkLayout\nVC\\Tools\\MSVC + Windows Kits\\10 (ucrt/um/shared)\nNumeric (major,minor,build,rev) SDK Sort"]
    Sdk --> Env["Synthesized INCLUDE & LIB\n(Works from Bare PowerShell / cmd / GUI)"]
    Env --> Driver{"Toolchain Selector\n(resolve_windows_toolchain)"}
    Driver -->|"clang / clang-cl + lld-link"| LldPe["Single-Step IR->PE\n-fuse-ld=lld /OPT:REF,ICF /BREPRO /CETCOMPAT"]
    Driver -->|"Visual Studio cl.exe + link.exe"| ClPe["cl.exe /O2 /Ob3 /GL /Gw /Gy /Zc:inline\n+ link.exe /LTCG /OPT:REF,ICF"]
    LldPe --> Exe["Fused PE .exe\nLoadLibraryExW(rook_driver.dll) -> 0-Spawn In-Process\n(Fallback: CreatePipe + CreateProcessA 64 KiB Chunked)"]
    ClPe --> Exe
```

- **Clean-Room Cache-Blocked `DGEMM` (`crates/rook-rt/src/linalg.rs`)**: On Windows `MSVC` and Linux hosts (where macOS `Accelerate` is absent), `clean_room_tiled_dgemm_finite` executes an L1/L2 cache-blocked (`MC = 96`, `KC = 256`, `NC = 128`), zero-transpose-clone `DGEMM` with a `4 x 4` `[f64; 4]` `f64::mul_add` (`vfmadd213pd` / `fmla`) register microkernel, alongside `ExternalCblasProvider` for dynamic `OpenBLAS` / Intel `oneMKL` / `BLIS` registration.

### 10.2 WebAssembly (`WASI` Preview 1/2 & Freestanding Browser/ESM `SIMD128`) Architecture

Rook treats WebAssembly as a first-class compilation and execution target across three tiers (`wasm32-wasip1`, `wasm32-wasip2` WIT Component Model via [`share/wit/rook.wit`](share/wit/rook.wit), and freestanding `wasm32-unknown-unknown` via [`crates/rook-wasm`](crates/rook-wasm) + [`share/wasm/`](share/wasm)):

1. **32/64-Bit Linear-Memory Layout Parity (`PointerWidth` & Fixed-Width `u64` ABI Headers)**:
   - `VecHeader` (`24 B`, `align(8)`), `NativeKernelDescriptor` (`40 B`, `align(8)`), and `FfiVecView` store all lengths, offsets, and function/data addresses in fixed-width `u64` fields (`data_addr: u64`, `fn_addr: u64`) rather than pointer-sized `usize`/`*const T`, guaranteeing identical struct offsets across 32-bit `wasm32`, 64-bit `wasm64`, and 64-bit native hosts.
2. **100% WebAssembly NaN-Canonicalization Immunity (`NA_real_` Payload `1954`)**:
   - WebAssembly hardware `f64.add`/`f64x2.add` instructions are permitted by the W3C spec to canonicalize quiet NaN payloads. Rook inspects raw `u64` NaN payload bits (`0x7ff8_0000_0000_07a2`) *prior* to executing floating-point arithmetic, routes `no_na`-proven vectors (`Simd128Kernels::prescan_f64_is_no_na`) through unguarded `f64x2` fast paths, and normalizes freshly generated domain NaNs via `canonicalize_fresh_nan_f64` — verified mechanically in CI under `wasmtime run -W nan-canonicalization=y`.
3. **Contracted vs. `Relaxed-SIMD` FMA & `Simd128Kernels` (`rook-rt::simd_wasm`, `rook-codegen::llvm_ir`)**:
   - Because baseline WebAssembly `SIMD128` lacks an IEEE-754 fused `fma` opcode (causing `@llvm.fma.v2f64` to lower to scalar `libm::fma` software calls!), `rook` emits `fmul contract <2 x double>` + `fadd contract <2 x double>` on baseline `simd128` and upgrades to `@llvm.fmuladd.v2f64` / `f64x2.relaxed_madd` (`0xFD 0x87 0x02`) when `+relaxed-simd` is enabled, powering an 8-accumulator `4 x 4` `f64x2` `DGEMM` microkernel and `O(N / 8)` `NA` prescanners.
4. **Pure-Rust Direct `.wasm`/`.wat` Encoder, Validator, & In-Browser Shared-Memory JIT (`rook-codegen::wasm_emit` & `wasm_lower`)**:
   - `TypedWasmModule<Unvalidated>::validate() -> RookResult<TypedWasmModule<Validated>>` enforces section ordering, index bounds, structured `block`/`loop`/`if` balance, and operand stack types before emitting W3C binary `\0asm\x01\0\0\0` or `.wat` text (`rook-fc1 --emit-wat`), enabling both zero-dependency `rook build --target wasm32-unknown-unknown` builds and in-browser `< 2 KiB` shared-`WebAssembly.Memory` kernel JIT compilation (`RookWasm.jitRunKernel`).
5. **Generational Handle Arena & Zero-Copy `TypedArray` Bridge (`crates/rook-wasm`, `share/wasm/rook.mjs`)**:
   - Host JavaScript/TypeScript callers never touch raw Rust pointers; sessions (`WasmSessionId`), buffers (`WasmBufferId`), and R values (`WasmValueId`) use 32-bit `NonZeroU32` handles packing `(12-bit generation, 20-bit slot index)`. `rook_wasm_bind_f64_vec` / `rook_wasm_val_f64_ptr` expose contiguous linear-memory slices directly to `Float64Array` / `Int32Array` with zero intermediate copies, paired with `MemoryVfs`, `HostClockState`, and `RookWorkerClient` off-main-thread RPC.

---

## 11. Cross-Cutting Invariants & Safety Guarantees

1. **Zero Panicking Paths**: Even internal compiler invariant violations return structured `RookError` values rather than panicking. Workspace lints in [`Cargo.toml`](Cargo.toml) deny `unwrap_used`, `expect_used`, `panic`, `panic_in_result_fn`, `unwrap_in_result`, `unreachable`, `todo`, `unimplemented`, `indexing_slicing`, `as_conversions`, lossy casts, `arithmetic_side_effects`, and `wildcard_enum_match_arm` across both library and test targets.
2. **Bit-Exact Deterministic Compilation**: Fixed-seed FNV-1a interning (`rook-source`), sorted directory traversal (`rook-doc-check`, `rook-lit`), portable `SplitMix64` fuzzing (`rook-unparser`, `rook-oracle`), explicit IEEE-754 bit serialization (`rook-ast`, `rook-hlrir`), and cross-arch `NA_real_` precedence normalization (`rook-core`) ensure byte-identical compilation artifacts and diagnostics across operating systems and CPU architectures.
3. **Bounded Memory & Stack Safety**: Configurable arena caps (`AstArena::with_max_nodes`, `SourceMap::with_limits`, `SymbolInterner::with_buckets_and_limit`) and explicit iterative worklists (e.g., `DemandWalker` in `rook-sema`) protect against hostile inputs and stack overflows.
4. **Audited `unsafe` Surface**: Pure compiler frontend/IR/tooling crates (`rook-error` through `rook-rir` and `crates/tools/*`) contain **zero `unsafe` code**. Narrow, audited `unsafe` blocks are restricted exclusively to `#[repr(C)]` C-ABI / `CBLAS` / `LAPACK` / `@rook_fn_*` FFI boundaries in `rook-rt`, `rook-eval`, `rook-codegen`, and `rook-driver`, with mandatory `# Safety` docs, `// SAFETY:` comments, and `unsafe_op_in_unsafe_fn = "deny"`.
5. **Mechanical Clean-Room & Operational Interlocks**: `deny.toml` enforces permissive-only dependencies and bans alternative error crates; `rook-doc-check` enforces line-1 SPDX headers and 100% AST documentation; `rook-cov-check` enforces exact 100.00% function/line/region/branch coverage; and `.git/hooks/pre-push` blocks accidental `git push` commands locally.
