#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/tests/test_run_benchmarks.sh
# @module test_run_benchmarks
# @brief 100% function, line, and branch coverage tests for `benches/run_benchmarks.sh`.

set -eu

TEST_BENCH_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
TEST_BENCH_ROOT="$(CDPATH='' cd -- "${TEST_BENCH_DIR}/../../.." && pwd)"
ROOK_SH_REPO_ROOT="${TEST_BENCH_ROOT}"
ROOK_SH_SOURCE_ONLY="1"
export ROOK_SH_REPO_ROOT
export ROOK_SH_SOURCE_ONLY
# shellcheck source=benches/run_benchmarks.sh
. "${TEST_BENCH_ROOT}/benches/run_benchmarks.sh"

# @function expect_bench_err
# @arg $1 expected_code:uint - Expected numeric `RookShError` status code.
# @arg $@ call_argv:str... - Benchmark function invocation expected to fail.
# @return Asserts `call_argv` returns `expected_code` under `ROOK_SH_TRAP_RETURN=1`.
# @error ROOK_SH_ERR_PARITY_MISMATCH
expect_bench_err() {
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

# @function stub_bench_exec
# @arg $@ cmd_argv:str... - Intercepted `cargo` / `rook-bench` command tokens.
# @return Succeeds deterministically without compiling or invoking GNU R.
# @error none
stub_bench_exec() {
    return 0
}

# @function run_all_benchmark_script_tests
# @noargs
# @return Exercises every function, flag arm, and environment branch in `benches/run_benchmarks.sh`.
# @error ROOK_SH_ERR_*
run_all_benchmark_script_tests() {
    validate_benchmark_cli_args --warmup 2 --runs 5 --filter mandel
    expect_bench_err "11" validate_benchmark_cli_args --warmup
    expect_bench_err "11" validate_benchmark_cli_args --runs
    expect_bench_err "11" validate_benchmark_cli_args --filter
    expect_bench_err "11" validate_benchmark_cli_args --unknown

    unset CARGO_TARGET_DIR || true
    d_default=""
    d_default="$(resolve_benchmark_target_dir "/repo")"
    if [ "${d_default}" != "/repo/target" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "unexpected default target dir '${d_default}'"
    fi

    CARGO_TARGET_DIR="/custom/tgt"
    export CARGO_TARGET_DIR
    d_custom=""
    d_custom="$(resolve_benchmark_target_dir "/repo")"
    if [ "${d_custom}" != "/custom/tgt" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "unexpected custom target dir '${d_custom}'"
    fi

    fake_ws="${TMPDIR:-/tmp}/rook_bench_sh_test_$$"
    rm -rf "${fake_ws}"
    mkdir -p "${fake_ws}/bin" "${fake_ws}/benches"
    printf '#!/bin/sh\nexit 0\n' > "${fake_ws}/bin/Rscript"
    printf '#!/bin/sh\nexit 0\n' > "${fake_ws}/bin/hyperfine"
    chmod +x "${fake_ws}/bin/Rscript" "${fake_ws}/bin/hyperfine"

    saved_path="${PATH}"
    PATH="${fake_ws}/bin:${PATH}"
    ROOK_SH_EXEC_RUNNER="stub_bench_exec"
    CARGO_TARGET_DIR="${fake_ws}/target"
    export PATH
    export ROOK_SH_EXEC_RUNNER
    export CARGO_TARGET_DIR

    BENCH_REPO_ROOT="${fake_ws}"
    main --warmup 1 --runs 2 --filter mandel > /dev/null

    # Exercise 100% of functions, lines, and branches in `scripts/sh/run_cached_quality_tool.sh`
    # shellcheck source=scripts/sh/run_cached_quality_tool.sh
    . "${TEST_BENCH_ROOT}/scripts/sh/run_cached_quality_tool.sh"
    unset CARGO_TARGET_DIR || true
    td1=""
    td1="$(resolve_cached_tool_target_dir "${fake_ws}")"
    if [ "${td1}" != "${fake_ws}/target" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "unexpected default cached target dir '${td1}'"
    fi
    CARGO_TARGET_DIR="${fake_ws}/target"
    export CARGO_TARGET_DIR
    td2=""
    td2="$(resolve_cached_tool_target_dir "${fake_ws}")"
    if [ "${td2}" != "${fake_ws}/target" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "unexpected custom cached target dir '${td2}'"
    fi

    # Missing binary -> rebuild ("1"), plus missing tool_name error
    CACHED_TOOL_ROOT="${fake_ws}"
    main rook-doc-check --files Cargo.toml > /dev/null
    expect_bench_err "12" main

    # Present fresh executable -> no rebuild ("0")
    mkdir -p "${fake_ws}/crates/rook-error" "${fake_ws}/crates/tools/rook-doc-check"
    mkdir -p "${fake_ws}/crates/tools/rook-cov-check" "${fake_ws}/crates/tools/rook-quality"
    mkdir -p "${fake_ws}/target/release"
    printf 'fn x() {}\n' > "${fake_ws}/crates/rook-error/old.rs"
    sleep 1
    printf '#!/bin/sh\nexit 0\n' > "${fake_ws}/target/release/rook-doc-check"
    chmod +x "${fake_ws}/target/release/rook-doc-check"
    main rook-doc-check --files Cargo.toml > /dev/null

    # Stale executable (newer `.rs` source) -> rebuild ("1")
    sleep 1
    printf 'fn y() {}\n' > "${fake_ws}/crates/rook-error/newer.rs"
    main rook-doc-check --files Cargo.toml > /dev/null

    unset ROOK_SH_EXEC_RUNNER
    unset CARGO_TARGET_DIR
    PATH="${saved_path}"
    export PATH
    rm -rf "${fake_ws}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ] || [ -n "${ROOK_SH_TRACE_FILE:-}" ]; then
    run_all_benchmark_script_tests
fi
