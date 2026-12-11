// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
/**
 * @file Zero-dependency WebAssembly SIMD128 ESM SDK for the `rook` R 4.x compiler and runtime.
 */

/**
 * Numeric status codes returned by `rook_wasm_*` C-ABI exports.
 */
export const WASM_STATUS = Object.freeze({
  OK: 0,
  INVALID_HANDLE: 1,
  SYNTAX_OR_SEMA_ERROR: 2,
  RUNTIME_ERROR: 3,
  CODEGEN_ERROR: 4,
  MEMORY_LIMIT_EXCEEDED: 5,
  INVALID_UTF8: 6,
  BUNDLE_CORRUPT: 7,
});

/**
 * Numeric R value type tags returned by `rook_wasm_val_type_tag`.
 */
export const WASM_VAL_TAG = Object.freeze({
  INVALID: 0,
  NULL: 1,
  LOGICAL: 2,
  INTEGER: 3,
  DOUBLE: 4,
  CHARACTER: 5,
  RAW: 6,
  COMPLEX: 7,
  COMPOSITE: 8,
});

/**
 * Minimal valid WebAssembly probe containing `v128.const` (`SIMD128`).
 */
const PROBE_SIMD128 = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x04, 0x01, 0x60, 0x00, 0x00,
  0x03, 0x02, 0x01, 0x00,
  0x0a, 0x17, 0x01, 0x15, 0x00, 0xfd, 0x0c,
  0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  0x1a, 0x0b,
]);

/**
 * Minimal valid WebAssembly probe containing `f64x2.relaxed_madd` (`Relaxed-SIMD`).
 */
const PROBE_RELAXED_SIMD = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7b,
  0x03, 0x02, 0x01, 0x00,
  0x0a, 0x0f, 0x01, 0x0d, 0x01, 0x01, 0x7b,
  0x20, 0x00, 0x20, 0x00, 0x20, 0x00, 0xfd, 0x87, 0x02, 0x0b,
]);

/**
 * Minimal valid WebAssembly probe containing `return_call 0` (`Tail-Call`).
 */
const PROBE_TAIL_CALL = new Uint8Array([
  0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
  0x01, 0x04, 0x01, 0x60, 0x00, 0x00,
  0x03, 0x02, 0x01, 0x00,
  0x0a, 0x06, 0x01, 0x04, 0x00, 0x12, 0x00, 0x0b,
]);

/**
 * Shared UTF-8 encoder instance.
 */
const TEXT_ENCODER = new TextEncoder();

/**
 * Shared UTF-8 decoder instance.
 */
const TEXT_DECODER = new TextDecoder("utf-8");

/**
 * Probes host WebAssembly engine support for `SIMD128`, `Relaxed-SIMD`, `Tail-Call`, and `SharedArrayBuffer`.
 *
 * @param {(bytes: Uint8Array) => boolean} [validator] - Bytecode validation function (defaults to `WebAssembly.validate`).
 * @param {boolean} [hasSharedBuffer] - Explicit `SharedArrayBuffer` availability override.
 * @returns {{ simd128: boolean, relaxedSimd: boolean, tailCall: boolean, threads: boolean }} Capability descriptor.
 */
export function detectWasmCapabilities(
  validator = WebAssembly.validate,
  hasSharedBuffer = typeof SharedArrayBuffer === "function",
) {
  return {
    simd128: Boolean(validator(PROBE_SIMD128)),
    relaxedSimd: Boolean(validator(PROBE_RELAXED_SIMD)),
    tailCall: Boolean(validator(PROBE_TAIL_CALL)),
    threads: Boolean(hasSharedBuffer),
  };
}

/**
 * Selects the optimal `.wasm` artifact filename for the detected host capabilities.
 *
 * @param {{ simd128: boolean, relaxedSimd: boolean, tailCall: boolean, threads: boolean }} caps - Detected capabilities.
 * @returns {string} Recommended `.wasm` artifact filename.
 */
export function selectOptimalWasmVariant(caps) {
  if (caps.relaxedSimd && caps.tailCall) {
    return "rook_wasm_relaxed_simd.wasm";
  }
  return "rook_wasm_simd128.wasm";
}

/**
 * Structured error thrown when a `rook-wasm` C-ABI operation returns a non-zero status code.
 */
export class RookWasmError extends Error {
  /**
   * Constructs a typed `RookWasmError`.
   *
   * @param {string} message - Rendered diagnostic message.
   * @param {number} statusCode - Numeric `WASM_STATUS` code.
   * @param {string} diagnosticCode - Stable `RookError` code (`"E0001"`..`"E0910"`).
   */
  constructor(message, statusCode, diagnosticCode) {
    super(message);
    this.name = "RookWasmError";
    this.statusCode = statusCode;
    this.diagnosticCode = diagnosticCode;
  }
}

/**
 * Low-level linear-memory bridge wrapping an instantiated `rook_wasm.wasm` export table.
 */
export class RookWasm {
  /**
   * Wraps a compiled WebAssembly instance exporting the `rook_wasm_*` ABI.
   *
   * @param {WebAssembly.Instance} instance - Instantiated `rook_wasm.wasm` module.
   */
  constructor(instance) {
    this.instance = instance;
    this.exports = instance.exports;
  }

  /**
   * Instantiates `RookWasm` from a `WebAssembly.Module`, `Uint8Array`, `ArrayBuffer`, or `Response`.
   *
   * @param {WebAssembly.Module | Uint8Array | ArrayBuffer | Response} source - Module bytes, compiled module, or fetch response.
   * @param {WebAssembly.Imports} [imports] - Optional host imports object.
   * @returns {Promise<RookWasm>} Initialized `RookWasm` bridge.
   */
  static async instantiate(source, imports = {}) {
    if (source instanceof WebAssembly.Module) {
      const inst = await WebAssembly.instantiate(source, imports);
      return new RookWasm(inst);
    }
    if (source instanceof Uint8Array || source instanceof ArrayBuffer) {
      const res = await WebAssembly.instantiate(source, imports);
      return new RookWasm(res.instance);
    }
    const streamed = await WebAssembly.instantiateStreaming(source, imports);
    return new RookWasm(streamed.instance);
  }

  /**
   * Returns the active linear-memory `ArrayBuffer`.
   *
   * @returns {ArrayBuffer} Current `WebAssembly.Memory` backing buffer.
   */
  memoryBuffer() {
    return this.exports.memory.buffer;
  }

  /**
   * Returns the C-ABI protocol version exported by `rook_wasm.wasm`.
   *
   * @returns {number} Protocol version (`1`).
   */
  abiVersion() {
    return this.exports.rook_wasm_abi_version() >>> 0;
  }

  /**
   * Allocates and populates a WASM buffer with `bytes`.
   *
   * @param {Uint8Array} bytes - Raw bytes to copy into WASM linear memory.
   * @param {number} [align] - Power-of-two alignment (`1` or `8`).
   * @returns {number} Non-zero `WasmBufferId`.
   */
  allocBytes(bytes, align = 1) {
    const id = this.exports.rook_wasm_buf_alloc(bytes.byteLength, align) >>> 0;
    if (id === 0) {
      throw new RookWasmError(
        "WebAssembly buffer allocation failed",
        WASM_STATUS.MEMORY_LIMIT_EXCEEDED,
        "E0906",
      );
    }
    if (bytes.byteLength > 0) {
      const ptr = this.exports.rook_wasm_buf_ptr(id) >>> 0;
      new Uint8Array(this.memoryBuffer(), ptr, bytes.byteLength).set(bytes);
    }
    return id;
  }

  /**
   * Encodes a UTF-8 string into a freshly allocated WASM buffer.
   *
   * @param {string} text - UTF-8 string.
   * @returns {number} Non-zero `WasmBufferId`.
   */
  allocString(text) {
    return this.allocBytes(TEXT_ENCODER.encode(text), 1);
  }

  /**
   * Allocates an 8-byte aligned scratch slot (`8` bytes) for `u32` / pointer out-parameters.
   *
   * @returns {{ slotBufId: number, slotPtr: number }} Scratch buffer ID and linear-memory byte offset.
   */
  allocOutSlot() {
    const slotBufId = this.allocBytes(new Uint8Array(8), 8);
    const slotPtr = this.exports.rook_wasm_buf_ptr(slotBufId) >>> 0;
    return { slotBufId, slotPtr };
  }

  /**
   * Reads a `u32` word at linear-memory `byteOffset`.
   *
   * @param {number} byteOffset - 4-byte aligned address in WASM linear memory.
   * @returns {number} Unsigned 32-bit integer value.
   */
  readU32At(byteOffset) {
    return new DataView(this.memoryBuffer()).getUint32(byteOffset, true);
  }

  /**
   * Copies out the bytes of `bufId` and immediately frees `bufId`.
   *
   * @param {number} bufId - Raw `WasmBufferId`.
   * @returns {Uint8Array} Copied byte array.
   */
  takeBufferBytes(bufId) {
    const len = this.exports.rook_wasm_buf_len(bufId) >>> 0;
    const ptr = this.exports.rook_wasm_buf_ptr(bufId) >>> 0;
    const copy = len === 0
      ? new Uint8Array(0)
      : new Uint8Array(this.memoryBuffer(), ptr, len).slice();
    this.exports.rook_wasm_buf_free(bufId);
    return copy;
  }

  /**
   * Decodes a UTF-8 string from `bufId` and immediately frees `bufId`.
   *
   * @param {number} bufId - Raw `WasmBufferId`.
   * @returns {string} Decoded UTF-8 string.
   */
  takeBufferString(bufId) {
    return TEXT_DECODER.decode(this.takeBufferBytes(bufId));
  }

  /**
   * Creates a fresh isolated `RookSession`.
   *
   * @returns {RookSession} Isolated R 4.x evaluation session.
   */
  createSession() {
    const sessId = this.exports.rook_wasm_session_new() >>> 0;
    return new RookSession(this, sessId);
  }

  /**
   * Compiles UTF-8 R source into a portable `.rookb` (`ROOKAOT\x02`) bytecode bundle.
   *
   * @param {string} code - UTF-8 R source text.
   * @param {number} [optLevel] - Optimization tier (`0..=3`, default `3`).
   * @returns {Uint8Array} Serialized `.rookb` bundle bytes.
   */
  compileBundle(code, optLevel = 3) {
    const srcId = this.allocString(code);
    const { slotBufId, slotPtr } = this.allocOutSlot();
    try {
      const st = this.exports.rook_wasm_compile_rookb(srcId, optLevel, slotPtr) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError("rookb compilation failed", st, "E0201");
      }
      return this.takeBufferBytes(this.readU32At(slotPtr));
    } finally {
      this.exports.rook_wasm_buf_free(srcId);
      this.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Compiles UTF-8 R source directly into a WebAssembly `SIMD128` / `Relaxed-SIMD` `.wasm` module.
   *
   * @param {string} code - UTF-8 R source text.
   * @param {number} [optLevel] - Optimization tier (`0..=3`, default `3`).
   * @param {boolean} [relaxedSimd] - Enable `+relaxed-simd,+tail-call` (`false` by default).
   * @returns {Uint8Array} Validated `.wasm` binary bytes (`\0asm\x01\0\0\0`).
   */
  compileKernelWasm(code, optLevel = 3, relaxedSimd = false) {
    const srcId = this.allocString(code);
    const { slotBufId, slotPtr } = this.allocOutSlot();
    try {
      const st = this.exports.rook_wasm_compile_kernel_wasm(
        srcId,
        optLevel,
        relaxedSimd ? 1 : 0,
        slotPtr,
      ) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError("WASM kernel compilation failed", st, "E0905");
      }
      return this.takeBufferBytes(this.readU32At(slotPtr));
    } finally {
      this.exports.rook_wasm_buf_free(srcId);
      this.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Compiles UTF-8 R source into an in-memory WebAssembly `SIMD128` module, instantiates it
   * sharing linear-memory host stubs, and invokes exported `exportName` with `args`.
   *
   * @param {string} code - UTF-8 R kernel source text.
   * @param {string} exportName - Exported function symbol (e.g. `"rook_fn_k"`).
   * @param {number[]} [args] - Numeric scalar/pointer arguments passed to the compiled export.
   * @returns {Promise<number>} Numeric scalar/handle return value from the compiled WASM kernel.
   */
  async jitRunKernel(code, exportName, args = []) {
    const wasmBytes = this.compileKernelWasm(code);
    const mod = await WebAssembly.compile(wasmBytes);
    /** @type {Record<string, WebAssembly.ImportValue>} */
    const envImports = { memory: this.exports.memory };
    for (const imp of WebAssembly.Module.imports(mod)) {
      envImports[imp.name] = () => 0;
    }
    const inst = await WebAssembly.instantiate(mod, { env: envImports });
    const fn = /** @type {(...xs: number[]) => number} */ (inst.exports[exportName]);
    if (typeof fn !== "function") {
      throw new RookWasmError(`missing JIT export '${exportName}'`, WASM_STATUS.CODEGEN_ERROR, "E0905");
    }
    return Number(fn(...args));
  }

  /**
   * Formats UTF-8 R source canonically (or losslessly when `lossless` is `true`).
   *
   * @param {string} code - UTF-8 R source text.
   * @param {boolean} [lossless] - Preserve trivia when `true`.
   * @returns {string} Formatted R source text.
   */
  format(code, lossless = false) {
    const srcId = this.allocString(code);
    const { slotBufId, slotPtr } = this.allocOutSlot();
    try {
      const st = this.exports.rook_wasm_format_utf8(srcId, lossless ? 1 : 0, slotPtr) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError("R source formatting failed", st, "E0201");
      }
      return this.takeBufferString(this.readU32At(slotPtr));
    } finally {
      this.exports.rook_wasm_buf_free(srcId);
      this.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Runs static lexical, syntax, scope, and semantic checks on `code`.
   *
   * @param {string} code - UTF-8 R source text.
   * @returns {boolean} `true` when `code` passes all static checks.
   */
  check(code) {
    const srcId = this.allocString(code);
    try {
      const st = this.exports.rook_wasm_check_utf8(srcId) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError("R static check failed", st, "E0301");
      }
      return true;
    } finally {
      this.exports.rook_wasm_buf_free(srcId);
    }
  }

  /**
   * Writes a virtual file into `MemoryVfs` so R scripts can load it via `source("...")`.
   *
   * @param {string} path - Virtual path.
   * @param {string | Uint8Array} content - File text or raw bytes.
   */
  vfsWrite(path, content) {
    const pathId = this.allocString(path);
    const bytes = typeof content === "string" ? TEXT_ENCODER.encode(content) : content;
    const dataId = this.allocBytes(bytes, 1);
    try {
      const st = this.exports.rook_wasm_vfs_write(pathId, dataId) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError("VFS write failed", st, "E0908");
      }
    } finally {
      this.exports.rook_wasm_buf_free(pathId);
      this.exports.rook_wasm_buf_free(dataId);
    }
  }

  /**
   * Reads a virtual file's raw bytes from `MemoryVfs`.
   *
   * @param {string} path - Virtual path.
   * @returns {Uint8Array} File contents.
   */
  vfsRead(path) {
    const pathId = this.allocString(path);
    const { slotBufId, slotPtr } = this.allocOutSlot();
    try {
      const st = this.exports.rook_wasm_vfs_read(pathId, slotPtr) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError(`VFS file not found: ${path}`, st, "E0908");
      }
      return this.takeBufferBytes(this.readU32At(slotPtr));
    } finally {
      this.exports.rook_wasm_buf_free(pathId);
      this.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Removes a virtual file from `MemoryVfs`.
   *
   * @param {string} path - Virtual path.
   */
  vfsRemove(path) {
    const pathId = this.allocString(path);
    try {
      const st = this.exports.rook_wasm_vfs_remove(pathId) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError(`VFS remove failed: ${path}`, st, "E0908");
      }
    } finally {
      this.exports.rook_wasm_buf_free(pathId);
    }
  }

  /**
   * Lists all mounted virtual file paths in `MemoryVfs`.
   *
   * @returns {string[]} Sorted virtual file paths.
   */
  vfsList() {
    const { slotBufId, slotPtr } = this.allocOutSlot();
    try {
      this.exports.rook_wasm_vfs_list(slotPtr);
      const raw = this.takeBufferString(this.readU32At(slotPtr));
      return raw.length === 0 ? [] : raw.split("\n");
    } finally {
      this.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Injects a monotonic host timestamp in microseconds.
   *
   * @param {bigint} micros - Monotonic microsecond timestamp as `BigInt`.
   */
  setClockMicros(micros) {
    this.exports.rook_wasm_set_clock_micros(micros);
  }

  /**
   * Reads and ticks the monotonic host clock in microseconds.
   *
   * @returns {bigint} Monotonic microsecond reading.
   */
  clockMicros() {
    return this.exports.rook_wasm_clock_micros();
  }
}

/**
 * Isolated R 4.x evaluation session owning `.GlobalEnv`, zero-copy vector views, and `stdout`.
 */
export class RookSession {
  /**
   * Wraps an allocated `WasmSessionId` handle.
   *
   * @param {RookWasm} bridge - Parent `RookWasm` bridge.
   * @param {number} sessionId - Non-zero `WasmSessionId`.
   */
  constructor(bridge, sessionId) {
    this.bridge = bridge;
    this.sessionId = sessionId;
    this.disposed = false;
  }

  /**
   * Builds a `RookWasmError` populated with `last_error_code` and `last_error_rendered`.
   *
   * @param {number} statusCode - Non-zero `WASM_STATUS` code.
   * @returns {RookWasmError} Structured diagnostic error.
   */
  readSessionError(statusCode) {
    const { slotBufId, slotPtr } = this.bridge.allocOutSlot();
    try {
      this.bridge.exports.rook_wasm_last_error_code(this.sessionId, slotPtr);
      const diagCode = this.bridge.takeBufferString(this.bridge.readU32At(slotPtr));
      this.bridge.exports.rook_wasm_last_error_rendered(this.sessionId, slotPtr);
      const rendered = this.bridge.takeBufferString(this.bridge.readU32At(slotPtr));
      return new RookWasmError(rendered, statusCode, diagCode);
    } finally {
      this.bridge.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Summarizes an evaluated `valueId` and drains captured `stdout`.
   *
   * @param {number} valueId - Raw `WasmValueId`.
   * @param {number} slotPtr - Scratch `u32` pointer in linear memory.
   * @returns {{ valueId: number, typeTag: number, length: number, formatted: string, stdout: string }} Evaluation result.
   */
  summarizeValue(valueId, slotPtr) {
    const ex = this.bridge.exports;
    const typeTag = ex.rook_wasm_val_type_tag(this.sessionId, valueId) >>> 0;
    const length = Number(ex.rook_wasm_val_len(this.sessionId, valueId));
    ex.rook_wasm_val_format_utf8(this.sessionId, valueId, slotPtr);
    const formatted = this.bridge.takeBufferString(this.bridge.readU32At(slotPtr));
    ex.rook_wasm_take_stdout(this.sessionId, slotPtr);
    const stdout = this.bridge.takeBufferString(this.bridge.readU32At(slotPtr));
    return { valueId, typeTag, length, formatted, stdout };
  }

  /**
   * Evaluates UTF-8 R source code inside this session's `.GlobalEnv`.
   *
   * @param {string} code - UTF-8 R source code.
   * @returns {{ valueId: number, typeTag: number, length: number, formatted: string, stdout: string }} Evaluation summary.
   */
  eval(code) {
    const srcId = this.bridge.allocString(code);
    const { slotBufId, slotPtr } = this.bridge.allocOutSlot();
    try {
      const st = this.bridge.exports.rook_wasm_eval_utf8(this.sessionId, srcId, slotPtr) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw this.readSessionError(st);
      }
      return this.summarizeValue(this.bridge.readU32At(slotPtr), slotPtr);
    } finally {
      this.bridge.exports.rook_wasm_buf_free(srcId);
      this.bridge.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Evaluates a pre-compiled `.rookb` (`ROOKAOT\x02`) binary bundle inside `.GlobalEnv`.
   *
   * @param {Uint8Array} rookbBytes - Serialized `.rookb` bundle bytes.
   * @returns {{ valueId: number, typeTag: number, length: number, formatted: string, stdout: string }} Evaluation summary.
   */
  evalBundle(rookbBytes) {
    const bId = this.bridge.allocBytes(rookbBytes, 1);
    const { slotBufId, slotPtr } = this.bridge.allocOutSlot();
    try {
      const st = this.bridge.exports.rook_wasm_eval_rookb(this.sessionId, bId, slotPtr) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw this.readSessionError(st);
      }
      return this.summarizeValue(this.bridge.readU32At(slotPtr), slotPtr);
    } finally {
      this.bridge.exports.rook_wasm_buf_free(bId);
      this.bridge.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Allocates an R `double` vector in `.GlobalEnv` and populates it zero-copy from `data`,
   * running the `SIMD128` `NA` verifier on finalize.
   *
   * @param {string} name - `.GlobalEnv` variable name.
   * @param {Float64Array} data - Source 64-bit float slice.
   */
  bindFloat64Vector(name, data) {
    const nameId = this.bridge.allocString(name);
    const { slotBufId, slotPtr } = this.bridge.allocOutSlot();
    try {
      const st = this.bridge.exports.rook_wasm_bind_f64_vec(
        this.sessionId,
        nameId,
        data.length,
        1,
        slotPtr,
      ) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError(`bindFloat64Vector('${name}') failed`, st, "E0906");
      }
      if (data.length > 0) {
        const writePtr = this.bridge.readU32At(slotPtr);
        new Float64Array(this.bridge.memoryBuffer(), writePtr, data.length).set(data);
      }
      this.bridge.exports.rook_wasm_finalize_f64_vec(this.sessionId, nameId);
    } finally {
      this.bridge.exports.rook_wasm_buf_free(nameId);
      this.bridge.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Allocates an R `integer` vector in `.GlobalEnv` and populates it zero-copy from `data`.
   *
   * @param {string} name - `.GlobalEnv` variable name.
   * @param {Int32Array} data - Source 32-bit signed integer slice.
   */
  bindInt32Vector(name, data) {
    const nameId = this.bridge.allocString(name);
    const { slotBufId, slotPtr } = this.bridge.allocOutSlot();
    try {
      const st = this.bridge.exports.rook_wasm_bind_i32_vec(
        this.sessionId,
        nameId,
        data.length,
        1,
        slotPtr,
      ) >>> 0;
      if (st !== WASM_STATUS.OK) {
        throw new RookWasmError(`bindInt32Vector('${name}') failed`, st, "E0906");
      }
      if (data.length > 0) {
        const writePtr = this.bridge.readU32At(slotPtr);
        new Int32Array(this.bridge.memoryBuffer(), writePtr, data.length).set(data);
      }
    } finally {
      this.bridge.exports.rook_wasm_buf_free(nameId);
      this.bridge.exports.rook_wasm_buf_free(slotBufId);
    }
  }

  /**
   * Returns a zero-copy `Float64Array` view over an evaluated R `double` vector in linear memory.
   *
   * @param {number} valueId - Evaluated `WasmValueId`.
   * @returns {Float64Array} Live zero-copy `Float64Array` subarray.
   */
  getFloat64View(valueId) {
    const ex = this.bridge.exports;
    const len = Number(ex.rook_wasm_val_len(this.sessionId, valueId));
    const ptr = ex.rook_wasm_val_f64_ptr(this.sessionId, valueId) >>> 0;
    if (ptr === 0) {
      throw new RookWasmError("value is not a non-empty R double vector", WASM_STATUS.INVALID_HANDLE, "E0907");
    }
    return new Float64Array(this.bridge.memoryBuffer(), ptr, len);
  }

  /**
   * Returns a zero-copy `Int32Array` view over an evaluated R `integer` vector in linear memory.
   *
   * @param {number} valueId - Evaluated `WasmValueId`.
   * @returns {Int32Array} Live zero-copy `Int32Array` subarray.
   */
  getInt32View(valueId) {
    const ex = this.bridge.exports;
    const len = Number(ex.rook_wasm_val_len(this.sessionId, valueId));
    const ptr = ex.rook_wasm_val_i32_ptr(this.sessionId, valueId) >>> 0;
    if (ptr === 0) {
      throw new RookWasmError("value is not a non-empty R integer vector", WASM_STATUS.INVALID_HANDLE, "E0907");
    }
    return new Int32Array(this.bridge.memoryBuffer(), ptr, len);
  }

  /**
   * Releases an evaluated `valueId` handle inside this session.
   *
   * @param {number} valueId - Raw `WasmValueId`.
   */
  freeValue(valueId) {
    const st = this.bridge.exports.rook_wasm_val_free(this.sessionId, valueId) >>> 0;
    if (st !== WASM_STATUS.OK) {
      throw new RookWasmError("invalid value handle", st, "E0907");
    }
  }

  /**
   * Returns the estimated live heap byte footprint of this session.
   *
   * @returns {bigint} Estimated heap usage in bytes.
   */
  heapBytes() {
    return this.bridge.exports.rook_wasm_session_heap_bytes(this.sessionId);
  }

  /**
   * Trims reusable scratch pools inside this session to minimize linear-memory resident pages.
   */
  trimMemory() {
    this.bridge.exports.rook_wasm_session_trim_memory(this.sessionId);
  }

  /**
   * Resets `.GlobalEnv` and frees all stored value handles in this session.
   */
  reset() {
    this.bridge.exports.rook_wasm_session_reset(this.sessionId);
  }

  /**
   * Frees this session handle idempotently.
   */
  dispose() {
    if (!this.disposed) {
      this.disposed = true;
      this.bridge.exports.rook_wasm_session_free(this.sessionId);
    }
  }

  /**
   * Explicit Resource Management (`using session = rook.createSession()`) disposal hook.
   */
  [Symbol.dispose]() {
    this.dispose();
  }
}
