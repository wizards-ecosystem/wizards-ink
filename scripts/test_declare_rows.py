import hashlib
import json
import shutil
import subprocess
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

import declare_rows

ROADMAP = """# Roadmap

## Program map

A row is `held` or `open`.

### M1: Repair

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-001 | held | The first repair | none | none yet | Held at `aaaaaaa` ([declaration](docs/declarations/m0.md)) |
| G-002 | open | A ready row | G-001 | none yet | Passes [the check](docs/decisions/0001-x.md) and [stage one](#stages) |
| G-003 | open | A row behind it | G-002 | none yet | A condensed test |
| G-004 | open | A row started on its design | G-001, G-002 (hold) | none yet | A condensed test |

### M2: Later

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-005 | open | A later row | G-001 | none yet | A later test |
"""

DAY = "2026-10-04"


def git(root, *args):
    return subprocess.run(
        ["git", *args], cwd=root, check=True, capture_output=True, text=True
    ).stdout.strip()


class DeclareTests(unittest.TestCase):
    def setUp(self):
        self.temp = TemporaryDirectory()
        base = Path(self.temp.name)
        self.root = base / "repo"
        (self.root / "docs" / "declarations").mkdir(parents=True)
        (self.root / "ROADMAP.md").write_bytes(ROADMAP.encode())
        (self.root / "docs" / "declarations" / "m0.md").write_bytes(b"# M0 declaration\n")
        git(self.root, "init", "-q")
        git(self.root, "add", "-A")
        git(self.root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "base")
        self.head = git(self.root, "rev-parse", "HEAD")
        self.bundle = base / "bundle"
        self.evidence = base / "evidence"
        self.make_evidence(self.head, "pass")

    def tearDown(self):
        self.temp.cleanup()

    def make_evidence(self, revision, status, tamper=False, jobs=("fuzz",), directory=None):
        directory = directory or self.evidence
        report = jobs[-1]
        files = {f"{report}/execution.json": b"{}\n", f"logs/{report}-0.log": b"ok\n"}
        for name, data in files.items():
            (directory / name).parent.mkdir(parents=True, exist_ok=True)
            (directory / name).write_bytes(data)
        manifest = {
            "kind": "nightly",
            "revision": revision,
            "status": status,
            "host": "Linux",
            "jobs": [{"name": job} for job in jobs],
            "files": {name: hashlib.sha256(data).hexdigest() for name, data in files.items()},
        }
        (directory / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
        if tamper:
            (directory / report / "execution.json").write_bytes(b"changed\n")

    def draft(self, *rows):
        return declare_rows.draft(self.root, list(rows), "HEAD", [self.evidence], DAY, "m1", self.bundle)

    def pages(self):
        pages = self.root / "docs" / "declarations"
        return sorted(path.name for path in pages.iterdir())

    def assert_refused_without_writing(self, *rows):
        before = self.pages()
        with self.assertRaises(declare_rows.DeclareError):
            self.draft(*rows)
        self.assertEqual(self.pages(), before)
        self.assertFalse(self.bundle.exists())

    def apply(self, record):
        return declare_rows.apply(self.root, record, "evidence-2027-01")

    def fill(self, record):
        text = record.read_text(encoding="utf-8").replace("FILL", "stated")
        record.write_bytes(text.encode())

    def test_a_draft_quotes_the_rows_and_retains_reports_not_logs(self):
        record = self.draft("G-002")
        text = record.read_text(encoding="utf-8")
        self.assertIn(f"| Source revision | `{self.head}` |", text)
        self.assertIn("](../docs/decisions/0001-x.md)", text)
        self.assertIn("](../ROADMAP.md#stages)", text)
        self.assertIn("FILL", text)
        artifacts = self.bundle / f"nightly-fuzz-{self.head[:7]}"
        self.assertTrue((artifacts / "fuzz" / "execution.json").is_file())
        self.assertTrue((artifacts / "manifest.json").is_file())
        self.assertFalse((artifacts / "logs").exists())
        digest = hashlib.sha256((artifacts / "manifest.json").read_bytes()).hexdigest()
        self.assertIn(f"`{artifacts.name}/manifest.json` SHA-256 `{digest}`", text)
        row = next(line for line in text.split("\n") if line.startswith("| G-002 "))
        self.assertTrue(row.endswith(" | FILL |"), row)
        self.assertIn("| Public wording | FILL", text)
        self.assertEqual(record.parent, self.bundle)
        self.assertEqual(self.pages(), ["m0.md"])

    def test_a_bundle_inside_the_tree_is_refused(self):
        with self.assertRaises(declare_rows.DeclareError) as refused:
            declare_rows.draft(
                self.root, ["G-002"], "HEAD", [self.evidence], DAY, "m1", self.root / "docs" / "evidence"
            )
        self.assertIn("inside the tree", str(refused.exception))
        self.assertEqual(self.pages(), ["m0.md"])
        self.assertFalse((self.root / "docs" / "evidence").exists())

    def test_a_page_name_carries_no_date(self):
        with self.assertRaises(declare_rows.DeclareError):
            declare_rows.draft(self.root, ["G-002"], "HEAD", [self.evidence], DAY, DAY, self.bundle)
        self.assertEqual(self.pages(), ["m0.md"])

    def test_nightly_runs_of_one_revision_are_retained_under_their_job_sets(self):
        five = ("compiler-memory", "asan", "soak", "coverage", "fuzz")
        nightly = self.evidence.parent / "nightly"
        miri = self.evidence.parent / "miri"
        self.make_evidence(self.head, "pass", jobs=five, directory=nightly)
        self.make_evidence(self.head, "pass", jobs=("miri",), directory=miri)
        record = declare_rows.draft(self.root, ["G-002"], "HEAD", [nightly, miri], DAY, "m1", self.bundle)
        text = record.read_text(encoding="utf-8")
        short = self.head[:7]
        for name, report in (
            (f"nightly-{'+'.join(five)}-{short}", "fuzz"),
            (f"nightly-miri-{short}", "miri"),
        ):
            artifacts = self.bundle / name
            self.assertTrue((artifacts / report / "execution.json").is_file())
            self.assertIn(f"`{name}/manifest.json` SHA-256 ", text)

    def test_the_record_names_its_declarer(self):
        text = self.draft("G-002").read_text(encoding="utf-8")
        self.assertIn("The owner declared G-002 held", text)
        shutil.rmtree(self.bundle)
        record = declare_rows.draft(
            self.root, ["G-002"], "HEAD", [self.evidence], DAY, "m1", self.bundle, "release-delegate"
        )
        text = record.read_text(encoding="utf-8")
        self.assertIn("The release delegate named under", text)
        self.assertIn("0167-the-integrator-declares-m1-rows-as-release-delegate.md", text)
        self.assertIn("The delegate accepts responsibility for it", text)
        self.assertNotIn("The owner declared", text)
        self.fill(record)
        self.assertEqual(self.apply(record), ["G-002"])
        page = (self.root / "docs" / "declarations" / "m1.md").read_text(encoding="utf-8")
        self.assertIn("| Declarer | The release delegate named under", page)
        self.assertIn("(../decisions/0167-", page)

    def test_the_release_delegate_declares_only_m1_rows(self):
        before = self.pages()
        with self.assertRaises(declare_rows.DeclareError) as refused:
            declare_rows.draft(
                self.root, ["G-002", "G-005"], "HEAD", [self.evidence], DAY, "m1", self.bundle, "release-delegate"
            )
        self.assertIn("G-005 is not an M1 row", str(refused.exception))
        self.assertNotIn("G-002", str(refused.exception))
        self.assertEqual(self.pages(), before)
        self.assertTrue(self.draft("G-005").is_file())

    def test_a_row_may_depend_on_another_in_the_batch(self):
        self.assertTrue(self.draft("G-002", "G-003").is_file())

    def test_a_row_with_an_open_hold_edge_is_refused(self):
        self.assert_refused_without_writing("G-004")
        self.assertTrue(self.draft("G-002", "G-004").is_file())

    def test_unready_unknown_and_held_rows_are_refused(self):
        self.assert_refused_without_writing("G-003")
        self.assert_refused_without_writing("G-001")
        self.assert_refused_without_writing("G-999")

    def test_evidence_that_does_not_bind_the_revision_is_refused(self):
        self.make_evidence("0" * 40, "pass")
        self.assert_refused_without_writing("G-002")

    def test_failed_or_tampered_evidence_is_refused(self):
        self.make_evidence(self.head, "fail")
        self.assert_refused_without_writing("G-002")
        self.make_evidence(self.head, "pass", tamper=True)
        self.assert_refused_without_writing("G-002")

    def test_apply_refuses_an_unfinished_record(self):
        record = self.draft("G-002")
        with self.assertRaises(declare_rows.DeclareError):
            self.apply(record)
        self.assertEqual((self.root / "ROADMAP.md").read_bytes(), ROADMAP.encode())
        self.assertEqual(self.pages(), ["m0.md"])

    def test_apply_refuses_a_tag_that_is_not_an_evidence_tag(self):
        record = self.draft("G-002")
        self.fill(record)
        with self.assertRaises(declare_rows.DeclareError):
            declare_rows.apply(self.root, record, "v1.0.0")
        self.assertEqual(self.pages(), ["m0.md"])

    def test_apply_holds_the_rows_and_writes_only_a_pointer_to_the_page(self):
        record = self.draft("G-002", "G-003")
        self.fill(record)
        self.assertEqual(self.apply(record), ["G-002", "G-003"])
        roadmap = (self.root / "ROADMAP.md").read_text(encoding="utf-8")
        short = self.head[:7]
        cell = f"Held at `{short}` ([declaration](docs/declarations/m1.md))"
        for row in ("G-002", "G-003"):
            line = next(line for line in roadmap.split("\n") if line.startswith(f"| {row} "))
            self.assertIn(" | held | ", line)
            self.assertTrue(line.endswith(f"| {cell} |"), line)
        self.assertNotIn("\r", roadmap)
        page = (self.root / "docs" / "declarations" / "m1.md").read_text(encoding="utf-8")
        digest = hashlib.sha256(record.read_bytes()).hexdigest()
        self.assertIn("A row is held only as its record states", page)
        self.assertIn(f"| Source revision | `{self.head}` |", page)
        self.assertIn(f"| Declared | {DAY} |", page)
        self.assertIn(f"/blob/evidence-2027-01/evidence/{record.name}), SHA-256 `{digest}` |", page)
        self.assertIn("Rows: G-002, G-003\n", page)
        for bound_in_the_record in ("Limitation", "Public wording", "Acceptance", "stated"):
            self.assertNotIn(bound_in_the_record, page.replace("acceptance and limitations", ""))

    def test_a_later_batch_adds_a_section_and_applies_only_that_section(self):
        record = self.draft("G-002")
        self.fill(record)
        self.apply(record)
        git(self.root, "add", "-A")
        git(self.root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "held")
        head = git(self.root, "rev-parse", "HEAD")
        later = self.evidence.parent / "later"
        self.make_evidence(head, "pass", directory=later)
        again = declare_rows.draft(self.root, ["G-003"], "HEAD", [later], DAY, "m1", self.bundle)
        self.assertNotEqual(again, record)
        self.fill(again)
        self.assertEqual(self.apply(again), ["G-003"])
        page = (self.root / "docs" / "declarations" / "m1.md").read_text(encoding="utf-8")
        self.assertEqual(page.count("\n## Held at `"), 2)

    def test_a_second_draft_of_one_revision_is_refused(self):
        self.draft("G-002")
        with self.assertRaises(declare_rows.DeclareError):
            self.draft("G-003")

    def test_apply_refuses_a_revision_off_this_branch(self):
        record = self.draft("G-002")
        self.fill(record)
        text = record.read_text(encoding="utf-8").replace(self.head, "f" * 40)
        record.write_bytes(text.encode())
        with self.assertRaises(declare_rows.DeclareError):
            self.apply(record)
        self.assertEqual((self.root / "ROADMAP.md").read_bytes(), ROADMAP.encode())


if __name__ == "__main__":
    unittest.main()
