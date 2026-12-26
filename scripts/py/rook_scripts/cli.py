# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Command-line entrypoint for `rook_scripts` (`list-bins`, `affected-crates`, `audit-lines`)."""

from __future__ import annotations

import sys
from collections.abc import Sequence
from enum import IntEnum
from pathlib import Path
from typing import TextIO

from rook_scripts.cargo_meta import (
    AffectedScope,
    list_workspace_bin_names,
    parse_cargo_metadata,
    resolve_affected_packages,
)
from rook_scripts.errors import RookPyError
from rook_scripts.ports import FsPort, OsFsAdapter, OsSubprocessAdapter, SubprocessPort
from rook_scripts.precommit_audit import HARD_MAX_LINES, SOFT_MAX_LINES, audit_line_budgets


class ExitStatus(IntEnum):
    """Deterministic CLI process exit codes for `rook_scripts`.

    Attributes:
        OK: Command succeeded (`0`).
        ERROR: Structured `RookPyError` occurred (`1`).
    """

    OK = 0
    ERROR = 1


def _fetch_metadata_json(workspace_root: Path, proc: SubprocessPort) -> str:
    """Runs `cargo metadata --no-deps --format-version 1` via `proc`.

    Args:
        workspace_root: Cargo workspace root directory.
        proc: Hexagonal `SubprocessPort` implementation.

    Returns:
        Captured UTF-8 `cargo metadata` JSON string.
    """
    res = proc.run_checked(
        ("cargo", "metadata", "--no-deps", "--format-version", "1"),
        cwd=workspace_root,
    )
    return res.stdout


def _parse_int_arg(label: str, raw: str) -> int:
    """Parses a decimal integer CLI flag value or raises `RookPyError`.

    Args:
        label: CLI flag name for diagnostics.
        raw: Raw string token supplied on the command line.

    Returns:
        Parsed integer value.

    Raises:
        RookPyError: If `raw` is not a valid base-10 integer.
    """
    try:
        return int(raw, 10)
    except ValueError as exc:
        err = RookPyError.invalid_cli_args(f"flag '{label}' expected integer, got '{raw}'")
        raise err from exc


def _run_audit_lines_cmd(tail: Sequence[str], workspace_root: Path, fs: FsPort) -> str:
    """Parses `audit-lines` flags and executes `audit_line_budgets`.

    Args:
        tail: CLI tokens following `audit-lines`.
        workspace_root: Workspace directory to scan.
        fs: Hexagonal `FsPort` implementation.

    Returns:
        Formatted single-line summary of checked files, warnings, and violations.

    Raises:
        RookPyError: If flags are invalid or hard line budgets are exceeded.
    """
    hard_limit = HARD_MAX_LINES
    enforce = True
    idx = 0
    while idx < len(tail):
        tok = tail[idx]
        if tok == "--report-only":
            enforce = False
            idx += 1
        elif tok == "--max":
            if idx + 1 >= len(tail):
                err = RookPyError.invalid_cli_args("missing integer value after '--max'")
                raise err
            hard_limit = _parse_int_arg("--max", tail[idx + 1])
            idx += 2
        else:
            err = RookPyError.invalid_cli_args(f"unrecognized audit-lines flag '{tok}'")
            raise err
    soft_limit = min(SOFT_MAX_LINES, hard_limit)
    report = audit_line_budgets(
        workspace_root,
        fs,
        hard_max_lines=hard_limit,
        soft_max_lines=soft_limit,
        enforce_hard_limit=enforce,
    )
    return (
        f"checked={report.checked_files} "
        f"soft_warnings={len(report.soft_warnings)} "
        f"hard_violations={len(report.hard_violations)}"
    )


def run_cli(
    argv: Sequence[str],
    workspace_root: Path,
    fs: FsPort,
    proc: SubprocessPort,
) -> str:
    """Executes a `rook_scripts` CLI subcommand and returns stdout text.

    Args:
        argv: Command-line arguments excluding `argv[0]`.
        workspace_root: Default Cargo workspace root directory.
        fs: Hexagonal `FsPort` implementation.
        proc: Hexagonal `SubprocessPort` implementation.

    Returns:
        Formatted stdout text produced by the subcommand.

    Raises:
        RookPyError: If `argv` is invalid or the requested subcommand fails.
    """
    if not argv:
        err = RookPyError.invalid_cli_args(
            "usage: rook_scripts <list-bins | affected-crates [files...] | audit-lines>"
        )
        raise err

    cmd = argv[0]
    tail = argv[1:]

    if cmd == "list-bins":
        meta_json = _fetch_metadata_json(workspace_root, proc)
        return "\n".join(list_workspace_bin_names(meta_json))

    if cmd == "affected-crates":
        meta = parse_cargo_metadata(_fetch_metadata_json(workspace_root, proc))
        scope, pkgs = resolve_affected_packages(meta, tail)
        if scope == AffectedScope.FULL_WORKSPACE:
            return "--workspace"
        if scope == AffectedScope.ZERO_CRATES:
            return ""
        return " ".join(f"-p {name}" for name in pkgs)

    if cmd == "audit-lines":
        return _run_audit_lines_cmd(tail, workspace_root, fs)

    err = RookPyError.invalid_cli_args(f"unknown subcommand '{cmd}'")
    raise err


def main(
    argv: Sequence[str] | None = None,
    workspace_root: Path | None = None,
    stdout: TextIO | None = None,
    stderr: TextIO | None = None,
) -> ExitStatus:
    """Top-level CLI dispatcher writing output to streams and returning `ExitStatus`.

    Args:
        argv: Optional argument slice (defaults to `sys.argv[1:]`).
        workspace_root: Optional workspace directory (defaults to `Path.cwd()`).
        stdout: Optional output stream (defaults to `sys.stdout`).
        stderr: Optional error stream (defaults to `sys.stderr`).

    Returns:
        `ExitStatus.OK` (`0`) on success, or `ExitStatus.ERROR` (`1`) on `RookPyError`.
    """
    eff_argv = list(sys.argv[1:]) if argv is None else list(argv)
    eff_root = Path.cwd() if workspace_root is None else workspace_root
    out_stream = sys.stdout if stdout is None else stdout
    err_stream = sys.stderr if stderr is None else stderr

    try:
        rendered = run_cli(eff_argv, eff_root, OsFsAdapter(), OsSubprocessAdapter())
    except RookPyError as err:
        err_stream.write(f"{err}\n")
        return ExitStatus.ERROR
    if rendered:
        out_stream.write(f"{rendered}\n")
    return ExitStatus.OK
