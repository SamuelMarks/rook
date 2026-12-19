// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
/**
 * @file Strict TypeScript declarations for `@rook-lang/wasm` (`rook.mjs` and `rook_worker.mjs`).
 */

/**
 * Numeric status codes returned by `rook_wasm_*` C-ABI exports.
 */
export declare const WASM_STATUS: Readonly<{
  OK: 0;
  INVALID_HANDLE: 1;
  SYNTAX_OR_SEMA_ERROR: 2;
  RUNTIME_ERROR: 3;
  CODEGEN_ERROR: 4;
  MEMORY_LIMIT_EXCEEDED: 5;
  INVALID_UTF8: 6;
  BUNDLE_CORRUPT: 7;
}>;

/**
 * Numeric R value type tags returned by `rook_wasm_val_type_tag`.
 */
export declare const WASM_VAL_TAG: Readonly<{
  INVALID: 0;
  NULL: 1;
  LOGICAL: 2;
  INTEGER: 3;
  DOUBLE: 4;
  CHARACTER: 5;
  RAW: 6;
  COMPLEX: 7;
  COMPOSITE: 8;
}>;

/**
 * Detected host WebAssembly ISA and shared-memory capabilities.
 */
export interface WasmCapabilities {
  /** `true` when 128-bit `SIMD128` (`v128`) opcodes validate. */
  readonly simd128: boolean;
  /** `true` when `Relaxed-SIMD` (`f64x2.relaxed_madd`) opcodes validate. */
  readonly relaxedSimd: boolean;
  /** `true` when `Tail-Call` (`return_call`) opcodes validate. */
  readonly tailCall: boolean;
  /** `true` when `SharedArrayBuffer` is available in the host realm. */
  readonly threads: boolean;
}

/**
 * Summary of an evaluated R expression in a `RookSession`.
 */
export interface RookEvalSummary {
  /** Non-zero `WasmValueId` handle (pass to `freeValue` or `getFloat64View`). */
  readonly valueId: number;
  /** Numeric `WASM_VAL_TAG` discriminant (`1..=8`). */
  readonly typeTag: number;
  /** Logical element count of the resulting R value. */
  readonly length: number;
  /** Canonically formatted R `print()` text of the value. */
  readonly formatted: string;
  /** Captured UTF-8 `stdout` emitted during evaluation. */
  readonly stdout: string;
}

/**
 * Evaluation summary returned over the `RookWorkerClient` RPC boundary.
 */
export interface RookWorkerEvalSummary {
  /** Numeric `WASM_VAL_TAG` discriminant (`1..=8`). */
  readonly typeTag: number;
  /** Logical element count. */
  readonly length: number;
  /** Canonically formatted R `print()` text. */
  readonly formatted: string;
  /** Captured UTF-8 `stdout`. */
  readonly stdout: string;
}

/**
 * Minimal `MessagePort` / `Worker` structural interface used by `RookWorkerClient`.
 */
export interface RookMessagePortLike {
  /**
   * Posts a structured-clone message to the peer endpoint.
   *
   * @param message - Structured-clone payload.
   * @param transfer - Optional transferable buffers.
   */
  postMessage(message: unknown, transfer?: Transferable[]): void;
  /** Handler invoked when a message arrives from the peer endpoint. */
  onmessage: ((event: { readonly data: unknown }) => void) | null;
}

/**
 * Probes host WebAssembly engine support for `SIMD128`, `Relaxed-SIMD`, `Tail-Call`, and `SharedArrayBuffer`.
 *
 * @param validator - Optional bytecode validation function (defaults to `WebAssembly.validate`).
 * @param hasSharedBuffer - Optional explicit `SharedArrayBuffer` availability flag.
 * @returns Detected `WasmCapabilities`.
 */
export declare function detectWasmCapabilities(
  validator?: (bytes: Uint8Array) => boolean,
  hasSharedBuffer?: boolean,
): WasmCapabilities;

/**
 * Selects the optimal `.wasm` artifact filename for `caps`.
 *
 * @param caps - Detected host `WasmCapabilities`.
 * @returns Recommended `.wasm` filename (`"rook_wasm_relaxed_simd.wasm"` or `"rook_wasm_simd128.wasm"`).
 */
export declare function selectOptimalWasmVariant(caps: WasmCapabilities): string;

/**
 * Structured error thrown when a `rook-wasm` C-ABI operation fails.
 */
export declare class RookWasmError extends Error {
  /** Numeric `WASM_STATUS` code (`1..=7`). */
  readonly statusCode: number;
  /** Stable `RookError` diagnostic code (`"E0001"`..`"E0910"`). */
  readonly diagnosticCode: string;

  /**
   * Constructs a `RookWasmError`.
   *
   * @param message - Multi-span rendered diagnostic message.
   * @param statusCode - Numeric `WASM_STATUS` code.
   * @param diagnosticCode - Stable `RookError` diagnostic code.
   */
  constructor(message: string, statusCode: number, diagnosticCode: string);
}

/**
 * Low-level linear-memory bridge wrapping an instantiated `rook_wasm.wasm` module.
 */
export declare class RookWasm {
  /** Underlying `WebAssembly.Instance`. */
  readonly instance: WebAssembly.Instance;
  /** Raw WebAssembly exports table. */
  readonly exports: WebAssembly.Exports;

  /**
   * Wraps an instantiated `rook_wasm.wasm` instance.
   *
   * @param instance - Instantiated WebAssembly module.
   */
  constructor(instance: WebAssembly.Instance);

  /**
   * Instantiates `RookWasm` from a `WebAssembly.Module`, `Uint8Array`, `ArrayBuffer`, or `Response`.
   *
   * @param source - Module bytes, compiled `WebAssembly.Module`, or streaming `Response`.
   * @param imports - Optional host imports object.
   * @returns Initialized `RookWasm` bridge.
   */
  static instantiate(
    source: WebAssembly.Module | Uint8Array | ArrayBuffer | Response,
    imports?: WebAssembly.Imports,
  ): Promise<RookWasm>;

  /**
   * Returns the active linear-memory `ArrayBuffer`.
   *
   * @returns Current `WebAssembly.Memory` backing buffer.
   */
  memoryBuffer(): ArrayBuffer;

  /**
   * Returns the exported `rook_wasm` C-ABI protocol version.
   *
   * @returns Protocol version (`1`).
   */
  abiVersion(): number;

  /**
   * Creates a fresh isolated `RookSession`.
   *
   * @returns Isolated R 4.x evaluation session.
   */
  createSession(): RookSession;

  /**
   * Compiles UTF-8 R source into a portable `.rookb` (`ROOKAOT\x02`) bytecode bundle.
   *
   * @param code - UTF-8 R source text.
   * @param optLevel - Optimization tier (`0..=3`, default `3`).
   * @returns Serialized `.rookb` bundle bytes.
   */
  compileBundle(code: string, optLevel?: number): Uint8Array;

  /**
   * Compiles UTF-8 R source directly into a WebAssembly `SIMD128` / `Relaxed-SIMD` `.wasm` module.
   *
   * @param code - UTF-8 R source text.
   * @param optLevel - Optimization tier (`0..=3`, default `3`).
   * @param relaxedSimd - Enable `+relaxed-simd,+tail-call`.
   * @returns Validated `.wasm` binary bytes.
   */
  compileKernelWasm(code: string, optLevel?: number, relaxedSimd?: boolean): Uint8Array;

  /**
   * Compiles UTF-8 R source into an in-memory WebAssembly `SIMD128` module, instantiates it,
   * and invokes exported `exportName` with `args`.
   *
   * @param code - UTF-8 R kernel source text.
   * @param exportName - Exported WebAssembly function symbol (e.g. `"rook_fn_k"`).
   * @param args - Optional numeric arguments passed to the compiled export.
   * @returns Numeric scalar/handle return value from the compiled WASM kernel.
   */
  jitRunKernel(code: string, exportName: string, args?: readonly number[]): Promise<number>;

  /**
   * Formats UTF-8 R source canonically (or losslessly when `lossless` is `true`).
   *
   * @param code - UTF-8 R source text.
   * @param lossless - Trivia-preserving mode.
   * @returns Formatted R source text.
   */
  format(code: string, lossless?: boolean): string;

  /**
   * Runs static lexical, syntax, scope, and semantic checks on `code`.
   *
   * @param code - UTF-8 R source text.
   * @returns `true` when `code` is statically valid.
   */
  check(code: string): boolean;

  /**
   * Writes a virtual file into `MemoryVfs`.
   *
   * @param path - Virtual file path.
   * @param content - UTF-8 string or raw bytes.
   */
  vfsWrite(path: string, content: string | Uint8Array): void;

  /**
   * Reads a virtual file from `MemoryVfs`.
   *
   * @param path - Virtual file path.
   * @returns Raw file bytes.
   */
  vfsRead(path: string): Uint8Array;

  /**
   * Removes a virtual file from `MemoryVfs`.
   *
   * @param path - Virtual file path.
   */
  vfsRemove(path: string): void;

  /**
   * Lists all mounted virtual file paths in `MemoryVfs`.
   *
   * @returns Sorted virtual file paths.
   */
  vfsList(): string[];

  /**
   * Injects a monotonic host timestamp in microseconds.
   *
   * @param micros - Monotonic microsecond timestamp.
   */
  setClockMicros(micros: bigint): void;

  /**
   * Reads and ticks the monotonic host clock in microseconds.
   *
   * @returns Monotonic microsecond reading.
   */
  clockMicros(): bigint;

  /**
   * Returns the exported `passglass_*` showcase C-ABI protocol version.
   *
   * @returns Showcase ABI protocol version (`1`).
   */
  passglassAbiVersion(): number;

  /**
   * Compiles R source code through all `rook` IR, WebAssembly `SIMD128`, and native assembly stages.
   *
   * @param request - Showcase compile request options.
   * @returns Correlated multi-stage compilation artifacts.
   */
  passglassCompile(request: PassglassCompileRequest): PassglassCompileResponse;

  /**
   * Executes R source code in a fuel-bounded `RSession` returning `stdout` and `.GlobalEnv` summaries.
   *
   * @param request - Showcase run request options.
   * @returns Fuel-bounded execution summary.
   */
  passglassRun(request: PassglassRunRequest): PassglassRunResponse;

  /**
   * Executes a non-blocking checkpointing step-debugger command (`Start`, `StepInto`, `StepOver`, `StepOut`, `StepBack`, `Continue`, `SyncBreakpoints`, `Dispose`).
   *
   * @param request - Step-debugger command payload.
   * @returns Updated debugger snapshot.
   */
  passglassDebug(request: PassglassDebugRequest): PassglassDebugResponse;
}

/**
 * Isolated R 4.x evaluation session owning `.GlobalEnv`, zero-copy vector views, and `stdout`.
 */
export declare class RookSession {
  /** Parent `RookWasm` bridge. */
  readonly bridge: RookWasm;
  /** Raw `WasmSessionId` handle. */
  readonly sessionId: number;

  /**
   * Wraps an allocated `sessionId` on `bridge`.
   *
   * @param bridge - Parent `RookWasm` bridge.
   * @param sessionId - Non-zero `WasmSessionId`.
   */
  constructor(bridge: RookWasm, sessionId: number);

  /**
   * Evaluates UTF-8 R source code inside `.GlobalEnv`.
   *
   * @param code - UTF-8 R source code.
   * @returns `RookEvalSummary`.
   */
  eval(code: string): RookEvalSummary;

  /**
   * Evaluates a pre-compiled `.rookb` (`ROOKAOT\x02`) binary bundle inside `.GlobalEnv`.
   *
   * @param rookbBytes - Serialized `.rookb` bundle bytes.
   * @returns `RookEvalSummary`.
   */
  evalBundle(rookbBytes: Uint8Array): RookEvalSummary;

  /**
   * Allocates an R `double` vector in `.GlobalEnv` and populates it zero-copy from `data`.
   *
   * @param name - `.GlobalEnv` variable name.
   * @param data - Source `Float64Array`.
   */
  bindFloat64Vector(name: string, data: Float64Array): void;

  /**
   * Allocates an R `integer` vector in `.GlobalEnv` and populates it zero-copy from `data`.
   *
   * @param name - `.GlobalEnv` variable name.
   * @param data - Source `Int32Array`.
   */
  bindInt32Vector(name: string, data: Int32Array): void;

  /**
   * Returns a zero-copy `Float64Array` view over an evaluated R `double` vector.
   *
   * @param valueId - Evaluated `WasmValueId`.
   * @returns Live zero-copy `Float64Array` subarray.
   */
  getFloat64View(valueId: number): Float64Array;

  /**
   * Returns a zero-copy `Int32Array` view over an evaluated R `integer` vector.
   *
   * @param valueId - Evaluated `WasmValueId`.
   * @returns Live zero-copy `Int32Array` subarray.
   */
  getInt32View(valueId: number): Int32Array;

  /**
   * Releases an evaluated `valueId` handle inside this session.
   *
   * @param valueId - Raw `WasmValueId`.
   */
  freeValue(valueId: number): void;

  /**
   * Drains the latest binary `RKCV\x01` Canvas2D scene command stream produced by `wasmCanvasDevice()`.
   *
   * @returns Raw `RKCV\x01` frame packet (`empty` when no canvas device frames exist).
   */
  takeCanvasStream(): Uint8Array;

  /**
   * Returns the estimated live heap byte footprint of this session.
   *
   * @returns Estimated heap usage in bytes.
   */
  heapBytes(): bigint;

  /**
   * Trims reusable scratch pools inside this session.
   */
  trimMemory(): void;

  /**
   * Resets `.GlobalEnv` and frees all stored value handles.
   */
  reset(): void;

  /**
   * Frees this session handle idempotently.
   */
  dispose(): void;

  /**
   * Explicit Resource Management (`Symbol.dispose`) hook.
   */
  [Symbol.dispose](): void;
}

/**
 * Attaches an asynchronous RPC dispatcher driving a persistent `RookSession` over `port`.
 *
 * @param rookWasm - Initialized `RookWasm` bridge.
 * @param port - Worker or `MessagePort` endpoint.
 * @returns Underlying worker `RookSession`.
 */
export declare function attachRookWorkerServer(
  rookWasm: RookWasm,
  port: RookMessagePortLike,
): RookSession;

/**
 * Promise-based client communicating with an `attachRookWorkerServer` endpoint off the UI main thread.
 */
export declare class RookWorkerClient {
  /**
   * Connects to a `Worker` or `MessagePort` endpoint.
   *
   * @param port - Client port.
   */
  constructor(port: RookMessagePortLike);

  /**
   * Sends a raw RPC command to the worker endpoint.
   *
   * @param cmd - Command identifier.
   * @param payload - Command payload object.
   * @param transfer - Optional `Transferable` array.
   * @returns Resolved worker response.
   */
  request(
    cmd: string,
    payload?: Record<string, unknown>,
    transfer?: Transferable[],
  ): Promise<unknown>;

  /**
   * Evaluates UTF-8 R source code inside the worker session.
   *
   * @param code - UTF-8 R source code.
   * @returns Evaluation summary.
   */
  eval(code: string): Promise<RookWorkerEvalSummary>;

  /**
   * Transfers or copies a `Float64Array` into the worker's `.GlobalEnv`.
   *
   * @param name - `.GlobalEnv` variable name.
   * @param data - Numeric `Float64Array`.
   * @param transferBuffer - Transfer `data.buffer` zero-copy when `true`.
   * @returns `true` once bound.
   */
  bindFloat64Vector(
    name: string,
    data: Float64Array,
    transferBuffer?: boolean,
  ): Promise<boolean>;

  /**
   * Formats UTF-8 R source on the worker thread.
   *
   * @param code - UTF-8 R source text.
   * @param lossless - Trivia-preserving mode.
   * @returns Formatted R source.
   */
  format(code: string, lossless?: boolean): Promise<string>;

  /**
   * Resets the worker session's `.GlobalEnv`.
   *
   * @returns `true` once reset.
   */
  reset(): Promise<boolean>;

  /**
   * Disposes the worker session handle.
   *
   * @returns `true` once disposed.
   */
  dispose(): Promise<boolean>;
}

/**
 * Decoded frame summary returned by `replayCanvasStream`.
 */
export interface RookCanvasFrameSummary {
  /** Frame width in `PostScript` points. */
  readonly widthPt: number;
  /** Frame height in `PostScript` points. */
  readonly heightPt: number;
  /** Number of replayed `RKCV\x01` drawing commands. */
  readonly commandCount: number;
}

/**
 * Replays a binary `RKCV\x01` scene stream emitted by `wasmCanvasDevice()` onto an HTML5
 * `<canvas>` / `OffscreenCanvas` 2D rendering context.
 *
 * @param packetBytes - Binary `RKCV\x01` frame returned by `session.takeCanvasStream()`.
 * @param ctx2d - Target 2D rendering context.
 * @returns Decoded `RookCanvasFrameSummary`.
 */
export declare function replayCanvasStream(
  packetBytes: Uint8Array,
  ctx2d: unknown,
): RookCanvasFrameSummary;

/**
 * Supported R 4.x target language standard identifiers (`R 4.0` through `R 4.6`).
 */
export type RLanguageStandard = "r4.0" | "r4.1" | "r4.2" | "r4.3" | "r4.4" | "r4.5" | "r4.6";

/**
 * Inclusive 1-based line interval in a lowered IR or assembly listing.
 */
export interface PassglassLineRange {
  /** Inclusive 1-based starting output line. */
  readonly startLine: number;
  /** Inclusive 1-based ending output line. */
  readonly endLine: number;
}

/**
 * Correlated output line spans across `MLIR`, `LLVM IR`, `WAT`, `x86_64`, and `AArch64` for one R source line.
 */
export interface PassglassLineCorrelation {
  /** One-based R source line number. */
  readonly sourceLine: number;
  /** Primary `MLIR` line range or `null`. */
  readonly mlirRange: PassglassLineRange | null;
  /** Primary `LLVM IR` line range or `null`. */
  readonly llvmRange: PassglassLineRange | null;
  /** Primary `.wat` line range or `null`. */
  readonly watRange: PassglassLineRange | null;
  /** Primary `x86_64` assembly line range or `null`. */
  readonly asmRange: PassglassLineRange | null;
  /** Primary `x86_64` assembly line range or `null`. */
  readonly x86_64AsmRange: PassglassLineRange | null;
  /** Primary `AArch64` assembly line range or `null`. */
  readonly aarch64AsmRange: PassglassLineRange | null;
  /** All correlated `MLIR` line ranges. */
  readonly mlirRanges: readonly PassglassLineRange[];
  /** All correlated `LLVM IR` line ranges. */
  readonly llvmRanges: readonly PassglassLineRange[];
  /** All correlated `.wat` line ranges. */
  readonly watRanges: readonly PassglassLineRange[];
  /** All correlated `x86_64` assembly line ranges. */
  readonly x86_64AsmRanges: readonly PassglassLineRange[];
  /** All correlated `AArch64` assembly line ranges. */
  readonly aarch64AsmRanges: readonly PassglassLineRange[];
}

/**
 * Static R 4.6 best-practice advisory returned by `passglassCompile`.
 */
export interface PassglassLintItem {
  /** Canonical R 4.6 lint rule identifier. */
  readonly rule: string;
  /** One-based source line number. */
  readonly line: number;
  /** One-based UTF-8 column number. */
  readonly col: number;
  /** Actionable advisory message. */
  readonly message: string;
}

/**
 * Request payload accepted by `RookWasm.passglassCompile`.
 */
export interface PassglassCompileRequest {
  /** UTF-8 R source text. */
  readonly source: string;
  /** Optional display filename attached to source locations. */
  readonly filename?: string;
  /** Optional target R 4.x standard (`"r4.0"`..`"r4.6"`). */
  readonly std?: RLanguageStandard;
  /** Optional optimization tier (`0..=3` or `"O0"`..`"O3"`). */
  readonly optLevel?: number | "O0" | "O1" | "O2" | "O3";
  /** Promote R 4.6 lints to hard errors under `"r4.6"`. */
  readonly strictR46?: boolean;
}

/**
 * Multi-stage correlated compiler output returned by `RookWasm.passglassCompile`.
 */
export interface PassglassCompileResponse {
  /** Always `true` on successful compilation. */
  readonly ok: true;
  /** Numeric `WASM_STATUS.OK` (`0`). */
  readonly statusCode: 0;
  /** Active R 4.x target standard token. */
  readonly std: RLanguageStandard;
  /** Active optimization tier label. */
  readonly optLevel: "O0" | "O1" | "O2" | "O3";
  /** Canonically formatted R source. */
  readonly formatted: string;
  /** S-expression AST dump. */
  readonly ast: string;
  /** Lexical scope, purity, and lattice summary. */
  readonly sema: string;
  /** Static R 4.6 best-practice advisories. */
  readonly lints: readonly PassglassLintItem[];
  /** Optimized High-Level R IR text. */
  readonly hlrir: string;
  /** Bufferized Low-Level R IR text. */
  readonly rir: string;
  /** Correlated `MLIR` module text. */
  readonly mlir: string;
  /** Correlated `LLVM IR` module text. */
  readonly llvmIr: string;
  /** Correlated WebAssembly `SIMD128` `.wat` text. */
  readonly wat: string;
  /** Encoded `.wasm` binary size in bytes. */
  readonly wasmSizeBytes: number;
  /** Pure-Rust `x86_64` (`SysV` AVX2/FMA) assembly preview. */
  readonly x86_64Asm: string;
  /** Pure-Rust `AArch64` (`AAPCS64` NEON) assembly preview. */
  readonly aarch64Asm: string;
  /** Sorted 1-based source-line correlation table. */
  readonly lineCorrelations: readonly PassglassLineCorrelation[];
}

/**
 * Summary of an R binding in `.GlobalEnv` or an active closure frame.
 */
export interface PassglassBindingSummary {
  /** Variable symbol name. */
  readonly name: string;
  /** R type/class tag (`"logical"`, `"integer"`, `"double"`, `"character"`, `"data.frame"`, `"closure"`, etc.). */
  readonly typeTag: string;
  /** Logical element count. */
  readonly length: number;
  /** Optional matrix/array/`data.frame` dimensions. */
  readonly dims: readonly number[] | null;
  /** Copy-On-Modify (`COW`) reference-count summary. */
  readonly cowSummary: string;
  /** Compact formatted value preview. */
  readonly preview: string;
}

/**
 * Active call-stack frame captured during debugging or unhandled runtime errors.
 */
export interface PassglassTracebackFrame {
  /** Deparsed call expression. */
  readonly call: string;
  /** Individual deparsed call lines. */
  readonly callLines: readonly string[];
  /** Normalized `"file:line"` source coordinate or `null`. */
  readonly srcref: string | null;
  /** Source filename or `null`. */
  readonly file: string | null;
  /** One-based source line number or `null`. */
  readonly line: number | null;
}

/**
 * Request payload accepted by `RookWasm.passglassRun`.
 */
export interface PassglassRunRequest {
  /** UTF-8 R source text. */
  readonly source: string;
  /** Optional display filename. */
  readonly filename?: string;
  /** Optional target R 4.x standard (`"r4.0"`..`"r4.6"`). */
  readonly std?: RLanguageStandard;
  /** Optional execution fuel budget (`1..=5_000_000`). */
  readonly fuel?: number;
}

/**
 * Execution summary returned by `RookWasm.passglassRun`.
 */
export interface PassglassRunResponse {
  /** Always `true` on clean or fuel-bounded completion. */
  readonly ok: true;
  /** Numeric `WASM_STATUS.OK` (`0`). */
  readonly statusCode: 0;
  /** Active R 4.x target standard token. */
  readonly std: RLanguageStandard;
  /** `true` when halted cleanly due to fuel exhaustion. */
  readonly fuelExhausted: boolean;
  /** Optional 1-based source line where fuel expired. */
  readonly sourceLine?: number | null;
  /** Captured UTF-8 `stdout`. */
  readonly stdout: string;
  /** Formatted final top-level R value. */
  readonly value: string;
  /** Total Copy-On-Modify (`COW`) vector clones observed. */
  readonly cowCopies: number;
  /** User bindings in `.GlobalEnv`. */
  readonly globalBindings: readonly PassglassBindingSummary[];
  /** Call stack at fuel exhaustion (empty on normal completion). */
  readonly callStack: readonly PassglassTracebackFrame[];
}

/**
 * Supported step-debugger commands accepted by `RookWasm.passglassDebug`.
 */
export type PassglassDebugCommand =
  | "Start"
  | "Continue"
  | "StepInto"
  | "StepOver"
  | "StepOut"
  | "StepBack"
  | "SyncBreakpoints"
  | "Dispose";

/**
 * Request payload accepted by `RookWasm.passglassDebug`.
 */
export interface PassglassDebugRequest {
  /** Debugger command action. */
  readonly command: PassglassDebugCommand;
  /** Generational debug session handle (required for all commands except `"Start"`). */
  readonly sessionId?: number;
  /** UTF-8 R source code (required for `"Start"`). */
  readonly source?: string;
  /** Optional display filename for `"Start"`. */
  readonly filename?: string;
  /** Optional target R 4.x standard for `"Start"`. */
  readonly std?: RLanguageStandard;
  /** Optional optimization tier for `"Start"` IR highlight correlations. */
  readonly optLevel?: number | "O0" | "O1" | "O2" | "O3";
  /** Optional 1-based source line breakpoints. */
  readonly breakpoints?: readonly number[];
  /** Optional statement/loop fuel budget for this step. */
  readonly fuel?: number;
}

/**
 * Debugger state snapshot returned by `RookWasm.passglassDebug`.
 */
export interface PassglassDebugResponse {
  /** Always `true` when the command succeeded. */
  readonly ok: true;
  /** Numeric `WASM_STATUS.OK` (`0`). */
  readonly statusCode: 0;
  /** Generational `WasmDebugSessionId` handle. */
  readonly sessionId: number;
  /** Active session lifecycle state. */
  readonly state: "paused" | "completed" | "fuel_exhausted" | "disposed";
  /** `true` once all top-level statements have finished. */
  readonly completed?: boolean;
  /** `true` when the step stopped because fuel expired. */
  readonly fuelExhausted?: boolean;
  /** Zero-based monotonic statement ordinal. */
  readonly stepOrdinal?: number;
  /** `true` when `"StepBack"` can rewind to an earlier statement ordinal. */
  readonly canStepBack?: boolean;
  /** Active source filename. */
  readonly sourceFile?: string;
  /** Active 1-based source line number (`null` when completed). */
  readonly sourceLine?: number | null;
  /** Sorted 1-based line breakpoints. */
  readonly breakpoints?: readonly number[];
  /** Local variable bindings in the innermost active closure/method frame. */
  readonly frameBindings?: readonly PassglassBindingSummary[];
  /** User variable bindings in `.GlobalEnv`. */
  readonly globalBindings?: readonly PassglassBindingSummary[];
  /** Active call-stack frames with `"file:line"` `srcref` coordinates. */
  readonly callStack?: readonly PassglassTracebackFrame[];
  /** Incremental UTF-8 `stdout` emitted during this step. */
  readonly stdoutDelta?: string;
  /** Cumulative UTF-8 `stdout` up to the current step ordinal. */
  readonly stdoutTotal?: string;
  /** Formatted value of the most recently completed top-level statement. */
  readonly lastValue?: string;
  /** Cumulative Copy-On-Modify (`COW`) clone count. */
  readonly cowCopies?: number;
  /** Correlated IR and native assembly highlight ranges for `sourceLine`. */
  readonly highlight?: PassglassLineCorrelation | null;
}
