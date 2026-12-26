#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/run_cached_quality_tool.sh
# @module run_cached_quality_tool
# @brief Executes pre-built `target/release/{rook-doc-check,rook-quality}` with automatic mtime rebuilds.

set -eu

CACHED_TOOL_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CACHED_TOOL_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CACHED_TOOL_ROOT}/scripts/sh/lib/rook_types.sh"

# @function resolve_cached_tool_target_dir
# @arg $1 repo_root:path - Workspace root directory path.
# @return Prints `CARGO_TARGET_DIR` when non-empty, otherwise `<repo_root>/target`.
# @error ROOK_SH_ERR_INVALID_TYPE
resolve_cached_tool_target_dir() {
    repo_root="$1"
    rook_require_nonempty_str "repo_root" "${repo_root}"
    if [ -n "${CARGO_TARGET_DIR:-}" ]; then
        printf '%s\n' "${CARGO_TARGET_DIR}"
    else
        printf '%s\n' "${repo_root}/target"
    fi
}

# @function cached_tool_needs_rebuild
# @arg $1 repo_root:path - Workspace root containing `crates/rook-error` and `crates/tools/*`.
# @arg $2 bin_path:path - Candidate compiled release binary path.
# @return Prints `1` when `bin_path` is missing or older than tool sources, otherwise `0`.
# @error none
cached_tool_needs_rebuild() {
    repo_root="$1"
    bin_path="$2"
    if [ ! -x "${bin_path}" ]; then
        printf '%s\n' "1"
        return 0
    fi
    stale_hits=""
    stale_hits="$(find \
        "${repo_root}/crates/rook-error" \
        "${repo_root}/crates/tools/rook-doc-check" \
        "${repo_root}/crates/tools/rook-cov-check" \
        "${repo_root}/crates/tools/rook-quality" \
        -type f \( -name '*.rs' -o -name 'Cargo.toml' \) \
        -newer "${bin_path}" -print -quit 2> /dev/null)"
    if [ -n "${stale_hits}" ]; then
        printf '%s\n' "1"
    else
        printf '%s\n' "0"
    fi
}

# @function run_cached_workspace_tool
# @arg $1 repo_root:path - Workspace root directory path.
# @arg $2 tool_name:str - Binary target name (`rook-doc-check` or `rook-quality`).
# @arg $@ tool_args:str... - Trailing CLI arguments forwarded to `tool_name`.
# @return Rebuilds release tool binaries only when stale and executes `tool_name`.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
run_cached_workspace_tool() {
    repo_root="$1"
    tool_name="$2"
    shift 2
    rook_require_dir "repo_root" "${repo_root}"
    rook_require_enum "tool_name" "${tool_name}" "rook-doc-check,rook-quality"

    target_dir=""
    target_dir="$(resolve_cached_tool_target_dir "${repo_root}")"
    bin_path="${target_dir}/release/${tool_name}"
    needs_build=""
    needs_build="$(cached_tool_needs_rebuild "${repo_root}" "${bin_path}")"
    if [ "${needs_build}" = "1" ]; then
        rook_run_cmd cargo build --release --locked --target-dir "${target_dir}" \
            --manifest-path "${repo_root}/Cargo.toml" -p rook-doc-check -p rook-quality
    fi
    rook_run_cmd "${bin_path}" "$@"
}

# @function main
# @arg $@ argv:str... - `<rook-doc-check|rook-quality> [args...]` invoked by pre-commit hooks.
# @return Dispatches `run_cached_workspace_tool` from `CACHED_TOOL_ROOT`.
# @error ROOK_SH_ERR_*
main() {
    tool="${1:-}"
    if [ "$#" -gt 0 ]; then
        shift
    fi
    run_cached_workspace_tool "${CACHED_TOOL_ROOT}" "${tool}" "$@"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
