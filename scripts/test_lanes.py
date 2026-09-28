import io
import subprocess
import sys
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory

import lanes

SCRIPT = Path(__file__).with_name("lanes.py")

ROADMAP = """# Roadmap

## Program map

A row is `held` or `open`.

## v0.3: Foundation

### M1: Repair

| ID | Status | Decision | Depends on | Record | Acceptance |
| --- | --- | --- | --- | --- | --- |
| G-001 | held | The first repair | none | none yet | met |
| G-002 | open | A ready row | G-001 | none yet | a condensed test |
| G-003 | open | A second ready row | G-001 | none yet | a condensed test |
| G-004 | open | A blocked row | G-002 | none yet | a condensed test |
| G-005 | open | A parked ready row | G-001 | none yet | a condensed test |
"""

LANES = """# Contributor lanes

## Lanes

| Lane | Owns | Rows | Holds | Exit |
| --- | --- | --- | --- | --- |
| alpha | src/alpha/ notes/alpha.md | G-002 | shared-page carved | G-002 is held |
| beta | src/beta/ | G-003 | none | G-003 is held |

## Shared surfaces

| Surface | Path | Why shared | Held by | For |
| --- | --- | --- | --- | --- |
| shared-page | notes/shared.md | Both lanes describe it | alpha | G-002 |
| carved | src/beta/hot.rs | Both lanes reach it | alpha | G-002 |

## Parked ready rows

| Rows | Why parked |
| --- | --- |
| G-005 | Waiting on an owner-operated run |

## Reserved paths

| Path | Why reserved |
| --- | --- |
| ROADMAP.md | Only the owner moves a row |
"""

TREE = [
    "ROADMAP.md",
    "docs/lanes.md",
    "src/alpha/one.rs",
    "src/alpha/two.rs",
    "src/beta/mod.rs",
    "src/beta/hot.rs",
    "src/betamax.rs",
    "notes/alpha.md",
    "notes/shared.md",
]


class Fixture:
    """A tree with a roadmap, a registry, and the files they name."""

    def __init__(self, stack, roadmap=ROADMAP, registry=LANES, extra=()):
        self.root = Path(stack.enter_context(TemporaryDirectory()))
        for name in list(TREE) + list(extra):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("placeholder\n", encoding="utf-8")
        self.write(roadmap, registry)

    def write(self, roadmap=None, registry=None):
        if roadmap is not None:
            (self.root / "ROADMAP.md").write_text(roadmap, encoding="utf-8")
        if registry is not None:
            (self.root / "docs/lanes.md").write_text(registry, encoding="utf-8")

    def defects(self):
        rows = lanes.read_roadmap((self.root / "ROADMAP.md").read_text(encoding="utf-8"))
        registry = lanes.read_registry(
            (self.root / "docs/lanes.md").read_text(encoding="utf-8")
        )
        return lanes.defects(rows, registry, self.root)

    def registry(self):
        return lanes.read_registry(
            (self.root / "docs/lanes.md").read_text(encoding="utf-8")
        )


def parked(rows, reason="Waiting on an owner-operated run"):
    return f"| Rows | Why parked |\n| --- | --- |\n| {rows} | {reason} |\n"


class ReadinessTest(unittest.TestCase):
    def test_ready_is_open_with_every_dependency_held(self):
        rows = lanes.read_roadmap(ROADMAP)
        self.assertEqual(sorted(lanes.ready_rows(rows)), ["G-002", "G-003", "G-005"])
        self.assertEqual(lanes.unmet("G-004", rows), ["G-002"])

    def test_a_row_whose_only_open_edge_is_a_hold_edge_is_ready(self):
        marked = ROADMAP.replace(
            "| G-004 | open | A blocked row | G-002 |",
            "| G-004 | open | A blocked row | G-001, G-002 (hold) |",
        )
        rows = lanes.read_roadmap(marked)
        self.assertIn("G-004", lanes.ready_rows(rows))
        self.assertEqual(lanes.unmet("G-004", rows), [])
        self.assertEqual(lanes.unmet("G-004", rows, hold=True), ["G-002"])

    def test_a_row_with_an_open_start_edge_is_blocked(self):
        marked = ROADMAP.replace(
            "| G-004 | open | A blocked row | G-002 |",
            "| G-004 | open | A blocked row | G-002, G-001 (hold) |",
        )
        rows = lanes.read_roadmap(marked)
        self.assertNotIn("G-004", lanes.ready_rows(rows))
        self.assertEqual(lanes.unmet("G-004", rows), ["G-002"])

    def test_an_unknown_annotation_is_a_registry_error(self):
        for annotated in ("G-002 (soft)", "G-002 hold", "G-002 (HOLD)", "G-002 (hold) (hold)"):
            broken = ROADMAP.replace(
                "| G-004 | open | A blocked row | G-002 |",
                f"| G-004 | open | A blocked row | {annotated} |",
            )
            with self.assertRaises(lanes.RegistryError, msg=annotated):
                lanes.read_roadmap(broken)

    def test_an_unknown_status_is_refused_rather_than_skipped(self):
        broken = ROADMAP.replace("| G-002 | open |", "| G-002 | blocked |")
        with self.assertRaises(lanes.RegistryError):
            lanes.read_roadmap(broken)

    def test_a_five_field_row_is_refused(self):
        broken = ROADMAP.replace(
            "| G-002 | open | A ready row | G-001 | none yet | a condensed test |",
            "| G-002 | A ready row | G-001 | none yet | a condensed test |",
        )
        with self.assertRaises(lanes.RegistryError):
            lanes.read_roadmap(broken)


class PrefixTest(unittest.TestCase):
    def test_a_directory_prefix_matches_only_on_a_segment_boundary(self):
        self.assertTrue(lanes.covers("src/beta/", "src/beta/mod.rs"))
        self.assertFalse(lanes.covers("src/beta/", "src/betamax.rs"))
        self.assertTrue(lanes.covers("notes/alpha.md", "notes/alpha.md"))
        self.assertFalse(lanes.covers("notes/alpha.md", "notes/alpha.md.bak"))

    def test_overlap_is_symmetric_and_boundary_aware(self):
        self.assertTrue(lanes.overlap("src/", "src/beta/mod.rs"))
        self.assertTrue(lanes.overlap("src/beta/mod.rs", "src/"))
        self.assertFalse(lanes.overlap("src/beta/", "src/betamax.rs"))


class RegistryShapeTest(unittest.TestCase):
    def setUp(self):
        self.stack = __import__("contextlib").ExitStack()
        self.addCleanup(self.stack.close)

    def fixture(self, **kwargs):
        return Fixture(self.stack, **kwargs)

    def test_the_committed_shape_has_no_defect(self):
        self.assertEqual(self.fixture().defects(), [])

    def test_two_lanes_cannot_claim_the_same_path(self):
        broken = LANES.replace("| beta | src/beta/ |", "| beta | src/alpha/ |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("both claim" in defect for defect in found), found)

    def test_a_lane_cannot_own_a_reserved_path(self):
        broken = LANES.replace("| beta | src/beta/ |", "| beta | ROADMAP.md |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("reserved path" in defect for defect in found), found)

    def test_a_lane_path_must_exist(self):
        broken = LANES.replace("src/beta/ |", "src/gamma/ |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("not a directory" in defect for defect in found), found)

    def test_a_lane_path_must_be_a_plain_relative_path(self):
        broken = LANES.replace("| beta | src/beta/ |", "| beta | /src/beta/ |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("not a usable path" in defect for defect in found), found)

    def test_a_lane_with_no_row_is_inert(self):
        broken = LANES.replace(
            "| beta | src/beta/ | G-003 | none |", "| beta | src/beta/ |  | none |"
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("no row" in defect for defect in found), found)

    def test_a_lane_needs_an_exit_condition(self):
        broken = LANES.replace("| G-003 is held |", "| TBD |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("exit condition" in defect for defect in found), found)


class SurfaceTest(unittest.TestCase):
    def setUp(self):
        self.stack = __import__("contextlib").ExitStack()
        self.addCleanup(self.stack.close)

    def fixture(self, **kwargs):
        return Fixture(self.stack, **kwargs)

    def test_a_free_loan_outside_every_lane_grants_nothing(self):
        broken = LANES.replace(
            "| shared-page | notes/shared.md | Both lanes describe it | alpha | G-002 |",
            "| shared-page | notes/shared.md | Both lanes describe it | free | - |",
        ).replace("| G-002 | shared-page carved |", "| G-002 | carved |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("grants nothing" in defect for defect in found), found)

    def test_a_free_carve_out_is_allowed_because_it_subtracts(self):
        ok = LANES.replace(
            "| carved | src/beta/hot.rs | Both lanes reach it | alpha | G-002 |",
            "| carved | src/beta/hot.rs | Both lanes reach it | free | - |",
        ).replace("| G-002 | shared-page carved |", "| G-002 | shared-page |")
        self.assertEqual(self.fixture(registry=ok).defects(), [])

    def test_a_hold_must_serve_a_row_the_holder_is_working(self):
        broken = LANES.replace(
            "| shared-page | notes/shared.md | Both lanes describe it | alpha | G-002 |",
            "| shared-page | notes/shared.md | Both lanes describe it | alpha | G-003 |",
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("is not working" in defect for defect in found), found)

    def test_a_held_surface_must_be_listed_by_its_holder(self):
        broken = LANES.replace(
            "| G-002 | shared-page carved |", "| G-002 | carved |"
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("does not list" in defect for defect in found), found)

    def test_a_lane_cannot_claim_a_surface_another_lane_holds(self):
        broken = LANES.replace(
            "| beta | src/beta/ | G-003 | none |",
            "| beta | src/beta/ | G-003 | shared-page |",
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("does not hold" in defect for defect in found), found)

    def test_a_free_surface_may_not_name_a_row(self):
        broken = LANES.replace(
            "| carved | src/beta/hot.rs | Both lanes reach it | alpha | G-002 |",
            "| carved | src/beta/hot.rs | Both lanes reach it | free | G-002 |",
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("free but names a row" in defect for defect in found), found)


class AssignmentTest(unittest.TestCase):
    def setUp(self):
        self.stack = __import__("contextlib").ExitStack()
        self.addCleanup(self.stack.close)

    def fixture(self, **kwargs):
        return Fixture(self.stack, **kwargs)

    def test_every_ready_row_is_assigned_or_parked(self):
        broken = LANES.replace("| G-003 | none | G-003 is held |", "| G-002 | none | done |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("neither assigned nor parked" in defect for defect in found), found)

    def test_a_row_cannot_be_assigned_twice(self):
        broken = LANES.replace("| beta | src/beta/ | G-003 |", "| beta | src/beta/ | G-002 |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("assigned to both" in defect for defect in found), found)

    def test_a_blocked_row_cannot_be_assigned(self):
        broken = LANES.replace(
            "| beta | src/beta/ | G-003 |", "| beta | src/beta/ | G-003, G-004 |"
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("waits on G-002" in defect for defect in found), found)

    def test_a_held_row_cannot_be_assigned(self):
        broken = LANES.replace(
            "| beta | src/beta/ | G-003 |", "| beta | src/beta/ | G-003, G-001 |"
        )
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("is held and still assigned" in defect for defect in found), found)

    def test_an_unknown_row_is_refused(self):
        broken = LANES.replace("| beta | src/beta/ | G-003 |", "| beta | src/beta/ | G-777 |")
        found = self.fixture(registry=broken).defects()
        self.assertTrue(any("no roadmap row" in defect for defect in found), found)

    def test_a_parked_row_must_be_ready_and_unassigned(self):
        blocked = LANES.replace(parked("G-005"), parked("G-004"))
        found = self.fixture(registry=blocked).defects()
        self.assertTrue(any("not ready to start" in defect for defect in found), found)

        both = LANES.replace(parked("G-005"), parked("G-003"))
        found = self.fixture(registry=both).defects()
        self.assertTrue(any("parked and assigned" in defect for defect in found), found)

    def test_a_parked_row_is_parked_once(self):
        twice = LANES.replace(
            parked("G-005"),
            "| Rows | Why parked |\n| --- | --- |\n| G-005 | One reason |\n| G-005 | Another |\n",
        )
        found = self.fixture(registry=twice).defects()
        self.assertTrue(any("parked twice" in defect for defect in found), found)


class GrantTest(unittest.TestCase):
    def setUp(self):
        self.stack = __import__("contextlib").ExitStack()
        self.addCleanup(self.stack.close)
        self.fix = Fixture(self.stack)
        subprocess.run(["git", "init", "-q"], cwd=self.fix.root, check=True)
        subprocess.run(["git", "add", "-A"], cwd=self.fix.root, check=True)

    def grant(self, name):
        registry = self.fix.registry()
        return lanes.grant(registry, registry.lanes[name], self.fix.root)

    def test_a_lane_gets_its_own_paths_and_the_surfaces_it_holds(self):
        self.assertEqual(
            self.grant("alpha"),
            [
                "notes/alpha.md",
                "notes/shared.md",
                "src/alpha/one.rs",
                "src/alpha/two.rs",
                "src/beta/hot.rs",
            ],
        )

    def test_a_carve_out_leaves_the_lane_it_sits_in(self):
        self.assertEqual(self.grant("beta"), ["src/beta/mod.rs"])

    def test_a_reserved_path_reaches_no_lane(self):
        for name in ("alpha", "beta"):
            self.assertNotIn("ROADMAP.md", self.grant(name))

    def test_a_neighbouring_name_is_not_swept_in(self):
        self.assertNotIn("src/betamax.rs", self.grant("beta"))


class CoverageTest(unittest.TestCase):
    """What a contract may name, including a file the task will create."""

    def setUp(self):
        self.registry = lanes.read_registry(LANES)

    def covers(self, lane, path):
        return lanes.coverage(self.registry, lane, path)

    def test_a_file_the_task_will_create_is_covered_by_a_directory_prefix(self):
        allowed, reason = self.covers("alpha", "src/alpha/three.rs")
        self.assertEqual((allowed, reason), (True, "inside the lane"))

    def test_another_lane_is_named_rather_than_a_bare_refusal(self):
        allowed, reason = self.covers("alpha", "src/beta/mod.rs")
        self.assertFalse(allowed)
        self.assertIn("lane beta", reason)

    def test_a_surface_names_its_holder(self):
        self.assertTrue(self.covers("alpha", "notes/shared.md")[0])
        allowed, reason = self.covers("beta", "notes/shared.md")
        self.assertFalse(allowed)
        self.assertIn("held by alpha", reason)

    def test_a_carve_out_is_refused_to_the_lane_it_sits_in(self):
        allowed, reason = self.covers("beta", "src/beta/hot.rs")
        self.assertFalse(allowed)
        self.assertIn("held by alpha", reason)

    def test_a_reserved_path_reaches_nobody(self):
        allowed, reason = self.covers("alpha", "ROADMAP.md")
        self.assertFalse(allowed)
        self.assertIn("reserved", reason)

    def test_an_unclaimed_path_sends_the_lane_to_the_owner(self):
        allowed, reason = self.covers("alpha", "notes/new.md")
        self.assertFalse(allowed)
        self.assertIn("ask the owner", reason)

    def test_a_neighbouring_name_is_not_covered(self):
        self.assertFalse(self.covers("beta", "src/betamax.rs")[0])


class CommandTest(unittest.TestCase):
    def run_script(self, root, *arguments):
        result = subprocess.run(
            [sys.executable, str(SCRIPT), "--root", str(root), *arguments],
            capture_output=True,
            text=True,
        )
        return result.returncode, result.stdout, result.stderr

    def setUp(self):
        self.stack = __import__("contextlib").ExitStack()
        self.addCleanup(self.stack.close)
        self.fix = Fixture(self.stack)
        subprocess.run(["git", "init", "-q"], cwd=self.fix.root, check=True)
        subprocess.run(["git", "add", "-A"], cwd=self.fix.root, check=True)

    def test_a_consistent_registry_checks_clean(self):
        code, _, err = self.run_script(self.fix.root, "--check")
        self.assertEqual((code, err), (0, ""))

    def test_an_inconsistent_registry_exits_one_and_says_why(self):
        self.fix.write(registry=LANES.replace("| beta | src/beta/ |", "| beta | src/alpha/ |"))
        code, _, err = self.run_script(self.fix.root, "--check")
        self.assertEqual(code, 1)
        self.assertIn("both claim", err)

    def test_an_unreadable_registry_exits_two(self):
        self.fix.write(registry="# Contributor lanes\n\nNo tables here.\n")
        code, _, err = self.run_script(self.fix.root, "--check")
        self.assertEqual(code, 2)
        self.assertIn("lanes:", err)

    def test_a_missing_file_exits_two(self):
        (self.fix.root / "docs/lanes.md").unlink()
        code, _, err = self.run_script(self.fix.root, "--check")
        self.assertEqual(code, 2)

    def test_the_report_names_the_frontier_and_what_blocks_the_rest(self):
        code, out, _ = self.run_script(self.fix.root)
        self.assertEqual(code, 0)
        self.assertIn("ready and unassigned: none", out)
        self.assertIn("G-004  waits on G-002", out)
        self.assertIn("exit: G-002 is held", out)

    def test_the_report_lists_the_hold_edges_an_assigned_row_still_waits_on(self):
        self.fix.write(
            roadmap=ROADMAP.replace(
                "| G-003 | open | A second ready row | G-001 |",
                "| G-003 | open | A second ready row | G-001, G-004 (hold) |",
            )
        )
        code, out, err = self.run_script(self.fix.root)
        self.assertEqual((code, err), (0, ""))
        self.assertIn("G-003 holds after G-004", out)
        self.assertNotIn("G-003  waits on", out)

    def test_the_report_names_a_ready_row_nobody_owns(self):
        self.fix.write(registry=LANES.replace("| G-003 | none | G-003 is held |", "| G-002 | none | done |"))
        code, _, err = self.run_script(self.fix.root)
        self.assertEqual(code, 1)
        self.assertIn("G-003 is ready and neither assigned nor parked", err)

    def test_one_lane_prints_its_candidate_paths(self):
        code, out, _ = self.run_script(self.fix.root, "--lane", "beta")
        self.assertEqual((code, out), (0, "src/beta/mod.rs\n"))

    def test_an_unknown_lane_exits_two(self):
        code, _, err = self.run_script(self.fix.root, "--lane", "gamma")
        self.assertEqual(code, 2)
        self.assertIn("no lane gamma", err)

    def test_covers_answers_yes_or_no_in_its_exit_code(self):
        code, out, _ = self.run_script(
            self.fix.root, "--covers", "alpha", "src/alpha/three.rs"
        )
        self.assertEqual((code, out.strip()), (0, "yes: inside the lane"))
        code, out, _ = self.run_script(self.fix.root, "--covers", "beta", "ROADMAP.md")
        self.assertEqual(code, 1)
        self.assertIn("no: reserved", out)


class RepositoryTest(unittest.TestCase):
    """The committed registry is the assignment this repository is working."""

    def test_the_committed_registry_is_consistent(self):
        root = SCRIPT.resolve().parent.parent
        buffer = io.StringIO()
        with redirect_stderr(buffer), redirect_stdout(io.StringIO()):
            code = lanes.main(["--check", "--root", str(root)])
        self.assertEqual((code, buffer.getvalue()), (0, ""))


if __name__ == "__main__":
    unittest.main()
