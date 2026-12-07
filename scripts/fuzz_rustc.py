#!/usr/bin/env python3
"""The fuzz build's rustc: AFL's coverage instruments this repository's crates and no dependency.

Coverage hooks inside Cranelift and regalloc2 cost most of an `engine_parties` execution and steer nothing the targets check.
"""

import os
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
COVERAGE = ("passes=sancov-module", "llvm-args=-sanitizer-coverage")


def without_coverage(args):
    kept = []
    flags = iter(args)
    for arg in flags:
        if arg == "-C":
            value = next(flags, "")
            if not value.startswith(COVERAGE):
                kept += [arg, value]
        elif not arg.startswith(tuple("-C" + flag for flag in COVERAGE)):
            kept.append(arg)
    return kept


rustc, *args = sys.argv[1:]
if not Path(os.environ.get("CARGO_MANIFEST_DIR", "/")).resolve().is_relative_to(ROOT):
    args = without_coverage(args)
os.execvp(rustc, [rustc, *args])
