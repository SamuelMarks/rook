# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""100% branch-coverage tests for `rook_scripts.precommit_audit`."""

from __future__ import annotations

from pathlib import Path

import pytest

from rook_scripts.errors import RookPyError, RookPyErrorCode
from rook_scripts.ports import InMemoryFsAdapter
from rook_scripts.precommit_audit import SourceLang, audit_line_budgets, classify_source_lang


def test_classify_source_lang_covers_all_extensions() -> None:
    """Verifies `classify_source_lang` across `.rs`, `.py`, `.sh`, and ignored files."""
    assert classify_source_lang(Path("lib.rs")) == SourceLang.RUST
    assert classify_source_lang(Path("cli.py")) == SourceLang.PYTHON
    assert classify_source_lang(Path("run.sh")) == SourceLang.SHELL
    assert classify_source_lang(Path("README.md")) == SourceLang.OTHER


def test_audit_line_budgets_enforces_soft_and_hard_thresholds() -> None:
    """Verifies `audit_line_budgets` soft warnings, hard failures, and report-only mode."""
    root = Path("/ws")
    fs = InMemoryFsAdapter(
        {
            Path("/ws/README.md"): "a\n" * 50,
            Path("/ws/ok.rs"): "a\n" * 5,
            Path("/ws/soft.py"): "a\n" * 8,
            Path("/ws/hard.sh"): "a\n" * 12,
        }
    )

    # Report-only mode records hard violations without raising.
    rep = audit_line_budgets(
        root,
        fs,
        hard_max_lines=10,
        soft_max_lines=6,
        enforce_hard_limit=False,
    )
    assert rep.checked_files == 3
    assert rep.soft_warnings == (("/ws/soft.py", 8),)
    assert rep.hard_violations == (("/ws/hard.sh", 12),)

    # Enforced mode raises `LINE_BUDGET_EXCEEDED` when `hard_violations` is non-empty.
    with pytest.raises(RookPyError) as hard_err:
        audit_line_budgets(root, fs, hard_max_lines=10, soft_max_lines=6, enforce_hard_limit=True)
    assert hard_err.value.code == RookPyErrorCode.LINE_BUDGET_EXCEEDED

    # Enforced mode succeeds cleanly when all files are within `hard_max_lines`.
    ok_rep = audit_line_budgets(
        root,
        fs,
        hard_max_lines=20,
        soft_max_lines=6,
        enforce_hard_limit=True,
    )
    assert ok_rep.hard_violations == ()

    # Invalid budget configurations raise `INVALID_CLI_ARGS`.
    with pytest.raises(RookPyError) as bad_budget:
        audit_line_budgets(root, fs, hard_max_lines=5, soft_max_lines=10)
    assert bad_budget.value.code == RookPyErrorCode.INVALID_CLI_ARGS
