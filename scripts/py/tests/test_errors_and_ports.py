# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""100% branch-coverage tests for `rook_scripts.errors` and `rook_scripts.ports`."""

from __future__ import annotations

import sys
from pathlib import Path
from unittest.mock import patch

import pytest

from rook_scripts.errors import ErrorPayload, RookPyError, RookPyErrorCode
from rook_scripts.ports import (
    CommandResult,
    InMemoryFsAdapter,
    OsFsAdapter,
    OsSubprocessAdapter,
    ScriptedSubprocessAdapter,
)


def test_rook_py_error_variants_and_formatting() -> None:
    """Verifies every `RookPyError` constructor, `.code`, and `__str__` formatting."""
    e_io = RookPyError.io_failure("a.txt", "denied")
    assert e_io.code == RookPyErrorCode.IO_FAILURE
    assert str(e_io) == "[PY_E001] a.txt: denied"

    e_sub = RookPyError.subprocess_failed("cargo test", 101, "  boom\n")
    assert e_sub.code == RookPyErrorCode.SUBPROCESS_FAILED
    assert "exited with status 101: boom" in str(e_sub)

    e_meta = RookPyError.cargo_metadata_invalid("packages", "empty")
    assert e_meta.code == RookPyErrorCode.CARGO_METADATA_INVALID
    assert "[PY_E003] packages: empty" in str(e_meta)

    e_cli = RookPyError.invalid_cli_args("missing flag")
    assert e_cli.code == RookPyErrorCode.INVALID_CLI_ARGS
    assert str(e_cli) == "[PY_E004] cli: missing flag"

    e_line = RookPyError.line_budget_exceeded("big.rs (2500 > 1999)")
    assert e_line.code == RookPyErrorCode.LINE_BUDGET_EXCEEDED
    assert "big.rs" in e_line.payload.format_diagnostic()

    direct = RookPyError(ErrorPayload(RookPyErrorCode.IO_FAILURE, "ctx", "msg"))
    assert direct.payload.context == "ctx"


def test_in_memory_fs_adapter_reads_lists_and_errors() -> None:
    """Verifies `InMemoryFsAdapter` file reading, prefix listing, and missing-path errors."""
    root = Path("/ws")
    f_rs = Path("/ws/src/lib.rs")
    f_py = Path("/ws/scripts/tool.py")
    mem = InMemoryFsAdapter({f_py: "x = 1\n", f_rs: "// doc\n"})

    assert mem.read_text(f_rs) == "// doc\n"
    assert mem.list_files(root) == (f_py, f_rs)
    assert mem.list_files(f_rs) == (f_rs,)

    with pytest.raises(RookPyError) as missing_file:
        mem.read_text(Path("/ws/missing.rs"))
    assert missing_file.value.code == RookPyErrorCode.IO_FAILURE

    with pytest.raises(RookPyError) as empty_root:
        mem.list_files(Path("/other"))
    assert empty_root.value.code == RookPyErrorCode.IO_FAILURE


def test_os_fs_adapter_skips_ignored_dirs_and_handles_os_errors(tmp_path: Path) -> None:
    """Verifies `OsFsAdapter` directory traversal, UTF-8 errors, and `iterdir` faults.

    Args:
        tmp_path: Pytest temporary directory fixture.
    """
    (tmp_path / ".git").mkdir()
    (tmp_path / ".git" / "ignored.rs").write_text("bad", encoding="utf-8")
    (tmp_path / "target").mkdir()
    (tmp_path / "target" / "ignored.py").write_text("bad", encoding="utf-8")
    (tmp_path / "src").mkdir()
    ok_file = tmp_path / "src" / "ok.rs"
    ok_file.write_text("fn main() {}\n", encoding="utf-8")

    fs = OsFsAdapter()
    assert fs.read_text(ok_file) == "fn main() {}\n"
    assert fs.list_files(tmp_path) == (ok_file,)

    bad_utf8 = tmp_path / "src" / "bad.bin"
    bad_utf8.write_bytes(b"\xff\xfe")
    with pytest.raises(RookPyError) as utf8_err:
        fs.read_text(bad_utf8)
    assert utf8_err.value.code == RookPyErrorCode.IO_FAILURE

    with pytest.raises(RookPyError) as missing_dir:
        fs.list_files(tmp_path / "nonexistent")
    assert missing_dir.value.code == RookPyErrorCode.IO_FAILURE

    with patch.object(Path, "iterdir", side_effect=OSError("perm denied")):
        with pytest.raises(RookPyError) as iter_err:
            fs.list_files(tmp_path)
        assert iter_err.value.code == RookPyErrorCode.IO_FAILURE


def test_os_and_scripted_subprocess_adapters_cover_all_branches(tmp_path: Path) -> None:
    """Verifies `OsSubprocessAdapter` and `ScriptedSubprocessAdapter` success and failure paths.

    Args:
        tmp_path: Pytest temporary directory fixture.
    """
    os_proc = OsSubprocessAdapter()
    ok_res = os_proc.run_checked((sys.executable, "-c", "print('ok')"), cwd=tmp_path)
    assert ok_res.exit_code == 0
    assert ok_res.stdout.strip() == "ok"

    with pytest.raises(RookPyError) as empty_argv:
        os_proc.run_checked((), cwd=tmp_path)
    assert empty_argv.value.code == RookPyErrorCode.INVALID_CLI_ARGS

    with pytest.raises(RookPyError) as missing_bin:
        os_proc.run_checked(("/nonexistent_rook_py_bin_999",), cwd=tmp_path)
    assert missing_bin.value.code == RookPyErrorCode.IO_FAILURE

    with pytest.raises(RookPyError) as nonzero_bin:
        os_proc.run_checked((sys.executable, "-c", "import sys; sys.exit(3)"), cwd=tmp_path)
    assert nonzero_bin.value.code == RookPyErrorCode.SUBPROCESS_FAILED

    scripted = ScriptedSubprocessAdapter(
        (
            CommandResult(0, "hello\n", ""),
            CommandResult(2, "", "failed\n"),
        )
    )
    first = scripted.run_checked(("echo", "hello"), cwd=tmp_path)
    assert first.stdout == "hello\n"
    assert len(scripted.recorded_calls) == 1

    with pytest.raises(RookPyError) as scripted_fail:
        scripted.run_checked(("false",), cwd=tmp_path)
    assert scripted_fail.value.code == RookPyErrorCode.SUBPROCESS_FAILED

    with pytest.raises(RookPyError) as scripted_exhausted:
        scripted.run_checked(("echo",), cwd=tmp_path)
    assert scripted_exhausted.value.code == RookPyErrorCode.IO_FAILURE
