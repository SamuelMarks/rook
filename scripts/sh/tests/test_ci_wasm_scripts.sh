#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/tests/test_ci_wasm_scripts.sh
# @module test_ci_wasm_scripts
# @brief 100% function, line, and branch coverage tests for `ci_wasm_build.sh`, `ci_wasm_conformance.sh`, and `ci_wasm_v8_coverage.sh`.

set -eu

TEST_WASM_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
TEST_WASM_ROOT="$(CDPATH='' cd -- "${TEST_WASM_DIR}/../../.." && pwd)"
ROOK_SH_REPO_ROOT="${TEST_WASM_ROOT}"
ROOK_SH_SOURCE_ONLY="1"
export ROOK_SH_REPO_ROOT
export ROOK_SH_SOURCE_ONLY
# shellcheck source=scripts/sh/ci_wasm_build.sh
. "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_build.sh"
# shellcheck source=scripts/sh/ci_wasm_conformance.sh
. "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_conformance.sh"
# shellcheck source=scripts/sh/ci_wasm_v8_coverage.sh
. "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_v8_coverage.sh"

# @function expect_wasm_err
# @arg $1 expected_code:uint - Expected `RookShError` status code.
# @arg $@ argv:str... - Command expected to fail.
# @return Asserts trapped error matches `expected_code`.
# @error ROOK_SH_ERR_PARITY_MISMATCH
expect_wasm_err() {
    expected_code="$1"
    shift
    set +e
    (
        set -e
        "$@" 2> /dev/null
    )
    rc="$?"
    set -e
    if [ "${rc}" != "${expected_code}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "expected ${expected_code}, got ${rc}"
    fi
}

# @function wasm_mock_runner
# @arg $@ argv:str... - Mocked external command (`cargo`, `wasm-opt`, `wasm-tools`, `wasmtime`, `node`, host `rook`).
# @return Simulates `.wasm` emission, stdout parity, mismatch, and oversized kernel creation.
# @error none
wasm_mock_runner() {
    cmd="$1"
    case "${cmd}" in
        wasm-opt)
            prev=""
            for tok in "$@"; do
                if [ "${prev}" = "-o" ]; then
                    printf 'wasm' > "${tok}"
                fi
                prev="${tok}"
            done
            ;;
        wasmtime)
            printf '%s\n' "${MOCK_WASI_OUT:-42}"
            ;;
        *rook)
            # Check if invoked as `rook build ... -o <kern_out>` vs `rook run ...`
            prev=""
            wrote_kern="0"
            for tok in "$@"; do
                if [ "${prev}" = "-o" ]; then
                    if [ "${MOCK_OVERSIZED_KERN:-0}" = "1" ]; then
                        dd if=/dev/zero of="${tok}" bs=1024 count=20 2> /dev/null
                    else
                        printf 'kern' > "${tok}"
                    fi
                    wrote_kern="1"
                fi
                prev="${tok}"
            done
            if [ "${wrote_kern}" = "0" ]; then
                printf '%s\n' "${MOCK_HOST_OUT:-42}"
            fi
            ;;
        *)
            return 0
            ;;
    esac
}

# @function test_wasm_build_and_v8_cov
# @arg $1 sb:path - Sandbox directory path.
# @return Exercises `ci_wasm_build.sh` and `ci_wasm_v8_coverage.sh` at 100% coverage.
# @error ROOK_SH_ERR_*
test_wasm_build_and_v8_cov() {
    sb="$1"
    mkdir -p "${sb}/tgt/wasm32-wasip1/wasm-dist" "${sb}/tgt/wasm32-unknown-unknown/wasm-dist"
    printf 'w' > "${sb}/tgt/wasm32-wasip1/wasm-dist/rook.wasm"
    printf 'w' > "${sb}/tgt/wasm32-wasip1/wasm-dist/rook-fc1.wasm"
    printf 'w' > "${sb}/tgt/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm"

    ROOK_SH_EXEC_RUNNER="wasm_mock_runner"
    export ROOK_SH_EXEC_RUNNER

    RUNNER_TEMP="${sb}/tmp"
    CARGO_TARGET_DIR="${sb}/tgt"
    export RUNNER_TEMP
    export CARGO_TARGET_DIR

    # Invoke `ci_wasm_build.sh` functions and `main` (re-sourced so `main` points to `ci_wasm_build.sh`).
    # shellcheck source=scripts/sh/ci_wasm_build.sh
    . "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_build.sh"
    main

    # Invoke `ci_wasm_v8_coverage.sh` `main` inside a sandbox cwd containing `share/` and `target/`.
    mkdir -p "${sb}/ws/share/wasm/tests" "${sb}/ws/target/release"
    printf '// test\n' > "${sb}/ws/share/wasm/tests/rook_wasm.test.mjs"
    printf 'bin' > "${sb}/ws/target/release/rook-quality"
    # shellcheck source=scripts/sh/ci_wasm_v8_coverage.sh
    . "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_v8_coverage.sh"
    (cd "${sb}/ws" && main)
}

# @function test_wasm_conformance_all_branches
# @arg $1 sb:path - Sandbox directory path.
# @return Exercises every `# RUN:` arm, NaN mismatch, 16 KiB overflow, bench mismatch, and `main`.
# @error ROOK_SH_ERR_*
test_wasm_conformance_all_branches() {
    sb="$1"
    # shellcheck source=scripts/sh/ci_wasm_conformance.sh
    . "${TEST_WASM_ROOT}/scripts/sh/ci_wasm_conformance.sh"

    ROOK_SH_EXEC_RUNNER="wasm_mock_runner"
    export ROOK_SH_EXEC_RUNNER

    ws="${sb}/conf_ws"
    mkdir -p "${ws}/tests/conformance/01_lex" "${ws}/tests/conformance/03_scalars"
    mkdir -p "${ws}/tests/conformance/13_wasm" "${ws}/benches/sustained" "${ws}/target/release"
    printf 'host' > "${ws}/target/release/rook"
    printf '# RUN: %%rook_fc1 --emit-tokens %%s\n' > "${ws}/tests/conformance/01_lex/t1.R"
    printf '# RUN: %%rook_fc1 --emit-ast %%s\n' > "${ws}/tests/conformance/01_lex/t2.R"
    printf '# RUN: %%rook_fc1 --unparse %%s\n' > "${ws}/tests/conformance/01_lex/t3.R"
    printf '# RUN: %%rook run %%s\n' > "${ws}/tests/conformance/03_scalars/s1.R"
    printf '# RUN: %%rook run %%s\n' > "${ws}/tests/conformance/13_wasm/w1.R"
    printf 'x <- 1L\n' > "${ws}/benches/01_demo.R"
    printf 'x <- 1L\n' > "${ws}/benches/sustained/14_recursive_closures_fib28.R"

    RUNNER_TEMP="${sb}/tmp"
    export RUNNER_TEMP
    (cd "${ws}" && main)

    # Bad `# RUN:` directive arm
    printf '# missing directive\n' > "${sb}/bad_run.R"
    expect_wasm_err "11" dispatch_conformance_script_in_wasmtime "${sb}/bad_run.R" "${sb}/tmp/wasm-ci/rook.wasm" "${sb}/tmp/wasm-ci/rook-fc1.wasm"

    # NaN-canonicalization mismatch arm
    MOCK_HOST_OUT="1"
    MOCK_WASI_OUT="2"
    export MOCK_HOST_OUT
    export MOCK_WASI_OUT
    expect_wasm_err "15" verify_nan_canonicalization_parity "${ws}/tests/conformance/03_scalars/s1.R" "${ws}/target/release/rook" "${sb}/tmp/wasm-ci/rook.wasm"

    # Standalone benchmark stdout mismatch arm
    expect_wasm_err "15" verify_standalone_wasm_bench_kernel "${ws}/benches/01_demo.R" "${sb}/tmp/wasm-ci" "${ws}/target/release/rook" "${sb}/tmp/wasm-ci/rook.wasm"
    unset MOCK_HOST_OUT
    unset MOCK_WASI_OUT

    # Standalone benchmark > 16384 byte budget arm
    MOCK_OVERSIZED_KERN="1"
    export MOCK_OVERSIZED_KERN
    expect_wasm_err "16" verify_standalone_wasm_bench_kernel "${ws}/benches/01_demo.R" "${sb}/tmp/wasm-ci" "${ws}/target/release/rook" "${sb}/tmp/wasm-ci/rook.wasm"
    unset MOCK_OVERSIZED_KERN
    unset ROOK_SH_EXEC_RUNNER
}

# @function run_wasm_ci_test_suite
# @noargs
# @return Runs all WASM CI script tests in an isolated temp sandbox.
# @error ROOK_SH_ERR_*
run_wasm_ci_test_suite() {
    sb="${TMPDIR:-/tmp}/rook_wasm_sh_test_$$"
    rm -rf "${sb}"
    mkdir -p "${sb}"
    test_wasm_build_and_v8_cov "${sb}"
    test_wasm_conformance_all_branches "${sb}"
    rm -rf "${sb}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ] || [ -n "${ROOK_SH_TRACE_FILE:-}" ]; then
    run_wasm_ci_test_suite
fi
