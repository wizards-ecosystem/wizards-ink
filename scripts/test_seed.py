import hashlib
import json
from pathlib import Path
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


if __name__ == "__main__":
    unittest.main()
