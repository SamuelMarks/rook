#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_package_unix_release.sh
# @module ci_package_unix_release
# @brief Stages Unix `rook-<tag>-<target>.tar.gz` release archives and SHA-256 checksums.

set -eu

CI_PKG_REPO_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_PKG_REPO_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_PKG_REPO_ROOT}/scripts/sh/lib/rook_types.sh"

# @function write_sha256_file
# @arg $1 dir_path:path - Directory containing `archive_name`.
# @arg $2 archive_name:str - File basename to hash (`<archive_name>.sha256` written in `dir_path`).
# @return Computes SHA-256 checksum via `sha256sum` or `shasum -a 256`.
# @error ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
write_sha256_file() {
    dir_path="$1"
    archive_name="$2"
    rook_require_file "archive" "${dir_path}/${archive_name}"
    if [ "${ROOK_SH_FORCE_SHASUM:-0}" != "1" ] && command -v sha256sum > /dev/null 2>&1; then
        (cd "${dir_path}" && rook_run_cmd sha256sum "${archive_name}" > "${archive_name}.sha256")
    else
        (cd "${dir_path}" && rook_run_cmd shasum -a 256 "${archive_name}" > "${archive_name}.sha256")
    fi
}

# @function package_unix_release_archive
# @arg $1 repo_root:path - Workspace root containing `target/`, `share/`, and documentation files.
# @arg $2 tag:str - Release version tag (`v*`).
# @arg $3 target:str - Rust target triple (e.g. `x86_64-unknown-linux-gnu`).
# @arg $4 bin_names:str - Whitespace-separated list of workspace binary target names.
# @return Stages binaries, shared driver library, Natvis, and docs into `dist/<pkg>.tar.gz`.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_BUILD_FAILED
package_unix_release_archive() {
    repo_root="$1"
    tag="$2"
    target="$3"
    bin_names="$4"
    rook_require_dir "repo_root" "${repo_root}"
    rook_require_nonempty_str "tag" "${tag}"
    rook_require_nonempty_str "target" "${target}"
    rook_require_nonempty_str "bin_names" "${bin_names}"

    pkg_name="rook-${tag}-${target}"
    dist_dir="${repo_root}/dist"
    stage_dir="${dist_dir}/${pkg_name}"
    mkdir -p "${stage_dir}/bin" "${stage_dir}/lib" "${stage_dir}/share/natvis"

    for bin in ${bin_names}; do
        src_bin="${repo_root}/target/${target}/dist/${bin}"
        rook_require_file "dist_bin:${bin}" "${src_bin}"
        cp "${src_bin}" "${stage_dir}/bin/${bin}"
        chmod +x "${stage_dir}/bin/${bin}"
    done

    for shlib_name in librook_driver.so librook_driver.dylib; do
        shlib_path="${repo_root}/target/${target}/dist/${shlib_name}"
        if [ -f "${shlib_path}" ]; then
            cp "${shlib_path}" "${stage_dir}/lib/${shlib_name}"
        fi
    done

    rook_require_file "natvis" "${repo_root}/share/natvis/rook.natvis"
    cp "${repo_root}/share/natvis/rook.natvis" "${stage_dir}/share/natvis/rook.natvis"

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
}

# @function main
# @noargs
# @return Queries binary targets via `rook_scripts` and packages Unix release archive for `TAG`/`TARGET`.
# @error ROOK_SH_ERR_*
main() {
    rook_require_nonempty_str "TAG" "${TAG:-}"
    rook_require_nonempty_str "TARGET" "${TARGET:-}"
    bins=""
    PYTHONPATH="${CI_PKG_REPO_ROOT}/scripts/py"
    export PYTHONPATH
    bins="$(rook_run_cmd python3 -m rook_scripts list-bins)"
    package_unix_release_archive "${CI_PKG_REPO_ROOT}" "${TAG}" "${TARGET}" "${bins}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
