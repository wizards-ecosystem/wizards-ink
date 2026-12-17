import hashlib
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

TOOL = Path(__file__).resolve().with_name("packet.py")
NAMES = "roster reserve cart window retry lease snapshot crates backlog failover mirrors teardown batches renders spinner postings".split()


class PacketTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.repo = Path(self.temp.name)
        self.git("init", "-q")
        self.git("config", "user.email", "fixture@example.invalid")
        self.git("config", "user.name", "Fixture")
        self.git("config", "commit.gpgsign", "false")
        materials = self.repo / "evals/predictability"
        self.snippets = materials / "snippets"
        self.snippets.mkdir(parents=True)
        (materials / "reader-sheet.md").write_bytes(b"Frozen sheet\n")
        self.names = [f"s{n:02}_{name}.wzi" for n, name in enumerate(NAMES, 1)]
        for name in self.names:
            (self.snippets / name).write_bytes(name.encode() + b"\n")
        (materials / "expected").mkdir()
        for path in ("answer-key.md", "expected/s01_roster.txt", "snippets/s01_decoy.wzi"):
            (materials / path).write_bytes(b"NOT FOR READERS")
        self.git("add", "evals")
        self.git("commit", "-qm", "Frozen fixtures")
        self.rev = self.git("rev-parse", "HEAD")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()

    def run_tool(self, *args):
        return subprocess.run([sys.executable, str(TOOL), *map(str, args)], cwd=self.repo,
                              capture_output=True, text=True)

    def test_all_rotations_contain_only_exact_frozen_bytes(self):
        (self.snippets / self.names[0]).write_bytes(b"wrong working tree")
        self.git("commit", "-qam", "Later fixture")
        self.git("replace", self.rev, "HEAD")
        for reader in range(1, 7):
            for sitting in (1, 2):
                with self.subTest(reader=reader, sitting=sitting):
                    archive = self.repo / f"{reader}-{sitting}.zip"
                    row = self.run_tool(self.rev, f"R{reader}", sitting, archive)
                    self.assertEqual(row.returncode, 0, row.stderr)
                    self.assertEqual(row.stdout.split(), [self.rev, f"R{reader}", str(sitting),
                                     hashlib.sha256(archive.read_bytes()).hexdigest()])
                    start = (reader - 1) * 2 + (sitting - 1) * 8
                    names = [self.names[(start + i) % 16] for i in range(8)]
                    with zipfile.ZipFile(archive) as packet:
                        self.assertEqual(packet.namelist(), ["reader-sheet.md"] +
                                         [f"{i:02}/{n}" for i, n in enumerate(names, 1)])
                        self.assertEqual(packet.read("reader-sheet.md"), b"Frozen sheet\n")
                        for i, name in enumerate(names, 1):
                            self.assertEqual(packet.read(f"{i:02}/{name}"), name.encode() + b"\n")

    def test_is_reproducible_and_preserves_existing_output(self):
        for name in ("a.zip", "b.zip"):
            self.assertEqual(self.run_tool(self.rev, "R4", 2, name).returncode, 0)
        a = (self.repo / "a.zip").read_bytes()
        self.assertEqual(a, (self.repo / "b.zip").read_bytes())
        self.assertNotEqual(self.run_tool(self.rev, "R5", 2, "a.zip").returncode, 0)
        self.assertEqual(a, (self.repo / "a.zip").read_bytes())

    def test_refuses_noncommit_and_bad_position(self):
        self.git("tag", "-a", "v-fixture", "-m", "fixture")
        for ref in ["HEAD", self.rev[:8], self.git("rev-parse", "HEAD^{tree}"),
                    self.git("rev-parse", "refs/tags/v-fixture")]:
            self.assertNotEqual(self.run_tool(ref, "R1", 1, "no.zip").returncode, 0)
        for reader, sitting in [("R0", 1), ("R7", 1), ("R1", 3)]:
            self.assertNotEqual(self.run_tool(self.rev, reader, sitting, "no.zip").returncode, 0)
        self.assertFalse((self.repo / "no.zip").exists())

    def test_refuses_missing_or_nonregular_member(self):
        name = f"evals/predictability/snippets/{self.names[0]}"
        oid = self.git("rev-parse", "HEAD:" + name)
        self.git("update-index", "--cacheinfo", f"120000,{oid},{name}")
        self.git("commit", "-qm", "Nonregular fixture")
        self.assertNotEqual(self.run_tool(self.git("rev-parse", "HEAD"), "R1", 1, "no.zip").returncode, 0)
        self.git("update-index", "--force-remove", name)
        self.git("commit", "-qm", "Missing fixture")
        self.assertNotEqual(self.run_tool(self.git("rev-parse", "HEAD"), "R1", 1, "no.zip").returncode, 0)
        self.assertFalse((self.repo / "no.zip").exists())


if __name__ == "__main__":
    unittest.main()
