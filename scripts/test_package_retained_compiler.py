import errno
import hashlib
import json
from pathlib import Path
import shutil
import tarfile
import tempfile
from unittest import TestCase, main
from unittest.mock import patch

import bootstrap_artifacts
import package_retained_compiler as producer
from package_release import package
from release_artifacts import capture
from seed import RUST
from verify_release_archive import REQUIRED


COMMIT = "a" * 40
TREE = "b" * 40
REPOSITORY = "wizards-ecosystem/wizards-ink"
SOURCE = {"revision": COMMIT, "tree": TREE, "sha256": "c" * 64, "dirty": False}
VERSION = "0.3.0"
STEM = f"wzi-{VERSION}-{producer.TARGET}"
STAGE_B = b"test compiler B"
TOOLCHAIN = b'release = "0.3.0"\ntarget = "linux"\ncurrent = "2026"\nlevels = ["2026"]\n'


def put(path: Path, content: bytes) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


def record(path: Path, data: dict) -> bytes:
    content = json.dumps(data).encode()
    put(path, content)
    return content


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class RetainedPackaging(TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.root = self.directory / "source"
        self.reference = self.directory / "reference"
        self.replay = self.directory / "replay"
        self.dist = self.directory / "dist"
        self.dist.mkdir()
        self.out = self.dist / f"{STEM}.tar.gz"
        self.bundle = self.directory / "candidate"
        (self.bundle / "dist").mkdir(parents=True)
        self.stock = self.directory / "staging" / STEM
        self.seed = self.directory / "seed.json"
        self.enterContext(patch.object(producer, "ROOT", self.root))
        self.enterContext(patch.object(bootstrap_artifacts, "ROOT", self.root))
        self.provenance = self.enterContext(patch.object(bootstrap_artifacts, "provenance", return_value=SOURCE))
        self.enterContext(patch.object(bootstrap_artifacts.platform, "system", return_value="Linux"))
        self.enterContext(patch.object(bootstrap_artifacts.platform, "machine", return_value="x86_64"))

        lib = self.reference / "toolchain" / "lib" / "wizzy"
        toolchain = self.reference / "toolchain"
        for name, data in (("wzi", b"stage zero"), ("wizrun", b"wizrun"), ("wizfiles", b"wizfiles")):
            put(toolchain / "bin" / name, data).chmod(0o755)
        for name in ("wizhost", "rust-lld"):
            put(lib / "bin" / name, name.encode()).chmod(0o755)
        for name in producer.RUNTIME_ARCHIVES.values():
            put(lib / producer.TARGET / name, name.encode())
        for name in ("COPYRIGHT.html", "COPYRIGHT-library.html"):
            put(lib / name, name.encode())
        put(lib / "lib" / "libLLVM.so", b"linker library")
        put(lib / "std" / "prelude.wzi", b"prelude")
        put(lib / "skill" / "SKILL.md", b"skill")
        put(lib / "toolchain.toml", TOOLCHAIN)
        put(self.root / "crates/wzi/skill/SKILL.md", b"skill")
        for name in REQUIRED[:-1]:
            put(self.root / name, name.encode())

        for name, data in (("Cargo.lock", b'[[package]]\nname = "wzi"\nversion = "0.3.0"\n'),
                           ("rust-toolchain.toml", b"pinned Rust")):
            put(self.root / name, data)
            put(self.reference / "inputs" / name, data)
        put(self.root / "compiler" / "main.wzi", b"program")
        for side, stage in (("first", "B"), ("second", "C")):
            base = self.reference / "builds" / side
            put(base / "A", b"test compiler A")
            put(base / stage, STAGE_B).chmod(0o755)
            put(base / f"{stage}.wzm", b"test compiler image")
            put(base / "compiler" / "main.wzi", b"program")
            put(base / "toolchain/lib/wizzy/std/prelude.wzi", b"prelude")
            put(base / "toolchain/lib/wizzy/toolchain.toml", TOOLCHAIN)
        original = self.reference / "toolchain" / "bin"
        manifest = {
            "kind": "wizzy-bootstrap-v1", "source": SOURCE,
            "artifacts": bootstrap_artifacts.artifacts(self.reference),
            "host": bootstrap_artifacts.fingerprint(original / "wzi"),
            "host_tools": bootstrap_artifacts.tree_fingerprint(original),
            "image_host": bootstrap_artifacts.fingerprint(toolchain / bootstrap_artifacts.IMAGE_HOST),
        }
        before = record(self.reference / "manifest.json", manifest)
        put(self.replay / "reference.json", before)
        rebuilt = record(self.replay / "bootstrap" / "manifest.json", {**manifest, "source": None})
        frozen = record(self.seed, {"kind": "wizzy-seed-inputs-v2", "revision": COMMIT, "tree": TREE,
                                    "source": {"sha256": SOURCE["sha256"]}, "vendor": {}, "rust": RUST})
        self.replay_sha = sha(record(self.replay / "replay.json", {
            "kind": "wizzy-seed-replay-v2", "source": SOURCE, "seed_sha256": sha(frozen), "hops": [],
            "reference_sha256": sha(before), "bootstrap_sha256": sha(rebuilt),
        }))
        shutil.copytree(toolchain, self.stock)
        for name in ("wzi", "wizrun", "wizfiles"):
            put(self.stock / "bin" / name, f"musl {name}".encode()).chmod(0o755)
        put(self.stock / "lib/wizzy/bin/wizhost", b"musl program host").chmod(0o755)
        for name in REQUIRED:
            put(self.stock / name, b"notices" if name == "third-party-notices.txt" else name.encode())
        self.substrate()

    def substrate(self, commit=COMMIT):
        provenance = self.bundle / "candidate-build.json"
        package(self.stock, self.bundle / "dist" / f"{STEM}.tar.gz", "tar.gz")
        capture(self.bundle / "dist", provenance, VERSION, commit, ["2026"], REPOSITORY, 1, 1, "workflow_dispatch")
        self.approved = sha(provenance.read_bytes())

    def build(self, **changes):
        return producer.build_archive(**{
            "commit": COMMIT, "version": VERSION, "reference": self.reference, "seed": self.seed,
            "replay": self.replay, "replay_receipt_sha256": self.replay_sha,
            "bundle": self.bundle, "provenance_sha256": self.approved,
            "repository": REPOSITORY, "output": self.out, **changes,
        })

    def test_emits_exact_stage_b_and_preserves_the_retained_toolchain(self):
        out, checksum = self.build()
        self.assertEqual(checksum, sha(out.read_bytes()))
        self.assertEqual(out.stat().st_mode & 0o777, 0o600)
        with tarfile.open(out, "r:gz") as archive:
            for path, data in (
                ("bin/wzi", STAGE_B), ("bin/wizrun", b"musl wizrun"),
                ("lib/wizzy/bin/wizhost", b"musl program host"), ("third-party-notices.txt", b"notices"),
                ("lib/wizzy/skill/SKILL.md", b"skill"), ("lib/wizzy/std/prelude.wzi", b"prelude"),
                (f"lib/wizzy/{producer.TARGET}/libwizbin.a", b"libwizbin.a"),
            ):
                with archive.extractfile(f"{STEM}/{path}") as content:
                    self.assertEqual(content.read(), data)
        self.assertEqual((self.reference / "toolchain" / "bin" / "wzi").read_bytes(), b"stage zero")
        elsewhere = self.directory / "again"
        elsewhere.mkdir()
        _, repeated = self.build(output=elsewhere / out.name)
        self.assertEqual(repeated, checksum)

    def test_rehearses_the_packaged_stage_b_before_writing_output(self):
        def inspect(extracted):
            self.assertEqual(extracted.parent.name, "installed")
            self.assertEqual((extracted / "bin" / "wzi").read_bytes(), STAGE_B)
            self.assertEqual((extracted / "bin" / "wizrun").read_bytes(), b"musl wizrun")
            self.assertFalse(self.out.exists())

        with patch.object(producer, "rehearse", side_effect=inspect) as run:
            self.build(rehearse_install=True)
        run.assert_called_once()
        self.assertTrue(self.out.exists())

    def test_changed_archive_identity_is_not_kept(self):
        def complete(_):
            self.enterContext(patch.object(producer, "samestat", return_value=False))

        with patch.object(producer, "rehearse", side_effect=complete):
            with self.assertRaisesRegex(ValueError, "archive changed during the install rehearsal"):
                self.build(rehearse_install=True)
        self.assertFalse(self.out.exists())

    def test_changed_archive_digest_is_not_kept(self):
        def complete(_):
            self.enterContext(patch.object(producer, "archive_digest", return_value="0" * 64))

        with patch.object(producer, "rehearse", side_effect=complete):
            with self.assertRaisesRegex(ValueError, "archive changed during the install rehearsal"):
                self.build(rehearse_install=True)
        self.assertFalse(self.out.exists())

    def test_unrunnable_packaged_stage_b_does_not_write_output(self):
        with self.assertRaises(OSError) as error:
            self.build(rehearse_install=True)
        self.assertEqual(error.exception.errno, errno.ENOEXEC)
        self.assertFalse(self.out.exists())

    def test_successor_receipt_does_not_run_the_rehearsal(self):
        receipt = self.replay / "replay.json"
        replay = json.loads(receipt.read_bytes())
        replay["hops"] = [{"revision": "d" * 40}]
        self.replay_sha = sha(record(receipt, replay))
        with patch.object(producer, "rehearse") as run:
            with self.assertRaisesRegex(ValueError, "root seed replay"):
                self.build(rehearse_install=True)
        run.assert_not_called()
        self.assertFalse(self.out.exists())

    def test_rejects_other_revision(self):
        with self.assertRaisesRegex(ValueError, "release checkout"):
            self.build(commit="d" * 40)
        self.assertFalse(self.out.exists())

    def test_rejects_dirty_source_before_staging(self):
        self.provenance.return_value = {**SOURCE, "dirty": True}
        with self.assertRaisesRegex(ValueError, "working tree state"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_other_replay_manifest(self):
        manifest = self.replay / "bootstrap" / "manifest.json"
        manifest.write_bytes(manifest.read_bytes() + b"\n")
        with self.assertRaisesRegex(ValueError, "does not bind"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_unapproved_replay_receipt(self):
        with self.assertRaisesRegex(ValueError, "manifest SHA-256 mismatch"):
            self.build(replay_receipt_sha256="0" * 64)
        self.assertFalse(self.out.exists())

    def test_rejects_a_different_retained_reference(self):
        put(self.replay / "reference.json", b"other reference")
        with self.assertRaisesRegex(ValueError, "different bootstrap reference"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_archive_extraction_uses_the_verified_snapshot(self):
        original = self.bundle / "dist" / f"{STEM}.tar.gz"
        checked = producer.checked_archive

        def mutate_input_after_snapshot(verified, stem):
            original.write_bytes(b"mutated archive")
            return checked(verified, stem)

        with patch.object(producer, "checked_archive", side_effect=mutate_input_after_snapshot):
            out, _ = self.build()
        with tarfile.open(out, "r:gz") as archive:
            with archive.extractfile(f"{STEM}/bin/wzi") as file:
                self.assertEqual(file.read(), STAGE_B)

    def test_rejects_changed_retained_compiler(self):
        put(self.reference / "builds" / "first" / "B", b"different binary")
        with self.assertRaisesRegex(ValueError, "retained outputs disagree"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_changed_standard_library(self):
        put(self.stock / "lib/wizzy/std/prelude.wzi", b"unrecorded prelude")
        self.substrate()
        with self.assertRaisesRegex(ValueError, "standard library or metadata differs"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_unapproved_substrate_provenance(self):
        with self.assertRaisesRegex(ValueError, "provenance differs"):
            self.build(provenance_sha256="0" * 64)
        self.assertFalse(self.out.exists())

    def test_rejects_substrate_from_another_commit(self):
        self.substrate(commit="d" * 40)
        with self.assertRaisesRegex(ValueError, "source mismatch"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_changed_substrate_archive(self):
        put(self.bundle / "dist" / f"{STEM}.tar.gz", b"unapproved archive")
        with self.assertRaisesRegex(ValueError, "substrate archive differs"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_changed_substrate_runtime(self):
        put(self.stock / "lib/wizzy" / producer.TARGET / "libwizbin.a", b"other runtime")
        self.substrate()
        with self.assertRaisesRegex(ValueError, "runtime or linker differs"):
            self.build()
        self.assertFalse(self.out.exists())

    def test_rejects_unrunnable_helpers_before_publishing_the_archive(self):
        for name in ("bin/wizrun", "bin/wizfiles", "lib/wizzy/bin/wizhost", "lib/wizzy/bin/rust-lld"):
            helper = self.stock / name
            helper.chmod(0o644)
            self.substrate()
            with self.subTest(name=name), tempfile.TemporaryDirectory(dir=self.dist) as output:
                out = Path(output) / self.out.name
                with self.assertRaisesRegex(ValueError, f"not executable: .*/{name}$"):
                    self.build(output=out)
                self.assertFalse(out.exists())
            helper.chmod(0o755)

    def test_never_replaces_a_previous_archive(self):
        put(self.out, b"existing")
        with self.assertRaisesRegex(ValueError, "output already exists"):
            self.build()
        self.assertEqual(self.out.read_bytes(), b"existing")


if __name__ == "__main__":
    main()
