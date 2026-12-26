# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Strongly-typed developer, CI, and pre-commit tooling package for `rook`."""

from __future__ import annotations

from rook_scripts.cargo_meta import (
    AffectedScope,
    CargoMetadata,
    CargoPackage,
    CargoTarget,
    CargoTargetKind,
    list_workspace_bin_names,
    parse_cargo_metadata,
    resolve_affected_packages,
)
from rook_scripts.cli import ExitStatus, main, run_cli
from rook_scripts.errors import ErrorPayload, RookPyError, RookPyErrorCode
from rook_scripts.ports import (
    CommandResult,
    FsPort,
    InMemoryFsAdapter,
    OsFsAdapter,
    OsSubprocessAdapter,
    ScriptedSubprocessAdapter,
    SubprocessPort,
)
from rook_scripts.precommit_audit import (
    LineBudgetReport,
    SourceLang,
    audit_line_budgets,
    classify_source_lang,
)

__all__ = [
    "AffectedScope",
    "CargoMetadata",
    "CargoPackage",
    "CargoTarget",
    "CargoTargetKind",
    "CommandResult",
    "ErrorPayload",
    "ExitStatus",
    "FsPort",
    "InMemoryFsAdapter",
    "LineBudgetReport",
    "OsFsAdapter",
    "OsSubprocessAdapter",
    "RookPyError",
    "RookPyErrorCode",
    "ScriptedSubprocessAdapter",
    "SourceLang",
    "SubprocessPort",
    "audit_line_budgets",
    "classify_source_lang",
    "list_workspace_bin_names",
    "main",
    "parse_cargo_metadata",
    "resolve_affected_packages",
    "run_cli",
]
