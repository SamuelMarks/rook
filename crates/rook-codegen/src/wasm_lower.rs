// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `MlirModule` to `WasmModule` `SIMD128` lowering (`rook-codegen::wasm_lower`).
//!
//! Lowers `scf.if`, `scf.for`, `scf.while`, `SimdElementalLoop` (`f64x2` / `i32x4`), `memref.*`,
//! scalar unboxed closures (with `return_call` tail-call optimization under `+tail-call`), and
//! optional `@ROOK_BUNDLE` linear-memory data segments into validated WebAssembly modules.

use crate::context::CodegenContext;
use crate::mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType,
    MlirVal, sanitize_ident,
};
use crate::wasm_emit::{
    SimdStripLoopSpec, TypedWasmModule, Validated, WasmDataSegment, WasmDefinedFunc, WasmExport,
    WasmExportKind, WasmFuncType, WasmGlobal, WasmImport, WasmImportKind, WasmInstr,
    WasmMemoryLimits, WasmModule, WasmValType, append_raw_simd_strip_loop, wasm_mod_err,
};
use rook_error::RookResult;
use std::collections::BTreeMap;

/// Maps an [`MlirType`] to its 32-bit WebAssembly [`WasmValType`].
///
/// # Arguments
/// * `ty` - Source [`MlirType`].
///
/// # Returns
/// Lowered [`WasmValType`] (`I32` for pointers/`Sexp` handles/booleans/32-bit ints, `I64` for indices, `F64`, or `V128`).
#[must_use]
pub const fn mlir_type_to_wasm(ty: MlirType) -> WasmValType {
    match ty {
        MlirType::I1
        | MlirType::I32
        | MlirType::MemRef1D(_)
        | MlirType::MemRef2D(_)
        | MlirType::SexpStruct
        | MlirType::LlvmPtr => WasmValType::I32,
        MlirType::Index | MlirType::I64 => WasmValType::I64,
        MlirType::F64 => WasmValType::F64,
        MlirType::Vector { .. } => WasmValType::V128,
    }
}

/// Pushes the zero initializer constant for `ty` onto `body`.
///
/// # Arguments
/// * `ty` - Target [`WasmValType`].
/// * `body` - Destination instruction list.
fn push_zero_for_type(ty: WasmValType, body: &mut Vec<WasmInstr>) {
    match ty {
        WasmValType::I32 | WasmValType::F32 => body.push(WasmInstr::I32Const(0)),
        WasmValType::I64 => body.push(WasmInstr::I64Const(0)),
        WasmValType::F64 => body.push(WasmInstr::F64Const(0.0)),
        WasmValType::V128 => {
            body.push(WasmInstr::I32Const(0));
            body.push(WasmInstr::I32x4Splat);
        }
    }
}

/// Bookkeeping table of imported and in-module functions for WebAssembly index resolution.
struct ModuleCallRegistry {
    /// Map `(module_ns, symbol_name) -> (wasm_func_idx, WasmFuncType)` for imported helpers.
    imports: BTreeMap<(String, String), (u32, WasmFuncType)>,
    /// Ordered import entries preserving exact function index order `0..imports.len()`.
    ordered_imports: Vec<WasmImport>,
    /// Map `"rook_fn_<sym>" -> (wasm_func_idx, WasmFuncType)` for in-module functions.
    defined: BTreeMap<String, (u32, WasmFuncType)>,
}

impl ModuleCallRegistry {
    /// Registers an imported function `(ns, name)` with `sig` if not yet present.
    ///
    /// # Arguments
    /// * `wasm` - Target [`WasmModule`] type table.
    /// * `ns` - Import module namespace.
    /// * `name` - Import symbol name.
    /// * `sig` - [`WasmFuncType`].
    fn ensure_import(&mut self, wasm: &mut WasmModule, ns: &str, name: &str, sig: WasmFuncType) {
        let key = (ns.to_owned(), name.to_owned());
        if self.imports.contains_key(&key) {
            return;
        }
        let tidx = wasm.intern_type(sig.clone());
        let fn_idx = u32::try_from(self.ordered_imports.len()).unwrap_or(0);
        self.ordered_imports.push(WasmImport {
            module: ns.to_owned(),
            name: name.to_owned(),
            kind: WasmImportKind::Func(tidx),
        });
        self.imports.insert(key, (fn_idx, sig));
    }

    /// Looks up the function index of an imported `(ns, name)` helper.
    ///
    /// # Arguments
    /// * `ns` - Import module namespace.
    /// * `name` - Import symbol name.
    ///
    /// # Returns
    /// Function index in `0..num_imports`.
    fn import_idx(&self, ns: &str, name: &str) -> u32 {
        self.imports
            .get(&(ns.to_owned(), name.to_owned()))
            .map_or(0, |&(idx, _)| idx)
    }
}

/// Lowers an [`MlirModule`] directly into a validated [`TypedWasmModule<Validated>`].
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target features (`+relaxed-simd`, `+tail-call`).
/// * `mlir` - Optimized [`MlirModule`].
///
/// # Returns
/// Structurally and stack-validated [`TypedWasmModule<Validated>`].
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if `mlir.funcs` is empty or validation fails.
pub fn lower_mlir_to_wasm(
    ctx: &CodegenContext,
    mlir: &MlirModule,
) -> RookResult<TypedWasmModule<Validated>> {
    lower_mlir_to_wasm_with_bundle(ctx, mlir, None)
}

/// Lowers an [`MlirModule`] into a validated [`TypedWasmModule<Validated>`], optionally embedding
/// a serialized `@ROOK_BUNDLE` (`ROOKAOT\x02`) payload in linear memory.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target features (`+relaxed-simd`, `+tail-call`).
/// * `mlir` - Optimized [`MlirModule`].
/// * `bundle_bytes` - Optional `ROOKAOT\x02` byte payload embedded at linear-memory offset `1024`.
///
/// # Returns
/// Validated [`TypedWasmModule<Validated>`] ready for `.encode_binary()` or `.print_wat()`.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if `mlir.funcs` is empty or validation fails.
pub fn lower_mlir_to_wasm_with_bundle(
    ctx: &CodegenContext,
    mlir: &MlirModule,
    bundle_bytes: Option<&[u8]>,
) -> RookResult<TypedWasmModule<Validated>> {
    if mlir.funcs.is_empty() {
        return Err(wasm_mod_err(
            "lower",
            "cannot lower empty MlirModule to WebAssembly",
        ));
    }
    let relaxed_simd = ctx.target.features.contains("+relaxed-simd");
    let tail_call = ctx.target.features.contains("+tail-call");

    let mut wasm = WasmModule {
        module_name: Some("rook_module".to_owned()),
        emit_name_section: true,
        ..WasmModule::default()
    };

    // Pre-compute in-module signatures so recursive/direct calls resolve before scanning imports.
    let mut raw_defined_sigs: BTreeMap<String, WasmFuncType> = BTreeMap::new();
    let mut ordered_defined_sigs: Vec<(String, WasmFuncType)> =
        Vec::with_capacity(mlir.funcs.len());
    for func in &mlir.funcs {
        let sig = WasmFuncType {
            params: func
                .params
                .iter()
                .map(|&(_, pty)| mlir_type_to_wasm(pty))
                .collect(),
            results: vec![mlir_type_to_wasm(func.ret_ty)],
        };
        let sym = format!("rook_fn_{}", func.sym_name);
        raw_defined_sigs.insert(sym.clone(), sig.clone());
        ordered_defined_sigs.push((sym, sig));
    }

    let mut reg = ModuleCallRegistry {
        imports: BTreeMap::new(),
        ordered_imports: Vec::new(),
        defined: BTreeMap::new(),
    };
    for func in &mlir.funcs {
        let mut val_tys: BTreeMap<MlirVal, WasmValType> = BTreeMap::new();
        for &(pv, pty) in &func.params {
            val_tys.insert(pv, mlir_type_to_wasm(pty));
        }
        collect_wasm_val_tys(&func.body, &mut val_tys);
        scan_block_imports(&func.body, &val_tys, &raw_defined_sigs, &mut wasm, &mut reg);
    }

    let imp_count = u32::try_from(reg.ordered_imports.len()).unwrap_or(0);
    wasm.imports.clone_from(&reg.ordered_imports);

    let min_pages = bundle_bytes.map_or(2_u32, |b| {
        let total = u32::try_from(b.len()).unwrap_or(0).saturating_add(66_560);
        total.wrapping_shr(16).max(2)
    });
    wasm.memory = Some(WasmMemoryLimits {
        min_pages,
        max_pages: None,
        shared: false,
    });
    wasm.exports.push(WasmExport {
        name: "memory".to_owned(),
        kind: WasmExportKind::Memory,
        index: 0,
    });

    for (idx, (sym, sig)) in ordered_defined_sigs.into_iter().enumerate() {
        let fn_idx = imp_count.saturating_add(u32::try_from(idx).unwrap_or(0));
        reg.defined.insert(sym.clone(), (fn_idx, sig));
        wasm.exports.push(WasmExport {
            name: sym,
            kind: WasmExportKind::Func,
            index: fn_idx,
        });
    }

    for func in &mlir.funcs {
        let (defined_fn, instr_lines) =
            lower_single_func(func, &mut wasm, &reg, relaxed_simd, tail_call);
        wasm.funcs.push(defined_fn);
        wasm.func_instr_lines.push(instr_lines);
    }

    if let Some(bytes) = bundle_bytes {
        append_bundle_data_segment(&mut wasm, bytes);
    }

    TypedWasmModule::new(wasm).validate()
}

/// Appends the `@ROOK_BUNDLE` (`ROOKAOT\x02`) active linear-memory data segment and exported
/// `ROOK_BUNDLE_PTR` / `ROOK_BUNDLE_LEN` globals to `wasm`.
///
/// # Arguments
/// * `wasm` - Target [`WasmModule`].
/// * `bytes` - Raw bundle payload bytes.
fn append_bundle_data_segment(wasm: &mut WasmModule, bytes: &[u8]) {
    let ptr_i32: i32 = 1024;
    let len_i32 = i32::try_from(bytes.len()).unwrap_or(i32::MAX);
    wasm.globals.push(WasmGlobal {
        val_type: WasmValType::I32,
        mutable: false,
        init_i32: ptr_i32,
    });
    wasm.globals.push(WasmGlobal {
        val_type: WasmValType::I32,
        mutable: false,
        init_i32: len_i32,
    });
    wasm.exports.push(WasmExport {
        name: "ROOK_BUNDLE_PTR".to_owned(),
        kind: WasmExportKind::Global,
        index: 0,
    });
    wasm.exports.push(WasmExport {
        name: "ROOK_BUNDLE_LEN".to_owned(),
        kind: WasmExportKind::Global,
        index: 1,
    });
    wasm.data_segments.push(WasmDataSegment {
        offset: 1024,
        bytes: bytes.to_vec(),
    });
}

/// Collects [`WasmValType`] mappings for every [`MlirVal`] defined inside `block`.
///
/// # Arguments
/// * `block` - [`MlirBlock`] to scan.
/// * `val_tys` - Destination value-type map.
fn collect_wasm_val_tys(block: &MlirBlock, val_tys: &mut BTreeMap<MlirVal, WasmValType>) {
    for inst in &block.insts {
        if let Some((v, mty)) = inst.result {
            val_tys.insert(v, mlir_type_to_wasm(mty));
        }
        match &inst.op {
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                collect_wasm_val_tys(then_body, val_tys);
                collect_wasm_val_tys(else_body, val_tys);
            }
            MlirOp::ScfFor {
                iv,
                iter_args,
                body,
                ..
            } => {
                val_tys.insert(*iv, WasmValType::I64);
                for &(pv, _, mty) in iter_args {
                    val_tys.insert(pv, mlir_type_to_wasm(mty));
                }
                collect_wasm_val_tys(body, val_tys);
            }
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => {
                for &(pv, _, mty) in init_args {
                    val_tys.insert(pv, mlir_type_to_wasm(mty));
                }
                collect_wasm_val_tys(cond_block, val_tys);
                collect_wasm_val_tys(body_block, val_tys);
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
}

/// Registers the `rook_rt.*` import corresponding to a single runtime-backed [`MlirOp`].
///
/// # Arguments
/// * `op` - [`MlirOp`] to check.
/// * `wasm` - Mutable [`WasmModule`] type registry.
/// * `reg` - Mutable [`ModuleCallRegistry`].
fn register_rt_op_import(op: &MlirOp, wasm: &mut WasmModule, reg: &mut ModuleCallRegistry) {
    match op {
        MlirOp::MemRefAlloc { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "alloc_vec",
            WasmFuncType {
                params: vec![WasmValType::I64, WasmValType::I32, WasmValType::I32],
                results: vec![WasmValType::I32],
            },
        ),
        MlirOp::LinalgFill { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "fill_zero",
            WasmFuncType {
                params: vec![WasmValType::I32],
                results: Vec::new(),
            },
        ),
        MlirOp::MemRefDim { .. }
        | MlirOp::LinalgGeneric1D { .. }
        | MlirOp::SimdElementalLoop { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "buf_len",
            WasmFuncType {
                params: vec![WasmValType::I32],
                results: vec![WasmValType::I64],
            },
        ),
        MlirOp::LinalgMatmul { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "matmul_blas",
            WasmFuncType {
                params: vec![WasmValType::I32, WasmValType::I32],
                results: vec![WasmValType::I32],
            },
        ),
        MlirOp::Retain { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "retain",
            WasmFuncType {
                params: vec![WasmValType::I32],
                results: Vec::new(),
            },
        ),
        MlirOp::Release { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "release",
            WasmFuncType {
                params: vec![WasmValType::I32],
                results: Vec::new(),
            },
        ),
        MlirOp::EnsureUnique { .. } => reg.ensure_import(
            wasm,
            "rook_rt",
            "ensure_unique",
            WasmFuncType {
                params: vec![WasmValType::I32],
                results: vec![WasmValType::I32],
            },
        ),
        MlirOp::ArithConstant { .. }
        | MlirOp::MemRefLoad { .. }
        | MlirOp::MemRefStore { .. }
        | MlirOp::ArithBinary { .. }
        | MlirOp::UnaryIntrinsic { .. }
        | MlirOp::RuntimeCall { .. }
        | MlirOp::ScfIf { .. }
        | MlirOp::ScfFor { .. }
        | MlirOp::ScfWhile { .. }
        | MlirOp::ScfYield { .. }
        | MlirOp::ScfCondition { .. }
        | MlirOp::FuncReturn { .. } => {}
    }
}

/// Scans `block` to register all required `rook_rt.*` and `env.*` function imports before code emission.
///
/// # Arguments
/// * `block` - [`MlirBlock`] to scan.
/// * `val_tys` - Pre-collected value-type table.
/// * `defined_sigs` - In-module function signature table.
/// * `wasm` - Mutable [`WasmModule`] type registry.
/// * `reg` - Mutable [`ModuleCallRegistry`].
fn scan_block_imports(
    block: &MlirBlock,
    val_tys: &BTreeMap<MlirVal, WasmValType>,
    defined_sigs: &BTreeMap<String, WasmFuncType>,
    wasm: &mut WasmModule,
    reg: &mut ModuleCallRegistry,
) {
    for inst in &block.insts {
        register_rt_op_import(&inst.op, wasm, reg);
        match &inst.op {
            MlirOp::RuntimeCall { callee, args } => {
                let param_tys: Vec<WasmValType> = args
                    .iter()
                    .map(|av| val_tys.get(av).copied().unwrap_or(WasmValType::I32))
                    .collect();
                let res_tys: Vec<WasmValType> = inst
                    .result
                    .map_or_else(Vec::new, |(_, mty)| vec![mlir_type_to_wasm(mty)]);
                let call_sig = WasmFuncType {
                    params: param_tys,
                    results: res_tys,
                };
                let is_in_mod = defined_sigs.get(callee).is_some_and(|s| *s == call_sig);
                if !is_in_mod {
                    let sym = external_call_import_name(callee, &call_sig);
                    reg.ensure_import(wasm, "env", &sym, call_sig);
                }
            }
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                scan_block_imports(then_body, val_tys, defined_sigs, wasm, reg);
                scan_block_imports(else_body, val_tys, defined_sigs, wasm, reg);
            }
            MlirOp::ScfFor { body, .. } => {
                scan_block_imports(body, val_tys, defined_sigs, wasm, reg);
            }
            MlirOp::ScfWhile {
                cond_block,
                body_block,
                ..
            } => {
                scan_block_imports(cond_block, val_tys, defined_sigs, wasm, reg);
                scan_block_imports(body_block, val_tys, defined_sigs, wasm, reg);
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
}

/// Synthesizes a disambiguated import name for typed external `RuntimeCall` symbols.
///
/// # Arguments
/// * `callee` - Base runtime callee name.
/// * `sig` - Lowered [`WasmFuncType`].
///
/// # Returns
/// Sanitized import symbol name.
fn external_call_import_name(callee: &str, sig: &WasmFuncType) -> String {
    let p_str = sig
        .params
        .iter()
        .map(|t| t.wat_name())
        .collect::<Vec<_>>()
        .join("_");
    let r_str = sig.results.first().map_or("void", |t| t.wat_name());
    sanitize_ident(&format!("{callee}_a{}_{r_str}_{p_str}", sig.params.len()))
}

/// Per-function lowering state allocating typed WebAssembly locals for every [`MlirVal`].
struct WasmFuncLowerer<'a> {
    /// Emitted WebAssembly instructions.
    body: Vec<WasmInstr>,
    /// Extra non-parameter locals appended to [`WasmDefinedFunc::locals`].
    extra_locals: Vec<WasmValType>,
    /// Number of function parameters (`local 0..num_params`).
    num_params: u32,
    /// Mapping from [`MlirVal`] to `(local_idx, WasmValType)`.
    val_locals: BTreeMap<MlirVal, (u32, WasmValType)>,
    /// Module-wide import & defined function call registry.
    reg: &'a ModuleCallRegistry,
    /// Enclosing function return [`WasmValType`].
    fn_ret_ty: WasmValType,
    /// `true` when `+relaxed-simd` is active.
    relaxed_simd: bool,
    /// `true` when `+tail-call` (`return_call`) is active.
    tail_call: bool,
    /// Shared `(len_i32, idx_i32, vec_end_i32, tmp_v128, tmp_f64)` SIMD loop scratch locals.
    simd_scratch: Option<(u32, u32, u32, u32, u32)>,
    /// Mapping from `self.body` instruction index to 1-based R source line number.
    instr_lines: BTreeMap<usize, u32>,
}

impl WasmFuncLowerer<'_> {
    /// Allocates a fresh non-parameter WebAssembly local of type `ty`.
    ///
    /// # Arguments
    /// * `ty` - Local [`WasmValType`].
    ///
    /// # Returns
    /// Zero-based local index.
    fn alloc_local(&mut self, ty: WasmValType) -> u32 {
        let idx = self
            .num_params
            .saturating_add(u32::try_from(self.extra_locals.len()).unwrap_or(0));
        self.extra_locals.push(ty);
        idx
    }

    /// Looks up `(local_idx, WasmValType)` for `v`.
    ///
    /// # Arguments
    /// * `v` - [`MlirVal`].
    ///
    /// # Returns
    /// `(local_idx, WasmValType)`.
    fn local_of(&self, v: MlirVal) -> (u32, WasmValType) {
        self.val_locals
            .get(&v)
            .copied()
            .unwrap_or((0, WasmValType::I32))
    }

    /// Lazily allocates the 5 scratch locals used by strip-mined `SIMD128` loops.
    ///
    /// # Returns
    /// `(len_i32, idx_i32, vec_end_i32, tmp_v128, tmp_f64)`.
    fn ensure_simd_scratch(&mut self) -> (u32, u32, u32, u32, u32) {
        if let Some(s) = self.simd_scratch {
            return s;
        }
        let len_l = self.alloc_local(WasmValType::I32);
        let idx_l = self.alloc_local(WasmValType::I32);
        let end_l = self.alloc_local(WasmValType::I32);
        let v128_l = self.alloc_local(WasmValType::V128);
        let f64_l = self.alloc_local(WasmValType::F64);
        let tuple = (len_l, idx_l, end_l, v128_l, f64_l);
        self.simd_scratch = Some(tuple);
        tuple
    }

    /// Pushes `v` coerced to `i64` onto `self.body` (extending `i32` handles via `i64.extend_i32_s`).
    ///
    /// # Arguments
    /// * `v` - Source [`MlirVal`].
    fn push_as_i64(&mut self, v: MlirVal) {
        let (lidx, lty) = self.local_of(v);
        self.body.push(WasmInstr::LocalGet(lidx));
        if lty == WasmValType::I32 {
            self.body.push(WasmInstr::I64ExtendI32S);
        }
    }

    /// Stores top-of-stack into `res_val` when `Some`, coercing if needed.
    ///
    /// # Arguments
    /// * `res_val` - Optional destination [`MlirVal`].
    fn store_result(&mut self, res_val: Option<MlirVal>) {
        if let Some(rv) = res_val {
            let (lidx, _) = self.local_of(rv);
            self.body.push(WasmInstr::LocalSet(lidx));
        }
    }

    /// Lowers all instructions in `block`.
    ///
    /// # Arguments
    /// * `block` - [`MlirBlock`] to lower.
    /// * `yield_locals` - Destination local indices for `scf.yield` / `scf.condition`.
    /// * `cond_local` - Optional `i32` local receiving `scf.condition` predicate.
    ///
    /// # Returns
    /// `true` if `block` ended with an unconditional `return` or `return_call`.
    fn lower_block(
        &mut self,
        block: &MlirBlock,
        yield_locals: &[u32],
        cond_local: Option<u32>,
    ) -> bool {
        let mut idx = 0usize;
        while let Some(inst) = block.insts.get(idx) {
            let start_idx = self.body.len();
            let res_v = inst.result.map(|(v, _)| v);
            let res_wty = inst
                .result
                .map_or(WasmValType::I32, |(_, mty)| mlir_type_to_wasm(mty));

            let is_ret_call = if let MlirOp::RuntimeCall { callee, args } = &inst.op
                && self.tail_call
                && let Some(rv) = res_v
                && let Some(next_inst) = block.insts.get(idx.saturating_add(1))
                && matches!(next_inst.op, MlirOp::FuncReturn { value } if value == rv)
                && let Some(&(fn_idx, ref sig)) = self.reg.defined.get(callee)
                && self.args_match_sig(args, sig)
                && sig.results.first().copied() == Some(self.fn_ret_ty)
            {
                for &av in args {
                    let (al, _) = self.local_of(av);
                    self.body.push(WasmInstr::LocalGet(al));
                }
                self.body.push(WasmInstr::ReturnCall(fn_idx));
                true
            } else {
                false
            };

            idx = idx.saturating_add(1);
            let did_ret = if is_ret_call {
                true
            } else {
                self.lower_single_inst_op(inst, res_v, res_wty, yield_locals, cond_local)
            };
            if let Some(ref loc) = inst.loc {
                let src_line = loc.line.raw();
                for i_idx in start_idx..self.body.len() {
                    self.instr_lines.entry(i_idx).or_insert(src_line);
                }
            }
            if did_ret {
                return true;
            }
        }
        false
    }

    /// Lowers the operation body of a single [`MlirInst`] into `self.body`.
    ///
    /// # Arguments
    /// * `inst` - Source [`MlirInst`].
    /// * `res_v` - Optional destination [`MlirVal`].
    /// * `res_wty` - Lowered result [`WasmValType`].
    /// * `yield_locals` - Destination local indices for `scf.yield` / `scf.condition`.
    /// * `cond_local` - Optional `i32` local receiving `scf.condition` predicate.
    ///
    /// # Returns
    /// `true` if `inst` emitted an unconditional `return`.
    fn lower_single_inst_op(
        &mut self,
        inst: &MlirInst,
        res_v: Option<MlirVal>,
        res_wty: WasmValType,
        yield_locals: &[u32],
        cond_local: Option<u32>,
    ) -> bool {
        match &inst.op {
            MlirOp::ArithConstant { literal } => {
                emit_const_literal(literal, res_wty, &mut self.body);
                self.store_result(res_v);
            }
            MlirOp::MemRefAlloc { len, elem, no_na } => {
                self.lower_memref_alloc_op(*len, *elem, *no_na, res_v);
            }
            MlirOp::LinalgFill { dst, .. } => self.lower_unary_rt_import("fill_zero", *dst, None),
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => self.lower_simd_or_generic_loop(*kernel, *elem, inputs, *output, res_v),
            MlirOp::SimdElementalLoop {
                kernel,
                vec_ty,
                inputs,
                output,
                ..
            } => self.lower_simd_elemental_op(*kernel, *vec_ty, inputs, *output, res_v),
            MlirOp::LinalgMatmul { lhs, rhs } => self.lower_matmul_op(*lhs, *rhs, res_v),
            MlirOp::MemRefDim { buffer } => self.lower_unary_rt_import("buf_len", *buffer, res_v),
            MlirOp::MemRefLoad { buffer, index } => {
                self.lower_memref_load(*buffer, *index, res_v, res_wty);
            }
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => self.lower_memref_store(*value, *buffer, *index),
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                self.lower_arith_binary(mnemonic, *lhs, *rhs, res_wty);
                self.store_result(res_v);
            }
            MlirOp::UnaryIntrinsic { mnemonic, input } => {
                self.lower_unary(mnemonic, *input);
                self.store_result(res_v);
            }
            MlirOp::Retain { value } => self.lower_unary_rt_import("retain", *value, None),
            MlirOp::Release { value } => self.lower_unary_rt_import("release", *value, None),
            MlirOp::EnsureUnique { input } => {
                self.lower_unary_rt_import("ensure_unique", *input, res_v);
            }
            MlirOp::RuntimeCall { callee, args } => {
                self.lower_runtime_call(callee, args, res_v, res_wty);
            }
            MlirOp::ScfIf {
                cond,
                then_body,
                else_body,
            } => self.lower_scf_if(*cond, then_body, else_body, res_v),
            MlirOp::ScfFor {
                iv,
                lower,
                upper,
                iter_args,
                body,
            } => self.lower_scf_for((*iv, *lower, *upper), iter_args, body, res_v),
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => self.lower_scf_while(init_args, cond_block, body_block, res_v),
            MlirOp::ScfYield { values } => self.lower_scf_yield_op(values, yield_locals),
            MlirOp::ScfCondition { cond, args } => {
                self.lower_scf_condition(*cond, args, yield_locals, cond_local);
            }
            MlirOp::FuncReturn { value } => return self.lower_func_return_op(*value),
        }
        false
    }

    /// Lowers `MlirOp::MemRefAlloc` into a `(rook_rt, alloc_vec)` WASM import call.
    ///
    /// # Arguments
    /// * `len` - Length [`MlirVal`].
    /// * `elem` - Element [`MlirElemTy`].
    /// * `no_na` - `no_na` buffer header invariant.
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_memref_alloc_op(
        &mut self,
        len: MlirVal,
        elem: MlirElemTy,
        no_na: bool,
        res_v: Option<MlirVal>,
    ) {
        self.push_as_i64(len);
        let code: i32 = match elem {
            MlirElemTy::I1 => 1,
            MlirElemTy::I8 => 2,
            MlirElemTy::I32 => 3,
            MlirElemTy::I64 => 4,
            MlirElemTy::F64 => 5,
        };
        self.body.push(WasmInstr::I32Const(code));
        self.body.push(WasmInstr::I32Const(i32::from(no_na)));
        self.body
            .push(WasmInstr::Call(self.reg.import_idx("rook_rt", "alloc_vec")));
        self.store_result(res_v);
    }

    /// Lowers `MlirOp::SimdElementalLoop` by extracting its element type and dispatching `lower_simd_or_generic_loop`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `vec_ty` - Vector or scalar [`MlirType`].
    /// * `inputs` - Input buffer operands.
    /// * `output` - Output buffer operand.
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_simd_elemental_op(
        &mut self,
        kernel: ElementalKernelOp,
        vec_ty: MlirType,
        inputs: &[MlirVal],
        output: MlirVal,
        res_v: Option<MlirVal>,
    ) {
        let elem = match vec_ty {
            MlirType::Vector { elem, .. } => elem,
            MlirType::I32 => MlirElemTy::I32,
            MlirType::Index
            | MlirType::I1
            | MlirType::I64
            | MlirType::F64
            | MlirType::MemRef1D(_)
            | MlirType::MemRef2D(_)
            | MlirType::SexpStruct
            | MlirType::LlvmPtr => MlirElemTy::F64,
        };
        self.lower_simd_or_generic_loop(kernel, elem, inputs, output, res_v);
    }

    /// Lowers `MlirOp::LinalgMatmul` into a `(rook_rt, matmul_blas)` WASM import call.
    ///
    /// # Arguments
    /// * `lhs` - Left matrix [`MlirVal`].
    /// * `rhs` - Right matrix [`MlirVal`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_matmul_op(&mut self, lhs: MlirVal, rhs: MlirVal, res_v: Option<MlirVal>) {
        let (ll, _) = self.local_of(lhs);
        let (rl, _) = self.local_of(rhs);
        self.body.push(WasmInstr::LocalGet(ll));
        self.body.push(WasmInstr::LocalGet(rl));
        self.body.push(WasmInstr::Call(
            self.reg.import_idx("rook_rt", "matmul_blas"),
        ));
        self.store_result(res_v);
    }

    /// Lowers a single-operand `("rook_rt", import_name)` call (`fill_zero`, `buf_len`, `retain`, `release`, `ensure_unique`).
    ///
    /// # Arguments
    /// * `import_name` - `"rook_rt"` import function name.
    /// * `arg` - Single [`MlirVal`] operand.
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_unary_rt_import(&mut self, import_name: &str, arg: MlirVal, res_v: Option<MlirVal>) {
        let (al, _) = self.local_of(arg);
        self.body.push(WasmInstr::LocalGet(al));
        self.body
            .push(WasmInstr::Call(self.reg.import_idx("rook_rt", import_name)));
        self.store_result(res_v);
    }

    /// Lowers `MlirOp::ScfYield` into `LocalGet`/`LocalSet` pairs targeting `yield_locals`.
    ///
    /// # Arguments
    /// * `values` - Yielded [`MlirVal`]s.
    /// * `yield_locals` - Destination WASM local indices.
    fn lower_scf_yield_op(&mut self, values: &[MlirVal], yield_locals: &[u32]) {
        for (yv, &dst_loc) in values.iter().zip(yield_locals.iter()) {
            let (yl, _) = self.local_of(*yv);
            self.body.push(WasmInstr::LocalGet(yl));
            self.body.push(WasmInstr::LocalSet(dst_loc));
        }
    }

    /// Lowers `MlirOp::FuncReturn` and returns `true`.
    ///
    /// # Arguments
    /// * `value` - Returned [`MlirVal`].
    ///
    /// # Returns
    /// Always `true`.
    fn lower_func_return_op(&mut self, value: MlirVal) -> bool {
        let (vl, vty) = self.local_of(value);
        if vty == self.fn_ret_ty {
            self.body.push(WasmInstr::LocalGet(vl));
        } else {
            push_zero_for_type(self.fn_ret_ty, &mut self.body);
        }
        self.body.push(WasmInstr::Return);
        true
    }

    /// Lowers a `MemRefLoad` operation onto `self.body`.
    ///
    /// # Arguments
    /// * `buffer` - Base buffer [`MlirVal`].
    /// * `index` - Element index [`MlirVal`].
    /// * `res_v` - Optional destination [`MlirVal`].
    /// * `res_wty` - Result [`WasmValType`].
    fn lower_memref_load(
        &mut self,
        buffer: MlirVal,
        index: MlirVal,
        res_v: Option<MlirVal>,
        res_wty: WasmValType,
    ) {
        self.push_memref_addr(buffer, index, res_wty);
        match res_wty {
            WasmValType::F64 => self.body.push(WasmInstr::F64Load {
                align: 3,
                offset: 0,
            }),
            WasmValType::I64 => self.body.push(WasmInstr::I64Load {
                align: 3,
                offset: 0,
            }),
            WasmValType::V128 => self.body.push(WasmInstr::V128Load {
                align: 3,
                offset: 0,
            }),
            WasmValType::I32 | WasmValType::F32 => {
                self.body.push(WasmInstr::I32Load {
                    align: 2,
                    offset: 0,
                });
            }
        }
        self.store_result(res_v);
    }

    /// Lowers a `MemRefStore` operation onto `self.body`.
    ///
    /// # Arguments
    /// * `value` - Stored value [`MlirVal`].
    /// * `buffer` - Destination buffer [`MlirVal`].
    /// * `index` - Target index [`MlirVal`].
    fn lower_memref_store(&mut self, value: MlirVal, buffer: MlirVal, index: MlirVal) {
        let (vl, vty) = self.local_of(value);
        self.push_memref_addr(buffer, index, vty);
        self.body.push(WasmInstr::LocalGet(vl));
        match vty {
            WasmValType::F64 => self.body.push(WasmInstr::F64Store {
                align: 3,
                offset: 0,
            }),
            WasmValType::I64 => self.body.push(WasmInstr::I64Store {
                align: 3,
                offset: 0,
            }),
            WasmValType::V128 => self.body.push(WasmInstr::V128Store {
                align: 3,
                offset: 0,
            }),
            WasmValType::I32 | WasmValType::F32 => {
                self.body.push(WasmInstr::I32Store {
                    align: 2,
                    offset: 0,
                });
            }
        }
    }

    /// Lowers an `ScfCondition` predicate and loop-carried yielded values onto `self.body`.
    ///
    /// # Arguments
    /// * `cond` - Continuation predicate [`MlirVal`].
    /// * `args` - Forwarded loop-carried [`MlirVal`]s.
    /// * `yield_locals` - Destination local slots.
    /// * `cond_local` - Optional `i32` local slot receiving predicate.
    fn lower_scf_condition(
        &mut self,
        cond: MlirVal,
        args: &[MlirVal],
        yield_locals: &[u32],
        cond_local: Option<u32>,
    ) {
        if let Some(cloc) = cond_local {
            let (cl, cty) = self.local_of(cond);
            if cty == WasmValType::I32 {
                self.body.push(WasmInstr::LocalGet(cl));
            } else {
                self.body.push(WasmInstr::I32Const(0));
            }
            self.body.push(WasmInstr::LocalSet(cloc));
        }
        for (av, &dst_loc) in args.iter().zip(yield_locals.iter()) {
            let (al, _) = self.local_of(*av);
            self.body.push(WasmInstr::LocalGet(al));
            self.body.push(WasmInstr::LocalSet(dst_loc));
        }
    }

    /// Checks whether `args` types match `sig.params`.
    ///
    /// # Arguments
    /// * `args` - Call argument [`MlirVal`]s.
    /// * `sig` - Target [`WasmFuncType`].
    ///
    /// # Returns
    /// `true` when arity and types match.
    fn args_match_sig(&self, args: &[MlirVal], sig: &WasmFuncType) -> bool {
        args.len() == sig.params.len()
            && args
                .iter()
                .zip(sig.params.iter())
                .all(|(&av, &pty)| self.local_of(av).1 == pty)
    }

    /// Pushes `buffer + (i32.wrap_i64(index) << shift)` onto `self.body`.
    ///
    /// # Arguments
    /// * `buffer` - Base pointer [`MlirVal`].
    /// * `index` - Element index [`MlirVal`].
    /// * `elem_ty` - Element [`WasmValType`].
    fn push_memref_addr(&mut self, buffer: MlirVal, index: MlirVal, elem_ty: WasmValType) {
        let (bl, _) = self.local_of(buffer);
        let (il, ity) = self.local_of(index);
        let shift: i32 = match elem_ty {
            WasmValType::F64 | WasmValType::I64 => 3,
            WasmValType::I32 | WasmValType::F32 => 2,
            WasmValType::V128 => 4,
        };
        self.body.push(WasmInstr::LocalGet(bl));
        self.body.push(WasmInstr::LocalGet(il));
        if ity == WasmValType::I64 {
            self.body.push(WasmInstr::I32WrapI64);
        }
        self.body.push(WasmInstr::I32Const(shift));
        self.body.push(WasmInstr::I32Shl);
        self.body.push(WasmInstr::I32Add);
    }

    /// Lowers a `SimdElementalLoop` or `LinalgGeneric1D` into a strip-mined `SIMD128` loop.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `elem` - [`MlirElemTy`].
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_simd_or_generic_loop(
        &mut self,
        kernel: ElementalKernelOp,
        elem: MlirElemTy,
        inputs: &[MlirVal],
        output: MlirVal,
        res_v: Option<MlirVal>,
    ) {
        let (out_loc, _) = self.local_of(output);
        let is_f64 = elem != MlirElemTy::I32;
        if matches!(elem, MlirElemTy::F64 | MlirElemTy::I32)
            && (is_f64
                || matches!(
                    kernel,
                    ElementalKernelOp::Add | ElementalKernelOp::Sub | ElementalKernelOp::Mul
                ))
        {
            let (len_l, idx_l, end_l, v128_l, f64_l) = self.ensure_simd_scratch();
            self.body.push(WasmInstr::LocalGet(out_loc));
            self.body
                .push(WasmInstr::Call(self.reg.import_idx("rook_rt", "buf_len")));
            self.body.push(WasmInstr::I32WrapI64);
            self.body.push(WasmInstr::LocalSet(len_l));
            let in_locs: Vec<u32> = inputs.iter().map(|&iv| self.local_of(iv).0).collect();
            append_raw_simd_strip_loop(
                &mut self.body,
                &SimdStripLoopSpec {
                    kernel,
                    is_f64,
                    relaxed_simd: self.relaxed_simd,
                    out_ptr_local: out_loc,
                    in_ptr_locals: &in_locs,
                    len_local: len_l,
                    scratch: (idx_l, end_l, v128_l, f64_l),
                },
            );
        }
        if let Some(rv) = res_v {
            let (rl, _) = self.local_of(rv);
            self.body.push(WasmInstr::LocalGet(out_loc));
            self.body.push(WasmInstr::LocalSet(rl));
        }
    }

    /// Lowers a scalar `ArithBinary` op.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR `arith.*` mnemonic.
    /// * `lhs` - Left [`MlirVal`].
    /// * `rhs` - Right [`MlirVal`].
    /// * `res_ty` - Result [`WasmValType`].
    fn lower_arith_binary(
        &mut self,
        mnemonic: &str,
        lhs: MlirVal,
        rhs: MlirVal,
        res_ty: WasmValType,
    ) {
        let (ll, lty) = self.local_of(lhs);
        let (rl, _) = self.local_of(rhs);
        self.body.push(WasmInstr::LocalGet(ll));
        self.body.push(WasmInstr::LocalGet(rl));
        match (mnemonic, lty) {
            ("arith.addf", _) => self.body.push(WasmInstr::F64Add),
            ("arith.subf", _) => self.body.push(WasmInstr::F64Sub),
            ("arith.mulf", _) => self.body.push(WasmInstr::F64Mul),
            ("arith.divf", _) => self.body.push(WasmInstr::F64Div),
            ("arith.addi", WasmValType::I64) => self.body.push(WasmInstr::I64Add),
            ("arith.subi", WasmValType::I64) => self.body.push(WasmInstr::I64Sub),
            ("arith.muli", WasmValType::I64) => self.body.push(WasmInstr::I64Mul),
            ("arith.divsi", WasmValType::I64) => self.body.push(WasmInstr::I64DivS),
            ("arith.addi", _) => self.body.push(WasmInstr::I32Add),
            ("arith.subi", _) => self.body.push(WasmInstr::I32Sub),
            ("arith.muli", _) => self.body.push(WasmInstr::I32Mul),
            ("arith.divsi", _) => self.body.push(WasmInstr::I32DivS),
            ("arith.cmpf", _) => {
                self.body.push(WasmInstr::F64Eq);
                if res_ty == WasmValType::I64 {
                    self.body.push(WasmInstr::I64ExtendI32S);
                }
            }
            ("arith.cmpi", WasmValType::I64) => {
                self.body.push(WasmInstr::I64Eq);
                if res_ty == WasmValType::I64 {
                    self.body.push(WasmInstr::I64ExtendI32S);
                }
            }
            ("arith.cmpi", _) => {
                self.body.push(WasmInstr::I32Eq);
                if res_ty == WasmValType::I64 {
                    self.body.push(WasmInstr::I64ExtendI32S);
                }
            }
            _ => {
                self.body.push(WasmInstr::Drop);
                self.body.push(WasmInstr::Drop);
                push_zero_for_type(res_ty, &mut self.body);
            }
        }
    }

    /// Lowers a scalar `UnaryIntrinsic` op.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR mnemonic (`arith.negf`, `math.sqrt`, etc.).
    /// * `input` - Input [`MlirVal`].
    fn lower_unary(&mut self, mnemonic: &str, input: MlirVal) {
        let (il, ity) = self.local_of(input);
        if ity == WasmValType::F64 {
            self.body.push(WasmInstr::LocalGet(il));
            match mnemonic {
                "arith.negf" => self.body.push(WasmInstr::F64Neg),
                "math.sqrt" => self.body.push(WasmInstr::F64Sqrt),
                _ => {
                    self.body.push(WasmInstr::F64Const(0.0));
                    self.body.push(WasmInstr::F64Add);
                }
            }
        } else if ity == WasmValType::I64 {
            self.body.push(WasmInstr::I64Const(0));
            self.body.push(WasmInstr::LocalGet(il));
            self.body.push(WasmInstr::I64Sub);
        } else {
            self.body.push(WasmInstr::I32Const(0));
            self.body.push(WasmInstr::LocalGet(il));
            self.body.push(WasmInstr::I32Sub);
        }
    }

    /// Lowers an in-module or imported `RuntimeCall`.
    ///
    /// # Arguments
    /// * `callee` - Symbol name.
    /// * `args` - Argument [`MlirVal`]s.
    /// * `res_v` - Optional result [`MlirVal`].
    /// * `res_wty` - Result [`WasmValType`].
    fn lower_runtime_call(
        &mut self,
        callee: &str,
        args: &[MlirVal],
        res_v: Option<MlirVal>,
        res_wty: WasmValType,
    ) {
        let mut param_tys = Vec::with_capacity(args.len());
        for &av in args {
            let (al, aty) = self.local_of(av);
            self.body.push(WasmInstr::LocalGet(al));
            param_tys.push(aty);
        }
        let call_sig = WasmFuncType {
            params: param_tys,
            results: res_v.map_or_else(Vec::new, |_| vec![res_wty]),
        };
        if let Some(&(fn_idx, ref def_sig)) = self.reg.defined.get(callee)
            && *def_sig == call_sig
        {
            self.body.push(WasmInstr::Call(fn_idx));
            self.store_result(res_v);
            return;
        }
        let imp_sym = external_call_import_name(callee, &call_sig);
        let imp_idx = self.reg.import_idx("env", &imp_sym);
        self.body.push(WasmInstr::Call(imp_idx));
        self.store_result(res_v);
    }

    /// Lowers an `scf.if` diamond into structured WebAssembly `if ... else ... end`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`MlirVal`].
    /// * `then_body` - `then` [`MlirBlock`].
    /// * `else_body` - `else` [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_scf_if(
        &mut self,
        cond: MlirVal,
        then_body: &MlirBlock,
        else_body: &MlirBlock,
        res_v: Option<MlirVal>,
    ) {
        let (cl, cty) = self.local_of(cond);
        if cty == WasmValType::I32 {
            self.body.push(WasmInstr::LocalGet(cl));
        } else {
            self.body.push(WasmInstr::I32Const(0));
        }
        let yield_locs: Vec<u32> = res_v.map_or_else(Vec::new, |rv| vec![self.local_of(rv).0]);
        self.body.push(WasmInstr::If(None));
        let _ = self.lower_block(then_body, &yield_locs, None);
        self.body.push(WasmInstr::Else);
        let _ = self.lower_block(else_body, &yield_locs, None);
        self.body.push(WasmInstr::End);
    }

    /// Lowers a counted `scf.for` loop into structured WebAssembly `block { loop { br_if 1 ... br 0 } }`.
    ///
    /// # Arguments
    /// * `bounds` - `(iv, lower, upper)` induction variable and inclusive range [`MlirVal`]s.
    /// * `iter_args` - `(param, init, ty)` loop-carried bindings.
    /// * `body` - Loop body [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_scf_for(
        &mut self,
        bounds: (MlirVal, MlirVal, MlirVal),
        iter_args: &[(MlirVal, MlirVal, MlirType)],
        body: &MlirBlock,
        res_v: Option<MlirVal>,
    ) {
        let (iv, lower, upper) = bounds;
        let (iv_loc, _) = self.local_of(iv);
        self.push_as_i64(lower);
        self.body.push(WasmInstr::LocalSet(iv_loc));
        let mut iter_locs = Vec::with_capacity(iter_args.len());
        for &(pv, init_v, _) in iter_args {
            let (pl, _) = self.local_of(pv);
            let (il, _) = self.local_of(init_v);
            self.body.push(WasmInstr::LocalGet(il));
            self.body.push(WasmInstr::LocalSet(pl));
            iter_locs.push(pl);
        }
        self.body.push(WasmInstr::Block(None));
        self.body.push(WasmInstr::Loop(None));
        self.body.push(WasmInstr::LocalGet(iv_loc));
        self.push_as_i64(upper);
        self.body.push(WasmInstr::I64GtS);
        self.body.push(WasmInstr::BrIf(1));
        let term = self.lower_block(body, &iter_locs, None);
        if !term {
            self.body.push(WasmInstr::LocalGet(iv_loc));
            self.body.push(WasmInstr::I64Const(1));
            self.body.push(WasmInstr::I64Add);
            self.body.push(WasmInstr::LocalSet(iv_loc));
            self.body.push(WasmInstr::Br(0));
        }
        self.body.push(WasmInstr::End);
        self.body.push(WasmInstr::End);
        if let (Some(rv), Some(&first_iter_loc)) = (res_v, iter_locs.first()) {
            let (rl, _) = self.local_of(rv);
            self.body.push(WasmInstr::LocalGet(first_iter_loc));
            self.body.push(WasmInstr::LocalSet(rl));
        }
    }

    /// Lowers an `scf.while` loop into structured WebAssembly `block { loop { <cond>; i32.eqz; br_if 1; <body>; br 0 } }`.
    ///
    /// # Arguments
    /// * `init_args` - `(param, init, ty)` loop-carried bindings.
    /// * `cond_block` - Condition [`MlirBlock`].
    /// * `body_block` - Body [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn lower_scf_while(
        &mut self,
        init_args: &[(MlirVal, MlirVal, MlirType)],
        cond_block: &MlirBlock,
        body_block: &MlirBlock,
        res_v: Option<MlirVal>,
    ) {
        let mut iter_locs = Vec::with_capacity(init_args.len());
        for &(pv, init_v, _) in init_args {
            let (pl, _) = self.local_of(pv);
            let (il, _) = self.local_of(init_v);
            self.body.push(WasmInstr::LocalGet(il));
            self.body.push(WasmInstr::LocalSet(pl));
            iter_locs.push(pl);
        }
        let cond_loc = self.alloc_local(WasmValType::I32);
        self.body.push(WasmInstr::Block(None));
        self.body.push(WasmInstr::Loop(None));
        let _ = self.lower_block(cond_block, &iter_locs, Some(cond_loc));
        self.body.push(WasmInstr::LocalGet(cond_loc));
        self.body.push(WasmInstr::I32Eqz);
        self.body.push(WasmInstr::BrIf(1));
        let term = self.lower_block(body_block, &iter_locs, None);
        if !term {
            self.body.push(WasmInstr::Br(0));
        }
        self.body.push(WasmInstr::End);
        self.body.push(WasmInstr::End);
        if let (Some(rv), Some(&first_iter_loc)) = (res_v, iter_locs.first()) {
            let (rl, _) = self.local_of(rv);
            self.body.push(WasmInstr::LocalGet(first_iter_loc));
            self.body.push(WasmInstr::LocalSet(rl));
        }
    }
}

/// Lowers one [`MlirFunc`] into a [`WasmDefinedFunc`] plus its per-instruction 1-based source line map.
///
/// # Arguments
/// * `func` - Source [`MlirFunc`].
/// * `wasm` - Mutable [`WasmModule`] type registry.
/// * `reg` - Module call registry.
/// * `relaxed_simd` - Whether `+relaxed-simd` is enabled.
/// * `tail_call` - Whether `+tail-call` is enabled.
///
/// # Returns
/// Pair `(WasmDefinedFunc, instr_source_lines)`.
fn lower_single_func(
    func: &MlirFunc,
    wasm: &mut WasmModule,
    reg: &ModuleCallRegistry,
    relaxed_simd: bool,
    tail_call: bool,
) -> (WasmDefinedFunc, BTreeMap<usize, u32>) {
    let param_tys: Vec<WasmValType> = func
        .params
        .iter()
        .map(|&(_, pty)| mlir_type_to_wasm(pty))
        .collect();
    let fn_ret_ty = mlir_type_to_wasm(func.ret_ty);
    let type_idx = wasm.intern_type(WasmFuncType {
        params: param_tys,
        results: vec![fn_ret_ty],
    });

    let mut all_val_tys: BTreeMap<MlirVal, WasmValType> = BTreeMap::new();
    collect_wasm_val_tys(&func.body, &mut all_val_tys);

    let num_params = u32::try_from(func.params.len()).unwrap_or(0);
    let mut val_locals: BTreeMap<MlirVal, (u32, WasmValType)> = BTreeMap::new();
    for (idx, &(pv, pty)) in func.params.iter().enumerate() {
        val_locals.insert(
            pv,
            (u32::try_from(idx).unwrap_or(0), mlir_type_to_wasm(pty)),
        );
    }

    let mut extra_locals = Vec::new();
    for (&v, &wty) in &all_val_tys {
        val_locals.entry(v).or_insert_with(|| {
            let lidx = num_params.saturating_add(u32::try_from(extra_locals.len()).unwrap_or(0));
            extra_locals.push(wty);
            (lidx, wty)
        });
    }

    let mut lowerer = WasmFuncLowerer {
        body: Vec::with_capacity(64),
        extra_locals,
        num_params,
        val_locals,
        reg,
        fn_ret_ty,
        relaxed_simd,
        tail_call,
        simd_scratch: None,
        instr_lines: BTreeMap::new(),
    };
    let terminated = lowerer.lower_block(&func.body, &[], None);
    if !terminated {
        push_zero_for_type(fn_ret_ty, &mut lowerer.body);
    }
    (
        WasmDefinedFunc {
            debug_name: format!("rook_fn_{}", func.sym_name),
            type_idx,
            locals: lowerer.extra_locals,
            body: lowerer.body,
        },
        lowerer.instr_lines,
    )
}

/// Parses an MLIR `ArithConstant` literal and pushes the matching WebAssembly constant opcode.
///
/// # Arguments
/// * `lit` - Raw MLIR constant literal (`"true"`, `"42"`, `"0x3ff0000000000000"`, `"1.5"`).
/// * `ty` - Target [`WasmValType`].
/// * `body` - Destination instruction buffer.
fn emit_const_literal(lit: &str, ty: WasmValType, body: &mut Vec<WasmInstr>) {
    match ty {
        WasmValType::I32 | WasmValType::F32 => {
            let val = if lit == "true" {
                1_i32
            } else if lit == "false" {
                0_i32
            } else {
                lit.parse::<i32>().unwrap_or(0)
            };
            body.push(WasmInstr::I32Const(val));
        }
        WasmValType::I64 => {
            let val = lit.parse::<i64>().unwrap_or(0);
            body.push(WasmInstr::I64Const(val));
        }
        WasmValType::F64 => {
            let val = lit.strip_prefix("0x").map_or_else(
                || lit.parse::<f64>().unwrap_or(0.0),
                |hex_bits| u64::from_str_radix(hex_bits, 16).map_or(0.0, f64::from_bits),
            );
            body.push(WasmInstr::F64Const(val));
        }
        WasmValType::V128 => push_zero_for_type(WasmValType::V128, body),
    }
}
