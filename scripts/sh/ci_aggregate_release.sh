#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# @file scripts/sh/ci_aggregate_release.sh
# @module ci_aggregate_release
# @brief Aggregates 7-platform benchmark shards and verifies consolidated `SHA256SUMS.txt` for release.

set -eu

CI_AGG_REL_ROOT="${ROOK_SH_REPO_ROOT:-$(CDPATH='' cd -- "$(dirname -- "$0")/../.." && pwd)}"
# shellcheck source=scripts/sh/lib/rook_error.sh
. "${CI_AGG_REL_ROOT}/scripts/sh/lib/rook_error.sh"
# shellcheck source=scripts/sh/lib/rook_types.sh
. "${CI_AGG_REL_ROOT}/scripts/sh/lib/rook_types.sh"
# shellcheck source=scripts/sh/ci_package_unix_release.sh
ROOK_SH_SOURCE_ONLY=1 . "${CI_AGG_REL_ROOT}/scripts/sh/ci_package_unix_release.sh"

# @function aggregate_release_benchmark_matrix
# @arg $1 assets_dir:path - Directory containing downloaded `release-*` tarballs and JSON shards.
# @arg $2 tool_dir:path - Temporary directory used to unpack `x86_64-unknown-linux-gnu` `rook-bench`.
# @arg $3 tag:str - Release version tag (`v*`).
# @arg $4 release_body_out:path - Destination Markdown file for GitHub Release body notes.
# @arg $5 step_summary_out:path - Optional `GITHUB_STEP_SUMMARY` file path (skipped if empty).
# @return Runs `rook-bench release-report`, hashes summary Markdown, and appends step summary.
# @error ROOK_SH_ERR_*
aggregate_release_benchmark_matrix() {
    assets_dir="$1"
    tool_dir="$2"
    tag="$3"
    release_body_out="$4"
    step_summary_out="$5"
    rook_require_dir "assets_dir" "${assets_dir}"
    rook_require_nonempty_str "tool_dir" "${tool_dir}"
    rook_require_nonempty_str "tag" "${tag}"
    rook_require_nonempty_str "release_body_out" "${release_body_out}"

    linux_tar="${assets_dir}/rook-${tag}-x86_64-unknown-linux-gnu.tar.gz"
    rook_require_file "linux_release_tarball" "${linux_tar}"

    rm -rf "${tool_dir}"
    mkdir -p "${tool_dir}"
    rook_run_cmd tar -xzf "${linux_tar}" -C "${tool_dir}"

    rook_bench_bin="${tool_dir}/rook-${tag}-x86_64-unknown-linux-gnu/bin/rook-bench"
    summary_md="rook-${tag}-benchmarks.md"

    rook_run_cmd "${rook_bench_bin}" release-report \
        --tag "${tag}" \
        --json-dir "${assets_dir}" \
        --require-all-targets \
        --markdown-out "${assets_dir}/${summary_md}" \
        --release-body-out "${release_body_out}"

    write_sha256_file "${assets_dir}" "${summary_md}"

    if [ -n "${step_summary_out}" ]; then
        cat "${release_body_out}" >> "${step_summary_out}"
    fi
}

# @function generate_and_verify_sha256sums
# @arg $1 assets_dir:path - Directory containing `*.sha256` per-asset files and corresponding artifacts.
# @return Writes sorted `SHA256SUMS.txt` and verifies all checksums via `sha256sum -c` or `shasum -a 256 -c`.
# @error ROOK_SH_ERR_FILE_NOT_FOUND, ROOK_SH_ERR_CHECKSUM_MISMATCH
generate_and_verify_sha256sums() {
    assets_dir="$1"
    rook_require_dir "assets_dir" "${assets_dir}"

    (
        cd "${assets_dir}"
        LC_ALL=C sort -k2 ./*.sha256 > SHA256SUMS.txt
        cat SHA256SUMS.txt
        if [ "${ROOK_SH_FORCE_SHASUM:-0}" != "1" ] && command -v sha256sum > /dev/null 2>&1; then
            if ! ${ROOK_SH_EXEC_RUNNER:-} sha256sum -c SHA256SUMS.txt; then
                rook_sh_raise "${ROOK_SH_ERR_CHECKSUM_MISMATCH}" "SHA256SUMS.txt verification failed"
            fi
        else
            if ! ${ROOK_SH_EXEC_RUNNER:-} shasum -a 256 -c SHA256SUMS.txt; then
                rook_sh_raise "${ROOK_SH_ERR_CHECKSUM_MISMATCH}" "SHA256SUMS.txt verification failed"
            fi
        fi
    )
}

# @function dispatch_aggregate_subcommand
# @arg $1 subcommand:str - Either `report` or `checksums`.
# @arg $2 assets_dir:path - Release assets directory (`release-assets`).
# @arg $3 tool_dir:path - Temporary tool unpack directory.
# @arg $4 tag:str - Release tag (`TAG` env var, required for `report`).
# @arg $5 step_summary:path - Optional `GITHUB_STEP_SUMMARY` path.
# @return Dispatches `report` or `checksums` release verification stage.
# @error ROOK_SH_ERR_INVALID_TYPE, ROOK_SH_ERR_*
dispatch_aggregate_subcommand() {
    subcommand="$1"
    assets_dir="$2"
    tool_dir="$3"
    tag="$4"
    step_summary="$5"
    rook_require_enum "subcommand" "${subcommand}" "report,checksums"
    if [ "${subcommand}" = "report" ]; then
        aggregate_release_benchmark_matrix "${assets_dir}" "${tool_dir}" "${tag}" "release-body.md" "${step_summary}"
    else
        generate_and_verify_sha256sums "${assets_dir}"
    fi
}

# @function main
# @arg $@ argv:str... - `<report|checksums>` subcommand invoked by GitHub Actions `release` job.
# @return Executes the requested release aggregation step.
# @error ROOK_SH_ERR_*
main() {
    subcmd="${1:-}"
    runner_tmp="${RUNNER_TEMP:-/tmp}"
    dispatch_aggregate_subcommand \
        "${subcmd}" \
        "release-assets" \
        "${runner_tmp}/rook-release-tool" \
        "${TAG:-}" \
        "${GITHUB_STEP_SUMMARY:-}"
}

if [ "${ROOK_SH_SOURCE_ONLY:-0}" != "1" ]; then
    main "$@"
fi
