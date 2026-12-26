# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Hexagonal filesystem and subprocess ports for deterministic 100%-covered Python tooling."""

from __future__ import annotations

import subprocess
from collections.abc import Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path
from typing import Protocol

from rook_scripts.errors import RookPyError


@dataclass(frozen=True)
class CommandResult:
    """Captured output of a completed external command execution.

    Attributes:
        exit_code: Process numeric exit status (`0` indicates success).
        stdout: Captured UTF-8 standard output stream.
        stderr: Captured UTF-8 standard error stream.
    """

    exit_code: int
    stdout: str
    stderr: str


class FsPort(Protocol):
    """Hexagonal filesystem abstraction decoupling logic from host disk I/O."""

    def read_text(self, path: Path) -> str:
        """Reads UTF-8 text from `path`.

        Args:
            path: Target filesystem path to read.

        Returns:
            Decoded UTF-8 file contents.
        """

    def list_files(self, root: Path) -> tuple[Path, ...]:
        """Recursively lists sorted non-ignored files under `root`.

        Args:
            root: Root directory to traverse.

        Returns:
            Sorted tuple of discovered file paths.
        """


class SubprocessPort(Protocol):
    """Hexagonal subprocess abstraction decoupling tooling from OS child processes."""

    def run_checked(self, argv: Sequence[str], cwd: Path) -> CommandResult:
        """Executes `argv` inside `cwd`, raising `RookPyError` on non-zero exit.

        Args:
            argv: Non-empty command and argument vector.
            cwd: Working directory for process execution.

        Returns:
            Captured `CommandResult` when `exit_code == 0`.
        """


class OsFsAdapter:
    """Production `FsPort` backed by `pathlib.Path` host operations.

    Attributes:
        skipped_dirs: Set of directory names skipped during recursive walks.
    """

    skipped_dirs: frozenset[str]

    def __init__(self) -> None:
        """Initializes `OsFsAdapter` skipping `.git`, `target`, and Python cache dirs."""
        self.skipped_dirs = frozenset(
            {".git", "target", "__pycache__", ".mypy_cache", ".ruff_cache"}
        )

    def read_text(self, path: Path) -> str:
        """Reads UTF-8 text from `path` on disk.

        Args:
            path: Target filesystem path.

        Returns:
            Decoded UTF-8 text string.

        Raises:
            RookPyError: If reading or UTF-8 decoding `path` fails.
        """
        try:
            return path.read_text(encoding="utf-8")
        except (OSError, UnicodeDecodeError) as exc:
            err = RookPyError.io_failure(str(path), str(exc))
            raise err from exc

    def list_files(self, root: Path) -> tuple[Path, ...]:
        """Recursively enumerates sorted files under `root`, skipping ignored directories.

        Args:
            root: Root directory path to scan.

        Returns:
            Sorted tuple of discovered `Path` entries.

        Raises:
            RookPyError: If `root` does not exist or directory listing fails.
        """
        if not root.is_dir():
            err = RookPyError.io_failure(str(root), "directory does not exist")
            raise err
        collected: list[Path] = []
        self._walk_into(root, collected)
        return tuple(collected)

    def _walk_into(self, directory: Path, out: list[Path]) -> None:
        """Appends sorted files under `directory` into `out`.

        Args:
            directory: Current directory being traversed.
            out: Mutable list accumulating file paths.

        Raises:
            RookPyError: If `directory.iterdir()` raises `OSError`.
        """
        try:
            entries = sorted(directory.iterdir())
        except OSError as exc:
            err = RookPyError.io_failure(str(directory), str(exc))
            raise err from exc
        for entry in entries:
            if entry.is_dir():
                if entry.name not in self.skipped_dirs:
                    self._walk_into(entry, out)
            else:
                out.append(entry)


class InMemoryFsAdapter:
    """Deterministic in-memory `FsPort` test double supporting fault injection.

    Attributes:
        files: Immutable mapping of virtual `Path` to UTF-8 contents.
    """

    files: dict[Path, str]

    def __init__(self, initial: Mapping[Path, str]) -> None:
        """Initializes `InMemoryFsAdapter` with virtual `initial` file entries.

        Args:
            initial: Mapping from virtual `Path` keys to UTF-8 text contents.
        """
        self.files = dict(initial)

    def read_text(self, path: Path) -> str:
        """Reads virtual UTF-8 text mapped at `path`.

        Args:
            path: Virtual file path to look up.

        Returns:
            Stored UTF-8 string.

        Raises:
            RookPyError: If `path` is not present in the virtual filesystem.
        """
        if path not in self.files:
            err = RookPyError.io_failure(str(path), "virtual file not found")
            raise err
        return self.files[path]

    def list_files(self, root: Path) -> tuple[Path, ...]:
        """Lists sorted virtual file paths equal to or nested beneath `root`.

        Args:
            root: Virtual root prefix path.

        Returns:
            Sorted tuple of matching virtual `Path` keys.

        Raises:
            RookPyError: If zero virtual files reside under `root`.
        """
        matched = sorted(p for p in self.files if p == root or root in p.parents)
        if not matched:
            err = RookPyError.io_failure(str(root), "virtual directory empty or missing")
            raise err
        return tuple(matched)


class OsSubprocessAdapter:
    """Production `SubprocessPort` executing commands via `subprocess.run`.

    Attributes:
        encoding: Text stream encoding (`"utf-8"`).
    """

    encoding: str

    def __init__(self) -> None:
        """Initializes `OsSubprocessAdapter` with UTF-8 stream decoding."""
        self.encoding = "utf-8"

    def run_checked(self, argv: Sequence[str], cwd: Path) -> CommandResult:
        """Spawns `argv` in `cwd` without a shell and validates a zero exit code.

        Args:
            argv: Non-empty command and argument sequence.
            cwd: Working directory for the child process.

        Returns:
            Captured `CommandResult` on zero exit status.

        Raises:
            RookPyError: If `argv` is empty, spawning fails, or exit status is non-zero.
        """
        if not argv:
            err = RookPyError.invalid_cli_args("subprocess argv must not be empty")
            raise err
        try:
            proc = subprocess.run(  # noqa: S603
                list(argv),
                cwd=str(cwd),
                capture_output=True,
                text=True,
                encoding=self.encoding,
                check=False,
            )
        except OSError as exc:
            err = RookPyError.io_failure(argv[0], str(exc))
            raise err from exc
        if proc.returncode != 0:
            err = RookPyError.subprocess_failed(" ".join(argv), proc.returncode, proc.stderr)
            raise err
        return CommandResult(proc.returncode, proc.stdout, proc.stderr)


class ScriptedSubprocessAdapter:
    """Deterministic `SubprocessPort` test double returning pre-scripted `CommandResult`s.

    Attributes:
        responses: Queued list of `CommandResult` responses consumed in FIFO order.
        recorded_calls: List of `(tuple(argv), cwd)` invocations observed.
    """

    responses: list[CommandResult]
    recorded_calls: list[tuple[tuple[str, ...], Path]]

    def __init__(self, responses: Sequence[CommandResult]) -> None:
        """Initializes `ScriptedSubprocessAdapter` with a FIFO queue of `responses`.

        Args:
            responses: Ordered `CommandResult` objects returned by successive calls.
        """
        self.responses = list(responses)
        self.recorded_calls = []

    def run_checked(self, argv: Sequence[str], cwd: Path) -> CommandResult:
        """Pops the next scripted `CommandResult` or raises `RookPyError` on failure/exhaustion.

        Args:
            argv: Invoked command token sequence.
            cwd: Working directory supplied by the caller.

        Returns:
            Scripted `CommandResult` when `exit_code == 0`.

        Raises:
            RookPyError: If the response queue is empty or the scripted `exit_code != 0`.
        """
        cmd_tuple = tuple(argv)
        self.recorded_calls.append((cmd_tuple, cwd))
        if not self.responses:
            err = RookPyError.io_failure("scripted-subprocess", "no scripted responses remaining")
            raise err
        nxt = self.responses.pop(0)
        if nxt.exit_code != 0:
            err = RookPyError.subprocess_failed(" ".join(cmd_tuple), nxt.exit_code, nxt.stderr)
            raise err
        return nxt
