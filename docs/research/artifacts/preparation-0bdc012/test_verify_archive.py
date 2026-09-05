import hashlib
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import tempfile
import unittest


sys.dont_write_bytecode = True
SOURCE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("checkpoint_verifier", SOURCE / "verify_archive.py")
VERIFY = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(VERIFY)


class ArchiveIntegrity(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "archive"
        shutil.copytree(SOURCE, self.root)

    def test_retained_archive_and_evidence_match(self):
        manifest = VERIFY.verify_inventory(self.root)
        inputs, proof, _ = VERIFY.verify_evidence(self.root)
        self.assertIn("verify_archive.py", manifest["files"])
        self.assertEqual(len(inputs["files"]), proof["fileCount"])

    def test_missing_payload_is_rejected(self):
        (self.root / "rust-gate/fmt.log").unlink()
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            VERIFY.verify_inventory(self.root)

    def test_same_size_modified_payload_is_rejected(self):
        path = self.root / "rust-gate/clippy.log"
        before = path.read_bytes()
        path.write_bytes(bytes([before[0] ^ 1]) + before[1:])
        with self.assertRaisesRegex(ValueError, "SHA256 differs"):
            VERIFY.verify_inventory(self.root)

    def test_unlisted_nested_archive_json_is_rejected(self):
        path = self.root / "extra/archive.json"
        path.parent.mkdir()
        path.write_text("{}", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "inventory differs"):
            VERIFY.verify_inventory(self.root)

    def test_duplicate_keys_and_nonlocal_paths_are_rejected(self):
        path = self.root / "duplicate.json"
        path.write_text('{"files": {}, "files": {}}', encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "duplicate JSON key"):
            VERIFY.read_json(path)
        for name in ("../outside", "/absolute", "C:/absolute", "folder\\file", "folder/../file", "./file"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                VERIFY.local_file(self.root, name)

    def test_linked_record_missing_or_changed_is_rejected(self):
        path = self.root / "record.json"
        original = b'{"result": "pass"}'
        record = {"bytes": len(original), "sha256": hashlib.sha256(original).hexdigest()}
        with self.assertRaisesRegex(ValueError, "missing file"):
            VERIFY.check_file(self.root, path.name, record)
        path.write_bytes(original)
        self.assertEqual(VERIFY.check_file(self.root, path.name, record), original)
        path.write_bytes(b'{"result": "fail"}')
        with self.assertRaisesRegex(ValueError, "SHA256 differs"):
            VERIFY.check_file(self.root, path.name, record)


if __name__ == "__main__":
    unittest.main()
