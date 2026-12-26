#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/lib/rook_types.sh
# @module rook_types
# @brief Strongly-typed runtime argument validators and hexagonal command ports for `rook` shell scripts.

set -eu

ROOK_TYPES_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../../.." && pwd)}"
if [ -f "${ROOK_TYPES_ROOT}/scripts/sh/lib/rook_error.sh" ]; then
    # shellcheck source=scripts/sh/lib/rook_error.sh
    . "${ROOK_TYPES_ROOT}/scripts/sh/lib/rook_error.sh"
fi

# @function rook_require_nonempty_str
# @arg $1 field_name:str - Parameter label reported on validation failure.
# @arg $2 value:str - Candidate string value to validate.
# @return Returns `0` when `value` has length `>= 1`.
# @error ROOK_SH_ERR_INVALID_TYPE
rook_require_nonempty_str() {
    field_name="$1"
    value="$2"
    if [ -z "${value}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_INVALID_TYPE}" "parameter '${field_name}' must be a non-empty string"
    fi
    return 0
}

# @function rook_require_uint
# @arg $1 field_name:str - Parameter label reported on validation failure.
# @arg $2 value:str - Candidate non-negative integer token (`0`..).
# @return Returns `0` when `value` consists solely of ASCII digits.
# @error ROOK_SH_ERR_INVALID_TYPE
rook_require_uint() {
    field_name="$1"
    value="$2"
    if [ -z "${value}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_INVALID_TYPE}" "parameter '${field_name}' expected uint, got empty string"
    fi
    case "${value}" in
        *[!0-9]*)
            rook_sh_raise "${ROOK_SH_ERR_INVALID_TYPE}" "parameter '${field_name}' expected uint, got '${value}'"
            ;;
        *)
            return 0
            ;;
    esac
}

# @function rook_require_positive_int
# @arg $1 field_name:str - Parameter label reported on validation failure.
# @arg $2 value:str - Candidate positive integer token (`>= 1`).
# @return Returns `0` when `value` is a valid unsigned integer strictly greater than `0`.
# @error ROOK_SH_ERR_INVALID_TYPE
rook_require_positive_int() {
    field_name="$1"
    value="$2"
    rook_require_uint "${field_name}" "${value}"
    if [ "${value}" -lt 1 ]; then
        rook_sh_raise "${ROOK_SH_ERR_INVALID_TYPE}" "parameter '${field_name}' must be >= 1, got '${value}'"
    fi
    return 0
}

# @function rook_require_enum
# @arg $1 field_name:str - Parameter label reported on validation failure.
# @arg $2 value:str - Candidate enum token.
# @arg $3 allowed_csv:str - Pipe-delimited or comma-delimited closed variant list (e.g. `wasip1,wasip2,wasm-esm`).
# @return Returns `0` when `value` matches an exact variant in `allowed_csv`.
# @error ROOK_SH_ERR_INVALID_TYPE
rook_require_enum() {
    field_name="$1"
    value="$2"
    allowed_csv="$3"
    padded=",${allowed_csv},"
    case "${padded}" in
        *",${value},"*)
            return 0
            ;;
        *)
            rook_sh_raise "${ROOK_SH_ERR_INVALID_TYPE}" "parameter '${field_name}' got '${value}', expected one of [${allowed_csv}]"
            ;;
    esac
}

# @function rook_require_file
# @arg $1 label:str - Logical artifact label for diagnostics.
# @arg $2 file_path:path - Filesystem path that must exist as a regular file.
# @return Returns `0` when `file_path` exists and is a regular file.
# @error ROOK_SH_ERR_FILE_NOT_FOUND
rook_require_file() {
    label="$1"
    file_path="$2"
    if [ ! -f "${file_path}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_FILE_NOT_FOUND}" "required file (${label}) not found at '${file_path}'"
    fi
    return 0
}

# @function rook_require_dir
# @arg $1 label:str - Logical directory label for diagnostics.
# @arg $2 dir_path:path - Filesystem path that must exist as a directory.
# @return Returns `0` when `dir_path` exists and is a directory.
# @error ROOK_SH_ERR_FILE_NOT_FOUND
rook_require_dir() {
    label="$1"
    dir_path="$2"
    if [ ! -d "${dir_path}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_FILE_NOT_FOUND}" "required directory (${label}) not found at '${dir_path}'"
    fi
    return 0
}

# @function rook_require_cmd
# @arg $1 tool_name:str - Required executable name on `PATH` (or mocked via `ROOK_SH_MISSING_CMD`).
# @arg $2 hint:str - Actionable installation hint appended on failure.
# @return Returns `0` when `tool_name` resolves on `PATH` and is not simulated as missing.
# @error ROOK_SH_ERR_MISSING_TOOL
rook_require_cmd() {
    tool_name="$1"
    hint="$2"
    if [ "${ROOK_SH_MISSING_CMD:-}" = "${tool_name}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_MISSING_TOOL}" "'${tool_name}' is required (${hint})"
    fi
    if ! command -v "${tool_name}" > /dev/null 2>&1; then
        rook_sh_raise "${ROOK_SH_ERR_MISSING_TOOL}" "'${tool_name}' is required (${hint})"
    fi
    return 0
}

# @function rook_run_cmd
# @arg $@ argv:str... - Command and arguments executed directly or via `ROOK_SH_EXEC_RUNNER` test port.
# @return Forwards the command's stdout/stderr and returns `0` on success.
# @error ROOK_SH_ERR_BUILD_FAILED
rook_run_cmd() {
    if [ -n "${ROOK_SH_EXEC_RUNNER:-}" ]; then
        if ! "${ROOK_SH_EXEC_RUNNER}" "$@"; then
            rook_sh_raise "${ROOK_SH_ERR_BUILD_FAILED}" "command failed: $*"
        fi
    else
        if ! "$@"; then
            rook_sh_raise "${ROOK_SH_ERR_BUILD_FAILED}" "command failed: $*"
        fi
    fi
    return 0
}
