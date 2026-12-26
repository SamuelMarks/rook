# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""100% branch-coverage tests for `rook_scripts.cli` and `rook_scripts.__main__`."""

from __future__ import annotations

import io
import json
import runpy
import sys
from pathlib import Path
from unittest.mock import patch

import pytest

from rook_scripts.cli import ExitStatus, main, run_cli
from rook_scripts.errors import RookPyError, RookPyErrorCode
from rook_scripts.ports import CommandResult, InMemoryFsAdapter, ScriptedSubprocessAdapter


def _meta_response() -> CommandResult:
    """Constructs a scripted `cargo metadata` `CommandResult` with two packages and one binary.

    Returns:
        Zero-exit `CommandResult` carrying valid `cargo metadata` JSON.
    """
    payload = {
        "workspace_root": "/ws",
        "packages": [
            {
                "name": "rook-error",
                "manifest_path": "/ws/crates/rook-error/Cargo.toml",
                "targets": [{"name": "rook_error", "kind": ["lib"]}],
                "dependencies": [],
            },
            {
                "name": "rook-driver",
                "manifest_path": "/ws/crates/rook-driver/Cargo.toml",
                "targets": [{"name": "rook", "kind": ["bin"]}],
                "dependencies": [{"name": "rook-error"}],
            },
        ],
    }
    return CommandResult(0, json.dumps(payload), "")


def test_run_cli_subcommands_and_error_branches() -> None:
    """Verifies `list-bins`, `affected-crates`, `audit-lines`, and invalid flag errors."""
    root = Path("/ws")
    fs = InMemoryFsAdapter({Path("/ws/a.py"): "x = 1\n" * 15})
    proc = ScriptedSubprocessAdapter(
        (_meta_response(), _meta_response(), _meta_response(), _meta_response())
    )

    assert run_cli(("list-bins",), root, fs, proc) == "rook"
    assert run_cli(("affected-crates", "Cargo.toml"), root, fs, proc) == "--workspace"
    assert run_cli(("affected-crates", "README.md"), root, fs, proc) == ""
    assert (
        run_cli(("affected-crates", "crates/rook-error/src/lib.rs"), root, fs, proc)
        == "-p rook-driver -p rook-error"
    )
    assert (
        run_cli(("audit-lines", "--max", "10", "--report-only"), root, fs, proc)
        == "checked=1 soft_warnings=0 hard_violations=1"
    )

    for bad_argv in (
        (),
        ("unknown-cmd",),
        ("audit-lines", "--max"),
        ("audit-lines", "--max", "not-an-int"),
        ("audit-lines", "--bogus"),
    ):
        with pytest.raises(RookPyError) as exc_info:
            run_cli(bad_argv, root, fs, proc)
        assert exc_info.value.code == RookPyErrorCode.INVALID_CLI_ARGS


def test_main_and_dunder_main_cover_all_stream_and_exit_branches(tmp_path: Path) -> None:
    """Verifies `main()` with success, empty output, error output, and `python -m rook_scripts`.

    Args:
        tmp_path: Pytest temporary directory fixture.
    """
    (tmp_path / "ok.py").write_text("x = 1\n", encoding="utf-8")

    out_buf = io.StringIO()
    err_buf = io.StringIO()
    status_ok = main(
        argv=("audit-lines", "--max", "50"),
        workspace_root=tmp_path,
        stdout=out_buf,
        stderr=err_buf,
    )
    assert status_ok == ExitStatus.OK
    assert "checked=1" in out_buf.getvalue()
    assert err_buf.getvalue() == ""

    # Empty stdout branch (`affected-crates README.md` returns `""`) writes nothing to stdout.
    out_empty = io.StringIO()
    with patch(
        "rook_scripts.cli.OsSubprocessAdapter.run_checked",
        return_value=_meta_response(),
    ):
        status_empty = main(
            argv=("affected-crates", "README.md"),
            workspace_root=tmp_path,
            stdout=out_empty,
            stderr=err_buf,
        )
    assert status_empty == ExitStatus.OK
    assert out_empty.getvalue() == ""

    # Error branch writes formatted `[PY_E...]` diagnostic to stderr and returns `ExitStatus.ERROR`.
    err_fail = io.StringIO()
    status_err = main(argv=(), workspace_root=tmp_path, stdout=out_buf, stderr=err_fail)
    assert status_err == ExitStatus.ERROR
    assert "[PY_E004]" in err_fail.getvalue()

    # Exercise `rook_scripts.__main__` (`python3 -m rook_scripts`) using default streams/cwd.
    with (
        patch.object(sys, "argv", ["rook_scripts", "audit-lines", "--report-only"]),
        pytest.raises(SystemExit) as sys_exit,
    ):
        runpy.run_module("rook_scripts", run_name="__main__")
    assert sys_exit.value.code == 0
