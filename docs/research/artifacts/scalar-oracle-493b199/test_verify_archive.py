from pathlib import Path
import shutil
import tempfile
import unittest

from verify_archive import apply_hunks, verify


class ArchiveIntegrity(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "archive"
        shutil.copytree(Path(__file__).resolve().parent, self.root)

    def test_complete_archive_preserves_both_gate_results(self):
        result = verify(self.root)
        self.assertEqual(result["firstGate"]["failed"], 1)
        self.assertEqual(result["successfulGate"]["passed"], 1505)

    def test_unlisted_nested_inventory_is_rejected(self):
        nested = self.root / "extra"
        nested.mkdir()
        (nested / "archive.json").write_bytes(b"{}")
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            verify(self.root)

    def test_missing_payload_is_rejected(self):
        (self.root / "review/readback.json").unlink()
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            verify(self.root)

    def test_modified_gzip_payload_is_rejected(self):
        path = self.root / "scalar.patch.gz"
        path.write_bytes(path.read_bytes() + b"changed")
        with self.assertRaisesRegex(ValueError, "identity differs"):
            verify(self.root)

    def test_duplicate_inventory_key_is_rejected(self):
        path = self.root / "archive.json"
        path.write_bytes(b'{"schemaVersion":1,' + path.read_bytes()[1:])
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            verify(self.root)

    def test_wrong_patch_base_is_rejected(self):
        lines = [b"--- a/example\n", b"+++ b/example\n", b"@@ -1 +1,2 @@\n", b" original\r\n", b"+new\r\n"]
        self.assertEqual(apply_hunks(b"original\r\n", lines), b"original\r\nnew\r\n")
        with self.assertRaisesRegex(ValueError, "patch base differs"):
            apply_hunks(b"different\r\n", lines)


if __name__ == "__main__":
    unittest.main()
