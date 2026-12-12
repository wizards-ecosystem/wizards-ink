import contextlib
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import bootstrap_artifacts
import toolchain


class ToolchainStaging(unittest.TestCase):
    def test_component_runtime_is_required_and_covered_by_replay(self):
        host = "x86_64-unknown-linux-gnu"
        target = "x86_64-unknown-linux-musl"
        with tempfile.TemporaryDirectory() as temporary:
            checkout = Path(temporary)

            def file(name, content=b"fixture"):
                path = checkout / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(content)
                return path

            file(f"sysroot/lib/rustlib/{host}/bin/rust-lld{toolchain.EXE}")
            file("sysroot/bin/libLLVM-test.dll")
            for notice in ("COPYRIGHT.html", "COPYRIGHT-library.html"):
                file(f"sysroot/share/doc/rust/{notice}")
            target_lib = f"sysroot/lib/rustlib/{target}/lib"
            file(f"{target_lib}/self-contained/libc.a")
            for program in ("wzi", "wizrun", "wizfiles"):
                file(f"cargo/release/{program}{toolchain.EXE}")
            file(f"cargo/{target}/release/libwizbin.a", b"core archive")
            file("Cargo.lock")
            file("rust-toolchain.toml")
            rustc_output = (str(checkout / "sysroot"), f"host: {host}", str(checkout / target_lib))
            metadata = json.dumps({"target_directory": str(checkout / "cargo"), "packages": []})
            out = checkout / "out"
            root = out / "toolchain"
            with (
                patch.object(toolchain.platform, "system", return_value="Linux"),
                patch.object(toolchain.platform, "machine", return_value="x86_64"),
                patch.object(bootstrap_artifacts, "ROOT", checkout),
                patch.object(toolchain, "musl_compiler_env", return_value={}),
                patch.object(toolchain, "cargo_build"),
                patch.object(toolchain, "rustc", side_effect=rustc_output * 2),
                patch.object(toolchain.subprocess, "check_output", return_value=metadata),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                with self.assertRaises(FileNotFoundError):
                    toolchain.stage(root, None)
                self.assertFalse(root.exists())

                file(f"cargo/{target}/release/libwizbin_component.a", b"component archive")
                toolchain.stage(root, None)
                for build, compiler in (("first", "B"), ("second", "C")):
                    for program in ("A", compiler):
                        file(f"out/builds/{build}/{program}{toolchain.EXE}")
                    file(f"out/builds/{build}/{compiler}.wzm")
                    for source in ("compiler", "std"):
                        file(f"out/builds/{build}/{source}/main.wzi")

                bootstrap_artifacts.capture_inputs(out)
                bootstrap_artifacts.record(out, None, None)
                bootstrap_artifacts.verify_retained(out)
                bootstrap_artifacts.verify_checkout(out)
                guest = root / "bin" / f"wizfiles{toolchain.EXE}"
                original = guest.read_bytes()
                guest.write_bytes(b"substituted helper")
                with self.assertRaises(ValueError):
                    bootstrap_artifacts.verify_retained(out)
                guest.write_bytes(original)
                for name in ("Cargo.lock", "rust-toolchain.toml"):
                    current = checkout / name
                    original = current.read_bytes()
                    current.write_bytes(b"changed checkout")
                    bootstrap_artifacts.verify_retained(out)
                    with self.assertRaises(ValueError, msg=name):
                        bootstrap_artifacts.verify_checkout(out)
                    with self.assertRaises(ValueError, msg=name):
                        bootstrap_artifacts.record(out, None, None)
                    current.write_bytes(original)
                    retained = out / "inputs" / name
                    retained.write_bytes(b"changed snapshot")
                    with self.assertRaises(ValueError, msg=name):
                        bootstrap_artifacts.verify_retained(out)
                    retained.write_bytes(original)
                for name in (f"bin/rust-lld{toolchain.EXE}", "bin/libLLVM-test.dll", f"{target}/libc.a", f"{target}/libwizbin_component.a"):
                    staged = root / "lib" / "wizzy" / name
                    original = staged.read_bytes()
                    staged.write_bytes(b"changed input")
                    with self.assertRaises(ValueError, msg=name):
                        bootstrap_artifacts.verify_retained(out)
                    staged.write_bytes(original)
