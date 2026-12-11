# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for WebAssembly Basic C ABI and 32/64-bit Header Parity.

id = DOM13-WASM-001
domain = 13
title = WebAssembly Basic C ABI sret lowering and fixed-width VecHeader parity
contract = On wasm32 and wasm64 targets, multi-field 16-byte Sexp structs pass indirectly via sret(%rook.sexp) / pointer parameters under CallingConvAbi::WasmBasicCAbi, while VecHeader and NativeKernelDescriptor preserve fixed-width u64 layout invariants across 32-bit and 64-bit linear memories.

case = wasm_sret_16byte_sexp | rook-fc1 --emit-llvm --target wasm32-wasip1 => abi=wasm-basic-c-sret
case = wasm32_datalayout | rook-fc1 --emit-llvm --target wasm32-unknown-unknown => e-m:e-p:32:32
case = wasm_no_libm_fma_trap | rook-fc1 --emit-llvm -O3 --target wasm32-wasip1 => fmul contract <2 x double>
case = wasm_export_attr | rook-fc1 --emit-llvm -O3 --target wasm32-unknown-unknown => "wasm-export-name"="rook_fn_
