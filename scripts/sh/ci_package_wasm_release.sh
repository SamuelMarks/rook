#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_package_wasm_release.sh
# @module ci_package_wasm_release
# @brief Builds, superoptimizes (`wasm-opt`), and packages `wasip1`, `wasip2`, and `wasm-esm` releases.

set -eu

CI_PKG_WASM_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_PKG_WASM_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_PKG_WASM_ROOT}/scripts/sh/lib/rook_types.sh"
# shellcheck source=scripts/sh/ci_package_unix_release.sh
ROOK_SH_SOURCE_ONLY=1 . "${CI_PKG_WASM_ROOT}/scripts/sh/ci_package_unix_release.sh"

# @function run_wasm_opt_release
# @arg $1 opt_flag:str - Optimization flag (`-O3` or `-Oz`).
# @arg $2 extra_mode:str - `"relaxed"` to enable Relaxed-SIMD + tail-call, or `"base"`.
# @arg $3 input_wasm:path - Source `.wasm` artifact path.
# @arg $4 output_wasm:path - Destination superoptimized `.wasm` path.
# @return Runs Binaryen `wasm-opt` with Rook's canonical WebAssembly feature set.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_BUILD_FAILED
run_wasm_opt_release() {
    opt_flag="$1"
    extra_mode="$2"
    input_wasm="$3"
    output_wasm="$4"
    rook_require_enum "extra_mode" "${extra_mode}" "base,relaxed"
    if [ "${extra_mode}" = "relaxed" ]; then
        rook_run_cmd wasm-opt "${opt_flag}" --enable-relaxed-simd --enable-tail-call \
            --converge --enable-simd --enable-bulk-memory --enable-sign-ext \
            --enable-nontrapping-float-to-int --enable-mutable-globals \
            --enable-reference-types --enable-multivalue --strip-dwarf --strip-producers \
            "${input_wasm}" -o "${output_wasm}"
    else
        rook_run_cmd wasm-opt "${opt_flag}" \
            --converge --enable-simd --enable-bulk-memory --enable-sign-ext \
            --enable-nontrapping-float-to-int --enable-mutable-globals \
            --enable-reference-types --enable-multivalue --strip-dwarf --strip-producers \
            "${input_wasm}" -o "${output_wasm}"
    fi
    rook_run_cmd wasm-tools validate --features all "${output_wasm}"
}

# @function stage_wasm_kind_artifacts
# @arg $1 repo_root:path - Workspace root directory.
# @arg $2 kind:WasmReleaseKind - One of `wasip1`, `wasip2`, or `wasm-esm`.
# @arg $3 stage_dir:path - Package staging directory.
# @return Compiles, superoptimizes, validates, and copies all artifacts for `kind`.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_BUILD_FAILED
stage_wasm_kind_artifacts() {
    repo_root="$1"
    kind="$2"
    stage_dir="$3"
    rook_require_enum "KIND" "${kind}" "wasip1,wasip2,wasm-esm"

    base_simd="-C target-feature=+simd128,+bulk-memory,+mutable-globals,+sign-ext,+nontrapping-fptoint"
    relaxed_simd="-C target-feature=+simd128,+relaxed-simd,+tail-call,+bulk-memory,+mutable-globals,+sign-ext,+nontrapping-fptoint"
    tgt_root="${repo_root}/target"

    if [ "${kind}" != "wasip2" ]; then
        rook_run_cmd cargo build --release --locked -p rook-bench --bins
    fi

    if [ "${kind}" = "wasip1" ]; then
        mkdir -p "${stage_dir}/bin"
        RUSTFLAGS="${base_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-driver --bins --target wasm32-wasip1 --profile wasm-dist
        run_wasm_opt_release "-O3" "base" "${tgt_root}/wasm32-wasip1/wasm-dist/rook.wasm" "${stage_dir}/bin/rook.wasm"
        run_wasm_opt_release "-O3" "base" "${tgt_root}/wasm32-wasip1/wasm-dist/rook-fc1.wasm" "${stage_dir}/bin/rook-fc1.wasm"

        RUSTFLAGS="${relaxed_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-driver --bin rook --target wasm32-wasip1 --profile wasm-dist
        unset RUSTFLAGS
        run_wasm_opt_release "-O3" "relaxed" "${tgt_root}/wasm32-wasip1/wasm-dist/rook.wasm" "${stage_dir}/bin/rook-relaxed-simd.wasm"
    elif [ "${kind}" = "wasip2" ]; then
        mkdir -p "${stage_dir}/bin" "${stage_dir}/share/wit"
        RUSTFLAGS="${base_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-driver --bin rook --target wasm32-wasip2 --profile wasm-dist
        unset RUSTFLAGS
        cp "${tgt_root}/wasm32-wasip2/wasm-dist/rook.wasm" "${stage_dir}/bin/rook_component.wasm"
        rook_run_cmd wasm-tools validate --features all "${stage_dir}/bin/rook_component.wasm"
        cp "${repo_root}/share/wit/rook.wit" "${stage_dir}/share/wit/rook.wit"
    else
        RUSTFLAGS="${base_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-wasm --target wasm32-unknown-unknown --profile wasm-dist
        run_wasm_opt_release "-O3" "base" "${tgt_root}/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm" "${stage_dir}/rook_wasm_simd128.wasm"

        RUSTFLAGS="${relaxed_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-wasm --target wasm32-unknown-unknown --profile wasm-dist
        run_wasm_opt_release "-O3" "relaxed" "${tgt_root}/wasm32-unknown-unknown/wasm-dist/rook_wasm.wasm" "${stage_dir}/rook_wasm_relaxed_simd.wasm"

        RUSTFLAGS="${base_simd}"
        export RUSTFLAGS
        rook_run_cmd cargo build --locked -p rook-wasm --target wasm32-unknown-unknown --profile wasm-size
        unset RUSTFLAGS
        run_wasm_opt_release "-Oz" "base" "${tgt_root}/wasm32-unknown-unknown/wasm-size/rook_wasm.wasm" "${stage_dir}/rook_wasm_size.wasm"

        for sdk_file in rook.mjs rook_worker.mjs rook.d.ts package.json; do
            cp "${repo_root}/share/wasm/${sdk_file}" "${stage_dir}/${sdk_file}"
        done
    fi
}

# @function package_wasm_release_archive
# @arg $1 repo_root:path - Workspace root directory.
# @arg $2 tag:str - Release version tag (`v*`).
# @arg $3 target:str - WebAssembly target triple.
# @arg $4 kind:WasmReleaseKind - One of `wasip1`, `wasip2`, or `wasm-esm`.
# @return Packages `.tar.gz` (and `.zip` when `kind == wasm-esm`) plus SHA-256 files under `dist/`.
# @error ROOK_SH_ERR_*
package_wasm_release_archive() {
    repo_root="$1"
    tag="$2"
    target="$3"
    kind="$4"
    rook_require_dir "repo_root" "${repo_root}"
    rook_require_nonempty_str "tag" "${tag}"
    rook_require_nonempty_str "target" "${target}"
    rook_require_enum "KIND" "${kind}" "wasip1,wasip2,wasm-esm"

    pkg_name="rook-${tag}-${target}"
    dist_dir="${repo_root}/dist"
    stage_dir="${dist_dir}/${pkg_name}"
    mkdir -p "${stage_dir}"

    stage_wasm_kind_artifacts "${repo_root}" "${kind}" "${stage_dir}"

    for doc_rel in LICENSE README.md ARCHITECTURE.md USAGE.md BENCHMARKS.md third_party/NOTICE; do
        doc_src="${repo_root}/${doc_rel}"
        if [ -f "${doc_src}" ]; then
            doc_base=""
            doc_base="$(basename "${doc_rel}")"
            cp "${doc_src}" "${stage_dir}/${doc_base}"
        fi
    done

    rook_run_cmd tar -C "${dist_dir}" -czf "${dist_dir}/${pkg_name}.tar.gz" "${pkg_name}"
    write_sha256_file "${dist_dir}" "${pkg_name}.tar.gz"

    if [ "${kind}" = "wasm-esm" ]; then
        (cd "${dist_dir}" && rook_run_cmd zip -rq "${pkg_name}.zip" "${pkg_name}")
        write_sha256_file "${dist_dir}" "${pkg_name}.zip"
    fi
}

# @function main
# @noargs
# @return Entrypoint reading `TAG`, `TARGET`, and `KIND` in GitHub Actions `build-release`.
# @error ROOK_SH_ERR_*
main() {
    package_wasm_release_archive "." "${TAG:-}" "${TARGET:-}" "${KIND:-}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
