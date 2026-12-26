# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""100% branch-coverage tests for `rook_scripts.cargo_meta`."""

from __future__ import annotations

import json

import pytest

from rook_scripts.cargo_meta import (
    AffectedScope,
    CargoTargetKind,
    list_workspace_bin_names,
    parse_cargo_metadata,
    resolve_affected_packages,
)
from rook_scripts.errors import RookPyError, RookPyErrorCode


def _sample_metadata_json() -> str:
    """Builds a multi-package synthetic `cargo metadata` JSON payload.

    Returns:
        JSON string modeling `rook-error` -> `rook-core` -> `rook-driver` plus external deps.
    """
    payload = {
        "workspace_root": "/ws",
        "packages": [
            {
                "name": "rook-error",
                "manifest_path": "/ws/crates/rook-error/Cargo.toml",
                "targets": [
                    {"name": "rook_error", "kind": ["lib"]},
                    {"name": "error_tests", "kind": ["test"]},
                ],
                "dependencies": [{"name": "derive_more"}],
            },
            {
                "name": "rook-core",
                "manifest_path": "/ws/crates/rook-core/Cargo.toml",
                "targets": [
                    {"name": "rook_core", "kind": ["rlib"]},
                    {"name": "core_bench", "kind": ["bench"]},
                    {"name": "demo_ex", "kind": ["example"]},
                    {"name": "build_script_build", "kind": ["custom-build"]},
                    {"name": "mystery", "kind": ["weird-kind"]},
                ],
                "dependencies": [{"name": "rook-error"}],
            },
            {
                "name": "rook-driver",
                "manifest_path": "/external/rook-driver/Cargo.toml",
                "targets": [
                    {"name": "rook", "kind": ["bin"]},
                    {"name": "rook-fc1", "kind": ["bin"]},
                ],
                "dependencies": [{"name": "rook-core"}],
            },
        ],
    }
    return json.dumps(payload)


def test_parse_metadata_and_list_workspace_bins() -> None:
    """Verifies `parse_cargo_metadata`, `CargoTargetKind`, and `list_workspace_bin_names`."""
    raw = _sample_metadata_json()
    meta = parse_cargo_metadata(raw)
    assert meta.workspace_root == "/ws"
    assert len(meta.packages) == 3
    assert meta.packages[0].rel_dir == "crates/rook-error"
    assert meta.packages[2].rel_dir == "/external/rook-driver"
    assert list_workspace_bin_names(raw) == ("rook", "rook-fc1")
    assert CargoTargetKind.from_raw("cdylib") == CargoTargetKind.LIB
    assert CargoTargetKind.from_raw("weird") == CargoTargetKind.OTHER


def test_resolve_affected_packages_covers_all_scopes() -> None:
    """Verifies `resolve_affected_packages` across zero, selected, and full-workspace diffs."""
    meta = parse_cargo_metadata(_sample_metadata_json())

    # Empty or Python/Markdown-only changes affect 0 Rust crates.
    assert resolve_affected_packages(meta, ("", "   ", "README.md", "scripts/py/a.py")) == (
        AffectedScope.ZERO_CRATES,
        (),
    )

    # Root manifest / Cargo.lock changes escalate to full workspace.
    scope_root, pkgs_root = resolve_affected_packages(meta, ("Cargo.toml",))
    assert scope_root == AffectedScope.FULL_WORKSPACE
    assert pkgs_root == ("rook-core", "rook-driver", "rook-error")

    # Shared conformance / lit / specs / share files escalate to full workspace.
    scope_lit, _ = resolve_affected_packages(meta, ("tests/lit/mlir/01.mlir",))
    assert scope_lit == AffectedScope.FULL_WORKSPACE

    # Editing `rook-error` propagates transitively to `rook-core` and `rook-driver`!
    scope_err, pkgs_err = resolve_affected_packages(
        meta,
        ("./crates/rook-error/src/lib.rs", "crates/rook-core/src/lib.rs"),
    )
    assert scope_err == AffectedScope.SELECTED_CRATES
    assert pkgs_err == ("rook-core", "rook-driver", "rook-error")

    # Exact directory match (`crates/rook-core`) selects `rook-core` and `rook-driver`.
    scope_core, pkgs_core = resolve_affected_packages(meta, ("crates/rook-core",))
    assert scope_core == AffectedScope.SELECTED_CRATES
    assert pkgs_core == ("rook-core", "rook-driver")


def test_parse_cargo_metadata_rejects_every_malformed_schema_branch() -> None:
    """Verifies `parse_cargo_metadata` raises `CARGO_METADATA_INVALID` on every bad input."""
    bad_payloads = (
        "{not-json",
        "[]",
        "{}",
        json.dumps({"workspace_root": "/ws"}),
        json.dumps({"workspace_root": "/ws", "packages": []}),
        json.dumps({"workspace_root": "/ws", "packages": ["not-a-dict"]}),
        json.dumps({"workspace_root": "/ws", "packages": [{"name": "a"}]}),
        json.dumps(
            {
                "workspace_root": "/ws",
                "packages": [
                    {"name": "a", "manifest_path": "/ws/a/Cargo.toml", "targets": ["bad"]}
                ],
            }
        ),
        json.dumps(
            {
                "workspace_root": "/ws",
                "packages": [
                    {
                        "name": "a",
                        "manifest_path": "/ws/a/Cargo.toml",
                        "targets": [{"name": "a", "kind": [123]}],
                    }
                ],
            }
        ),
        json.dumps(
            {
                "workspace_root": "/ws",
                "packages": [
                    {
                        "name": "a",
                        "manifest_path": "/ws/a/Cargo.toml",
                        "targets": [],
                        "dependencies": "not-a-list",
                    }
                ],
            }
        ),
        json.dumps(
            {
                "workspace_root": "/ws",
                "packages": [
                    {
                        "name": "a",
                        "manifest_path": "/ws/a/Cargo.toml",
                        "targets": [],
                        "dependencies": ["not-a-dict"],
                    }
                ],
            }
        ),
    )
    for raw in bad_payloads:
        with pytest.raises(RookPyError) as exc_info:
            parse_cargo_metadata(raw)
        assert exc_info.value.code == RookPyErrorCode.CARGO_METADATA_INVALID
