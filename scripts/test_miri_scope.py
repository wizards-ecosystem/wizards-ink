import io
import unittest
from contextlib import contextmanager, redirect_stderr, redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory

import miri_scope
from miri_scope import (
    ITEM,
    JIT_ONLY,
    MISSING,
    REACHED,
    UNCOUNTED,
    UNREACHED,
    Site,
    SourceError,
    check,
    filters,
    holds,
    masked,
    render,
    unsafe_sites,
)

HEAP = """\
//! unsafe { in a doc comment is not a block }

/// unsafe impl in a doc comment is not an item
unsafe impl Send for Rooted {}

fn word(&self) -> usize {
    // SAFETY: an unsafe { in a line comment is not a block either.
    unsafe { self.ptr.as_ref().header.word.get() }
}

fn text() -> &'static str {
    let brace = '{';
    let quote = '\\'';
    let text = "not unsafe { here } // nor here";
    let raw = r#"unsafe { "quoted" }"#;
    unsafe {
        if reused {
            reset(&mut node.value, value);
        } else {
            ptr.write(node);
        }
    }
}

unsafe fn drop_value<T>(ptr: NonNull<u8>) {
    unsafe { ManuallyDrop::drop(&mut ptr.as_mut().value) };
}
"""

UNIFY = """\
impl TyParts {
    fn take(ty: Ty) -> Self {
        unsafe {
            match &*ty {
                Ty::Int => Self::Int,
            }
        }
    }
}
"""

CHILD = """#[test]
#[cfg_attr(miri, ignore = "Miri cannot spawn the child process")]
fn spawns_a_child() {}

// #[cfg_attr(miri, ignore)]
// fn commented_out() {}

#[cfg_attr(miri, ignore)]
#[should_panic]
fn ignored_then_panics() {}

#[test]
fn runs_everywhere() {}
"""

JIT = """\
fn publish(&mut self, len: usize) {
    // SAFETY: JIT-only: compiled code wrote every slot below `len` before
    // publishing it.
    unsafe { self.values.set_len(len) };
}

fn host(&mut self) -> &mut State {
    // Unlike the JIT-only publication above, a helper test drives this.
    // SAFETY: callers pass a live, exclusive pointer.
    unsafe { self.ptr.as_mut() }
}
"""

FILES = ("src/heap.rs", "src/unify.rs")


def lcov(records: dict[str, dict[int, int]]) -> str:
    lines = []
    for name, counts in records.items():
        lines.append(f"SF:{name}")
        for at, hits in sorted(counts.items()):
            lines.append(f"DA:{at},{hits}")
        lines.append("end_of_record")
    return "\n".join(lines) + "\n"


class Fixture:
    """A root with the two sources, and a report written per test."""

    def __init__(self, root: Path):
        self.root = root
        (root / "src").mkdir()
        (root / "src" / "heap.rs").write_text(HEAP, encoding="utf-8")
        (root / "src" / "unify.rs").write_text(UNIFY, encoding="utf-8")
        self.report = root / "scope.lcov"

    def heap(self) -> str:
        return str(self.root / "src" / "heap.rs")

    def unify(self) -> str:
        return str(self.root / "src" / "unify.rs")

    def rows(self, report: str):
        self.report.write_text(report, encoding="utf-8")
        return check(self.report, self.root, FILES)

    def full(self) -> str:
        return lcov(
            {
                self.heap(): {8: 3, 17: 1, 18: 1, 19: 1, 21: 0, 26: 2},
                self.unify(): {3: 5, 4: 5, 5: 5},
            }
        )


@contextmanager
def fixture():
    with TemporaryDirectory() as directory:
        yield Fixture(Path(directory))


class FilterTests(unittest.TestCase):
    def test_the_set_is_the_heap_module_the_two_named_tests_and_the_native_state_tests(self):
        arguments = filters()
        self.assertEqual(
            arguments[:6],
            [
                "interp::heap::",
                "interp::value::tests::list_window_laws_ignore_hidden_storage_and_handle_aliasing",
                "check::types::unifier_tests::"
                "controlled_unification_preserves_left_to_right_parent_mismatch_and_probe_isolation",
                "native::continuation::",
                "native::helper_tests::",
                "native::tests::",
            ],
        )
        self.assertNotIn("interp::", arguments)
        for analysis in ("native::", "native::dataflow::", "native::preparation::", "native::sign::"):
            self.assertNotIn(analysis, arguments)
        for name in (
            "a_thousand_loads_in_one_machine_publish_once_and_consult_the_root_once",
            "cancelled_and_panicking_machines_leave_literal_counts_alone",
            "sixty_four_threads_and_sixty_four_machines_share_one_node_per_text",
            "every_recursive_heap_payload_drops_iteratively_on_a_small_stack",
        ):
            self.assertNotIn(name, arguments)

    def test_every_test_ignored_under_miri_is_skipped_by_name_and_nothing_else_is(self):
        arguments = filters()
        skipped = [name for flag, name in zip(arguments, arguments[1:]) if flag == "--skip"]
        self.assertIn("fresh_built_allocation_failure_aborts_before_building", skipped)
        self.assertEqual(skipped, miri_scope.miri_ignored_tests(miri_scope.ROOT))
        self.assertEqual(
            arguments,
            list(miri_scope.TESTS) + [part for name in skipped for part in ("--skip", name)],
        )
        with TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / miri_scope.SOURCES / "child.rs"
            source.parent.mkdir(parents=True)
            source.write_text(CHILD, encoding="utf-8")
            self.assertEqual(
                miri_scope.miri_ignored_tests(root), ["ignored_then_panics", "spawns_a_child"]
            )
            self.assertEqual(
                filters(root),
                list(miri_scope.TESTS)
                + ["--skip", "ignored_then_panics", "--skip", "spawns_a_child"],
            )

    def test_the_command_line_prints_one_argument_per_line(self):
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(miri_scope.main(["--filters"]), 0)
        self.assertEqual(out.getvalue().split("\n")[:-1], filters())

    def test_every_gated_file_exists_and_the_heap_carries_blocks(self):
        for relative in miri_scope.FILES:
            self.assertTrue((miri_scope.ROOT / relative).is_file(), relative)
        heap = (miri_scope.ROOT / miri_scope.FILES[0]).read_text(encoding="utf-8")
        blocks = [site for site in unsafe_sites(heap) if site.kind == "block"]
        self.assertGreater(len(blocks), 20)

    def test_the_native_tier_is_gated_and_its_jit_only_blocks_are_the_five_publications(self):
        self.assertIn("crates/wizc/src/native.rs", miri_scope.FILES)
        source = (miri_scope.ROOT / "crates/wizc/src/native.rs").read_text(encoding="utf-8")
        lines = source.splitlines()
        jit = [
            lines[site.first - 1].strip()
            for site in unsafe_sites(source)
            if site.kind == "block" and miri_scope.jit_only(lines, site)
        ]
        self.assertEqual(
            jit,
            [
                "unsafe { self.entries.set_len(len) };",
                "unsafe { nodes.set_len(len) };",
                "unsafe { values.set_len(len) };",
                "unsafe {",
                "entry: unsafe {",
            ],
        )


class SiteTests(unittest.TestCase):
    def test_comments_and_literals_are_blanked_but_keep_their_lines(self):
        text = masked(HEAP)
        self.assertEqual(text.count("\n"), HEAP.count("\n"))
        self.assertEqual(len(text), len(HEAP))
        self.assertNotIn("doc comment", text)
        self.assertNotIn("nor here", text)
        self.assertNotIn("quoted", text)
        self.assertIn("&'static str", text)
        self.assertNotIn("'{'", text)
        self.assertNotIn("SAFETY", text)

    def test_blocks_and_items_are_found_outside_comments_and_literals(self):
        self.assertEqual(
            unsafe_sites(HEAP),
            [
                Site("impl", 4, 4),
                Site("block", 8, 8),
                Site("block", 16, 22),
                Site("block", 26, 26),
            ],
        )
        self.assertEqual(unsafe_sites(UNIFY), [Site("block", 3, 7)])

    def test_block_comments_and_escapes_do_not_hide_or_invent_a_block(self):
        source = "/* unsafe { */ let c = '\\u{1F600}'; /* /* nested */ } */\nunsafe { a }\n"
        self.assertEqual(unsafe_sites(source), [Site("block", 2, 2)])

    def test_an_unclosed_block_is_an_error(self):
        with self.assertRaises(SourceError):
            unsafe_sites("fn f() {\n    unsafe { let inner = { 1;\n}\n")


class CheckTests(unittest.TestCase):
    def test_positive_control_every_block_reached_holds_and_names_each_site(self):
        with fixture() as fix:
            rows = fix.rows(fix.full())
            self.assertTrue(holds(rows))
            self.assertEqual(
                [(row.file, row.site.first, row.status) for row in rows],
                [
                    ("src/heap.rs", 4, ITEM),
                    ("src/heap.rs", 8, REACHED),
                    ("src/heap.rs", 16, REACHED),
                    ("src/heap.rs", 26, REACHED),
                    ("src/unify.rs", 3, REACHED),
                ],
            )
            text = render(rows)
            self.assertIn("src/heap.rs:16-22 block reached", text)
            self.assertIn("src/heap.rs:4 impl not executable", text)
            self.assertIn("4 of 4 unsafe blocks reached; 1 unsafe impl items listed", text)
            self.assertNotIn("unreached:", text)

    def test_negative_control_a_block_reached_by_no_test_fails_and_is_named(self):
        with fixture() as fix:
            rows = fix.rows(
                lcov(
                    {
                        fix.heap(): {8: 3, 17: 0, 18: 0, 19: 0, 21: 0, 26: 2},
                        fix.unify(): {3: 5, 4: 5, 5: 5},
                    }
                )
            )
            self.assertFalse(holds(rows))
            self.assertEqual([row.status for row in rows if row.site.first == 16], [UNREACHED])
            text = render(rows)
            self.assertIn("3 of 4 unsafe blocks reached", text)
            self.assertIn("unreached: src/heap.rs:16-22 (unreached)", text)

    def test_a_block_with_no_counted_lines_and_a_missing_file_both_fail(self):
        with fixture() as fix:
            rows = fix.rows(lcov({fix.heap(): {8: 3, 17: 1, 26: 2}}))
            self.assertFalse(holds(rows))
            statuses = {(row.file, row.site.first): row.status for row in rows}
            self.assertEqual(statuses[("src/heap.rs", 26)], REACHED)
            self.assertEqual(statuses[("src/unify.rs", 3)], MISSING)
            rows = fix.rows(lcov({fix.heap(): {8: 3, 17: 1, 26: 2}, fix.unify(): {9: 1}}))
            self.assertFalse(holds(rows))
            statuses = {(row.file, row.site.first): row.status for row in rows}
            self.assertEqual(statuses[("src/unify.rs", 3)], UNCOUNTED)

    def test_windows_paths_and_repeated_records_are_merged(self):
        with fixture() as fix:
            heap = fix.heap().replace("/", "\\")
            report = (
                f"SF:{heap}\nDA:8,0\nDA:17,0\nDA:26,1\nend_of_record\n"
                f"SF:{heap}\nDA:8,2\nDA:17,1\nend_of_record\n"
                f"SF:{fix.unify()}\nDA:4,1\nend_of_record\n"
            )
            self.assertTrue(holds(fix.rows(report)))

    def test_a_jit_only_block_is_listed_under_its_heading_and_not_required(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "src" / "jit.rs").write_text(JIT, encoding="utf-8")
            report = root / "scope.lcov"
            jit = str(root / "src" / "jit.rs")
            report.write_text(lcov({jit: {4: 0, 10: 7}}), encoding="utf-8")
            rows = check(report, root, ("src/jit.rs",))
            self.assertEqual(
                [(row.site.first, row.status) for row in rows],
                [(4, f"{JIT_ONLY}, unreached"), (10, REACHED)],
            )
            self.assertTrue(holds(rows))
            text = render(rows)
            self.assertIn("1 of 1 unsafe blocks reached", text)
            self.assertIn("JIT-only blocks, listed and not required: 1", text)
            self.assertIn("jit-only: src/jit.rs:4-4 (JIT-only, unreached)", text)
            self.assertNotIn("unreached: src/jit.rs:4", text)

    def test_a_comment_that_only_mentions_jit_only_does_not_exempt_its_block(self):
        with TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            (root / "src" / "jit.rs").write_text(JIT, encoding="utf-8")
            report = root / "scope.lcov"
            jit = str(root / "src" / "jit.rs")
            report.write_text(lcov({jit: {4: 0, 10: 0}}), encoding="utf-8")
            rows = check(report, root, ("src/jit.rs",))
            self.assertEqual([row.status for row in rows], [f"{JIT_ONLY}, unreached", UNREACHED])
            self.assertFalse(holds(rows))
            self.assertIn("unreached: src/jit.rs:10-10 (unreached)", render(rows))

    def test_a_malformed_report_is_refused(self):
        with fixture() as fix:
            with self.assertRaises(SourceError):
                fix.rows("DA:1,1\n")
            with self.assertRaises(SourceError):
                fix.rows("SF:x\nDA:one,1\n")

    def test_the_command_line_exit_code_follows_the_gate(self):
        with fixture() as fix:
            original = (miri_scope.ROOT, miri_scope.FILES)
            miri_scope.ROOT, miri_scope.FILES = fix.root, FILES
            try:
                fix.report.write_text(fix.full(), encoding="utf-8")
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(miri_scope.main(["--check", str(fix.report)]), 0)
                self.assertIn("4 of 4 unsafe blocks reached", out.getvalue())

                fix.report.write_text(
                    lcov({fix.heap(): {8: 1, 17: 1, 26: 1}}), encoding="utf-8"
                )
                out = io.StringIO()
                with redirect_stdout(out):
                    self.assertEqual(miri_scope.main(["--check", str(fix.report)]), 1)
                self.assertIn("unreached: src/unify.rs:3-7 (file not in report)", out.getvalue())

                with redirect_stderr(io.StringIO()) as err:
                    self.assertEqual(miri_scope.main(["--check", str(fix.root / "absent")]), 2)
                self.assertIn("absent", err.getvalue())
            finally:
                miri_scope.ROOT, miri_scope.FILES = original


if __name__ == "__main__":
    unittest.main()
