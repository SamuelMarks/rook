#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/tests/test_ci_release_scripts.sh
# @module test_ci_release_scripts
# @brief 100% function, line, and branch coverage tests for Unix/WASM release packaging, smoke, and aggregation scripts.

set -eu

TEST_REL_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
TEST_REL_ROOT="$(CDPATH='' cd -- "${TEST_REL_DIR}/../../.." && pwd)"
ROOK_SH_REPO_ROOT="${TEST_REL_ROOT}"
ROOK_SH_SOURCE_ONLY="1"
export ROOK_SH_REPO_ROOT
export ROOK_SH_SOURCE_ONLY

# @function expect_rel_err
# @arg $1 expected_code:uint - Expected `RookShError` status code.
# @arg $@ argv:str... - Command expected to fail.
# @return Verifies trapped error code equals `expected_code`.
# @error ROOK_SH_ERR_PARITY_MISMATCH
expect_rel_err() {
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

# @function release_mock_runner
# @arg $@ argv:str... - Intercepted external tool invocation.
# @return Simulates `python3`, `wasm-opt`, `tar`, `zip`, `rook-bench`, `sha256sum`, `shasum`, `wasmtime`, and `node`.
# @error none
release_mock_runner() {
    cmd="$1"
    case "${cmd}" in
        python3)
            printf 'rook\n'
            ;;
        wasm-opt)
            prev=""
            for tok in "$@"; do
                if [ "${prev}" = "-o" ]; then
                    printf 'wasmbytes' > "${tok}"
                fi
                prev="${tok}"
            done
            ;;
        tar)
            shift
            command tar "$@"
            ;;
        zip)
            printf 'zipbytes' > "$3"
            ;;
        *rook-bench)
            prev=""
            for tok in "$@"; do
                if [ "${prev}" = "--markdown-out" ]; then
                    printf '# Matrix\n' > "${tok}"
                elif [ "${prev}" = "--release-body-out" ]; then
                    printf '# Body\n' > "${tok}"
                fi
                prev="${tok}"
            done
            ;;
        sha256sum)
            if [ "${MOCK_FAIL_CHECKSUM:-0}" = "1" ]; then
                return 1
            fi
            printf '0000000000000000000000000000000000000000000000000000000000000000  %s\n' "$2"
            ;;
        shasum)
            if [ "${MOCK_FAIL_CHECKSUM:-0}" = "1" ]; then
                return 1
            fi
            printf '0000000000000000000000000000000000000000000000000000000000000000  %s\n' "$4"
            ;;
        *)
            return 0
            ;;
    esac
}

# @function setup_fake_release_repo
# @arg $1 ws:path - Sandbox workspace root to populate.
# @return Populates fake Cargo dist outputs, `share/`, fake `sha256sum` stub, and partial docs.
# @error none
setup_fake_release_repo() {
    ws="$1"
    mkdir -p "${ws}/fakebin" "${ws}/share/natvis" "${ws}/share/wit" "${ws}/share/wasm" "${ws}/benches"
    mkdir -p "${ws}/target/x86_64-unknown-linux-gnu/dist"
    mkdir -p "${ws}/target/wasm32-wasip1/wasm-dist" "${ws}/target/wasm32-wasip2/wasm-dist"
    mkdir -p "${ws}/target/wasm32-unknown-unknown/wasm-dist" "${ws}/target/wasm32-unknown-unknown/wasm-size"

    printf '#!/bin/sh\nexit 0\n' > "${ws}/fakebin/sha256sum"
    chmod +x "${ws}/fakebin/sha256sum"

    printf 'bin' > "${ws}/target/x86_64-unknown-linux-gnu/dist/rook"
    printf 'bin' > "${ws}/target/x86_64-unknown-linux-gnu/dist/rook-bench"
    printf 'so' > "${ws}/target/x86_64-unknown-linux-gnu/dist/librook_driver.so"
    # Intentionally omit `librook_driver.dylib` and `BENCHMARKS.md` so `[ -f ... ]` hits BOTH true and false!
    printf '<AutoVisualizer/>' > "${ws}/share/natvis/rook.natvis"
    printf 'package rook:wit;\n' > "${ws}/share/wit/rook.wit"
    for f in rook.mjs rook_worker.mjs rook.d.ts package.json; do
        printf '// %s\n' "${f}" > "${ws}/share/wasm/${f}"
    done
    printf 'Apache-2.0\n' > "${ws}/LICENSE"
    printf '# Rook\n' > "${ws}/README.md"
    printf 'x <- 1L\n' > "${ws}/benches/01_mandelbrot.R"
    printf 'w' > "${ws}/target/wasm32-wasip1/wasm-dist/rook.wasm"
    printf 'w' > "${ws}/target/wasm32-wasip1/wasm-dist/rook-fc1.wasm"
    printf 'w' > "${ws}/target/wasm32-wasip2/wasm-dist/rook.wasm"
    printf 'w' > "${ws}/target/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm"
    printf 'w' > "${ws}/target/wasm32-unknown-unknown/wasm-size/rook_wasm.wasm"
}

# @function test_unix_and_wasm_packaging_and_smoke
# @arg $1 ws:path - Populated sandbox workspace root.
# @return Exercises `ci_package_unix_release.sh`, `ci_package_wasm_release.sh`, and `ci_smoke_wasm_release.sh`.
# @error ROOK_SH_ERR_*
test_unix_and_wasm_packaging_and_smoke() {
    ws="$1"
    # shellcheck source=scripts/sh/ci_package_unix_release.sh
    . "${TEST_REL_ROOT}/scripts/sh/ci_package_unix_release.sh"

    CI_PKG_REPO_ROOT="${ws}"
    TAG="v0.1.0"
    TARGET="x86_64-unknown-linux-gnu"
    export TAG
    export TARGET
    main
    package_unix_release_archive "${ws}" "v0.1.0" "x86_64-unknown-linux-gnu" "rook rook-bench"

    # Exercise `shasum -a 256` fallback branch in `write_sha256_file`
    ROOK_SH_FORCE_SHASUM="1"
    export ROOK_SH_FORCE_SHASUM
    write_sha256_file "${ws}/dist" "rook-v0.1.0-x86_64-unknown-linux-gnu.tar.gz"
    unset ROOK_SH_FORCE_SHASUM

    # Exercise all 3 `KIND` variants in `ci_package_wasm_release.sh`
    # shellcheck source=scripts/sh/ci_package_wasm_release.sh
    . "${TEST_REL_ROOT}/scripts/sh/ci_package_wasm_release.sh"
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-wasip1" KIND="wasip1" main)
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-wasip2" KIND="wasip2" main)
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-unknown-unknown" KIND="wasm-esm" main)

    # Exercise all 3 `KIND` variants + byte-budget error in `ci_smoke_wasm_release.sh`
    # shellcheck source=scripts/sh/ci_smoke_wasm_release.sh
    . "${TEST_REL_ROOT}/scripts/sh/ci_smoke_wasm_release.sh"
    RUNNER_TEMP="${ws}/smoke_tmp"
    export RUNNER_TEMP
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-wasip1" KIND="wasip1" main)
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-wasip2" KIND="wasip2" main)
    (cd "${ws}" && TAG="v0.1.0" TARGET="wasm32-unknown-unknown" KIND="wasm-esm" main)
    expect_rel_err "16" assert_max_byte_budget "demo" "200" "100"
}

# @function test_aggregate_release_all_branches
# @arg $1 ws:path - Populated sandbox workspace root containing `dist/`.
# @return Exercises `report` (with & without `GITHUB_STEP_SUMMARY`) and `checksums` (`sha256sum` & `shasum`, ok & fail).
# @error ROOK_SH_ERR_*
test_aggregate_release_all_branches() {
    ws="$1"
    # shellcheck source=scripts/sh/ci_aggregate_release.sh
    . "${TEST_REL_ROOT}/scripts/sh/ci_aggregate_release.sh"

    mkdir -p "${ws}/release-assets"
    cp "${ws}/dist/rook-v0.1.0-x86_64-unknown-linux-gnu.tar.gz" "${ws}/release-assets/"
    cp "${ws}/dist/rook-v0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256" "${ws}/release-assets/"

    RUNNER_TEMP="${ws}/agg_tmp"
    TAG="v0.1.0"
    export RUNNER_TEMP
    export TAG

    # `report` with non-empty `GITHUB_STEP_SUMMARY` and with empty `GITHUB_STEP_SUMMARY`
    GITHUB_STEP_SUMMARY="${ws}/step_summary.md"
    export GITHUB_STEP_SUMMARY
    (cd "${ws}" && main report > /dev/null)
    unset GITHUB_STEP_SUMMARY
    (cd "${ws}" && main report > /dev/null)

    # `checksums` via `sha256sum` (pass + fail) and via `shasum -a 256` (pass + fail)
    (cd "${ws}" && main checksums > /dev/null)
    MOCK_FAIL_CHECKSUM="1"
    export MOCK_FAIL_CHECKSUM
    expect_rel_err "17" generate_and_verify_sha256sums "${ws}/release-assets"
    unset MOCK_FAIL_CHECKSUM

    ROOK_SH_FORCE_SHASUM="1"
    export ROOK_SH_FORCE_SHASUM
    (cd "${ws}" && main checksums > /dev/null)
    MOCK_FAIL_CHECKSUM="1"
    export MOCK_FAIL_CHECKSUM
    expect_rel_err "17" generate_and_verify_sha256sums "${ws}/release-assets"
    unset MOCK_FAIL_CHECKSUM
    unset ROOK_SH_FORCE_SHASUM
}

# @function run_release_ci_test_suite
# @noargs
# @return Executes all release packaging, smoke, and checksum aggregation tests.
# @error ROOK_SH_ERR_*
run_release_ci_test_suite() {
    ws="${TMPDIR:-/tmp}/rook_rel_sh_test_$$"
    rm -rf "${ws}"
    setup_fake_release_repo "${ws}"

    saved_path="${PATH}"
    PATH="${ws}/fakebin:${PATH}"
    ROOK_SH_EXEC_RUNNER="release_mock_runner"
    export PATH
    export ROOK_SH_EXEC_RUNNER

    test_unix_and_wasm_packaging_and_smoke "${ws}"
    test_aggregate_release_all_branches "${ws}"

    unset ROOK_SH_EXEC_RUNNER
    PATH="${saved_path}"
    export PATH
    rm -rf "${ws}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ] || [ -n "${ROOK_SH_TRACE_FILE:-}" ]; then
    run_release_ci_test_suite
fi
