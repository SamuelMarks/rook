#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/tests/test_rook_error_and_types.sh
# @module test_rook_error_and_types
# @brief 100% function, line, and branch coverage tests for `rook_error.sh` and `rook_types.sh`.

set -eu

TEST_ERR_DIR="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
TEST_ERR_ROOT="$(CDPATH='' cd -- "${TEST_ERR_DIR}/../../.." && pwd)"
ROOK_SH_REPO_ROOT="${TEST_ERR_ROOT}"
ROOK_SH_SOURCE_ONLY="1"
export ROOK_SH_REPO_ROOT
export ROOK_SH_SOURCE_ONLY
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${TEST_ERR_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${TEST_ERR_ROOT}/scripts/sh/lib/rook_types.sh"

# @function assert_eq
# @arg $1 actual:str - Observed value.
# @arg $2 expected:str - Expected value.
# @return Returns `0` when `actual == expected`.
# @error ROOK_SH_ERR_PARITY_MISMATCH
assert_eq() {
    actual="$1"
    expected="$2"
    if [ "${actual}" != "${expected}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "expected '${expected}', got '${actual}'"
    fi
}

# @function expect_trapped_error
# @arg $1 expected_code:uint - Expected numeric exit status from `rook_sh_raise`.
# @arg $@ call_argv:str... - Function and arguments expected to raise `RookShError`.
# @return Verifies `call_argv` exits an isolated subshell with `expected_code`.
# @error ROOK_SH_ERR_PARITY_MISMATCH
expect_trapped_error() {
    expected_code="$1"
    shift
    set +e
    (
        set -e
        "$@" 2> /dev/null
    )
    rc="$?"
    set -e
    assert_eq "${rc}" "${expected_code}"
}

# @function mock_exec_runner
# @arg $@ cmd_argv:str... - Command forwarded by `rook_run_cmd`.
# @return Succeeds unless first token is `fail_me`.
# @error none
mock_exec_runner() {
    if [ "$1" = "fail_me" ]; then
        return 1
    fi
    return 0
}

# @function test_error_codes_and_raise_modes
# @noargs
# @return Covers all 10 `rook_sh_error_code` variants and both `rook_sh_raise` exit/return arms.
# @error ROOK_SH_ERR_PARITY_MISMATCH
test_error_codes_and_raise_modes() {
    c10=""
    c11=""
    c12=""
    c13=""
    c14=""
    c15=""
    c16=""
    c17=""
    c18=""
    c19=""
    c10="$(rook_sh_error_code "${ROOK_SH_ERR_MISSING_TOOL}")"
    c11="$(rook_sh_error_code "${ROOK_SH_ERR_INVALID_ARG}")"
    c12="$(rook_sh_error_code "${ROOK_SH_ERR_INVALID_TYPE}")"
    c13="$(rook_sh_error_code "${ROOK_SH_ERR_FILE_NOT_FOUND}")"
    c14="$(rook_sh_error_code "${ROOK_SH_ERR_BUILD_FAILED}")"
    c15="$(rook_sh_error_code "${ROOK_SH_ERR_PARITY_MISMATCH}")"
    c16="$(rook_sh_error_code "${ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED}")"
    c17="$(rook_sh_error_code "${ROOK_SH_ERR_CHECKSUM_MISMATCH}")"
    c18="$(rook_sh_error_code "${ROOK_SH_ERR_COV_GATE_FAILED}")"
    c19="$(rook_sh_error_code "UNKNOWN_VARIANT")"
    assert_eq "${c10}:${c11}:${c12}:${c13}:${c14}" "10:11:12:13:14"
    assert_eq "${c15}:${c16}:${c17}:${c18}:${c19}" "15:16:17:18:19"

    expect_trapped_error "11" rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "bad flag"

    set +e
    (rook_sh_raise "${ROOK_SH_ERR_BUILD_FAILED}" "subshell exit" 2> /dev/null)
    sub_rc="$?"
    set -e
    assert_eq "${sub_rc}" "14"
}

# @function test_type_validators_and_run_cmd
# @noargs
# @return Covers every true/false branch in `rook_types.sh`.
# @error ROOK_SH_ERR_*
test_type_validators_and_run_cmd() {
    rook_require_nonempty_str "name" "rook"
    expect_trapped_error "12" rook_require_nonempty_str "name" ""

    rook_require_uint "warmup" "0"
    rook_require_uint "warmup" "15"
    expect_trapped_error "12" rook_require_uint "warmup" ""
    expect_trapped_error "12" rook_require_uint "warmup" "12x"

    rook_require_positive_int "runs" "3"
    expect_trapped_error "12" rook_require_positive_int "runs" "0"

    rook_require_enum "kind" "wasip2" "wasip1,wasip2,wasm-esm"
    expect_trapped_error "12" rook_require_enum "kind" "invalid" "wasip1,wasip2,wasm-esm"

    tmp_dir="${TMPDIR:-/tmp}/rook_types_test_$$"
    rm -rf "${tmp_dir}"
    mkdir -p "${tmp_dir}"
    printf '%s\n' "ok" > "${tmp_dir}/sample.txt"

    rook_require_file "sample" "${tmp_dir}/sample.txt"
    expect_trapped_error "13" rook_require_file "sample" "${tmp_dir}/missing.txt"

    rook_require_dir "tmp_dir" "${tmp_dir}"
    expect_trapped_error "13" rook_require_dir "tmp_dir" "${tmp_dir}/missing_dir"

    rook_require_cmd "sh" "POSIX shell"
    expect_trapped_error "10" rook_require_cmd "nonexistent_rook_cmd_999" "install it"
    ROOK_SH_MISSING_CMD="sh"
    export ROOK_SH_MISSING_CMD
    expect_trapped_error "10" rook_require_cmd "sh" "simulated missing"
    unset ROOK_SH_MISSING_CMD

    rook_run_cmd true
    expect_trapped_error "14" rook_run_cmd false

    ROOK_SH_EXEC_RUNNER="mock_exec_runner"
    export ROOK_SH_EXEC_RUNNER
    rook_run_cmd echo "intercepted"
    expect_trapped_error "14" rook_run_cmd fail_me
    unset ROOK_SH_EXEC_RUNNER

    rm -rf "${tmp_dir}"
}

# @function main
# @noargs
# @return Executes all `rook_error.sh` and `rook_types.sh` unit tests.
# @error ROOK_SH_ERR_*
main() {
    test_error_codes_and_raise_modes
    test_type_validators_and_run_cmd
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ] || [ -n "${ROOK_SH_TRACE_FILE:-}" ]; then
    main "$@"
fi
