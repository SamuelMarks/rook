#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_smoke_wasm_release.sh
# @module ci_smoke_wasm_release
# @brief Unpacks WebAssembly release archives, runs Wasmtime/Node smoke tests, and checks size budgets.

set -eu

CI_SMOKE_WASM_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_SMOKE_WASM_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_SMOKE_WASM_ROOT}/scripts/sh/lib/rook_types.sh"

# @function assert_max_byte_budget
# @arg $1 label:str - Human-readable artifact budget label.
# @arg $2 observed_bytes:uint - Measured byte count.
# @arg $3 max_bytes:uint - Maximum permitted byte count.
# @return Returns `0` when `observed_bytes <= max_bytes`.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED
assert_max_byte_budget() {
    label="$1"
    observed_bytes="$2"
    max_bytes="$3"
    rook_require_uint "observed_bytes" "${observed_bytes}"
    rook_require_positive_int "max_bytes" "${max_bytes}"
    if [ "${observed_bytes}" -gt "${max_bytes}" ]; then
        rook_sh_raise "${ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED}" "${label} size ${observed_bytes}B exceeded budget ${max_bytes}B"
    fi
}

# @function smoke_test_wasm_esm_bundle
# @arg $1 ext_root:path - Extracted `wasm-esm` release root directory.
# @return Enforces raw/gzip byte budgets on `rook_wasm_*.wasm` and executes Node ESM smoke evaluation.
# @error ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_SIZE_BUDGET_EXCEEDED, ROOK_SH_ERR_BUILD_FAILED
smoke_test_wasm_esm_bundle() {
    ext_root="$1"
    simd_wasm="${ext_root}/rook_wasm_simd128.wasm"
    size_wasm="${ext_root}/rook_wasm_size.wasm"
    rook_require_file "simd128_wasm" "${simd_wasm}"
    rook_require_file "size_wasm" "${size_wasm}"

    raw_wc=""
    raw_wc="$(wc -c < "${simd_wasm}")"
    simd_raw="$((raw_wc + 0))"
    gzip -9 -c "${simd_wasm}" > "${ext_root}/.simd128.wasm.gz"
    raw_wc="$(wc -c < "${ext_root}/.simd128.wasm.gz")"
    simd_gz="$((raw_wc + 0))"
    raw_wc="$(wc -c < "${size_wasm}")"
    size_raw="$((raw_wc + 0))"
    gzip -9 -c "${size_wasm}" > "${ext_root}/.size.wasm.gz"
    raw_wc="$(wc -c < "${ext_root}/.size.wasm.gz")"
    size_gz="$((raw_wc + 0))"
    rm -f "${ext_root}/.simd128.wasm.gz" "${ext_root}/.size.wasm.gz"

    printf 'WASM bundle sizes: simd128=%sB (%sB gz), size=%sB (%sB gz)\n' \
        "${simd_raw}" "${simd_gz}" "${size_raw}" "${size_gz}"

    assert_max_byte_budget "simd128_raw" "${simd_raw}" "10485760"
    assert_max_byte_budget "simd128_gz" "${simd_gz}" "3670016"
    assert_max_byte_budget "size_raw" "${size_raw}" "8388608"
    assert_max_byte_budget "size_gz" "${size_gz}" "3145728"

    node_snippet="import assert from 'node:assert/strict';" \
        && node_snippet="${node_snippet} import fs from 'node:fs'; import path from 'node:path';" \
        && node_snippet="${node_snippet} import { pathToFileURL } from 'node:url';" \
        && node_snippet="${node_snippet} const root = process.env.EXT_ROOT;" \
        && node_snippet="${node_snippet} const { RookWasm } = await import(pathToFileURL(path.join(root, 'rook.mjs')).href);" \
        && node_snippet="${node_snippet} const rw = await RookWasm.instantiate(new Uint8Array(fs.readFileSync(path.join(root, 'rook_wasm_simd128.wasm'))));" \
        && node_snippet="${node_snippet} const sess = rw.createSession();" \
        && node_snippet="${node_snippet} sess.bindFloat64Vector('v', new Float64Array([1.0, 2.0, 3.0, 4.0]));" \
        && node_snippet="${node_snippet} const res = sess.eval('v * 3.0');" \
        && node_snippet="${node_snippet} assert.deepEqual(Array.from(sess.getFloat64View(res.valueId)), [3.0, 6.0, 9.0, 12.0]);" \
        && node_snippet="${node_snippet} sess.dispose();"
    EXT_ROOT="${ext_root}"
    export EXT_ROOT
    rook_run_cmd node --input-type=module -e "${node_snippet}"
    unset EXT_ROOT
}

# @function smoke_test_wasm_release_archive
# @arg $1 repo_root:path - Workspace root containing `dist/` and `benches/`.
# @arg $2 smoke_base:path - Temporary directory where the release archive is extracted.
# @arg $3 tag:str - Release version tag (`v*`).
# @arg $4 target:str - WebAssembly target triple.
# @arg $5 kind:WasmReleaseKind - One of `wasip1`, `wasip2`, or `wasm-esm`.
# @return Extracts `dist/rook-<tag>-<target>.tar.gz` and runs runtime smoke verification.
# @error ROOK_SH_ERR_*
smoke_test_wasm_release_archive() {
    repo_root="$1"
    smoke_base="$2"
    tag="$3"
    target="$4"
    kind="$5"
    rook_require_nonempty_str "tag" "${tag}"
    rook_require_nonempty_str "target" "${target}"
    rook_require_enum "KIND" "${kind}" "wasip1,wasip2,wasm-esm"

    pkg_name="rook-${tag}-${target}"
    archive_path="${repo_root}/dist/${pkg_name}.tar.gz"
    rook_require_file "release_tarball" "${archive_path}"

    smoke_dir="${smoke_base}/rook-release-smoke-${target}"
    rm -rf "${smoke_dir}"
    mkdir -p "${smoke_dir}"
    rook_run_cmd tar -xzf "${archive_path}" -C "${smoke_dir}"
    ext_root="${smoke_dir}/${pkg_name}"

    if [ "${kind}" = "wasip1" ]; then
        rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir="${repo_root}" "${ext_root}/bin/rook.wasm" run -O3 "${repo_root}/benches/01_mandelbrot.R"
        rook_run_cmd wasmtime run -W simd=y,relaxed-simd=y,tail-call=y --dir="${repo_root}" "${ext_root}/bin/rook-relaxed-simd.wasm" run -O3 "${repo_root}/benches/01_mandelbrot.R"
    elif [ "${kind}" = "wasip2" ]; then
        rook_run_cmd wasmtime run -S cli-exit-with-code=y -W simd=y --dir="${repo_root}" "${ext_root}/bin/rook_component.wasm" --version
    else
        smoke_test_wasm_esm_bundle "${ext_root}"
    fi
}

# @function main
# @noargs
# @return Default GitHub Actions entrypoint reading `RUNNER_TEMP`, `TAG`, `TARGET`, and `KIND`.
# @error ROOK_SH_ERR_*
main() {
    smoke_test_wasm_release_archive "." "${RUNNER_TEMP:-/tmp}" "${TAG:-}" "${TARGET:-}" "${KIND:-}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
