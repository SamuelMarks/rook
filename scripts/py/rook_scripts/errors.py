# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Single unified error enum (`RookPyErrorCode`) and exception carrier (`RookPyError`).

Mirrors Rust's `derive_more` `rook_error::RookError` architecture in Python: all fallible
operations across `rook_scripts` raise exclusively `RookPyError` carrying a closed
`RookPyErrorCode` discriminant and an immutable `ErrorPayload`.
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import Enum


class RookPyErrorCode(Enum):
    """Closed enumeration of every error domain across `rook_scripts`.

    Attributes:
        IO_FAILURE: Filesystem read, write, or directory listing failed.
        SUBPROCESS_FAILED: External tool subprocess exited with a non-zero status.
        CARGO_METADATA_INVALID: `cargo metadata` JSON payload failed schema validation.
        INVALID_CLI_ARGS: Unrecognized or missing command-line flag/subcommand.
        LINE_BUDGET_EXCEEDED: One or more source files exceeded the maximum line ceiling.
    """

    IO_FAILURE = "PY_E001"
    SUBPROCESS_FAILED = "PY_E002"
    CARGO_METADATA_INVALID = "PY_E003"
    INVALID_CLI_ARGS = "PY_E004"
    LINE_BUDGET_EXCEEDED = "PY_E005"


@dataclass(frozen=True)
class ErrorPayload:
    """Strongly-typed immutable diagnostic payload carried by `RookPyError`.

    Attributes:
        code: Canonical `RookPyErrorCode` enum variant.
        context: Logical file path, command, or stage where failure occurred.
        detail: Human-readable explanation of the failure.
    """

    code: RookPyErrorCode
    context: str
    detail: str

    def format_diagnostic(self) -> str:
        """Formats the payload into a deterministic `[<code>] <context>: <detail>` line.

        Returns:
            Deterministic single-line diagnostic message string.
        """
        return f"[{self.code.value}] {self.context}: {self.detail}"


class RookPyError(Exception):
    """Single unified exception raised across all `rook_scripts` modules.

    Attributes:
        payload: Immutable `ErrorPayload` describing the error variant and context.
    """

    payload: ErrorPayload

    def __init__(self, payload: ErrorPayload) -> None:
        """Initializes `RookPyError` from a strongly-typed `ErrorPayload`.

        Args:
            payload: Structured `ErrorPayload` carrying code, context, and detail.
        """
        self.payload = payload
        super().__init__(payload.format_diagnostic())

    @property
    def code(self) -> RookPyErrorCode:
        """Returns the `RookPyErrorCode` discriminant for this error.

        Returns:
            Active `RookPyErrorCode` enum variant.
        """
        return self.payload.code

    def __str__(self) -> str:
        """Formats `RookPyError` as its canonical diagnostic line.

        Returns:
            Formatted `[<code>] <context>: <detail>` string.
        """
        return self.payload.format_diagnostic()

    @classmethod
    def io_failure(cls, path: str, detail: str) -> RookPyError:
        """Constructs an `IO_FAILURE` variant of `RookPyError`.

        Args:
            path: Filesystem path involved in the failed I/O operation.
            detail: Underlying OS or encoding error message.

        Returns:
            Constructed `RookPyError` with `RookPyErrorCode.IO_FAILURE`.
        """
        return cls(ErrorPayload(RookPyErrorCode.IO_FAILURE, path, detail))

    @classmethod
    def subprocess_failed(cls, command: str, exit_code: int, stderr: str) -> RookPyError:
        """Constructs a `SUBPROCESS_FAILED` variant of `RookPyError`.

        Args:
            command: Invoked executable or command summary.
            exit_code: Non-zero process exit status.
            stderr: Captured UTF-8 stderr text.

        Returns:
            Constructed `RookPyError` with `RookPyErrorCode.SUBPROCESS_FAILED`.
        """
        msg = f"exited with status {exit_code}: {stderr.strip()}"
        return cls(ErrorPayload(RookPyErrorCode.SUBPROCESS_FAILED, command, msg))

    @classmethod
    def cargo_metadata_invalid(cls, context: str, detail: str) -> RookPyError:
        """Constructs a `CARGO_METADATA_INVALID` variant of `RookPyError`.

        Args:
            context: JSON field or manifest path where validation failed.
            detail: Schema mismatch explanation.

        Returns:
            Constructed `RookPyError` with `RookPyErrorCode.CARGO_METADATA_INVALID`.
        """
        return cls(ErrorPayload(RookPyErrorCode.CARGO_METADATA_INVALID, context, detail))

    @classmethod
    def invalid_cli_args(cls, detail: str) -> RookPyError:
        """Constructs an `INVALID_CLI_ARGS` variant of `RookPyError`.

        Args:
            detail: Usage or flag validation failure message.

        Returns:
            Constructed `RookPyError` with `RookPyErrorCode.INVALID_CLI_ARGS`.
        """
        return cls(ErrorPayload(RookPyErrorCode.INVALID_CLI_ARGS, "cli", detail))

    @classmethod
    def line_budget_exceeded(cls, summary: str) -> RookPyError:
        """Constructs a `LINE_BUDGET_EXCEEDED` variant of `RookPyError`.

        Args:
            summary: Semicolon-joined list of oversized file paths and line counts.

        Returns:
            Constructed `RookPyError` with `RookPyErrorCode.LINE_BUDGET_EXCEEDED`.
        """
        return cls(ErrorPayload(RookPyErrorCode.LINE_BUDGET_EXCEEDED, "line-budget", summary))
