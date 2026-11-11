import hashlib
import unittest
from pathlib import Path

REGISTRY = Path(__file__).resolve().parent.parent / "crates/wizc/tests/fixtures/packages/registry"


def tree_digest(root: Path) -> str:
    files = sorted(
        (path.relative_to(root).as_posix().encode(), path.read_bytes())
        for path in root.rglob("*")
        if path.is_file()
    )
    listing = b"".join(
        name + b"\0" + hashlib.sha256(content).hexdigest().encode() + b"\n"
        for name, content in files
    )
    return hashlib.sha256(listing).hexdigest()


class TreeDigest(unittest.TestCase):
    def test_every_fixture_artifact_is_named_by_the_hashlib_digest_of_its_tree(self):
        artifacts = sorted((REGISTRY / "artifacts").iterdir())
        self.assertTrue(artifacts)
        for artifact in artifacts:
            self.assertEqual(tree_digest(artifact), artifact.name)


if __name__ == "__main__":
    unittest.main()
