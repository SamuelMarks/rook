// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Shared-memory `< 2 KiB` `SIMD128` WebAssembly JIT kernel emitter (`rook-codegen::wasm_emit::simd_jit`).

use super::{
    TypedWasmModule, Validated, WasmDefinedFunc, WasmExport, WasmExportKind, WasmFuncType,
    WasmImport, WasmImportKind, WasmInstr, WasmMemoryLimits, WasmModule, WasmValType, wasm_mod_err,
};
use crate::mlir::{ElementalKernelOp, MlirElemTy};
use rook_error::RookResult;

/// Pluggable host callback port for self-hosting in-browser / V8 shared-memory WebAssembly JIT.
///
/// Allows `rook-wasm` to compile a hot vector or scalar kernel into a `< 2 KiB` `.wasm` module
/// importing `(import "env" "memory" (memory ...))`, pass the bytes to the host JavaScript
/// `new WebAssembly.Instance(new WebAssembly.Module(bytes), { env: { memory } })` loader, and
/// invoke the compiled native SIMD function directly over `rook-wasm`'s own linear memory with
/// zero buffer copies.
pub trait SharedMemoryWasmJitPort {
    /// Compiles and executes an exported shared-memory kernel over `wasm_bytes`.
    ///
    /// # Arguments
    /// * `wasm_bytes` - Validated `.wasm` module importing `("env", "memory")`.
    /// * `export_name` - Exported kernel symbol name (e.g., `"rook_jit_kernel"`).
    /// * `out_ptr` - Destination 32-bit byte offset in shared linear memory.
    /// * `in_ptrs` - Input 32-bit byte offsets in shared linear memory (`1..=4` slices).
    /// * `elem_len` - Number of elements to process.
    ///
    /// # Returns
    /// `Ok(out_ptr)` on successful kernel execution.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::WasmRuntimeExecFailed`] (`E0909`) if host compilation or execution traps.
    fn instantiate_and_run_simd_kernel(
        &mut self,
        wasm_bytes: &[u8],
        export_name: &str,
        out_ptr: u32,
        in_ptrs: &[u32],
        elem_len: u32,
    ) -> RookResult<u32>;
}

/// Strongly-typed configuration bundle for emitting a strip-mined `SIMD128` vector + scalar remainder loop.
pub struct SimdStripLoopSpec<'a> {
    /// Elemental operation kind (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`, `Sqrt`).
    pub kernel: ElementalKernelOp,
    /// `true` for `f64x2` / `f64` lanes, `false` for `i32x4` / `i32` lanes.
    pub is_f64: bool,
    /// `true` to lower fused multiply-add kernels via `f64x2.relaxed_madd`.
    pub relaxed_simd: bool,
    /// Local index holding the destination 32-bit byte pointer.
    pub out_ptr_local: u32,
    /// Local indices holding the `1..=4` input 32-bit byte pointers.
    pub in_ptr_locals: &'a [u32],
    /// Local index holding the `i32` element count.
    pub len_local: u32,
    /// Scratch locals `(idx_i32, vec_end_i32, tmp_v128, tmp_f64)`.
    pub scratch: (u32, u32, u32, u32),
}

/// Emits a validated `< 2 KiB` `.wasm` SIMD128 kernel importing `("env", "memory")` for in-browser JIT.
///
/// Exported signature: `(func (export "<export_name>") (param $out i32) (param $in0.. i32) (param $len i32) (result i32))`
/// returning `$out` after computing `elem_len` elements via `v128` (`f64x2` / `i32x4`) + scalar remainder.
///
/// # Arguments
/// * `export_name` - Exported kernel function name.
/// * `kernel` - [`ElementalKernelOp`] (`Add`, `Sub`, `Mul`, `Div`, `Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`, `Sqrt`).
/// * `elem` - Element scalar type (`F64` or `I32`).
/// * `min_pages` - Minimum imported linear-memory page count (`>= 1`).
/// * `relaxed_simd` - When `true`, lowers `Fma`/`Fms`/`ScaledMulAdd`/`SumSq2` via `f64x2.relaxed_madd`.
///
/// # Returns
/// Validated [`TypedWasmModule<Validated>`] ready for `.encode_binary()` or `.print_wat()`.
///
/// # Errors
/// Returns [`rook_error::RookError::WasmModuleInvalid`] (`E0905`) if `elem` is not `F64` or `I32`.
pub fn emit_shared_memory_simd_kernel_wasm(
    export_name: &str,
    kernel: ElementalKernelOp,
    elem: MlirElemTy,
    min_pages: u32,
    relaxed_simd: bool,
) -> RookResult<TypedWasmModule<Validated>> {
    let is_f64 = match elem {
        MlirElemTy::F64 => true,
        MlirElemTy::I32 => false,
        MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I64 => {
            return Err(wasm_mod_err(
                "lower",
                format!("unsupported SIMD JIT element type '{}'", elem.as_str()),
            ));
        }
    };
    if !is_f64
        && !matches!(
            kernel,
            ElementalKernelOp::Add | ElementalKernelOp::Sub | ElementalKernelOp::Mul
        )
    {
        return Err(wasm_mod_err(
            "lower",
            format!(
                "integer i32x4 SIMD kernel does not support '{}'",
                kernel.as_str()
            ),
        ));
    }
    let arity: u32 = match kernel {
        ElementalKernelOp::Sqrt => 1,
        ElementalKernelOp::Add
        | ElementalKernelOp::Sub
        | ElementalKernelOp::Mul
        | ElementalKernelOp::Div
        | ElementalKernelOp::SumSq2 => 2,
        ElementalKernelOp::Fma | ElementalKernelOp::Fms | ElementalKernelOp::SubAdd => 3,
        ElementalKernelOp::ScaledMulAdd => 4,
    };

    let total_params = usize::try_from(arity.saturating_add(2)).unwrap_or(3);
    let mut module = WasmModule {
        module_name: Some("rook_simd_jit".to_owned()),
        imports: vec![WasmImport {
            module: "env".to_owned(),
            name: "memory".to_owned(),
            kind: WasmImportKind::Memory(WasmMemoryLimits {
                min_pages: min_pages.max(1),
                max_pages: None,
                shared: false,
            }),
        }],
        exports: vec![WasmExport {
            name: export_name.to_owned(),
            kind: WasmExportKind::Func,
            index: 0,
        }],
        emit_name_section: false,
        ..WasmModule::default()
    };
    let sig = WasmFuncType {
        params: vec![WasmValType::I32; total_params],
        results: vec![WasmValType::I32],
    };
    let tidx = module.intern_type(sig);

    let len_local = arity.saturating_add(1);
    let idx_local = arity.saturating_add(2);
    let vec_end_local = arity.saturating_add(3);
    let tmp_v128_local = arity.saturating_add(4);
    let tmp_f64_local = arity.saturating_add(5);

    let mut body = Vec::with_capacity(96);
    let in_locals: Vec<u32> = (1..=arity).collect();
    append_raw_simd_strip_loop(
        &mut body,
        &SimdStripLoopSpec {
            kernel,
            is_f64,
            relaxed_simd,
            out_ptr_local: 0,
            in_ptr_locals: &in_locals,
            len_local,
            scratch: (idx_local, vec_end_local, tmp_v128_local, tmp_f64_local),
        },
    );
    body.push(WasmInstr::LocalGet(0));

    module.funcs.push(WasmDefinedFunc {
        debug_name: export_name.to_owned(),
        type_idx: tidx,
        locals: vec![
            WasmValType::I32,
            WasmValType::I32,
            WasmValType::V128,
            WasmValType::F64,
        ],
        body,
    });
    TypedWasmModule::new(module).validate()
}

/// Appends a strip-mined `v128` (`f64x2` / `i32x4`) main loop + scalar remainder epilogue into `body`.
///
/// # Arguments
/// * `body` - Destination [`WasmInstr`] buffer.
/// * `spec` - [`SimdStripLoopSpec`] bundling kernel, element width, pointer locals, and scratch slots.
pub fn append_raw_simd_strip_loop(body: &mut Vec<WasmInstr>, spec: &SimdStripLoopSpec<'_>) {
    let (idx_local, vec_end_local, _, tmp_f64) = spec.scratch;
    let lanes_i32: i32 = if spec.is_f64 { 2 } else { 4 };
    let mask_i32: i32 = if spec.is_f64 { -2 } else { -4 };
    let shift_i32: i32 = if spec.is_f64 { 3 } else { 2 };
    let in_loc = |pos: usize| {
        spec.in_ptr_locals
            .get(pos)
            .copied()
            .unwrap_or(spec.out_ptr_local)
    };
    let ins = [in_loc(0), in_loc(1), in_loc(2), in_loc(3)];

    body.push(WasmInstr::I32Const(0));
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::LocalGet(spec.len_local));
    body.push(WasmInstr::I32Const(mask_i32));
    body.push(WasmInstr::I32And);
    body.push(WasmInstr::LocalSet(vec_end_local));

    body.push(WasmInstr::Block(None));
    body.push(WasmInstr::Loop(None));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::LocalGet(vec_end_local));
    body.push(WasmInstr::I32GeS);
    body.push(WasmInstr::BrIf(1));

    push_elem_addr(body, spec.out_ptr_local, idx_local, shift_i32);
    emit_simd_vec_expr(body, spec, ins, shift_i32);
    body.push(WasmInstr::V128Store {
        align: 3,
        offset: 0,
    });

    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(lanes_i32));
    body.push(WasmInstr::I32Add);
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::Br(0));
    body.push(WasmInstr::End);
    body.push(WasmInstr::End);

    body.push(WasmInstr::Block(None));
    body.push(WasmInstr::Loop(None));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::LocalGet(spec.len_local));
    body.push(WasmInstr::I32GeS);
    body.push(WasmInstr::BrIf(1));

    push_elem_addr(body, spec.out_ptr_local, idx_local, shift_i32);
    emit_simd_rem_scalar_expr(
        body,
        spec.kernel,
        spec.is_f64,
        ins,
        (idx_local, shift_i32, tmp_f64),
    );
    if spec.is_f64 {
        body.push(WasmInstr::F64Store {
            align: 3,
            offset: 0,
        });
    } else {
        body.push(WasmInstr::I32Store {
            align: 2,
            offset: 0,
        });
    }

    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(1));
    body.push(WasmInstr::I32Add);
    body.push(WasmInstr::LocalSet(idx_local));
    body.push(WasmInstr::Br(0));
    body.push(WasmInstr::End);
    body.push(WasmInstr::End);
}

/// Pushes `base_ptr + (idx << elem_shift)` onto the WebAssembly operand stack.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `base_local` - Base byte pointer local.
/// * `idx_local` - Element index local.
/// * `elem_shift` - Byte-stride shift (`3` for `f64`, `2` for `i32`).
fn push_elem_addr(body: &mut Vec<WasmInstr>, base_local: u32, idx_local: u32, elem_shift: i32) {
    body.push(WasmInstr::LocalGet(base_local));
    body.push(WasmInstr::LocalGet(idx_local));
    body.push(WasmInstr::I32Const(elem_shift));
    body.push(WasmInstr::I32Shl);
    body.push(WasmInstr::I32Add);
}

/// Loads one `v128` vector from `base_local + (idx_local << elem_shift)`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `base_local` - Input slice pointer local.
/// * `idx_local` - Element index local.
/// * `elem_shift` - Byte-stride shift (`3` or `2`).
fn push_v128_at(body: &mut Vec<WasmInstr>, base_local: u32, idx_local: u32, elem_shift: i32) {
    push_elem_addr(body, base_local, idx_local, elem_shift);
    body.push(WasmInstr::V128Load {
        align: 3,
        offset: 0,
    });
}

/// Emits the `v128` vector expression for `spec.kernel` onto `body`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `spec` - [`SimdStripLoopSpec`].
/// * `ins` - Four input pointer locals.
/// * `shift` - Byte-stride shift.
fn emit_simd_vec_expr(
    body: &mut Vec<WasmInstr>,
    spec: &SimdStripLoopSpec<'_>,
    ins: [u32; 4],
    shift: i32,
) {
    let [in0, in1, in2, in3] = ins;
    let (idx_local, _, tmp_v128, _) = spec.scratch;
    match (spec.kernel, spec.is_f64) {
        (ElementalKernelOp::Add, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Add);
        }
        (ElementalKernelOp::Add, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Add);
        }
        (ElementalKernelOp::Sub, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Sub);
        }
        (ElementalKernelOp::Sub, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Sub);
        }
        (ElementalKernelOp::Mul, true) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Mul);
        }
        (ElementalKernelOp::Mul, false) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::I32x4Mul);
        }
        (ElementalKernelOp::Div, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Div);
        }
        (ElementalKernelOp::Sqrt, _) => {
            push_v128_at(body, in0, idx_local, shift);
            body.push(WasmInstr::F64x2Sqrt);
        }
        (ElementalKernelOp::Fma, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            if spec.relaxed_simd {
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Add);
            }
        }
        (ElementalKernelOp::Fms, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            if spec.relaxed_simd {
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Neg);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in2, idx_local, shift);
                body.push(WasmInstr::F64x2Sub);
            }
        }
        (ElementalKernelOp::SubAdd, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Sub);
            push_v128_at(body, in2, idx_local, shift);
            body.push(WasmInstr::F64x2Add);
        }
        (ElementalKernelOp::ScaledMulAdd, _) => {
            push_v128_at(body, in0, idx_local, shift);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::F64x2Mul);
            push_v128_at(body, in2, idx_local, shift);
            if spec.relaxed_simd {
                push_v128_at(body, in3, idx_local, shift);
                body.push(WasmInstr::F64x2RelaxedMadd);
            } else {
                body.push(WasmInstr::F64x2Mul);
                push_v128_at(body, in3, idx_local, shift);
                body.push(WasmInstr::F64x2Add);
            }
        }
        (ElementalKernelOp::SumSq2, _) => {
            push_v128_at(body, in0, idx_local, shift);
            body.push(WasmInstr::LocalTee(tmp_v128));
            body.push(WasmInstr::LocalGet(tmp_v128));
            body.push(WasmInstr::F64x2Mul);
            push_v128_at(body, in1, idx_local, shift);
            body.push(WasmInstr::LocalTee(tmp_v128));
            body.push(WasmInstr::LocalGet(tmp_v128));
            body.push(WasmInstr::F64x2Mul);
            body.push(WasmInstr::F64x2Add);
        }
    }
}

/// Emits the scalar remainder expression for `kernel` onto `body`.
///
/// # Arguments
/// * `body` - Destination instruction vector.
/// * `kernel` - [`ElementalKernelOp`].
/// * `is_f64` - `true` for `f64`, `false` for `i32`.
/// * `ins` - Four input pointer locals.
/// * `idx_shift_tmp` - Triple `(idx_local, elem_shift, tmp_f64_local)`.
fn emit_simd_rem_scalar_expr(
    body: &mut Vec<WasmInstr>,
    kernel: ElementalKernelOp,
    is_f64: bool,
    ins: [u32; 4],
    idx_shift_tmp: (u32, i32, u32),
) {
    let [in0, in1, in2, in3] = ins;
    let (idx_local, shift, tmp_f64) = idx_shift_tmp;
    let load_sc = |b: &mut Vec<WasmInstr>, ptr_loc: u32| {
        push_elem_addr(b, ptr_loc, idx_local, shift);
        if is_f64 {
            b.push(WasmInstr::F64Load {
                align: 3,
                offset: 0,
            });
        } else {
            b.push(WasmInstr::I32Load {
                align: 2,
                offset: 0,
            });
        }
    };
    match (kernel, is_f64) {
        (ElementalKernelOp::Add, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::Add, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Add);
        }
        (ElementalKernelOp::Sub, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Sub);
        }
        (ElementalKernelOp::Sub, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Sub);
        }
        (ElementalKernelOp::Mul, true) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
        }
        (ElementalKernelOp::Mul, false) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::I32Mul);
        }
        (ElementalKernelOp::Div, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Div);
        }
        (ElementalKernelOp::Sqrt, _) => {
            load_sc(body, in0);
            body.push(WasmInstr::F64Sqrt);
        }
        (ElementalKernelOp::Fma, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::Fms, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Sub);
        }
        (ElementalKernelOp::SubAdd, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Sub);
            load_sc(body, in2);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::ScaledMulAdd, _) => {
            load_sc(body, in0);
            load_sc(body, in1);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in2);
            body.push(WasmInstr::F64Mul);
            load_sc(body, in3);
            body.push(WasmInstr::F64Add);
        }
        (ElementalKernelOp::SumSq2, _) => {
            load_sc(body, in0);
            body.push(WasmInstr::LocalTee(tmp_f64));
            body.push(WasmInstr::LocalGet(tmp_f64));
            body.push(WasmInstr::F64Mul);
            load_sc(body, in1);
            body.push(WasmInstr::LocalTee(tmp_f64));
            body.push(WasmInstr::LocalGet(tmp_f64));
            body.push(WasmInstr::F64Mul);
            body.push(WasmInstr::F64Add);
        }
    }
}
