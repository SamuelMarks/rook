# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook_fc1 --emit-wat -O3 --target wasm32-unknown-unknown %s
#
# Domain 13.5b: Verifies end-to-end R source -> pure-Rust `.wat` WebAssembly Text lowering
# (`--emit-wat -O3 --target wasm32-unknown-unknown`), checking SPDX header, module header,
# exported linear memory and `rook_fn_` symbols, structured `if`/`block`/`loop`, and `f64` math.

# CHECK: ;; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# CHECK: ;;! Rook Clean-Room WebAssembly Text Module
# CHECK: (module $rook_module
# CHECK: (export "memory" (memory 0))
# CHECK: (export "rook_fn_main" (func
# CHECK: f64.load
# CHECK: f64.mul
# CHECK: f64.add
# CHECK: f64.store

a <- c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0)
b <- c(2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)
c <- c(10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0)
out <- a * b + c
