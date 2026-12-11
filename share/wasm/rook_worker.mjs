// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
/**
 * @file Off-main-thread WebWorker / MessagePort RPC dispatcher and client for `rook-wasm`.
 */

import { RookWasmError } from "./rook.mjs";

/**
 * Attaches an asynchronous RPC dispatcher driving a persistent `RookSession` over a `MessagePort`.
 *
 * @param {import("./rook.mjs").RookWasm} rookWasm - Initialized `RookWasm` bridge.
 * @param {{ postMessage: (msg: unknown) => void, onmessage: ((ev: { data: unknown }) => void) | null }} port - Worker or `MessagePort` endpoint.
 * @returns {import("./rook.mjs").RookSession} Underlying worker `RookSession`.
 */
export function attachRookWorkerServer(rookWasm, port) {
  const session = rookWasm.createSession();
  port.onmessage = (event) => {
    const req = /** @type {{ id: number, cmd: string, payload?: Record<string, unknown> }} */ (event.data);
    try {
      let result = null;
      if (req.cmd === "eval") {
        const summary = session.eval(String(req.payload.code));
        session.freeValue(summary.valueId);
        result = {
          typeTag: summary.typeTag,
          length: summary.length,
          formatted: summary.formatted,
          stdout: summary.stdout,
        };
      } else if (req.cmd === "bind_f64") {
        session.bindFloat64Vector(
          String(req.payload.name),
          new Float64Array(/** @type {ArrayBufferLike} */ (req.payload.buffer)),
        );
        result = true;
      } else if (req.cmd === "format") {
        result = rookWasm.format(String(req.payload.code), Boolean(req.payload.lossless));
      } else if (req.cmd === "reset") {
        session.reset();
        result = true;
      } else if (req.cmd === "dispose") {
        session.dispose();
        result = true;
      } else {
        throw new RookWasmError(`unknown worker command '${req.cmd}'`, 3, "E0908");
      }
      port.postMessage({ id: req.id, ok: true, result });
    } catch (err) {
      const statusCode = err instanceof RookWasmError ? err.statusCode : 3;
      const diagnosticCode = err instanceof RookWasmError ? err.diagnosticCode : "E0909";
      const message = err instanceof Error ? err.message : String(err);
      port.postMessage({ id: req.id, ok: false, message, statusCode, diagnosticCode });
    }
  };
  return session;
}

/**
 * Promise-based client communicating with an `attachRookWorkerServer` endpoint off the UI main thread.
 */
export class RookWorkerClient {
  /**
   * Connects to a `Worker` or `MessagePort` endpoint.
   *
   * @param {{ postMessage: (msg: unknown, transfer?: Transferable[]) => void, onmessage: ((ev: { data: unknown }) => void) | null }} port - Client port.
   */
  constructor(port) {
    this.port = port;
    this.nextId = 1;
    /** @type {Map<number, { resolve: (v: unknown) => void, reject: (e: Error) => void }>} */
    this.pending = new Map();
    this.port.onmessage = (event) => {
      const msg = /** @type {{ id: number, ok: boolean, result?: unknown, message?: string, statusCode?: number, diagnosticCode?: string }} */ (event.data);
      const entry = this.pending.get(msg.id);
      if (entry !== undefined) {
        this.pending.delete(msg.id);
        if (msg.ok) {
          entry.resolve(msg.result);
        } else {
          entry.reject(new RookWasmError(msg.message, msg.statusCode, msg.diagnosticCode));
        }
      }
    };
  }

  /**
   * Sends a raw RPC command to the worker endpoint.
   *
   * @param {string} cmd - Command identifier (`"eval"`, `"bind_f64"`, `"format"`, `"reset"`, `"dispose"`).
   * @param {Record<string, unknown>} [payload] - Structured command payload.
   * @param {Transferable[]} [transfer] - Optional `Transferable` `ArrayBuffer` list.
   * @returns {Promise<unknown>} Resolved worker response payload.
   */
  request(cmd, payload = {}, transfer = []) {
    const id = this.nextId;
    this.nextId += 1;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.port.postMessage({ id, cmd, payload }, transfer);
    });
  }

  /**
   * Evaluates UTF-8 R source code inside the worker session.
   *
   * @param {string} code - UTF-8 R source code.
   * @returns {Promise<{ typeTag: number, length: number, formatted: string, stdout: string }>} Evaluation result.
   */
  eval(code) {
    return /** @type {Promise<{ typeTag: number, length: number, formatted: string, stdout: string }>} */ (
      this.request("eval", { code })
    );
  }

  /**
   * Transfers or shares a `Float64Array` into the worker's `.GlobalEnv` under `name`.
   *
   * @param {string} name - `.GlobalEnv` variable name.
   * @param {Float64Array} data - Numeric array (copied into a dedicated transferable `ArrayBuffer` when needed).
   * @param {boolean} [transferBuffer] - Transfer `data.buffer` zero-copy when `true`.
   * @returns {Promise<boolean>} `true` once bound.
   */
  bindFloat64Vector(name, data, transferBuffer = false) {
    if (transferBuffer) {
      return /** @type {Promise<boolean>} */ (
        this.request("bind_f64", { name, buffer: data.buffer }, [data.buffer])
      );
    }
    const copy = data.slice();
    return /** @type {Promise<boolean>} */ (
      this.request("bind_f64", { name, buffer: copy.buffer }, [copy.buffer])
    );
  }

  /**
   * Formats UTF-8 R source on the worker thread.
   *
   * @param {string} code - UTF-8 R source text.
   * @param {boolean} [lossless] - Trivia-preserving mode.
   * @returns {Promise<string>} Formatted R source.
   */
  format(code, lossless = false) {
    return /** @type {Promise<string>} */ (this.request("format", { code, lossless }));
  }

  /**
   * Resets the worker session's `.GlobalEnv`.
   *
   * @returns {Promise<boolean>} `true` once reset.
   */
  reset() {
    return /** @type {Promise<boolean>} */ (this.request("reset"));
  }

  /**
   * Disposes the worker session handle.
   *
   * @returns {Promise<boolean>} `true` once disposed.
   */
  dispose() {
    return /** @type {Promise<boolean>} */ (this.request("dispose"));
  }
}
