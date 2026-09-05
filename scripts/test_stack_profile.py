import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

from stack_profile import child_environment, hash_files, stability, validate_report


class StackProfileTests(unittest.TestCase):
    def test_provenance_includes_untracked_content_and_detects_changes(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "tracked.rs").write_text("before", encoding="utf-8")
            (root / "new.rs").write_text("new", encoding="utf-8")
            before = hash_files(root, ["tracked.rs", "new.rs"])
            reordered = hash_files(root, ["new.rs", "tracked.rs", "new.rs"])
            self.assertEqual(before, reordered)
            (root / "new.rs").write_text("changed", encoding="utf-8")
            after = hash_files(root, ["tracked.rs", "new.rs"])
            self.assertNotEqual(before["sha256"], after["sha256"])
            self.assertEqual(stability(before["sha256"], before["sha256"], after["sha256"], "binary", "binary"), "stale")
            self.assertEqual(stability("source", "source", "source", "before", "after"), "stale")
            self.assertEqual(stability("source", "source", "source", "binary", "binary"), "stable")

    def test_child_environment_removes_only_the_stack_override(self):
        original = {"RUST_MIN_STACK": "12345678", "RUSTFLAGS": "-C opt-level=1", "PATH": "tools"}
        self.assertEqual(child_environment(original), {"RUSTFLAGS": "-C opt-level=1", "PATH": "tools"})
        self.assertIn("RUST_MIN_STACK", original)

    def test_validation_rejects_a_missing_ordinary_caller(self):
        document = {
            "schema_version": 1,
            "metric": "max_observed_frame_address_displacement_bytes",
            "rust_min_stack_present": False,
            "cargo_profile": "dev",
            "runs": [{"thread_kind": "executable_main", "reports": []}],
        }
        with self.assertRaisesRegex(ValueError, "both ordinary caller kinds"):
            validate_report(document, "wizc", "dev")


if __name__ == "__main__":
    unittest.main()
