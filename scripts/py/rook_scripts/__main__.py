# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
"""Executable `python3 -m rook_scripts` module entrypoint."""

from __future__ import annotations

import sys

from rook_scripts.cli import main

sys.exit(int(main()))
