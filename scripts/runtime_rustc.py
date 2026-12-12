#!/usr/bin/env python3
"""Supply local path mappings after Cargo has computed each runtime unit's identity."""

import json
import os
import sys


def main():
    rustc, *args = sys.argv[1:]
    mappings = json.loads(os.environ["WIZZY_RUNTIME_PREFIXES"])
    if "OUT_DIR" in os.environ and "CARGO_PKG_NAME" in os.environ:
        package = os.environ["CARGO_PKG_NAME"] + "-" + os.environ["CARGO_PKG_VERSION"]
        mappings.append([os.environ["OUT_DIR"], "cargo-build/" + package])
    flags = [f"--remap-path-prefix={source}={name}" for source, name in mappings]
    os.execvp(rustc, [rustc, *args, *flags])


if __name__ == "__main__":
    main()
