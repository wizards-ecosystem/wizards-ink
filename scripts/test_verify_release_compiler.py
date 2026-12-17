import gzip
import hashlib
import io
import json
import tarfile
import unittest

from seed import RUST
from verify_release_compiler import TARGET, stage_b, verify_archive

COMMIT = "a" * 40
TREE = "b" * 40
STEM = f"wzi-0.1.0-{TARGET}"
HOST = b"stage 0 test compiler"
COMPILER = b"stage B test compiler"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def digest(data):
    return {"bytes": len(data), "sha256": sha(data)}


def encoded(record):
    return json.dumps(record, sort_keys=True).encode()


def evidence(*, target=TARGET, omit=(), change=(), dirty=False, mutate="", hops=None):
    source_hash = sha(b"test source")
    source = {"revision": COMMIT, "tree": TREE, "sha256": source_hash, "dirty": dirty}
    seed = encoded({
        "kind": "wizzy-seed-inputs-v2", "revision": COMMIT, "tree": TREE,
        "source": {"path": "source.tar", "sha256": source_hash},
        "vendor": {"path": "vendor.tar", "sha256": sha(b"test vendor")}, "rust": RUST,
    })
    artifacts = {
        "target": target, "first/A": digest(b"A"), "second/A": digest(b"A"),
        "B": digest(COMPILER), "C": digest(COMPILER),
        "B.wzm": digest(b"image"), "C.wzm": digest(b"image"),
    }
    for name in omit:
        del artifacts[name]
    for name in change:
        artifacts[name] = digest(b"test mismatch")
    reference = {
        "kind": "wizzy-bootstrap-v1", "source": source, "host": digest(HOST),
        "host_tools": {"files": 1, "sha256": sha(HOST)}, "image_host": digest(b"host"), "artifacts": artifacts,
    }
    rebuilt = encoded({**reference, "source": None, "artifacts": {
        **artifacts, **({"C": digest(b"other C")} if mutate == "artifacts" else {}),
    }})
    reference = encoded(reference)
    receipt = encoded({
        "kind": "wizzy-seed-replay-v1" if mutate == "legacy" else "wizzy-seed-replay-v2", "source": source,
        "hops": [] if hops is None else hops,
        "seed_sha256": sha(seed), "reference_sha256": sha(reference),
        "bootstrap_sha256": sha(rebuilt),
    })
    return (
        reference + (b"\n" if mutate == "reference" else b""),
        seed + (b"\n" if mutate == "seed" else b""),
        receipt,
        rebuilt + (b"\n" if mutate == "rebuilt" else b""),
    )


def packed(binaries, helper_mode=0o755):
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:gz", format=tarfile.USTAR_FORMAT) as archive:
        for binary in binaries:
            entry = tarfile.TarInfo(f"{STEM}/bin/wzi")
            entry.size = len(binary)
            entry.mode = 0o755
            archive.addfile(entry, io.BytesIO(binary))
        for path in ("bin/wizrun", "bin/wizfiles", "lib/wizzy/bin/wizhost", "lib/wizzy/bin/rust-lld"):
            entry = tarfile.TarInfo(f"{STEM}/{path}")
            entry.size = 1
            entry.mode = helper_mode
            archive.addfile(entry, io.BytesIO(b"x"))
    stream.seek(0)
    return stream


class ReleaseCompilerTest(unittest.TestCase):
    def test_only_matching_stage_b_and_evidence_pass(self):
        expected = stage_b(COMMIT, TREE, *evidence())
        self.assertEqual(verify_archive(packed([COMPILER]), STEM, expected), f"{STEM}/bin/wzi")
        for binaries, error in (
            ([HOST], "differs from recorded stage B"),
            ([], "release archive lacks"),
            ([COMPILER, COMPILER], "unsupported release archive member"),
        ):
            with self.subTest(binaries=binaries), self.assertRaisesRegex(ValueError, error):
                verify_archive(packed(binaries), STEM, expected)
        for commit, tree, error in (
            (COMMIT.upper(), TREE, "expected full release commit and tree"),
            (COMMIT, TREE[:-1], "expected full release commit and tree"),
            ("f" * 40, TREE, "frozen seed differs"),
            (COMMIT, "f" * 40, "frozen seed differs"),
        ):
            with self.subTest(commit=commit, tree=tree), self.assertRaisesRegex(ValueError, error):
                stage_b(commit, tree, *evidence())
        for options, error in (
            ({"target": "x86_64-unknown-linux-gnu"}, "reference is not for"),
            ({"dirty": True}, "reference differs from the clean release source"),
            ({"omit": ("second/A",)}, "missing bootstrap artifact pair: first/A and second/A"),
            ({"change": ("second/A",)}, "bootstrap artifacts disagree: first/A and second/A"),
            ({"change": ("C",)}, "bootstrap artifacts disagree: B and C"),
            ({"change": ("C.wzm",)}, "bootstrap artifacts disagree: B.wzm and C.wzm"),
            ({"mutate": "seed"}, "replay receipt does not bind"),
            ({"mutate": "reference"}, "replay receipt does not bind"),
            ({"mutate": "rebuilt"}, "replay receipt does not bind"),
            ({"mutate": "artifacts"}, "replay artifact digests differ"),
            ({"mutate": "legacy"}, "expected a wizzy-seed-replay-v2"),
            ({"hops": [{"revision": "another-revision"}]}, "without successor hops"),
            ({"hops": ""}, "without successor hops"),
        ):
            with self.subTest(options=options), self.assertRaisesRegex(ValueError, error):
                stage_b(COMMIT, TREE, *evidence(**options))

    def test_installed_helpers_must_be_executable_by_nonowners(self):
        expected = stage_b(COMMIT, TREE, *evidence())
        with self.assertRaisesRegex(ValueError, "not executable: .*/bin/wizrun"):
            verify_archive(packed([COMPILER], helper_mode=0o700), STEM, expected)

    def test_archive_rejects_trailing_payload(self):
        expected = stage_b(COMMIT, TREE, *evidence())
        archive = packed([COMPILER]).getvalue() + gzip.compress(b"extra bytes")
        with self.assertRaisesRegex(ValueError, "unexpected trailing data"):
            verify_archive(io.BytesIO(archive), STEM, expected)


if __name__ == "__main__":
    unittest.main()
