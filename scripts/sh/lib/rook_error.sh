#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/lib/rook_error.sh
# @module rook_error
# @brief Single unified Shell error enum (`ROOK_SH_ERR_*`) and diagnostic dispatcher for `rook`.

set -eu

if [ "${ROOK_SH_ERROR_LOADED:-0}" != "1" ]; then
    readonly ROOK_SH_ERROR_LOADED="1"
    readonly ROOK_SH_ERR_MISSING_TOOL="ROOK_SH_ERR_MISSING_TOOL"
    readonly ROOK_SH_ERR_INVALID_ARG="ROOK_SH_ERR_INVALID_ARG"
    readonly ROOK_SH_ERR_INVALID_TYPE="ROOK_SH_ERR_INVALID_TYPE"
    readonly ROOK_SH_ERR_FILE_NOT_FOUND="ROOK_SH_ERR_FILE_NOT_FOUND"
    readonly ROOK_SH_ERR_BUILD_FAILED="ROOK_SH_ERR_BUILD_FAILED"
    readonly ROOK_SH_ERR_PARITY_MISMATCH="ROOK_SH_ERR_PARITY_MISMATCH"
    readonly ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED="ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED"
    readonly ROOK_SH_ERR_CHECKSUM_MISMATCH="ROOK_SH_ERR_CHECKSUM_MISMATCH"
    readonly ROOK_SH_ERR_COV_GATE_FAILED="ROOK_SH_ERR_COV_GATE_FAILED"
    export ROOK_SH_ERROR_LOADED
    export ROOK_SH_ERR_MISSING_TOOL
    export ROOK_SH_ERR_INVALID_ARG
    export ROOK_SH_ERR_INVALID_TYPE
    export ROOK_SH_ERR_FILE_NOT_FOUND
    export ROOK_SH_ERR_BUILD_FAILED
    export ROOK_SH_ERR_PARITY_MISMATCH
    export ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED
    export ROOK_SH_ERR_CHECKSUM_MISMATCH
    export ROOK_SH_ERR_COV_GATE_FAILED
fi

# @function rook_sh_error_code
# @arg $1 variant:RookShError - Canonical `ROOK_SH_ERR_*` enum variant identifier.
# @return Prints deterministic numeric exit status (`10`..`19`) to stdout.
# @error none
rook_sh_error_code() {
    variant="$1"
    case "${variant}" in
        "${ROOK_SH_ERR_MISSING_TOOL}")
            printf '%s\n' "10"
            ;;
        "${ROOK_SH_ERR_INVALID_ARG}")
            printf '%s\n' "11"
            ;;
        "${ROOK_SH_ERR_INVALID_TYPE}")
            printf '%s\n' "12"
            ;;
        "${ROOK_SH_ERR_FILE_NOT_FOUND}")
            printf '%s\n' "13"
            ;;
        "${ROOK_SH_ERR_BUILD_FAILED}")
            printf '%s\n' "14"
            ;;
        "${ROOK_SH_ERR_PARITY_MISMATCH}")
            printf '%s\n' "15"
            ;;
        "${ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED}")
            printf '%s\n' "16"
            ;;
        "${ROOK_SH_ERR_CHECKSUM_MISMATCH}")
            printf '%s\n' "17"
            ;;
        "${ROOK_SH_ERR_COV_GATE_FAILED}")
            printf '%s\n' "18"
            ;;
        *)
            printf '%s\n' "19"
            ;;
    esac
}

# @function rook_sh_format_error
# @arg $1 variant:RookShError - Canonical `ROOK_SH_ERR_*` enum variant identifier.
# @arg $2 detail:str - Human-readable failure context message.
# @return Prints formatted single-line `[<variant>] error: <detail>` diagnostic to stdout.
# @error none
rook_sh_format_error() {
    variant="$1"
    detail="$2"
    printf '[%s] error: %s\n' "${variant}" "${detail}"
}

# @function rook_sh_raise
# @arg $1 variant:RookShError - Canonical `ROOK_SH_ERR_*` enum variant identifier.
# @arg $2 detail:str - Actionable failure explanation emitted to stderr.
# @return Terminates or returns with the deterministic numeric status of `variant`.
# @error ROOK_SH_ERR_*
rook_sh_raise() {
    variant="$1"
    detail="$2"
    code=""
    msg=""
    code="$(rook_sh_error_code "${variant}")"
    msg="$(rook_sh_format_error "${variant}" "${detail}")"
    printf '%s\n' "${msg}" >&2
    exit "${code}"
}
