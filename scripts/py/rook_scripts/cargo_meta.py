# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Strongly-typed `cargo metadata` codec, binary target extractor, and affected-DAG solver."""

from __future__ import annotations

import json
from collections.abc import Sequence
from dataclasses import dataclass
from enum import Enum
from pathlib import PurePosixPath

from rook_scripts.errors import RookPyError

ROOT_ESCALATION_FILES: frozenset[str] = frozenset(
    {
        "Cargo.toml",
        "Cargo.lock",
        "clippy.toml",
        "deny.toml",
        "rust-toolchain.toml",
        ".cargo/config.toml",
    }
)


class CargoTargetKind(Enum):
    """Classified Cargo build target category.

    Attributes:
        BIN: Executable binary target (`"bin"`).
        LIB: Library target (`"lib"`, `"rlib"`, `"cdylib"`, `"staticlib"`, `"proc-macro"`).
        TEST: Integration test binary (`"test"`).
        BENCH: Benchmark target (`"bench"`).
        EXAMPLE: Example target (`"example"`).
        CUSTOM_BUILD: Build script (`"custom-build"`).
        OTHER: Any future or unrecognized Cargo target kind.
    """

    BIN = "bin"
    LIB = "lib"
    TEST = "test"
    BENCH = "bench"
    EXAMPLE = "example"
    CUSTOM_BUILD = "custom-build"
    OTHER = "other"

    @classmethod
    def from_raw(cls, raw_kind: str) -> CargoTargetKind:
        """Maps a raw Cargo `"kind"` string into a `CargoTargetKind`.

        Args:
            raw_kind: Raw string inside a target's `"kind"` list.

        Returns:
            Corresponding `CargoTargetKind` variant.
        """
        table: dict[str, CargoTargetKind] = {
            "bin": cls.BIN,
            "lib": cls.LIB,
            "rlib": cls.LIB,
            "cdylib": cls.LIB,
            "staticlib": cls.LIB,
            "proc-macro": cls.LIB,
            "test": cls.TEST,
            "bench": cls.BENCH,
            "example": cls.EXAMPLE,
            "custom-build": cls.CUSTOM_BUILD,
        }
        return table.get(raw_kind, cls.OTHER)


@dataclass(frozen=True)
class CargoTarget:
    """Strongly-typed Cargo target descriptor inside a workspace package.

    Attributes:
        name: Cargo target name (e.g. `"rook"`, `"rook-fc1"`).
        kinds: Tuple of classified `CargoTargetKind` tags.
    """

    name: str
    kinds: tuple[CargoTargetKind, ...]


@dataclass(frozen=True)
class CargoPackage:
    """Strongly-typed Cargo workspace member package metadata.

    Attributes:
        name: Package name (e.g. `"rook-error"`).
        rel_dir: Workspace-relative POSIX directory path (e.g. `"crates/rook-error"`).
        targets: Declared Cargo targets belonging to this package.
        dep_names: Workspace dependency package names referenced by this package.
    """

    name: str
    rel_dir: str
    targets: tuple[CargoTarget, ...]
    dep_names: tuple[str, ...]


@dataclass(frozen=True)
class CargoMetadata:
    """Validated Cargo workspace metadata model with zero untyped dicts.

    Attributes:
        workspace_root: Canonical workspace root path string reported by Cargo.
        packages: Tuple of validated workspace `CargoPackage` entries.
    """

    workspace_root: str
    packages: tuple[CargoPackage, ...]


class AffectedScope(Enum):
    """Scope of Rust workspace verification required for a staged file diff.

    Attributes:
        ZERO_CRATES: No Rust crates affected (e.g., docs/Python/Shell-only diff).
        SELECTED_CRATES: Exact subset of affected crates and reverse dependents.
        FULL_WORKSPACE: Root manifest/toolchain changed; check `--workspace`.
    """

    ZERO_CRATES = "zero"
    SELECTED_CRATES = "selected"
    FULL_WORKSPACE = "workspace"


def _require_str(mapping: dict[str, object], key: str, ctx: str) -> str:
    """Extracts a required non-empty `str` field from a JSON object dict.

    Args:
        mapping: Decoded JSON object dictionary.
        key: Required property key.
        ctx: Diagnostic context label.

    Returns:
        Validated non-empty string value.

    Raises:
        RookPyError: If `key` is missing, not a `str`, or empty.
    """
    val = mapping.get(key)
    if not isinstance(val, str) or not val:
        err = RookPyError.cargo_metadata_invalid(ctx, f"expected non-empty string field '{key}'")
        raise err
    return val


def _require_list(mapping: dict[str, object], key: str, ctx: str) -> list[object]:
    """Extracts a required `list` field from a JSON object dict.

    Args:
        mapping: Decoded JSON object dictionary.
        key: Required property key.
        ctx: Diagnostic context label.

    Returns:
        Validated list of raw JSON items.

    Raises:
        RookPyError: If `key` is missing or not a JSON array.
    """
    val = mapping.get(key)
    if not isinstance(val, list):
        err = RookPyError.cargo_metadata_invalid(ctx, f"expected array field '{key}'")
        raise err
    return val


def _parse_target(raw_obj: object, pkg_name: str) -> CargoTarget:
    """Validates a single target object inside `package.targets[]`.

    Args:
        raw_obj: Raw decoded JSON element.
        pkg_name: Enclosing package name for diagnostics.

    Returns:
        Validated `CargoTarget`.

    Raises:
        RookPyError: If `raw_obj` is not a valid target dictionary.
    """
    ctx = f"package:{pkg_name}:target"
    if not isinstance(raw_obj, dict):
        err = RookPyError.cargo_metadata_invalid(ctx, "target entry must be an object")
        raise err
    t_name = _require_str(raw_obj, "name", ctx)
    raw_kinds = _require_list(raw_obj, "kind", ctx)
    kinds: list[CargoTargetKind] = []
    for k in raw_kinds:
        if not isinstance(k, str):
            err = RookPyError.cargo_metadata_invalid(ctx, "target kind must be a string")
            raise err
        kinds.append(CargoTargetKind.from_raw(k))
    return CargoTarget(name=t_name, kinds=tuple(kinds))


def _rel_package_dir(manifest_path: str, workspace_root: str) -> str:
    """Computes the workspace-relative POSIX directory for `manifest_path`.

    Args:
        manifest_path: Package `Cargo.toml` path string.
        workspace_root: Workspace root directory path string.

    Returns:
        Normalized workspace-relative POSIX directory (e.g. `"crates/rook-core"`).
    """
    norm_manifest = manifest_path.replace("\\", "/")
    norm_root = workspace_root.replace("\\", "/").rstrip("/")
    pkg_dir = str(PurePosixPath(norm_manifest).parent)
    prefix = f"{norm_root}/"
    if pkg_dir.startswith(prefix):
        return pkg_dir[len(prefix) :]
    return pkg_dir


def _parse_package(raw_obj: object, workspace_root: str) -> CargoPackage:
    """Validates a single package entry inside `metadata.packages[]`.

    Args:
        raw_obj: Raw decoded JSON package element.
        workspace_root: Workspace root directory path string.

    Returns:
        Validated `CargoPackage`.

    Raises:
        RookPyError: If `raw_obj` is missing required package fields.
    """
    if not isinstance(raw_obj, dict):
        err = RookPyError.cargo_metadata_invalid("packages[]", "package entry must be an object")
        raise err
    name = _require_str(raw_obj, "name", "packages[]")
    ctx = f"package:{name}"
    manifest_path = _require_str(raw_obj, "manifest_path", ctx)
    raw_targets = _require_list(raw_obj, "targets", ctx)
    targets = tuple(_parse_target(t, name) for t in raw_targets)

    deps_raw = raw_obj.get("dependencies", [])
    if not isinstance(deps_raw, list):
        err = RookPyError.cargo_metadata_invalid(ctx, "field 'dependencies' must be an array")
        raise err
    dep_names: list[str] = []
    for dep in deps_raw:
        if not isinstance(dep, dict):
            err = RookPyError.cargo_metadata_invalid(ctx, "dependency entry must be an object")
            raise err
        dep_names.append(_require_str(dep, "name", f"{ctx}:dep"))

    return CargoPackage(
        name=name,
        rel_dir=_rel_package_dir(manifest_path, workspace_root),
        targets=targets,
        dep_names=tuple(sorted(set(dep_names))),
    )


def parse_cargo_metadata(metadata_json: str) -> CargoMetadata:
    """Parses `cargo metadata --no-deps --format-version 1` JSON into `CargoMetadata`.

    Args:
        metadata_json: Raw UTF-8 JSON output from `cargo metadata`.

    Returns:
        Strongly-typed `CargoMetadata` instance.

    Raises:
        RookPyError: If `metadata_json` is malformed or violates the expected schema.
    """
    try:
        decoded: object = json.loads(metadata_json)
    except ValueError as exc:
        err = RookPyError.cargo_metadata_invalid("json", str(exc))
        raise err from exc
    if not isinstance(decoded, dict):
        err = RookPyError.cargo_metadata_invalid("root", "top-level JSON must be an object")
        raise err
    ws_root = _require_str(decoded, "workspace_root", "root")
    raw_pkgs = _require_list(decoded, "packages", "root")
    if not raw_pkgs:
        err = RookPyError.cargo_metadata_invalid("packages", "workspace contains 0 packages")
        raise err
    packages = tuple(_parse_package(item, ws_root) for item in raw_pkgs)
    return CargoMetadata(workspace_root=ws_root, packages=packages)


def list_workspace_bin_names(metadata_json: str) -> tuple[str, ...]:
    """Extracts sorted unique executable `"bin"` target names from `cargo metadata` JSON.

    Replaces the inline `python3 -c` snippet previously embedded in `.github/workflows/ci.yml`.

    Args:
        metadata_json: Raw UTF-8 JSON output from `cargo metadata --no-deps --format-version 1`.

    Returns:
        Sorted tuple of unique binary target names across all workspace packages.
    """
    meta = parse_cargo_metadata(metadata_json)
    bins = {
        target.name
        for pkg in meta.packages
        for target in pkg.targets
        if CargoTargetKind.BIN in target.kinds
    }
    return tuple(sorted(bins))


def _expand_reverse_closure(
    packages: tuple[CargoPackage, ...],
    direct: set[str],
) -> tuple[str, ...]:
    """Computes the sorted transitive reverse-dependency closure starting from `direct`.

    Args:
        packages: Workspace `CargoPackage` descriptors.
        direct: Directly modified workspace package names.

    Returns:
        Sorted tuple of affected workspace package names.
    """
    rev_deps: dict[str, set[str]] = {pkg.name: set() for pkg in packages}
    for pkg in packages:
        for dep in pkg.dep_names:
            if dep in rev_deps:
                rev_deps[dep].add(pkg.name)

    closure = set(direct)
    frontier = list(direct)
    while frontier:
        cur = frontier.pop()
        for dependent in rev_deps[cur]:
            if dependent not in closure:
                closure.add(dependent)
                frontier.append(dependent)
    return tuple(sorted(closure))


def resolve_affected_packages(
    metadata: CargoMetadata,
    staged_paths: Sequence[str],
) -> tuple[AffectedScope, tuple[str, ...]]:
    """Computes the transitive reverse-dependency closure of workspace crates for `staged_paths`.

    Args:
        metadata: Validated `CargoMetadata` for the workspace.
        staged_paths: Workspace-relative POSIX paths modified in the commit.

    Returns:
        Pair of `(AffectedScope, sorted_affected_package_names)`.
    """
    norm_paths = [p.replace("\\", "/").lstrip("./") for p in staged_paths if p.strip()]
    all_names = tuple(sorted(pkg.name for pkg in metadata.packages))
    if any(
        p in ROOT_ESCALATION_FILES
        or p.startswith(("tests/conformance/", "tests/lit/", "specs/", "share/"))
        for p in norm_paths
    ):
        return (AffectedScope.FULL_WORKSPACE, all_names)

    ordered_pkgs = sorted(metadata.packages, key=lambda p: len(p.rel_dir), reverse=True)
    direct: set[str] = set()
    for path in norm_paths:
        for pkg in ordered_pkgs:
            if path == pkg.rel_dir or path.startswith(f"{pkg.rel_dir}/"):
                direct.add(pkg.name)
                break

    if not direct:
        return (AffectedScope.ZERO_CRATES, ())

    return (AffectedScope.SELECTED_CRATES, _expand_reverse_closure(metadata.packages, direct))
