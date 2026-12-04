#!/bin/sh
# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# POSIX /bin/sh differential benchmark runner comparing release-optimized `rook` (-O2 / -O3)
# against the official GNU R 4.x bytecode compiler (`compiler::cmpfile` / `compiler::loadcmp`)
# and surgically updating ONLY the marker-delimited table in `BENCHMARKS.md`.
#
# Usage:
#   ./benches/run_benchmarks.sh [--warmup <N>] [--runs <N>] [--filter <substr>]

set -eu

SCRIPT_DIR=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(CDPATH='' cd -- "${SCRIPT_DIR}/.." && pwd)
cd -- "${REPO_ROOT}"

if ! command -v Rscript >/dev/null 2>&1; then
    printf '%s\n' "error: 'Rscript' (official GNU R 4.x) is required on PATH." >&2
    exit 1
fi

if ! command -v hyperfine >/dev/null 2>&1; then
    printf '%s\n' "error: 'hyperfine' is required on PATH (e.g. 'cargo install hyperfine' or 'brew install hyperfine')." >&2
    exit 1
fi

TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
export CARGO_TARGET_DIR="${TARGET_DIR}"

printf '%s\n' "==> Building release-optimized rook and rook-bench..."
cargo build --release --locked -p rook-driver -p rook-bench

printf '%s\n' "==> Running differential benchmark suite against official GNU R and updating BENCHMARKS.md..."
exec "${TARGET_DIR}/release/rook-bench" compare \
    --rook-bin "${TARGET_DIR}/release/rook" \
    --suite-dir "${REPO_ROOT}/benches" \
    --markdown-out "${REPO_ROOT}/BENCHMARKS.md" \
    --work-dir "${TARGET_DIR}/benchmarks-work" \
    "$@"
