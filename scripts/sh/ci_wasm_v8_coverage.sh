#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_wasm_v8_coverage.sh
# @module ci_wasm_v8_coverage
# @brief Executes the Node.js V8 ESM/Worker SDK test suite and enforces 100.00% V8 branch coverage.

set -eu

CI_V8_COV_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_V8_COV_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_V8_COV_ROOT}/scripts/sh/lib/rook_types.sh"

# @function run_wasm_v8_coverage_gate
# @arg $1 v8_cov_dir:path - Clean temporary directory receiving `NODE_V8_COVERAGE` JSON files.
# @arg $2 wasm_binary:path - Path to optimized `rook_wasm.wasm`.
# @arg $3 test_mjs:path - Path to `share/wasm/tests/rook_wasm.test.mjs`.
# @arg $4 quality_bin:path - Path to compiled `rook-quality` executable.
# @return Runs `node --test` with block coverage enabled and verifies 100.00% via `rook-quality`.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
run_wasm_v8_coverage_gate() {
    v8_cov_dir="$1"
    wasm_binary="$2"
    test_mjs="$3"
    quality_bin="$4"
    rook_require_nonempty_str "v8_cov_dir" "${v8_cov_dir}"
    rook_require_file "wasm_binary" "${wasm_binary}"
    rook_require_file "test_mjs" "${test_mjs}"
    rook_require_file "quality_bin" "${quality_bin}"

    rm -rf "${v8_cov_dir}"
    mkdir -p "${v8_cov_dir}"

    NODE_V8_COVERAGE="${v8_cov_dir}"
    ROOK_WASM_BINARY="${wasm_binary}"
    export NODE_V8_COVERAGE
    export ROOK_WASM_BINARY
    rook_run_cmd node --test "${test_mjs}"
    unset NODE_V8_COVERAGE
    unset ROOK_WASM_BINARY

    rook_run_cmd "${quality_bin}" check-v8-cov "${v8_cov_dir}"
}

# @function main
# @noargs
# @return Default GitHub Actions entrypoint for the V8 100% SDK coverage gate.
# @error ROOK_SH_ERR_*
main() {
    runner_tmp="${RUNNER_TEMP:-/tmp}"
    run_wasm_v8_coverage_gate \
        "${runner_tmp}/wasm-ci/v8-cov" \
        "${runner_tmp}/wasm-ci/rook_wasm.wasm" \
        "share/wasm/tests/rook_wasm.test.mjs" \
        "target/release/rook-quality"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
