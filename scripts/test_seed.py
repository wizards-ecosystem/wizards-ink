from contextlib import redirect_stderr
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import seed


class SeedManifestTests(unittest.TestCase):
    def test_replay_checks_both_manifest_pins_before_materializing(self):
        inputs, reference = Path("seed.json"), Path("reference.json")
        source = {
            "kind": "wizzy-seed-inputs-v2",
            "revision": "1" * 40,
            "tree": "2" * 40,
            "source": {"path": "source.tar", "sha256": "3" * 64},
            "vendor": {"path": "vendor.tar.gz", "sha256": "4" * 64},
            "rust": seed.RUST,
        }
        exact = {inputs: json.dumps(source).encode(), reference: b'{"kind":"wizzy-bootstrap-v1"}'}
        pins = {path: hashlib.sha256(raw).hexdigest() for path, raw in exact.items()}
        for changed in (inputs, reference):
            with (
                self.subTest(manifest=changed),
                patch.object(Path, "resolve", lambda path, **_: path),
                patch.object(Path, "read_bytes", autospec=True) as read,
                patch.object(seed, "archive") as archive,
                patch.object(seed.tempfile, "TemporaryDirectory") as work,
            ):
                read.side_effect = lambda path: exact[path] + (b"\n" if path == changed else b"")
                with self.assertRaisesRegex(ValueError, rf"manifest SHA-256 mismatch: {changed}"):
                    seed.replay(inputs, Path("replay"), reference, manifest_sha256=pins[inputs],
                                reference_sha256=pins[reference], hops=[], record=None)
                archive.assert_not_called()
                work.assert_not_called()
                self.assertEqual(seed.manifest_bytes(changed, None)[0], exact[changed] + b"\n")
                read.side_effect = exact.__getitem__
                self.assertEqual(seed.manifest_bytes(changed, pins[changed]), (exact[changed], pins[changed]))



class SuccessorPinTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.enterContext(patch.object(seed, "RUST", {}))
        self.seed = self.bundle("0")
        self.next = self.bundle("1")
        self.last = self.bundle("2")
        products = {"B": "compiled", "toolchain": "substrate"}
        self.reference = self.pin("bootstrap.json", {"kind": "wizzy-bootstrap-v1",
                                  "source": self.seed.inputs().identity, "artifacts": products})
        self.hop = self.pin("first-hop.json", {
            "kind": "wizzy-compiler-hop-v1",
            "parent": {"revision": "0" * 40, "reference_sha256": self.reference.sha256,
                       "inputs_sha256": self.seed.sha256, "compiler": "compiled", "toolchain": "substrate"},
            "source": self.next.inputs().identity, "inputs_sha256": self.next.sha256, "artifacts": products,
        })

    def pin(self, name, document):
        path = self.root / name
        path.write_text(json.dumps(document), encoding="utf-8")
        return seed.PinnedManifest(path, seed.digest(path))

    def bundle(self, digit):
        source = self.root / f"source-{digit}"
        source.write_text(digit, encoding="utf-8")
        archive = {"path": source.name, "sha256": seed.digest(source)}
        return self.pin(f"inputs-{digit}.json", {"kind": "wizzy-seed-inputs-v2",
                        "revision": digit * 40, "tree": digit * 40, "source": archive,
                        "vendor": archive, "rust": {}})

    def test_chain_keeps_the_verified_hash_as_the_next_parent(self):
        first, candidate = seed.successors(self.seed.inputs(), self.reference.path,
                                            [(self.next.inputs(), self.hop)], self.last.inputs())
        self.assertEqual(first.reference_sha256, self.hop.sha256)
        self.assertEqual(candidate.header["parent"]["reference_sha256"], self.hop.sha256)
        self.assertEqual(candidate.header["parent"]["inputs_sha256"], self.next.sha256)
        self.assertIsNone(candidate.reference_sha256)

    def test_cli_rejects_each_wrong_pin_before_compiling(self):
        out = self.root / "out"
        for field, pin in enumerate((self.next, self.hop, self.last)):
            with self.subTest(field=field), patch.object(seed.Inputs, "materialize") as materialize:
                pins = [self.next.sha256, self.hop.sha256, self.last.sha256]
                pins[field] = "f" * 64
                args = ["seed.py", "--manifest", str(self.seed.path), "--manifest-sha256", self.seed.sha256,
                        "--against", str(self.reference.path), "--against-sha256", self.reference.sha256,
                        "--hop", str(self.next.path), pins[0], str(self.hop.path), pins[1],
                        "--record-hop", str(self.last.path), pins[2], "--out", str(out)]
                with patch.object(seed.sys, "argv", args), redirect_stderr(io.StringIO()) as errors:
                    self.assertEqual(seed.main(), 1)
                self.assertIn(f"manifest SHA-256 mismatch: {pin.path}", errors.getvalue())
                materialize.assert_not_called()
                self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
