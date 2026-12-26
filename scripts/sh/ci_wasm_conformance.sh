#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_wasm_conformance.sh
# @module ci_wasm_conformance
# @brief Runs 13-domain Wasmtime conformance, NaN-canonicalization parity, and 16 KiB kernel checks.

set -eu

CI_WASM_CONF_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_WASM_CONF_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_WASM_CONF_ROOT}/scripts/sh/lib/rook_types.sh"

# @function dispatch_conformance_script_in_wasmtime
# @arg $1 script_path:path - Conformance `.R` file containing a `# RUN:` header directive.
# @arg $2 rook_wasi:path - Optimized `rook.wasm` (`wasm32-wasip1`) binary path.
# @arg $3 rook_fc1_wasi:path - Optimized `rook-fc1.wasm` (`wasm32-wasip1`) binary path.
# @return Executes `script_path` in Wasmtime according to its `# RUN:` pipeline stage.
# @error ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_INVALID_ARG, ROOK_SH_ERR_BUILD_FAILED
dispatch_conformance_script_in_wasmtime() {
    script_path="$1"
    rook_wasi="$2"
    rook_fc1_wasi="$3"
    rook_require_file "conformance_script" "${script_path}"
    run_line=""
    run_line="$(grep -m 1 '^# RUN:' "${script_path}" || echo "")"
    case "${run_line}" in
        *"%rook_fc1 --emit-tokens"*)
            rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_fc1_wasi}" --emit-tokens "${script_path}" > /dev/null
            ;;
        *"%rook_fc1 --emit-ast"*)
            rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_fc1_wasi}" --emit-ast "${script_path}" > /dev/null
            ;;
        *"%rook_fc1 --unparse"*)
            rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_fc1_wasi}" --unparse "${script_path}" > /dev/null
            ;;
        *"%rook run"*)
            rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_wasi}" run "${script_path}" > /dev/null
            ;;
        *)
            rook_sh_raise "${ROOK_SH_ERR_INVALID_ARG}" "unexpected or missing # RUN: directive in '${script_path}': ${run_line}"
            ;;
    esac
}

# @function verify_nan_canonicalization_parity
# @arg $1 script_path:path - Scalar or WASM `.R` conformance script.
# @arg $2 rook_host:path - Host native `rook` binary path.
# @arg $3 rook_wasi:path - WASI `rook.wasm` binary path.
# @return Verifies identical stdout under Wasmtime `-W nan-canonicalization=y,simd=y`.
# @error ROOK_SH_ERR_PARITY_MISMATCH, ROOK_SH_ERR_BUILD_FAILED
verify_nan_canonicalization_parity() {
    script_path="$1"
    rook_host="$2"
    rook_wasi="$3"
    host_out=""
    wasi_out=""
    host_out="$(rook_run_cmd "${rook_host}" run -O3 "${script_path}")"
    wasi_out="$(rook_run_cmd wasmtime run -W nan-canonicalization=y,simd=y --dir=. "${rook_wasi}" run -O3 "${script_path}")"
    if [ "${host_out}" != "${wasi_out}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "NaN-canonicalization parity mismatch on '${script_path}'"
    fi
}

# @function verify_standalone_wasm_bench_kernel
# @arg $1 bench_script:path - Benchmark `.R` workload path.
# @arg $2 out_dir:path - Temporary output directory for standalone `.wasm` kernels.
# @arg $3 rook_host:path - Host native `rook` binary path.
# @arg $4 rook_wasi:path - WASI `rook.wasm` binary path.
# @return Compiles standalone `.wasm` kernel, asserts `<= 16384` bytes, and checks Wasmtime stdout parity.
# @error ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED, ROOK_SH_ERR_PARITY_MISMATCH, ROOK_SH_ERR_BUILD_FAILED
verify_standalone_wasm_bench_kernel() {
    bench_script="$1"
    out_dir="$2"
    rook_host="$3"
    rook_wasi="$4"
    stem=""
    stem="$(basename "${bench_script}" .R)"
    kern_out="${out_dir}/${stem}.wasm"
    rook_run_cmd "${rook_host}" build -O3 --target wasm32-unknown-unknown --wasm-opt O3 "${bench_script}" -o "${kern_out}"
    rook_run_cmd wasm-tools validate --features all "${kern_out}"

    raw_wc=""
    raw_wc="$(wc -c < "${kern_out}")"
    kern_bytes="$((raw_wc + 0))"
    if [ "${kern_bytes}" -gt 16384 ]; then
        rook_sh_raise "${ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED}" "standalone kernel '${kern_out}' exceeded 16 KiB (${kern_bytes} bytes)"
    fi

    nat_out=""
    wasi_out=""
    nat_out="$(rook_run_cmd "${rook_host}" run -O3 "${bench_script}")"
    wasi_out="$(rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_wasi}" run -O3 "${bench_script}")"
    if [ "${nat_out}" != "${wasi_out}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_PARITY_MISMATCH}" "benchmark stdout mismatch on '${bench_script}'"
    fi
}

# @function run_ci_wasm_conformance_suite
# @arg $1 repo_root:path - Workspace root containing `tests/conformance` and `benches`.
# @arg $2 wasm_ci_dir:path - Directory containing optimized `rook.wasm` and `rook-fc1.wasm`.
# @arg $3 rook_host:path - Host release `rook` binary path.
# @return Executes conformance, NaN-canonicalization, standalone kernel budgets, and `fib(28L)`.
# @error ROOK_SH_ERR_*
run_ci_wasm_conformance_suite() {
    repo_root="$1"
    wasm_ci_dir="$2"
    rook_host="$3"
    rook_wasi="${wasm_ci_dir}/rook.wasm"
    rook_fc1="${wasm_ci_dir}/rook-fc1.wasm"
    rook_require_file "rook_host" "${rook_host}"
    rook_require_file "rook_wasi" "${rook_wasi}"
    rook_require_file "rook_fc1_wasi" "${rook_fc1}"

    conf_raw="${wasm_ci_dir}/conformance_files.raw"
    conf_list="${wasm_ci_dir}/conformance_files.lst"
    find "${repo_root}/tests/conformance" -type f -name '*.R' ! -path '*/negative_syntax/*' > "${conf_raw}"
    LC_ALL=C sort "${conf_raw}" > "${conf_list}"
    while IFS= read -r script; do
        dispatch_conformance_script_in_wasmtime "${script}" "${rook_wasi}" "${rook_fc1}"
    done < "${conf_list}"

    for nan_script in "${repo_root}/tests/conformance/03_scalars/"*.R "${repo_root}/tests/conformance/13_wasm/"*.R; do
        verify_nan_canonicalization_parity "${nan_script}" "${rook_host}" "${rook_wasi}"
    done

    for bench in "${repo_root}/benches/"*.R; do
        verify_standalone_wasm_bench_kernel "${bench}" "${wasm_ci_dir}" "${rook_host}" "${rook_wasi}"
    done

    rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir=. "${rook_wasi}" run "${repo_root}/benches/sustained/14_recursive_closures_fib28.R"
}

# @function main
# @noargs
# @return Runs the full Wasmtime conformance & parity suite from workspace root.
# @error ROOK_SH_ERR_*
main() {
    runner_tmp="${RUNNER_TEMP:-/tmp}"
    run_ci_wasm_conformance_suite "." "${runner_tmp}/wasm-ci" "target/release/rook"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
