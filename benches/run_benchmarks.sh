#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file benches/run_benchmarks.sh
# @module run_benchmarks
# @brief POSIX `/bin/sh` differential benchmark runner comparing `rook` (`-O2`/`-O3`) against GNU R 4.x.

set -eu

BENCH_REPO_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${BENCH_REPO_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${BENCH_REPO_ROOT}/scripts/sh/lib/rook_types.sh"

# @function validate_benchmark_prereqs
# @noargs
# @return Returns `0` when both `Rscript` and `hyperfine` are available on `PATH`.
# @error ROOK_SH_ERR_MISSING_TOOL
validate_benchmark_prereqs() {
    rook_require_cmd "Rscript" "official GNU R 4.x must be on PATH"
    rook_require_cmd "hyperfine" "install via 'cargo install hyperfine' or 'brew install hyperfine'"
}

# @function validate_benchmark_cli_args
# @arg $@ args:str... - Optional `--warmup <uint>`, `--runs <positive_int>`, and `--filter <str>` flags.
# @return Returns `0` when all supplied benchmark CLI flags and typed arguments are valid.
# @error ROOK_SH_ERR_INVALID_ARG, ROOK_SH_ERR_INVALID_TYPE
validate_benchmark_cli_args() {
    while [ "$#" -gt 0 ]; do
        flag="$1"
        shift
        case "${flag}" in
            --warmup)
                if [ "$#" -eq 0 ]; then
                    rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "missing value after '--warmup'"
                fi
                rook_require_uint "--warmup" "$1"
                shift
                ;;
            --runs)
                if [ "$#" -eq 0 ]; then
                    rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "missing value after '--runs'"
                fi
                rook_require_positive_int "--runs" "$1"
                shift
                ;;
            --filter)
                if [ "$#" -eq 0 ]; then
                    rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "missing value after '--filter'"
                fi
                rook_require_nonempty_str "--filter" "$1"
                shift
                ;;
            *)
                rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "unrecognized flag '${flag}' (expected --warmup, --runs, or --filter)"
                ;;
        esac
    done
    return 0
}

# @function resolve_benchmark_target_dir
# @arg $1 repo_root:path - Canonical repository root directory path.
# @return Prints `CARGO_TARGET_DIR` when set and non-empty, otherwise `<repo_root>/target`.
# @error ROOK_SH_ERR_INVALID_TYPE
resolve_benchmark_target_dir() {
    repo_root="$1"
    rook_require_nonempty_str "repo_root" "${repo_root}"
    if [ -n "${CARGO_TARGET_DIR:-}" ]; then
        printf '%s\n' "${CARGO_TARGET_DIR}"
    else
        printf '%s\n' "${repo_root}/target"
    fi
}

# @function run_benchmark_workflow
# @arg $1 repo_root:path - Canonical repository root directory path.
# @arg $@ extra_args:str... - Validated trailing `--warmup`/`--runs`/`--filter` flags forwarded to `rook-bench`.
# @return Builds release `rook` + `rook-bench` and runs `rook-bench compare`, updating `BENCHMARKS.md`.
# @error ROOK_SH_ERR_MISSING_TOOL, ROOK_SH_ERR_INVALID_ARG, ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_BUILD_FAILED
run_benchmark_workflow() {
    repo_root="$1"
    shift
    rook_require_dir "repo_root" "${repo_root}"
    validate_benchmark_prereqs
    validate_benchmark_cli_args "$@"
    target_dir=""
    target_dir="$(resolve_benchmark_target_dir "${repo_root}")"
    export CARGO_TARGET_DIR="${target_dir}"

    printf '%s\n' "==> Building release-optimized rook and rook-bench..."
    rook_run_cmd cargo build --release --locked -p rook-driver -p rook-bench

    printf '%s\n' "==> Running differential benchmark suite against official GNU R and updating BENCHMARKS.md..."
    rook_run_cmd "${target_dir}/release/rook-bench" compare \
        --rook-bin "${target_dir}/release/rook" \
        --suite-dir "${repo_root}/benches" \
        --markdown-out "${repo_root}/BENCHMARKS.md" \
        --work-dir "${target_dir}/benchmarks-work" \
        "$@"
}

# @function main
# @arg $@ cli_args:str... - Command-line flags passed to `benches/run_benchmarks.sh`.
# @return Executes `run_benchmark_workflow` from `BENCH_REPO_ROOT`.
# @error ROOK_SH_ERR_*
main() {
    cd -- "${BENCH_REPO_ROOT}"
    run_benchmark_workflow "${BENCH_REPO_ROOT}" "$@"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
