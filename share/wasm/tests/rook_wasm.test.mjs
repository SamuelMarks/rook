// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
/**
 * @file 100%-V8-branch-covered Node.js test suite for `share/wasm/rook.mjs` and `share/wasm/rook_worker.mjs`.
 */

import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  RookSession,
  RookWasm,
  RookWasmError,
  WASM_STATUS,
  WASM_VAL_TAG,
  detectWasmCapabilities,
  replayCanvasStream,
  selectOptimalWasmVariant,
} from "../rook.mjs";
import { RookWorkerClient, attachRookWorkerServer } from "../rook_worker.mjs";

/**
 * Resolves the compiled `rook_wasm.wasm` binary path from `ROOK_WASM_BINARY` or Cargo target directories.
 *
 * @returns {string} Absolute filesystem path to `rook_wasm.wasm`.
 */
function resolveRookWasmPath() {
  if (process.env.ROOK_WASM_BINARY && fs.existsSync(process.env.ROOK_WASM_BINARY)) {
    return process.env.ROOK_WASM_BINARY;
  }
  const here = path.dirname(fileURLToPath(import.meta.url));
  const repoRoot = path.resolve(here, "../../..");
  const candidates = [
    path.join(repoRoot, "target/wasm32-unknown-unknown/release/rook_wasm.wasm"),
    path.join(repoRoot, "target/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm"),
    path.join(repoRoot, "target/wasm32-unknown-unknown/wasm-size/rook_wasm.wasm"),
    "/Users/samuel/repos/shared-cargo-target/global-target/wasm32-unknown-unknown/release/rook_wasm.wasm",
    "/Users/samuel/repos/shared-cargo-target/global-target/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm",
    "/Users/samuel/repos/shared-cargo-target/global-target/wasm32-unknown-unknown/wasm-size/rook_wasm.wasm",
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(`rook_wasm.wasm not found; build with: cargo build -p rook-wasm --target wasm32-unknown-unknown --release`);
}

/**
 * Creates a deterministic in-memory duplex `MessagePort` pair for synchronous/Promise RPC testing.
 *
 * @returns {{ clientPort: { postMessage: (msg: unknown) => void, onmessage: ((ev: { data: unknown }) => void) | null }, serverPort: { postMessage: (msg: unknown) => void, onmessage: ((ev: { data: unknown }) => void) | null } }} Paired ports.
 */
function createInMemoryPortPair() {
  const clientPort = {
    onmessage: null,
    /**
     * Delivers `msg` to `serverPort.onmessage`.
     *
     * @param {unknown} msg - Structured message payload.
     */
    postMessage(msg) {
      if (serverPort.onmessage !== null) {
        serverPort.onmessage({ data: msg });
      }
    },
  };
  const serverPort = {
    onmessage: null,
    /**
     * Delivers `msg` to `clientPort.onmessage`.
     *
     * @param {unknown} msg - Structured message payload.
     */
    postMessage(msg) {
      if (clientPort.onmessage !== null) {
        clientPort.onmessage({ data: msg });
      }
    },
  };
  return { clientPort, serverPort };
}

test("WebAssembly capability probing and variant selection cover all branches", () => {
  const realCaps = detectWasmCapabilities();
  assert.equal(typeof realCaps.simd128, "boolean");
  assert.equal(realCaps.simd128, true);

  const allTrue = detectWasmCapabilities(() => true, true);
  assert.equal(selectOptimalWasmVariant(allTrue), "rook_wasm_relaxed_simd.wasm");

  const noRelaxed = detectWasmCapabilities(() => false, false);
  assert.equal(selectOptimalWasmVariant(noRelaxed), "rook_wasm_simd128.wasm");

  const relaxedNoTail = { simd128: true, relaxedSimd: true, tailCall: false, threads: false };
  assert.equal(selectOptimalWasmVariant(relaxedNoTail), "rook_wasm_simd128.wasm");
});

test("RookWasm instantiation modes, bundles, kernel compilation, VFS, clock, and zero-copy sessions", async () => {
  const wasmBytes = new Uint8Array(fs.readFileSync(resolveRookWasmPath()));

  // 1. Instantiate via Uint8Array, ArrayBuffer, WebAssembly.Module, and streaming Response
  const rwFromBytes = await RookWasm.instantiate(wasmBytes);
  assert.equal(rwFromBytes.abiVersion(), 1);

  const rwFromBuf = await RookWasm.instantiate(wasmBytes.buffer.slice(0));
  assert.equal(rwFromBuf.abiVersion(), 1);

  const compiledMod = await WebAssembly.compile(wasmBytes);
  const rwFromMod = await RookWasm.instantiate(compiledMod, {});
  assert.equal(rwFromMod.abiVersion(), 1);

  const fakeResp = new Response(wasmBytes, {
    headers: { "Content-Type": "application/wasm" },
  });
  const rw = await RookWasm.instantiate(fakeResp);
  assert.equal(rw.abiVersion(), 1);

  // 2. Buffer limit error branch (E0906) and zero-length buffer branch
  const emptyId = rw.allocBytes(new Uint8Array(0));
  assert.equal(rw.takeBufferBytes(emptyId).byteLength, 0);
  assert.throws(
    () => rw.allocBytes({ byteLength: 500_000_000 }),
    (err) => err instanceof RookWasmError && err.statusCode === WASM_STATUS.MEMORY_LIMIT_EXCEEDED,
  );

  // 3. Static check, canonical & lossless format, `.rookb` bundle, and `.wasm` kernel compiler
  assert.equal(rw.check("f <- function(x) x + 1.0"), true);
  assert.throws(() => rw.check("x <- (1 +"), RookWasmError);

  assert.match(rw.format("x<-1+2"), /x <- 1 \+ 2/);
  assert.match(rw.format("# keep\nx <- 1\n", true), /# keep/);
  assert.throws(() => rw.format("x <- (1 +"), RookWasmError);

  const bundle = rw.compileBundle("ans <- 6L * 7L\nprint(ans)\nans");
  const bundleO2 = rw.compileBundle("1L + 2L", 2);
  assert.ok(bundle.byteLength > 8 && bundleO2.byteLength > 8);
  assert.throws(() => rw.compileBundle("x <- (1 +"), RookWasmError);

  const kernDefault = rw.compileKernelWasm("k <- function(x) x * 2.0");
  const kernSimd = rw.compileKernelWasm("k <- function(x) x * 2.0", 3, false);
  const kernRelaxed = rw.compileKernelWasm("k <- function(x) x * 2.0", 3, true);
  assert.equal(kernDefault[0], 0x00);
  assert.equal(kernSimd[0], 0x00);
  assert.equal(kernRelaxed[0], 0x00);
  assert.throws(() => rw.compileKernelWasm("x <- (1 +"), RookWasmError);
  const jitVal = await rw.jitRunKernel("k <- function(x) x + 1.0", "rook_fn_lambda_3", [0]);
  const jitMain = await rw.jitRunKernel("z <- function() 42L", "rook_fn_main");
  assert.equal(typeof jitVal, "number");
  assert.equal(typeof jitMain, "number");
  await assert.rejects(() => rw.jitRunKernel("z <- function() 42L", "missing_fn"), RookWasmError);

  // 4. VFS (`vfsList` empty & populated, `vfsWrite` string & Uint8Array, `vfsRead`, `vfsRemove`, errors)
  assert.deepEqual(rw.vfsList(), []);
  rw.vfsWrite("utils.R", "triple <- function(v) v * 3.0");
  rw.vfsWrite("raw.bin", new Uint8Array([10, 20, 30]));
  assert.deepEqual(rw.vfsList(), ["raw.bin", "utils.R"]);
  assert.deepEqual(Array.from(rw.vfsRead("raw.bin")), [10, 20, 30]);
  assert.throws(() => rw.vfsWrite("   ", "bad"), RookWasmError);
  assert.throws(() => rw.vfsRead("missing.R"), RookWasmError);
  rw.vfsRemove("raw.bin");
  assert.throws(() => rw.vfsRemove("raw.bin"), RookWasmError);

  // 5. Monotonic host clock
  rw.setClockMicros(9000n);
  assert.equal(rw.clockMicros(), 9000n);
  assert.equal(rw.clockMicros(), 9001n);

  // 6. RookSession evaluation, VFS `source("utils.R")`, NA_real_ vs NaN, and zero-copy views
  const sess = rw.createSession();
  assert.ok(sess instanceof RookSession);
  assert.ok(sess.heapBytes() > 0n);

  const r1 = sess.eval('source("utils.R")\ntriple(c(2.0, 4.0, NA_real_, NaN))');
  assert.equal(r1.typeTag, WASM_VAL_TAG.DOUBLE);
  assert.equal(r1.length, 4);
  assert.match(r1.stdout, /6\s+12\s+NA\s+NaN/);
  const viewF64 = sess.getFloat64View(r1.valueId);
  assert.equal(viewF64[0], 6.0);
  assert.equal(viewF64[1], 12.0);
  const rawU64 = new BigUint64Array(viewF64.buffer, viewF64.byteOffset, 4);
  assert.equal(rawU64[2], 0x7ff80000000007a2n);
  assert.equal(rawU64[3], 0x7ff8000000000000n);
  assert.throws(() => sess.getInt32View(r1.valueId), RookWasmError);
  sess.freeValue(r1.valueId);
  assert.throws(() => sess.freeValue(r1.valueId), RookWasmError);

  // Zero-copy input binding (`Float64Array` & `Int32Array`, empty & non-empty + error branches)
  sess.bindFloat64Vector("empty_d", new Float64Array(0));
  sess.bindInt32Vector("empty_i", new Int32Array(0));
  sess.bindFloat64Vector("in_d", new Float64Array([1.5, 2.5, 3.5]));
  sess.bindInt32Vector("in_i", new Int32Array([10, 20, 30]));
  assert.throws(() => sess.bindFloat64Vector("  ", new Float64Array([1])), RookWasmError);
  assert.throws(() => sess.bindInt32Vector("  ", new Int32Array([1])), RookWasmError);

  const rInt = sess.eval("in_i + 5L");
  assert.equal(rInt.typeTag, WASM_VAL_TAG.INTEGER);
  assert.deepEqual(Array.from(sess.getInt32View(rInt.valueId)), [15, 25, 35]);
  assert.throws(() => sess.getFloat64View(rInt.valueId), RookWasmError);
  sess.freeValue(rInt.valueId);

  // Evaluate `.rookb` bundle & error branches
  const rBun = sess.evalBundle(bundle);
  assert.equal(rBun.stdout.trim(), "[1] 42\n[1] 42");
  sess.freeValue(rBun.valueId);
  assert.throws(() => sess.evalBundle(new Uint8Array([1, 2, 3])), RookWasmError);
  assert.throws(
    () => sess.eval("stop('wasm_err')"),
    (err) => err instanceof RookWasmError && err.diagnosticCode === "E0600",
  );

  sess.trimMemory();
  sess.reset();
  rw.vfsRemove("utils.R");
  sess[Symbol.dispose]();
  sess.dispose();
});

test("RookWorkerClient and attachRookWorkerServer cover all RPC commands and error arms", async () => {
  const wasmBytes = new Uint8Array(fs.readFileSync(resolveRookWasmPath()));
  const rw = await RookWasm.instantiate(wasmBytes);
  const { clientPort, serverPort } = createInMemoryPortPair();
  attachRookWorkerServer(rw, serverPort);
  const client = new RookWorkerClient(clientPort);

  // Unmatched response ID is safely ignored
  clientPort.onmessage({ data: { id: 999999, ok: true, result: null } });

  await client.bindFloat64Vector("w_copy", new Float64Array([2.0, 4.0]));
  await client.bindFloat64Vector("w_xfer", new Float64Array([10.0, 20.0]), true);
  const res = await client.eval("w_copy + w_xfer");
  assert.match(res.formatted, /12/);
  assert.match(await client.format("a<-1"), /a <- 1/);
  assert.match(await client.format("# c\na <- 1\n", true), /# c/);
  assert.equal(await client.reset(), true);

  await assert.rejects(() => client.request("unknown_op"), RookWasmError);
  assert.equal(await client.dispose(), true);

  // Exercise non-RookWasmError Error and non-Error primitive throws in attachRookWorkerServer
  const { clientPort: cp2, serverPort: sp2 } = createInMemoryPortPair();
  let throwPrimitive = false;
  const mockBridge = {
    /**
     * Returns a stub worker session.
     *
     * @returns {{ dispose: () => void }} Stub session.
     */
    createSession() {
      return {
        /** No-op dispose. */
        dispose() {},
      };
    },
    /**
     * Throws either an `Error` or a string primitive to cover both worker catch branches.
     *
     * @returns {string} Never returns.
     */
    format() {
      if (throwPrimitive) {
        throw "raw_string_failure";
      }
      throw new TypeError("plain_error");
    },
  };
  attachRookWorkerServer(/** @type {never} */ (mockBridge), sp2);
  const c2 = new RookWorkerClient(cp2);
  await assert.rejects(() => c2.format("x"), RookWasmError);
  throwPrimitive = true;
  await assert.rejects(() => c2.format("x"), RookWasmError);
});

/**
 * Creates a deterministic recording Canvas2D mock implementing all 2D context methods used by `replayCanvasStream`.
 *
 * @returns {{ ops: string[], ctx: Record<string, unknown> }} Recorded operations and mock 2D context.
 */
function createRecordingCanvas2D() {
  /** @type {string[]} */
  const ops = [];
  const ctx = {
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineCap: "round",
    lineJoin: "round",
    font: "",
    textAlign: "left",
    imageSmoothingEnabled: true,
    /** Clears rectangle. */
    clearRect() { ops.push("clearRect"); },
    /** Fills rectangle. */
    fillRect() { ops.push("fillRect"); },
    /** Strokes rectangle. */
    strokeRect() { ops.push("strokeRect"); },
    /** Saves state. */
    save() { ops.push("save"); },
    /** Restores state. */
    restore() { ops.push("restore"); },
    /** Starts path. */
    beginPath() { ops.push("beginPath"); },
    /** Closes sub-path. */
    closePath() { ops.push("closePath"); },
    /** Appends rect sub-path. */
    rect() { ops.push("rect"); },
    /** Clips to current path. */
    clip() { ops.push("clip"); },
    /** Moves pen. */
    moveTo() { ops.push("moveTo"); },
    /** Draws line segment. */
    lineTo() { ops.push("lineTo"); },
    /** Appends arc. */
    arc() { ops.push("arc"); },
    /** Sets dash pattern. */
    setLineDash() { ops.push("setLineDash"); },
    /** Strokes path. */
    stroke() { ops.push("stroke"); },
    /** Fills path. */
    fill() { ops.push("fill"); },
    /** Blits image data. */
    putImageData() { ops.push("putImageData"); },
    /** Translates origin. */
    translate() { ops.push("translate"); },
    /** Rotates axes. */
    rotate() { ops.push("rotate"); },
    /** Draws text. */
    fillText() { ops.push("fillText"); },
  };
  return { ops, ctx };
}

test("wasmCanvasDevice takeCanvasStream and replayCanvasStream cover all RKCV opcodes and error branches", async () => {
  const wasmBytes = new Uint8Array(fs.readFileSync(resolveRookWasmPath()));
  const rw = await RookWasm.instantiate(wasmBytes);
  const sess = rw.createSession();

  // Empty stream when no canvas device was opened
  assert.equal(sess.takeCanvasStream().byteLength, 0);

  // Blank transparent canvas page (`bgA === 0`, `cmdCount === 0`, `clipOpen === false`)
  const rBlank = sess.eval('wasmCanvasDevice(width = 4, height = 3, bg = "transparent"); dev.off()');
  sess.freeValue(rBlank.valueId);
  const blankPkt = sess.takeCanvasStream();
  const recBlank = createRecordingCanvas2D();
  const blankSummary = replayCanvasStream(blankPkt, /** @type {never} */ (recBlank.ctx));
  assert.equal(blankSummary.commandCount, 0);

  // Full plot exercising ClipRect, Polyline (`lty` 1, 2, 3, 4), Polygon (fill-only, stroke-only, evenodd),
  // Rect (fill-only & stroke-only), Circle (fill-only & stroke-only), RasterRgba, and TextSpan (faces 1..4, family, adj 0/0.5/1, rot)
  const plotScript = `
    wasmCanvasDevice(width = 6, height = 5, bg = "white")
    plot(1:4, c(2, 4, 3, 5), type = "b", pch = 19, main = "Title", ylab = "Y")
    points(2, 3, pch = 1)
    lines(c(1, 4), c(2, 5), lty = 2)
    lines(c(1, 4), c(3, 4), lty = 3)
    lines(c(1, 4), c(4, 2), lty = 4)
    rect(1.2, 2.2, 1.8, 2.8, col = "gold", border = NA)
    polygon(c(2, 2.5, 2.2), c(2.2, 2.2, 2.8), col = "skyblue", border = NA)
    polygon(c(3, 3.5, 3.2), c(2.2, 2.2, 2.8), col = NA, border = "navy")
    polypath(c(2, 3, 3, 2), c(3, 3, 4, 4), col = "#FF000040", border = "red", rule = "evenodd")
    ras <- as.raster(matrix(c("red", "blue", "green", "white"), nrow = 2, ncol = 2))
    rasterImage(ras, 1.5, 3.5, 2.5, 4.5, interpolate = TRUE)
    rasterImage(ras, 2.6, 3.5, 3.5, 4.5, interpolate = FALSE)
    par(family = "mono")
    text(2, 4.5, "left", adj = 0, font = 3)
    text(3, 4.5, "right", adj = 1, font = 4)
    dev.off()
  `;
  const rPlot = sess.eval(plotScript);
  sess.freeValue(rPlot.valueId);
  const pkt = sess.takeCanvasStream();
  assert.ok(pkt.byteLength > 200);
  const rec = createRecordingCanvas2D();
  const summary = replayCanvasStream(pkt, /** @type {never} */ (rec.ctx));
  assert.equal(summary.widthPt, 432);
  assert.equal(summary.heightPt, 360);
  assert.ok(summary.commandCount > 15);
  for (const expectedOp of ["clip", "stroke", "fill", "fillRect", "strokeRect", "arc", "putImageData", "fillText"]) {
    assert.ok(rec.ops.includes(expectedOp), `missing Canvas2D op ${expectedOp}`);
  }

  // Error branches: truncated header, bad magic, bad version, and disposed session takeCanvasStream()
  assert.throws(() => replayCanvasStream(new Uint8Array(10), /** @type {never} */ (rec.ctx)), RookWasmError);
  const badMagic = new Uint8Array(32);
  badMagic.set([0x42, 0x41, 0x44, 0x21, 1]);
  assert.throws(() => replayCanvasStream(badMagic, /** @type {never} */ (rec.ctx)), RookWasmError);
  const badVer = new Uint8Array(32);
  badVer.set([0x52, 0x4b, 0x43, 0x56, 2]);
  assert.throws(() => replayCanvasStream(badVer, /** @type {never} */ (rec.ctx)), RookWasmError);

  sess.dispose();
  assert.throws(() => sess.takeCanvasStream(), RookWasmError);
});

test("Passglass showcase compile, fuel-bounded run, and checkpointing step debugger cover all branches", async () => {
  const wasmBytes = new Uint8Array(fs.readFileSync(resolveRookWasmPath()));
  const rw = await RookWasm.instantiate(wasmBytes);

  assert.equal(rw.passglassAbiVersion(), 1);

  // 1. Multi-stage correlated compilation & R 4.0..4.6 target standard gating
  const compiled = rw.passglassCompile({
    source: "scale_vec <- function(x) x * 2.0\nscale_vec(c(1.0, 2.0))",
    filename: "showcase.R",
    std: "r4.6",
    optLevel: "O2",
  });
  assert.equal(compiled.ok, true);
  assert.equal(compiled.std, "r4.6");
  assert.ok(String(compiled.mlir).includes('loc("showcase.R":'));
  assert.ok(String(compiled.llvmIr).includes("!dbg"));
  assert.ok(String(compiled.wat).includes("(module"));
  assert.ok(String(compiled.x86_64Asm).length > 0);
  assert.ok(String(compiled.aarch64Asm).length > 0);
  assert.ok(Array.isArray(compiled.lineCorrelations) && compiled.lineCorrelations.length > 0);

  // Standard gating error (`|>` rejected under `r4.0` with E1005)
  assert.throws(
    () => rw.passglassCompile({ source: "1 |> identity()", std: "r4.0" }),
    (err) => err instanceof RookWasmError && err.diagnosticCode === "E1005",
  );

  // `passglass_alloc` exhaustion branch (`reqPtr === 0`; `passglass_result_buf` already occupies 1 slot)
  rw.exports.rook_wasm_set_max_arena_slots(1);
  try {
    assert.throws(
      () => rw.passglassCompile({ source: "1L + 1L" }),
      (err) => err instanceof RookWasmError && err.statusCode === WASM_STATUS.MEMORY_LIMIT_EXCEEDED,
    );
  } finally {
    rw.exports.rook_wasm_set_max_arena_slots(0);
  }

  // 2. Fuel-bounded showcase runner
  const runRes = rw.passglassRun({
    source: 'vals <- c(10L, 20L)\ncat("total=", sum(vals), "\\n", sep="")\nvals',
    std: "r4.6",
  });
  assert.equal(runRes.ok, true);
  assert.equal(runRes.fuelExhausted, false);
  assert.match(String(runRes.stdout), /total=30/);

  // 3. Checkpointing step-through debugger (`Start`, `StepInto`, `StepOver`, `StepBack`, `Continue`, `Dispose`)
  const dbgStart = rw.passglassDebug({
    command: "Start",
    filename: "dbg_showcase.R",
    source: "inc <- function(v) {\n  v + 1L\n}\nout <- inc(4L)\ncat('out=', out, '\\n', sep='')",
    breakpoints: [4],
  });
  const sid = Number(dbgStart.sessionId);
  assert.equal(dbgStart.state, "paused");
  assert.equal(dbgStart.sourceLine, 1);

  const atBp = rw.passglassDebug({ command: "Continue", sessionId: sid });
  assert.equal(atBp.sourceLine, 4);

  const insideFn = rw.passglassDebug({ command: "StepInto", sessionId: sid });
  assert.equal(insideFn.sourceLine, 2);
  assert.ok(Array.isArray(insideFn.frameBindings) && insideFn.frameBindings.length === 1);

  const afterFn = rw.passglassDebug({ command: "StepOut", sessionId: sid });
  assert.equal(afterFn.sourceLine, 5);

  const steppedBack = rw.passglassDebug({ command: "StepBack", sessionId: sid, breakpoints: [] });
  assert.equal(steppedBack.state, "paused");

  const done = rw.passglassDebug({ command: "Continue", sessionId: sid });
  assert.equal(done.state, "completed");
  assert.equal(done.stdoutTotal, "out=5\n");

  const disposed = rw.passglassDebug({ command: "Dispose", sessionId: sid });
  assert.equal(disposed.state, "disposed");
});
