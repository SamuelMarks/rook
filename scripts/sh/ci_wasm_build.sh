#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_wasm_build.sh
# @module ci_wasm_build
# @brief Builds host `rook`, WASI `rook.wasm`/`rook-fc1.wasm`, and freestanding `rook_wasm.wasm` for CI.

set -eu

CI_WASM_BUILD_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_WASM_BUILD_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_WASM_BUILD_ROOT}/scripts/sh/lib/rook_types.sh"

# @function optimize_and_validate_wasm_module
# @arg $1 input_wasm:path - Unoptimized `.wasm` binary emitted by Cargo.
# @arg $2 output_wasm:path - Destination `.wasm` path written by `wasm-opt`.
# @return Superoptimizes `input_wasm` with Binaryen `wasm-opt -O3` and validates via `wasm-tools`.
# @error ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
optimize_and_validate_wasm_module() {
    input_wasm="$1"
    output_wasm="$2"
    rook_require_file "input_wasm" "${input_wasm}"
    rook_run_cmd wasm-opt -O3 --converge \
        --enable-simd --enable-bulk-memory --enable-sign-ext \
        --enable-nontrapping-float-to-int --enable-mutable-globals \
        --enable-reference-types --enable-multivalue \
        --strip-dwarf --strip-producers \
        "${input_wasm}" -o "${output_wasm}"
    rook_run_cmd wasm-tools validate --features all "${output_wasm}"
}

# @function run_ci_wasm_build
# @arg $1 out_dir:path - Staging directory (`${RUNNER_TEMP}/wasm-ci`) receiving optimized `.wasm` outputs.
# @arg $2 target_dir:path - Cargo `target` directory containing compiled WASM artifacts.
# @return Builds host & WASM binaries, runs `wasm-opt`, and validates all three `.wasm` outputs.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
run_ci_wasm_build() {
    out_dir="$1"
    target_dir="$2"
    rook_require_nonempty_str "out_dir" "${out_dir}"
    rook_require_nonempty_str "target_dir" "${target_dir}"

    wasm_flags="-C target-feature=+simd128,+bulk-memory,+mutable-globals,+sign-ext,+nontrapping-fptoint"
    rook_run_cmd cargo build --release --locked -p rook-driver --bins -p rook-quality

    RUSTFLAGS="${wasm_flags}"
    export RUSTFLAGS
    rook_run_cmd cargo build --locked -p rook-driver --bins --target wasm32-wasip1 --profile wasm-dist
    rook_run_cmd cargo build --locked -p rook-wasm --target wasm32-unknown-unknown --profile wasm-dist
    unset RUSTFLAGS

    mkdir -p "${out_dir}"
    optimize_and_validate_wasm_module \
        "${target_dir}/wasm32-wasip1/wasm-dist/rook.wasm" \
        "${out_dir}/rook.wasm"
    optimize_and_validate_wasm_module \
        "${target_dir}/wasm32-wasip1/wasm-dist/rook-fc1.wasm" \
        "${out_dir}/rook-fc1.wasm"
    optimize_and_validate_wasm_module \
        "${target_dir}/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm" \
        "${out_dir}/rook_wasm.wasm"
}

# @function main
# @noargs
# @return Entrypoint reading `RUNNER_TEMP` and `CARGO_TARGET_DIR` for GitHub Actions `test-wasm`.
# @error ROOK_SH_ERR_*
main() {
    runner_tmp="${RUNNER_TEMP:-/tmp}"
    cargo_tgt="${CARGO_TARGET_DIR:-target}"
    run_ci_wasm_build "${runner_tmp}/wasm-ci" "${cargo_tgt}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
