# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Multi-language (`*.rs`, `*.py`, `*.sh`) line-budget auditor for pre-commit and refactoring."""

from __future__ import annotations

from dataclasses import dataclass
from enum import Enum
from pathlib import Path

from rook_scripts.errors import RookPyError
from rook_scripts.ports import FsPort

HARD_MAX_LINES: int = 1999
SOFT_MAX_LINES: int = 1200


class SourceLang(Enum):
    """Tracked first-party source language subject to the `< 2,000`-line quality mandate.

    Attributes:
        RUST: Rust source or test file (`*.rs`).
        PYTHON: Python module or test file (`*.py`).
        SHELL: POSIX `/bin/sh` or Bash script (`*.sh`).
        OTHER: Non-gated extension.
    """

    RUST = "rs"
    PYTHON = "py"
    SHELL = "sh"
    OTHER = "other"


def classify_source_lang(path: Path) -> SourceLang:
    """Classifies `path` by file extension into a `SourceLang`.

    Args:
        path: Filesystem path to inspect.

    Returns:
        Matching `SourceLang` (`RUST`, `PYTHON`, `SHELL`, or `OTHER`).
    """
    suffix = path.suffix
    if suffix == ".rs":
        return SourceLang.RUST
    if suffix == ".py":
        return SourceLang.PYTHON
    if suffix == ".sh":
        return SourceLang.SHELL
    return SourceLang.OTHER


@dataclass(frozen=True)
class LineBudgetReport:
    """Summary of physical line-budget checks across `*.rs`, `*.py`, and `*.sh` files.

    Attributes:
        checked_files: Total number of `*.rs`, `*.py`, and `*.sh` files audited.
        soft_warnings: Files exceeding `soft_max_lines` but within `hard_max_lines`.
        hard_violations: Files exceeding `hard_max_lines` (`>= 2,000` lines by default).
    """

    checked_files: int
    soft_warnings: tuple[tuple[str, int], ...]
    hard_violations: tuple[tuple[str, int], ...]


def audit_line_budgets(
    root: Path,
    fs: FsPort,
    hard_max_lines: int = HARD_MAX_LINES,
    soft_max_lines: int = SOFT_MAX_LINES,
    *,
    enforce_hard_limit: bool = True,
) -> LineBudgetReport:
    """Audits all `*.rs`, `*.py`, and `*.sh` files under `root` against modular line budgets.

    Args:
        root: Workspace directory root to scan.
        fs: Hexagonal `FsPort` implementation.
        hard_max_lines: Maximum permitted physical lines per file (`1,999` default).
        soft_max_lines: Advisory target ceiling per file (`1,200` default).
        enforce_hard_limit: When `True`, raises `RookPyError` if `hard_violations` is non-empty.

    Returns:
        Populated `LineBudgetReport` summarizing checked counts, warnings, and violations.

    Raises:
        RookPyError: If `hard_max_lines < 1`, `soft_max_lines > hard_max_lines`, or a hard
            violation occurs when `enforce_hard_limit` is `True`.
    """
    if hard_max_lines < 1 or soft_max_lines < 1 or soft_max_lines > hard_max_lines:
        err = RookPyError.invalid_cli_args(
            f"invalid line budgets (soft={soft_max_lines}, hard={hard_max_lines})"
        )
        raise err

    checked = 0
    soft_list: list[tuple[str, int]] = []
    hard_list: list[tuple[str, int]] = []

    for file_path in fs.list_files(root):
        if classify_source_lang(file_path) == SourceLang.OTHER:
            continue
        checked += 1
        line_count = len(fs.read_text(file_path).splitlines())
        if line_count > hard_max_lines:
            hard_list.append((file_path.as_posix(), line_count))
        elif line_count > soft_max_lines:
            soft_list.append((file_path.as_posix(), line_count))

    report = LineBudgetReport(
        checked_files=checked,
        soft_warnings=tuple(soft_list),
        hard_violations=tuple(hard_list),
    )
    if enforce_hard_limit and report.hard_violations:
        formatted = "; ".join(f"{path} ({count} > {hard_max_lines})" for path, count in hard_list)
        err = RookPyError.line_budget_exceeded(formatted)
        raise err
    return report
