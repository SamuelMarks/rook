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
