from pathlib import Path
import shutil
import tempfile
import unittest

from integrity import apply_hunks
from verify_archive import verify


class CombinedArchiveIntegrity(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "archive"
        shutil.copytree(Path(__file__).resolve().parent, self.root)

    def test_portable_gate_and_capture_population(self):
        result = verify(self.root)
        self.assertEqual(result["tests"], {"passed": 1515, "failed": 0, "ignored": 3})
        self.assertEqual(result["coreObservations"], 96)

    def test_unlisted_nested_archive_is_rejected(self):
        (self.root / "components/unlisted").mkdir()
        (self.root / "components/unlisted/archive.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            verify(self.root)

    def test_missing_component_inventory_is_rejected(self):
        (self.root / "components/core-archive.json").unlink()
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            verify(self.root)

    def test_changed_compressed_map_is_rejected(self):
        path = self.root / "packet/full-gate/compiler-inputs.json.gz"
        path.write_bytes(path.read_bytes() + b"changed")
        with self.assertRaisesRegex(ValueError, "identity differs"):
            verify(self.root)

    def test_duplicate_inventory_key_is_rejected(self):
        path = self.root / "archive.json"
        path.write_bytes(b'{"schemaVersion":1,' + path.read_bytes()[1:])
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            verify(self.root)

    def test_patch_context_preserves_original_line_endings(self):
        lines = [b"index aaa..bbb 100644\n", b"--- a/source\n", b"+++ b/source\n", b"@@ -1 +1,2 @@ function\n", b" original\r\n", b"+added\r\n"]
        self.assertEqual(apply_hunks(b"original\r\n", lines), b"original\r\nadded\r\n")
        with self.assertRaisesRegex(ValueError, "patch base differs"):
            apply_hunks(b"original\n", lines)


if __name__ == "__main__":
    unittest.main()
